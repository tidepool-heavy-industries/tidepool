#!/usr/bin/env python3
"""Source-layout contracts for the native Buck Rust generator, without a build."""

import ast
import importlib.util
import json
import os
import pathlib
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from scripts.tests.test_buck2_profiles import resolve as profile_rules


GENERATOR = Path(__file__).resolve().parents[1] / "buck2-first-party.py"
FEATURES = GENERATOR.with_name("buck2_cargo_features.py")
PROFILE = GENERATOR.with_name("native-profile.toml")
TEST_OWNERSHIP = GENERATOR.with_name("test_source_ownership.py")


def declared_generator_list(name):
    """Read a source-owned cohort without importing the generator's CLI."""
    for statement in ast.parse(GENERATOR.read_text()).body:
        if isinstance(statement, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id == name
            for target in statement.targets
        ):
            return ast.literal_eval(statement.value)
    raise AssertionError(f"missing generator declaration: {name}")


class FirstPartySources(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.base = Path(temporary.name)
        self.root = self.base / "repo"
        (self.root / "scripts").mkdir(parents=True)
        subprocess.run(["git", "init", "--quiet", str(self.root)], check=True)
        workspace = self.root / ".exomonad/workspace"
        workspace.mkdir(parents=True)
        subprocess.run(["git", "init", "--quiet", str(workspace)], check=True)
        subprocess.run(["git", "-C", str(workspace), "-c", "user.name=fixture",
                        "-c", "user.email=fixture@invalid", "commit", "--quiet",
                        "--allow-empty", "-m", "workspace fixture"], check=True)
        self.workspace_revision = subprocess.check_output(
            ["git", "-C", str(workspace), "rev-parse", "HEAD"], text=True).strip()
        subprocess.run(["git", "-C", str(self.root), "update-index", "--add",
                        "--cacheinfo", "160000", self.workspace_revision,
                        ".exomonad/workspace"], check=True)
        shutil.copyfile(GENERATOR, self.root / "scripts/buck2-first-party.py")
        shutil.copyfile(FEATURES, self.root / "scripts/buck2_cargo_features.py")
        shutil.copyfile(PROFILE, self.root / "scripts/native-profile.toml")
        shutil.copyfile(TEST_OWNERSHIP, self.root / "scripts/test_source_ownership.py")
        shutil.copyfile(GENERATOR.with_name("native_test_aliases.py"), self.root / "scripts/native_test_aliases.py")
        contract = GENERATOR.parent.parent / "build/rust/execution-contract.py"
        (self.root / "build/rust").mkdir(parents=True)
        shutil.copyfile(contract, self.root / "build/rust/execution-contract.py")
        # The synthetic graph carries the real ownership registry, including
        # declared files that a selected case does not otherwise populate.
        spec = importlib.util.spec_from_file_location("fixture_test_ownership", TEST_OWNERSHIP)
        ownership = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(ownership)
        for sources in ownership.TEST_ONLY_SOURCES.values():
            for source in sources:
                self.write(source, "")
        self.bin = self.base / "bin"
        self.bin.mkdir()
        cargo = self.bin / "cargo"
        cargo.write_text("#!/usr/bin/env python3\nimport os, sys\n"
                         "from pathlib import Path\n"
                         "sys.stdout.write(Path(os.environ['BUCK_TEST_METADATA']).read_text())\n")
        cargo.chmod(0o755)
        self.write("tidepool/repr/Cargo.toml", "[package]\nname = 'tidepool-repr'\n")
        self.write("bridge/atomic-write/Cargo.toml", "[package]\nname = 'tidepool-atomic-write'\n")
        self.write("bridge/atomic-write/tests/fixtures/directory_fault.c", "fixture")
        self.write("tidepool/repr/src/lib.rs", "pub fn structural() {}\n")
        self.write("tidepool/repr/tests/suites/repr.rs", "\n".join(
            f'#[path = "../{name}.rs"] mod {name};'
            for name in ("execution_schema_contract", "execution_schema_codec",
                         "extend_checked_equivalence", "metadata_strictness", "strict_jsonl_directory")
        ))
        for module in ("execution_schema_codec", "extend_checked_equivalence",
                       "metadata_strictness", "strict_jsonl_directory"):
            self.write(f"tidepool/repr/tests/{module}.rs", "")
        self.write("tidepool/repr/tests/execution_schema_contract.rs",
                   'const FAULT: &str = include_str!("../../../bridge/atomic-write/tests/fixtures/directory_fault.c");\n')
        self.write("bridge/atomic-write/src/lib.rs", "pub fn write() {}\n")
        self.write("tidepool/heap/Cargo.toml", "[package]\nname = 'tidepool-heap'\n")
        self.write("tidepool/heap/src/lib.rs", "pub fn heap() {}\n")
        self.write("tidepool/heap/tests/gc_unit.rs", "#[test] fn gc() {}\n")
        self.write("tidepool/heap/tests/raw_scan_validation.rs", "#[test] fn scan() {}\n")
        self.write("tidepool/codegen/Cargo.toml", "[package]\nname = 'tidepool-codegen'\n")
        self.write("tidepool/codegen/src/lib.rs", "pub mod prepared_program { pub fn session_var_id(_: &str, _: &str) -> u64 { 0 } }\n")
        self.write("tidepool/codegen/tests/native_md5_link.rs", "#[test] fn linked() {}\n")
        self.write("tidepool/codegen/tests/prepared_control.rs", "#[test] fn full_suite() {}\n")
        for source in ("apply_tests.rs", "bytes_tests.rs", "caller_result_tests.rs",
                      "double_to_int_tests.rs", "entry_tests.rs", "foreign_apply_tests.rs",
                      "freer_boundary_tests.rs", "lifetime_tests.rs", "no_success_tests.rs",
                      "retention_tests.rs", "settlement_tests.rs", "tests.rs"):
            self.write(f"tidepool/codegen/src/prepared_program/{source}", "")
        self.write("bridge/atomic-write/tests/strict_directory.rs", "#[test] fn write() {}\n")
        self.write("tidepool/extract-cmd/Cargo.toml", "[package]\nname = 'tidepool-extract-cmd'\n")
        self.write("tidepool/extract-cmd/src/lib.rs", "pub fn frontend() {}\n")
        self.write("tidepool/extract-cmd/src/main.rs", "fn main() {}\n")
        self.write("tidepool/extract-cmd/src/fixtures/build_products_worker.rs", "fn main() {}\n")
        self.write("tidepool/bridge-derive/Cargo.toml", "[package]\nname = 'tidepool-bridge-derive'\n")
        self.write("tidepool/bridge-derive/src/lib.rs", "extern crate proc_macro;\n")
        self.write("tidepool/runtime/Cargo.toml", "[package]\nname = 'tidepool-runtime'\n")
        self.write("tidepool/runtime/src/lib.rs",
                   'const SESSION: &str = include_str!("../../../bridge/haskell/src/Tidepool/Session.hs");\n')
        self.write("bridge/haskell/src/Tidepool/Session.hs", "module Tidepool.Session where\n")
        self.write("exomonad/agent/Cargo.toml", "[package]\nname = 'exomonad-agent'\n")
        self.write("exomonad/agent/src/lib.rs", "mod backend;\n")
        self.write("exomonad/agent/src/backend/mod.rs", "#[cfg(feature = \"codex-compat\")] mod codex;\n")
        self.write("exomonad/agent/src/backend/codex/mod.rs", "pub fn backend() {}\n")
        self.write("third-party/rust/Cargo.toml", """
[dependencies]
codex-shoal-protocol = { package = "codex-shoal-protocol", version = "=0.1.0" }
sha2-0_10_9 = { package = "sha2", version = "=0.10.9" }
sha2-0_11_0 = { package = "sha2", version = "=0.11.0" }
""")
        fixtures = (
            "join-v2.cbor", "join-v2.json", "inventory-v2.cbor", "inventory-v2.json",
            "join-v3.cbor", "join-v3.json", "join-typed-v3.cbor", "join-typed-v3.json",
            "inventory-v3.cbor", "inventory-v3.json",
            "join-v4.cbor", "join-v5.json", "join-typed-v4.cbor", "join-typed-v5.json",
        )
        includes = "\n".join(
            f'const FIXTURE_{index}: &[u8] = include_bytes!("../../../bridge/haskell/test-cell-splitter/fixtures/declaration-join/{name}");'
            for index, name in enumerate(fixtures)
        )
        self.write("tidepool/toolchain/Cargo.toml", "[package]\nname = 'tidepool-toolchain'\n")
        self.write("tidepool/toolchain/src/lib.rs", includes + "\n")
        for name in fixtures:
            self.write(f"bridge/haskell/test-cell-splitter/fixtures/declaration-join/{name}", name)
        self.write("build/protocol/outputs.txt", "tidepool/runtime/src/generated/mod.rs\n")
        self.write("exomonad/host/Cargo.toml", "[package]\nname = 'exomonad-host'\n")
        self.write("bridge/testing/Cargo.toml", "[package]\nname = 'tidepool-testing'\n")
        self.packages = [self.package("tidepool-repr", "tidepool/repr", [
            ("tidepool_repr", "lib", "src/lib.rs"), ("repr", "test", "tests/suites/repr.rs")]),
            self.package("tidepool-atomic-write", "bridge/atomic-write", [
                ("tidepool_atomic_write", "lib", "src/lib.rs"),
                ("strict_directory", "test", "tests/strict_directory.rs")]),
            self.package("tidepool-heap", "tidepool/heap", [
                ("tidepool_heap", "lib", "src/lib.rs"),
                ("gc_unit", "test", "tests/gc_unit.rs"),
                ("raw_scan_validation", "test", "tests/raw_scan_validation.rs")]),
            self.package("tidepool-codegen", "tidepool/codegen", [
                ("tidepool_codegen", "lib", "src/lib.rs"),
                ("native_md5_link", "test", "tests/native_md5_link.rs"),
                ("prepared_control", "test", "tests/prepared_control.rs")]),
            self.package("tidepool-extract-cmd", "tidepool/extract-cmd", [
                ("tidepool_extract_cmd", "lib", "src/lib.rs"),
                ("tidepool-extract", "bin", "src/main.rs")]),
            self.package("tidepool-bridge-derive", "tidepool/bridge-derive", [
                ("tidepool_bridge_derive", "proc-macro", "src/lib.rs")]),
            self.package("tidepool-runtime", "tidepool/runtime", [
                ("tidepool_runtime", "lib", "src/lib.rs")]),
            self.package("tidepool-toolchain", "tidepool/toolchain", [
                ("tidepool_toolchain", "lib", "src/lib.rs")]),
            self.package("exomonad-assets", "exomonad/assets", [
                ("tidepool_build_script", "custom-build", "build.rs"),
                ("exomonad_assets", "lib", "src/lib.rs"),
            ]),
            self.package("exomonad-host", "exomonad/host", [
                ("exomonad_host", "lib", "src/lib.rs"),

                ("exomonad", "bin", "src/bin/exomonad.rs"),
                ("tidepool-compile-report", "bin", "src/compile_report_main.rs"),
            ]),
            self.package("tidepool-testing", "bridge/testing", [
                ("tidepool_testing", "lib", "src/lib.rs"),
            ]),
            self.package("exomonad-agent", "exomonad/agent", [
                ("exomonad_agent", "lib", "src/lib.rs"),
            ])]
        self.write("exomonad/assets/Cargo.toml", "[package]\nname = 'exomonad-assets'\n")
        self.write("exomonad/assets/build.rs", "fn main() {}\n")
        self.write("exomonad/assets/src/lib.rs", 'pub static BASE: &str = include_str!("../../prompts/base.md");\n')
        self.write("exomonad/prompts/base.md", "default instructions\n")
        for source in ("src/lib.rs", "src/main.rs", "src/bin/exomonad.rs",
                       "src/compile_report_main.rs"):
            self.write(f"exomonad/host/{source}", "fn main() {}\n")
        self.write("bridge/facade/Cargo.toml", "[package]\nname = 'tidepool'\n")
        self.write("bridge/facade/build.rs", "fn main() {}\n")
        self.write("bridge/facade/src/lib.rs", "pub fn generic() {}\n")
        self.write("bridge/facade/src/bin/tidepool-stamp.rs", "fn main() {}\n")
        self.write("bridge/facade/src/bin/tidepool-compile-report.rs", "fn main() {}\n")
        self.packages.append(self.package("tidepool", "bridge/facade", [
            ("tidepool_build_script", "custom-build", "build.rs"),
            ("tidepool", "lib", "src/lib.rs"),
            ("tidepool-stamp", "bin", "src/bin/tidepool-stamp.rs"),
            ("tidepool-compile-report", "bin", "src/bin/tidepool-compile-report.rs"),
        ]))
        self.metadata = self.base / "metadata.json"
        self.metadata.write_text(json.dumps({"packages": self.packages,
            "workspace_members": [package["id"] for package in self.packages],
            "resolve": {"nodes": [{"id": package["id"], "deps": []}
                                  for package in self.packages]}}))

    def package(self, name, directory, targets):
        return {"id": name, "name": name, "manifest_path": str(self.root / directory / "Cargo.toml"),
                "version": "0.1.0", "source": None, "features": {"default": []}, "dependencies": [],
                "targets": [{"name": target_name, "kind": [kind],
                             "src_path": str(self.root / directory / source), "edition": "2021"}
                            for target_name, kind, source in targets]}

    def write(self, path, contents):
        target = self.root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(contents)

    def generate(self, *args):
        metadata = json.loads(self.metadata.read_text())
        node_ids = {node["id"] for node in metadata["resolve"]["nodes"]}
        metadata["resolve"]["nodes"].extend(
            {"id": package["id"], "deps": []}
            for package in metadata["packages"] if package["id"] not in node_ids
        )
        self.metadata.write_text(json.dumps(metadata))
        env = os.environ | {"PATH": f"{self.bin}:{os.environ['PATH']}",
                            "BUCK_TEST_METADATA": str(self.metadata)}
        return subprocess.run([sys.executable, str(self.root / "scripts/buck2-first-party.py"),
                               "--package", "tidepool-repr", "--package", "tidepool-atomic-write",
                               "--package", "tidepool-heap",
                               "--package", "tidepool-codegen",
                               "--package", "tidepool-extract-cmd",
                               "--package", "tidepool-bridge-derive",
                               "--package", "tidepool-runtime",
                               "--package", "tidepool-toolchain",
                               *args], cwd=self.root, env=env, capture_output=True, text=True)

    def arguments(self, expression):
        """Read emitted literal arguments; preserve configured expressions as AST."""
        if isinstance(expression, ast.Dict):
            return {self.arguments(key): self.arguments(value)
                    for key, value in zip(expression.keys, expression.values)}
        if isinstance(expression, (ast.List, ast.Tuple)):
            return [self.arguments(value) for value in expression.elts]
        if isinstance(expression, ast.Constant):
            return expression.value
        return expression

    def rules(self, path):
        tree = ast.parse((self.root / path / "BUCK").read_text())
        rules = {}
        loaded = set()
        for statement in tree.body:
            self.assertIsInstance(statement, ast.Expr)
            self.assertIsInstance(statement.value, ast.Call)
            call = statement.value
            self.assertIsInstance(call.func, ast.Name)
            if call.func.id == "load":
                loaded.update(self.arguments(argument) for argument in call.args[1:])
                continue
            if call.func.id.startswith("tidepool_rust_"):
                self.assertIn(call.func.id, loaded, "generated Rust rule must have its Buck load")
            arguments = {keyword.arg: self.arguments(keyword.value) for keyword in call.keywords}
            # A no-argument owning macro (for example tidepool_codegen_md5)
            # emits its fixed targets internally rather than declaring a name.
            if "name" not in arguments:
                self.assertFalse(call.args or call.keywords)
            name = arguments.get("name", call.func.id)
            self.assertNotIn(name, rules, "duplicate named Buck rule")
            rules[name] = (call.func.id, arguments)
        self.assertTrue(rules)
        return rules

    def rule(self, path, name, kind=None):
        rules = self.rules(path)
        self.assertIn(name, rules)
        actual_kind, arguments = rules[name]
        if kind is not None:
            self.assertEqual(actual_kind, kind)
        return arguments

    def groups(self, path):
        rules = self.rules(path)
        groups = {name: arguments["mapped_srcs"] for name, (kind, arguments) in rules.items()
                  if kind == "rust_filegroup"}
        self.assertTrue(groups)
        return rules, groups

    def family_contract(self, directory, binary):
        rule = self.rule(directory, binary + "_execution_contract", "test_execution_contract")
        return json.loads(rule["requirements_json"])

    def test_binary_families_select_emitted_test_rules_instead_of_production_binaries(self):
        # A partial fixture graph does not publish the complete workspace roster.
        # Capture the generator's real projections without adding a production hook.
        generator = self.root / "scripts/buck2-first-party.py"
        generator.write_text(generator.read_text() + '''
(ROOT / "test-roster.json").write_text(json.dumps({
    "packages": NATIVE_TARGETS, "execution_families": FAMILY_ROSTER,
}))
''')
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        roster = json.loads((self.root / "test-roster.json").read_text())
        checked = 0
        for package in roster["packages"].values():
            for target in package["binaries"].values():
                if "test_build" not in target:
                    continue
                entry = roster["execution_families"][target["test_build"]]
                self.assertEqual(len(entry["targets"]), 1)
                family = next(iter(entry["targets"].values()))
                self.assertEqual(family["target"], target["test"])
                self.assertNotEqual(family["target"], target["build"])
                directory, name = family["target"].removeprefix("//").split(":")
                emitted = self.rule(directory, name, "tidepool_rust_isolated_test")
                self.assertEqual(target["test_build"], f"//{directory}:{emitted['name']}_binary")
                checked += 1
        self.assertGreater(checked, 0)

    def family_for_rule(self, directory, group):
        label = group["execution_contract"].removeprefix(":")
        contract = json.loads(self.rule(directory, label, "test_execution_contract")["requirements_json"])
        return contract["families"][group["execution_family"]]

    def test_mixed_harness_guard_has_no_execution_resource_union(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        for directory, binary in (("exomonad/host", "exomonad_host"), ("tidepool/runtime", "tidepool_runtime")):
            guard = self.rule(directory, binary + "_unit_tests_all", "tidepool_rust_test_cases")
            self.assertNotIn("execution_family", guard)
            self.assertNotIn("resource_env", guard)
            self.assertNotIn("resources", guard)
            self.assertIn("execution_contract", guard)

    def test_codegen_numeric_measurements_do_not_inherit_compiler_fixtures(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        cpu = self.rule("tidepool/codegen", "tidepool_codegen_cpu_measurements_tests", "tidepool_rust_test_cases")
        compiler = self.rule("tidepool/codegen", "tidepool_codegen_measurements_tests", "tidepool_rust_test_cases")
        self.assertEqual(cpu["binary"], compiler["binary"])
        self.assertNotIn("resources", cpu)
        self.assertNotIn("resource_env", cpu)
        self.assertNotIn("haskell_worker", cpu)
        cpu_family = self.family_for_rule("tidepool/codegen", cpu)
        self.assertEqual(cpu_family["compiler"], "none")
        self.assertEqual(cpu_family["disposition"], "manual_measurement")
        self.assertEqual(set(cpu_family["resource_env"]),
                         {"TIDEPOOL_TEST_SYSTEMCTL", "TIDEPOOL_TEST_SYSTEMD_RUN"})
        self.assertEqual(compiler["resources"], ["//bridge/haskell:freer_resume_prepared"])
        self.assertEqual(compiler["resource_env"], {
            "TIDEPOOL_FREER_RESUME_FIXTURE_DIR": "$(location //bridge/haskell:freer_resume_prepared)",
        })
        # Both groups reuse the shared Rust harness. Runtime fixture ownership
        # must stay outside its compile/link inputs, not move into the binary.
        binary = self.rule("tidepool/codegen", "tidepool_codegen_unit_tests", "tidepool_rust_isolated_test")
        for key in ("resources", "resource_env", "haskell_worker"):
            self.assertNotIn(key, binary)
        self.assertFalse(any("//bridge/haskell:" in dependency for dependency in binary.get("deps", [])))
        self.assertEqual(binary["named_deps"]["prepared_md5_native"], ":prepared_md5_native")

    def test_codegen_measurement_discovery_assigns_exactly_one_resource_owner(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        spec = importlib.util.spec_from_file_location(
            "codegen_family_contract", GENERATOR.parent.parent / "build/rust/execution-contract.py")
        owner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(owner)
        contract = owner.validate_contract(self.family_contract("tidepool/codegen", "tidepool_codegen_unit_tests_binary"))
        prefix = "prepared_program::foreign_apply_tests::measurements::"
        numeric = [prefix + "execution_cpu_budget_paired_overhead", prefix + "execution_cpu_budget_interval_sweep"]
        compiler = prefix + "foreign_dispatch_cost_on_freer_artifact"
        # Supply a minimal discovered member for each ordinary module. The
        # existing discovery consumer checks the real generated family contract.
        names = [module + "::fixture" for module in contract["families"]["ordinary"]["members"]["modules"]]
        assignment = owner.validate_discovery(contract, names + numeric + [compiler])
        self.assertEqual({name: assignment[name] for name in numeric},
                         {name: "cpu_measurements" for name in numeric})
        self.assertEqual(assignment[compiler], "measurements")
        self.assertTrue(all(assignment[name] == "ordinary" for name in names))
        crossed = json.loads(json.dumps(contract))
        crossed["families"]["measurements"]["members"]["exclude_exact"] = []
        with self.assertRaisesRegex(ValueError, "must match exactly one family"):
            owner.validate_discovery(crossed, names + numeric + [compiler])
        orphaned = json.loads(json.dumps(contract))
        del orphaned["families"]["cpu_measurements"]
        with self.assertRaisesRegex(ValueError, "must match exactly one family"):
            owner.validate_discovery(orphaned, names + numeric + [compiler])

    def test_host_display_profiles_own_disjoint_cases_with_matching_runtime_inputs(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        def family(name):
            rule = self.rule("exomonad/host", f"exomonad_host_{name}_tests", "tidepool_rust_test_cases")
            self.assertEqual(rule["execution_family"], name)
            return self.family_for_rule("exomonad/host", rule)
        minimal, full = family("latency_measurements"), family("measurements")
        self.assertEqual(minimal["env"]["TIDEPOOL_TEST_TRACE_PROFILE"], "minimal")
        self.assertEqual(full["env"]["TIDEPOOL_TEST_TRACE_PROFILE"], "full")
        for key in ("compiler", "isolation", "resource_env", "disposition"):
            self.assertEqual(minimal[key], full[key])
        self.assertEqual(minimal["compiler"], "owned-rooted")
        spec = importlib.util.spec_from_file_location("host_contract", self.root / "build/rust/execution-contract.py")
        owner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(owner)
        contract = owner.validate_contract(self.family_contract("exomonad/host", "exomonad_host_unit_tests"))
        pairs = [
            "actor_host::m1_host_tests::warm_cell_performance::production_engine_store_display_attribution_smoke",
            "actor_host::m1_host_tests::warm_cell_performance::production_engine_store_warm_display_cells_50",
            "actor_host::m1_host_tests::eight_actor_performance::production_engine_store_eight_actors_distinct_cells",
            "actor_host::m1_host_tests::eight_actor_performance::production_engine_store_eight_actors_sequential_cells",
        ]
        low_cases = {base + "_minimal" for base in pairs}
        self.assertEqual(set(minimal["members"]["exact"]), low_cases)
        self.assertEqual(set(full["members"]["exclude_exact"]), low_cases)
        for base in pairs:
            for case, expected in ((base, "measurements"), (base + "_minimal", "latency_measurements")):
                matches = [name for name, member in contract["families"].items() if owner.family_matches(member, case)]
                self.assertEqual(matches, [expected], case)

    def test_hosted_aliases_share_the_canonical_setup_and_only_narrow_selection(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        canonical = self.rule("exomonad/host", "exomonad_host_hosted_tests", "tidepool_rust_test_cases")
        for name in ("facade_recipe_source_capture_test", "facade_prepared_recipe_contract_test", "facade_host_tests"):
            alias = self.rule("exomonad/host", name, "tidepool_rust_test_cases")
            self.assertEqual(alias["expected_count"], len(alias["exact_tests"]))
            for key in ("execution_contract", "execution_family", "resource_env", "resources", "haskell_worker", "timeout", "jobs"):
                self.assertEqual(alias[key], canonical[key], (name, key))
            self.assertNotIn("case_compiler_modes", alias)
            self.assertNotIn("env", alias)
            self.assertNotIn("ignored", alias)

    def test_host_pure_browser_and_hosted_inputs_remain_distinct(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        pure = self.rule("exomonad/host", "exomonad_host_pure_tests", "tidepool_rust_test_cases")
        hosted = self.rule("exomonad/host", "exomonad_host_hosted_tests", "tidepool_rust_test_cases")
        browser = self.rule("exomonad/host", "exomonad_host_browser_tests", "tidepool_rust_test_cases")
        self.assertNotIn("TIDEPOOL_EXTRACT", pure["resource_env"])
        self.assertNotIn("//web:dist", pure["resources"])
        self.assertIn("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", hosted["resource_env"])
        self.assertNotIn("LD_LIBRARY_PATH", hosted["resource_env"])
        self.assertNotIn("TIDEPOOL_BROWSER_DRIVER", hosted["resource_env"])
        self.assertIn("TIDEPOOL_BROWSER_DRIVER", browser["resource_env"])

    def test_family_roster_projects_all_roles_and_selection_only_aliases(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        families = self.family_contract("exomonad/host", "exomonad_host_unit_tests")["families"]
        self.assertEqual(families["hosted"]["compiler"], "owned-rooted")
        self.assertEqual(families["cli"]["compiler"], "rooted")
        spec = importlib.util.spec_from_file_location(
            "host_family_contract", GENERATOR.parent.parent / "build/rust/execution-contract.py")
        contract = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(contract)
        for case, expected in (
            ("coherent_candidate_single_compile_checks_added_deleted_and_warmed_modules", "hosted"),
            ("coherent_source_generation_retains_reads_prompts_and_recovers_without_links", "cli"),
        ):
            name = "exomonad::source::tests::" + case
            owners = [key for key, family in families.items() if contract.family_matches(family, name)]
            self.assertEqual(owners, [expected], name)
        self.assertEqual(families["measurements"]["disposition"], "manual_measurement")
        self.assertEqual(families["process_helpers"]["disposition"], "support_process")
        rules = self.rules("exomonad/host")
        for name in families:
            target = self.rule("exomonad/host", "exomonad_host_" + name + "_tests", "tidepool_rust_test_cases")
            self.assertEqual(target["execution_family"], name)
        aliases = [settings for kind, settings in rules.values()
                   if kind == "tidepool_rust_test_cases" and settings.get("exact_tests")]
        self.assertTrue(aliases)
        for alias in aliases:
            self.assertNotIn("env", alias)
            self.assertNotIn("case_compiler_modes", alias)
            self.assertEqual(alias["expected_count"], len(alias["exact_tests"]))

    def test_runtime_pure_cuts_do_not_start_a_compiler(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        families = self.family_contract("tidepool/runtime", "tidepool_runtime_unit_tests")["families"]
        self.assertEqual(families["pure"]["compiler"], "none")
        self.assertIn("session::render", families["pure"]["members"]["modules"])
        self.assertIn("session::binding_table", families["pure"]["members"]["modules"])
        self.assertIn("retained_core_receive_tests", families["owned"]["members"]["modules"])
        self.assertEqual(families["fresh_process"]["compiler"], "owned-rooted")
        self.assertEqual(families["fresh_process"]["env"]["TIDEPOOL_TEST_COMPILER_ROTATE_AFTER"], "1")
        self.assertEqual(families["process_helpers"]["disposition"], "support_process")
        spec = importlib.util.spec_from_file_location(
            'recovery_family_contract', GENERATOR.parent.parent / 'build/rust/execution-contract.py')
        contract = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(contract)
        for case in ('successor_transfer_retains_only_the_sealed_live_bootstrap_dependencies',
                     'successor_initialization_refuses_changed_or_released_native_dependencies'):
            name = 'session::resident::authored_publication_tests::' + case
            owners = [key for key, family in families.items() if contract.family_matches(family, name)]
            self.assertEqual(owners, ['owned'])
            self.assertEqual(families[owners[0]]['compiler'], 'owned-rooted')
        fresh = 'session::resident::exact_recovery_acceptance_tests::'
        for case, expected in {
            'exact_publication_recovery_in_fresh_worker_preserves_originals_checked_shadows_and_raw_retraction_refusal': 'fresh_process',
            'process_helpers::exact_recovery_fresh_process_child': 'process_helpers',
            'materialization_retraction_attaches_authored_owner_before_publication': 'owned',
            'initial_public_owner_survives_restart_before_first_cell': 'pure',
        }.items():
            owners = [key for key, family in families.items() if contract.family_matches(family, fresh + case)]
            self.assertEqual(owners, [expected], case)

    def test_runtime_trace_observers_have_pure_resources_and_unique_ownership(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        families = self.family_contract("tidepool/runtime", "tidepool_runtime_unit_tests")["families"]
        pure = self.rule("tidepool/runtime", "tidepool_runtime_pure_tests", "tidepool_rust_test_cases")
        for key in ("resources", "resource_env", "haskell_worker"):
            self.assertNotIn(key, pure)
        self.assertEqual(families["pure"]["compiler"], "none")
        observer = "session::turn::scaling_tests::cell_request_observer_tests"
        self.assertIn(observer, families["pure"]["members"]["modules"])
        self.assertIn(observer, families["owned"]["members"]["exclude_modules"])
        spec = importlib.util.spec_from_file_location(
            "observer_family_contract", GENERATOR.parent.parent / "build/rust/execution-contract.py")
        contract = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(contract)
        cases = [
            "publication_mode_capture_requires_scoped_join_and_excludes_transaction_wrappers",
            "cell_capture_retains_existing_typed_host_timings_in_logical_order",
            "cell_capture_decodes_info_invocation_summaries_and_refuses_unknown_schema",
            "invocation_summary_decoder_preserves_missing_clocks_and_refuses_unknown_work",
            "cell_capture_marks_wrong_typed_present_fields_incomplete",
            "cell_capture_reports_bounded_or_unreadable_host_timings",
            "cell_requests_belong_to_the_sequential_active_cell",
            "cell_capture_preserves_empty_and_rejects_malformed_or_duplicate_requests",
        ]
        for case in cases:
            name = observer + "::" + case
            owners = [key for key, family in families.items() if contract.family_matches(family, name)]
            self.assertEqual(owners, ["pure"], name)
        # The surrounding compiler-backed scaling histories must remain owned.
        adjacent = "session::turn::scaling_tests::guarded_integer_capture_rejects_wrong_native_result"
        self.assertEqual([key for key, family in families.items()
                          if contract.family_matches(family, adjacent)], ["owned"])

    def test_missing_contract_and_old_override_are_refused_by_macro_owner(self):
        namespace, _ = profile_rules("fast-dev")
        with self.assertRaisesRegex(ValueError, "declared family contract"):
            namespace["tidepool_rust_test_cases"](name="missing", binary=":binary")
        with self.assertRaises(TypeError):
            namespace["tidepool_rust_test_cases"](name="old", binary=":binary", execution_contract=":contract", case_compiler_modes={"case": "direct"})

    def test_toolchain_parent_and_retained_input_families_are_exclusive(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        contract = self.family_contract("tidepool/toolchain", "tidepool_toolchain_unit_tests_binary")
        spec = importlib.util.spec_from_file_location("family_policy_control", GENERATOR.parent.parent / "build/rust/execution-contract.py")
        owner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(owner)
        for name, expected in {
            "module_candidates::tests::real_worker_source_boot_products_reuse_and_refuse_changed_boot": "cold_workers",
            "module_candidates::fixture_packets::published_fixture_intent_refuses_malformed_or_combined_selections": "owned",
            "module_candidates::fixture_packets::packet_helpers::source_boot_published_candidate_packet_producer": "packet_helpers",
            "module_candidates::fixture_packets::process_helpers::source_boot_candidate_packet_producer": "process_helpers",
            "recovery_artifacts::tests::process_helpers::materialization_sync_fault_child": "process_helpers",
            "certified_products::tests::measurements::retained_original_package_validation_cost": "retained_diagnostics",
            "module_candidates::codec_measurement::retained_record_codec_measurement": "retained_diagnostics",
            "checked_cell::tests::external_vectors::canonical_input_witness_matches_haskell_original_and_preview": "retained_diagnostics",
            "artifacts::world_value_selection_tests::active_only::real_world_reference_history_restores_same_owner_and_rejects_crossed_ready": "active_only",
        }.items():
            choices = [family for family, policy in contract["families"].items() if owner.family_matches(policy, name)]
            self.assertEqual(choices, [expected], name)
        cold_workers = contract["families"]["cold_workers"]
        self.assertEqual(cold_workers["compiler"], "owned-rooted")
        self.assertEqual(cold_workers["env"]["TIDEPOOL_TEST_COMPILER_ROTATE_AFTER"], "1")
        self.assertIn("TIDEPOOL_SOURCE_BOOT_FIXTURES", cold_workers["resource_env"])
        self.assertEqual(contract["families"]["packet_helpers"]["compiler"], "owned-rooted")
        self.assertEqual(contract["families"]["process_helpers"]["disposition"], "support_process")
        self.assertEqual(contract["families"]["retained_diagnostics"]["disposition"], "manual_measurement")
        self.assertEqual(contract["families"]["active_only"]["env"]["TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES"], "0")
        self.assertNotRegex((self.root / "tidepool/toolchain/BUCK").read_text(), r" = [0-9]+_[0-9]+")

    def test_runtime_measurement_modes_preserve_ordinary_neighbors(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        families = self.family_contract("tidepool/runtime", "tidepool_runtime_unit_tests")["families"]
        self.assertEqual(families["direct_measurements"]["compiler"], "portable")
        self.assertEqual(families["durable_measurements"]["compiler"], "owned-rooted")
        self.assertIn("TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT", families["durable_measurements"]["resource_env"])
        target = self.rule("tidepool/runtime", "tidepool_runtime_durable_measurements_tests", "tidepool_rust_test_cases")
        self.assertIsNone(target["resource_env"]["TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT"])
        self.assertEqual(families["packet_replay"]["disposition"], "manual_measurement")
        active = families["active_only"]
        self.assertEqual(active["env"]["TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES"], "0")
        self.assertEqual(active["env"]["TIDEPOOL_TEST_TRACE_PROFILE"], "full")
        for name in ("direct_measurements", "durable_measurements", "packet_replay"):
            for module in families[name]["members"]["modules"]:
                self.assertIn(module, families["owned"]["members"]["exclude_modules"])

    def test_impossible_exclusions_refuse_before_graph_publication(self):
        # Mutate the contract at the validation boundary, independent of
        # how the generator constructs the hosted family's selector lists.
        with (self.root / "build/rust/execution-contract.py").open("a") as owner:
            owner.write("""
validate_unmodified_contract = validate_contract

def validate_contract(data):
    if "hosted" in data["families"]:
        data["families"]["hosted"]["members"]["exclude_modules"].append("unrelated_suite")
    return validate_unmodified_contract(data)
""")
        self.write("exomonad/host/BUCK", "retained graph")
        result = self.generate("--package", "exomonad-host")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("exclusion module cannot intersect positive membership", result.stderr)
        self.assertEqual((self.root / "exomonad/host/BUCK").read_text(), "retained graph")

    def test_portable_direct_marker_crosses_delegated_environment(self):
        spec = importlib.util.spec_from_file_location("portable_delegation_control", GENERATOR.parent.parent / "build/rust/isolated-libtest.py")
        runner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(runner)
        requirement = {"compiler": "portable", "isolation": "delegated", "resource_env": [], "env": {}}
        environment = runner.project_family_environment(requirement, [])
        environment.update({"TIDEPOOL_TEST_SYSTEMD_RUN": sys.executable,
                            "TIDEPOOL_TEST_SYSTEMCTL": sys.executable})
        command, _ = runner.delegated_command([sys.executable], 10, "app.slice", {}, environment=environment)
        self.assertIn("--setenv=TIDEPOOL_EXTRACT_NO_DAEMON=1", command)

    def test_path_bound_diagnostics_test_source_has_one_execution_family(self):
        self.write("tidepool/extract-cmd/src/lib.rs", "pub mod diagnostics;\n")
        self.write("tidepool/extract-cmd/src/diagnostics.rs",
                   '#[cfg(test)] #[path = "diagnostics_tests.rs"] mod tests;\n')
        self.write("tidepool/extract-cmd/src/diagnostics_tests.rs",
                   '#[test] fn machine_stderr_prefixes_match_the_emitters() {}\n')
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        unit = self.groups("tidepool/extract-cmd")[1]["tidepool_extract_cmd_unit_tests_sources"]
        self.assertIn("src/diagnostics_tests.rs", unit)
        contract = self.family_contract("tidepool/extract-cmd", "tidepool_extract_cmd_unit_tests_binary")
        spec = importlib.util.spec_from_file_location("diagnostics_family_control", GENERATOR.parent.parent / "build/rust/execution-contract.py")
        owner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(owner)
        name = "diagnostics::tests::machine_stderr_prefixes_match_the_emitters"
        self.assertEqual([family for family, requirement in contract["families"].items()
                          if owner.family_matches(requirement, name)], ["ordinary"])

    def test_runtime_haskell_reads_are_resources_outside_rust_source_groups(self):
        paths = ["exomonad/host/src/actor_host/runtime.hs",
                 "exomonad/examples/workspace/.exomonad/Runtime.hs",
                 "bridge/haskell/examples/Runtime.hs"]
        for path in paths:
            self.write(path, "module Runtime where\nvalue = 1\n")
        self.write("exomonad/host/src/actor_host/tests.rs", "\n".join(
            f'let source = tidepool_testing::fixture_source("{path}");' for path in paths))
        self.write("build/test-fixtures.json", json.dumps({
            "schema": 1, "kind": "haskell-test-fixtures", "files": paths,
        }))
        # The Haskell-owned export is generated by the complete graph owner.
        self.write("bridge/haskell/rust_inputs.bzl",
                   'export_file(name = "rust_input_examples_Runtime_hs", src = "examples/Runtime.hs",)')
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        _, groups = self.groups("exomonad/host")
        before = groups["exomonad_host_unit_tests_sources"]
        self.assertIn("src/actor_host/tests.rs", before)
        self.assertFalse(set(paths) & set(before.values()))
        self.assertFalse(any(name.endswith(".hs") for name in before))
        host = self.rule("exomonad/host", "facade_host_tests")
        self.assertEqual(host["resource_env"]["TIDEPOOL_TEST_FIXTURE_ROOT"],
                         "$(location //bridge/testing:haskell_test_fixtures)")
        pure = self.rule("exomonad/host", "exomonad_host_pure_tests")
        self.assertNotIn("TIDEPOOL_TEST_FIXTURE_ROOT", pure.get("resource_env", {}))
        self.assertNotIn("//bridge/testing:haskell_test_fixtures", pure.get("resources", []))
        self.write(paths[0], "module Runtime where\nvalue = 2\n")
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.groups("exomonad/host")[1]["exomonad_host_unit_tests_sources"], before)

    def test_new_runtime_path_is_issued_as_a_resource_without_a_name_table(self):
        generator = self.root / "scripts/buck2-first-party.py"
        source = generator.read_text()
        insertion = '    fixture_names = []\n'
        self.assertIn(insertion, source)
        generator.write_text(source.replace(
            insertion,
            '    resource_env["TIDEPOOL_FRESH_DECLARED_PATH"] = "$(location :fresh_fixture)"\n'
            '    resources.append(":fresh_fixture")\n' + insertion,
            1,
        ))
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        target = self.rule("tidepool/extract-cmd", "tidepool_extract_cmd_ordinary_tests")
        self.assertEqual(target["resource_env"]["TIDEPOOL_FRESH_DECLARED_PATH"],
                         "$(location :fresh_fixture)")
        self.assertNotIn("TIDEPOOL_FRESH_DECLARED_PATH", target.get("env", {}))
        self.assertIn(":fresh_fixture", target["resources"])

    def test_canonical_workspace_inputs_keep_their_exact_owner_and_scaffold_overrides(self):
        relative = ".exomonad/workspace/Project/Work.hs"
        self.write(relative, "module Project.Work where\nvalue = 1\n")
        skill = ".exomonad/workspace/skills/exomonad-agent-spec/SKILL.md"
        for path in declared_generator_list("RUNTIME_SOURCE_PROJECTIONS")[("exomonad-host", "exomonad_host_unit_tests")]:
            self.write(path, "canonical skill publication\n")
        self.write("exomonad/examples/workspace/flake.nix", "project-owned scaffold\n")
        self.write("exomonad/host/src/actor_host/tests.rs", '\n'.join([
            'const WORK: &str = include_str!("../../../../.exomonad/workspace/Project/Work.hs");',
            'const FLAKE: &str = include_str!("../../../examples/workspace/flake.nix");',
            'const SKILL: &str = include_str!("../../../../.exomonad/workspace/skills/exomonad-agent-spec/SKILL.md");',
        ]))
        self.write("build/test-fixtures.json", json.dumps({
            "schema": 1, "kind": "haskell-test-fixtures", "files": [relative],
        }))
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        sources = self.groups("exomonad/host")[1]["exomonad_host_unit_tests_sources"]
        label = "toolchains//:workspace_git_resource[source_Project_Work_hs]"
        self.assertEqual(sources[label], relative)
        self.assertEqual(sources["//exomonad/examples/workspace:facade_scaffold_sources"],
                         "exomonad/examples/workspace")
        self.assertNotIn("//exomonad/examples/workspace:facade_test_sources", sources)
        self.assertEqual(sources["//:actor_skill_exomonad_agent_spec"], skill)
        self.assertNotIn("toolchains//:workspace_git_resource[source_skills_exomonad_agent_spec_SKILL_md]", sources)

    def test_complete_fixture_projection_preserves_paths_and_owners(self):
        tree = ast.parse(GENERATOR.read_text())
        definition = next(node for node in tree.body
                          if isinstance(node, ast.FunctionDef) and node.name == "fixture_resource_outputs")
        files = {
            "exomonad/host/src/fixtures/a-b.hs": "//exomonad/host:haskell_test_fixture_6162",
            ".exomonad/workspace/checks/progress-route.hs": "//:facade_doc_progress",
            "bridge/haskell/examples/Runtime.hs": "//bridge/haskell:rust_input_examples_Runtime_hs",
        }
        outputs = {self.root / "exomonad/host/BUCK": "", self.root / "bridge/testing/BUCK": ""}
        environment = dict(HASKELL_TEST_FIXTURES=files, outputs=outputs,
                           ROOT=self.root, json=json, pathlib=pathlib)
        exec(compile(ast.Module(body=[definition], type_ignores=[]), str(GENERATOR), "exec"), environment)
        environment["fixture_resource_outputs"]()
        manifest = json.loads(outputs[self.root / "build/test-fixtures.json"])
        self.assertEqual(manifest, {"schema": 1, "kind": "haskell-test-fixtures", "files": sorted(files)})
        for path, label in files.items():
            self.assertIn(f'{json.dumps(path)}: {json.dumps(label)}', outputs[self.root / "bridge/testing/BUCK"])
        self.assertIn('src = "src/fixtures/a-b.hs"', outputs[self.root / "exomonad/host/BUCK"])
        self.assertIn('out = "a-b.hs"', outputs[self.root / "exomonad/host/BUCK"])

    def test_fixture_reads_refuse_missing_invalid_or_unregistered_runtime_inputs(self):
        for relative, expected in [
            ("../outside.hs", "invalid Haskell test fixture path"),
            ("exomonad/host/missing.hs", "missing or outside-repository Haskell test fixture"),
            ("exomonad/host/src/fixture.hs", "need complete native graph regeneration"),
        ]:
            with self.subTest(relative=relative):
                self.write("exomonad/host/src/fixture.hs", "value = 1\n")
                self.write("exomonad/host/src/actor_host/tests.rs",
                           f'let value = tidepool_testing::fixture_source("{relative}");')
                self.write("exomonad/host/BUCK", "retained graph\n")
                result = self.generate("--package", "exomonad-host")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(expected, result.stderr)
                self.assertEqual((self.root / "exomonad/host/BUCK").read_text(), "retained graph\n")

    def test_partial_projection_refuses_new_includes_before_publication(self):
        old = "exomonad/host/src/actor_host/old.hs"
        new = "exomonad/host/src/actor_host/new.hs"
        for path in (old, new):
            self.write(path, "value = 1\n")
        self.write("exomonad/host/src/actor_host/tests.rs",
                   'const SOURCE: &str = include_str!("new.hs");')
        manifest = json.dumps({"schema": 1, "kind": "haskell-test-fixtures", "files": [old]})
        self.write("build/test-fixtures.json", manifest)
        self.write("exomonad/host/BUCK", "retained facade graph\n")
        self.write("bridge/testing/BUCK", "retained fixture graph\n")
        result = self.generate("--package", "exomonad-host")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("need complete native graph regeneration", result.stderr)
        self.assertEqual((self.root / "build/test-fixtures.json").read_text(), manifest)
        self.assertEqual((self.root / "exomonad/host/BUCK").read_text(), "retained facade graph\n")
        self.assertEqual((self.root / "bridge/testing/BUCK").read_text(), "retained fixture graph\n")

    def test_partial_projection_preserves_registered_includes_and_unselected_fixtures(self):
        old = "exomonad/host/src/actor_host/old.hs"
        new = "exomonad/host/src/actor_host/new.hs"
        for path in (old, new):
            self.write(path, "value = 1\n")
        self.write("exomonad/host/src/actor_host/tests.rs",
                   'const SOURCE: &str = include_str!("new.hs");')
        manifest = json.dumps({"schema": 1, "kind": "haskell-test-fixtures", "files": [old, new]})
        self.write("build/test-fixtures.json", manifest)
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        tree = self.rule("bridge/testing", "haskell_test_fixtures", "filegroup")
        self.assertEqual(set(tree["srcs"]), {old, new})
        self.assertEqual((self.root / "build/test-fixtures.json").read_text(), manifest)
        old_label = tree["srcs"][old].partition(":")[2]
        self.assertEqual(self.rule("exomonad/host", old_label, "export_file")["src"],
                         "src/actor_host/old.hs")
        new_label = tree["srcs"][new].partition(":")[2]
        self.assertEqual(self.rule("exomonad/host", new_label, "export_file")["src"],
                         "src/actor_host/new.hs")
        self.assertIn("src/actor_host/new.hs", self.groups("exomonad/host")[1]["exomonad_host_unit_tests_sources"])

    def test_integration_executable_inputs_use_the_declared_binary_owner(self):
        metadata = json.loads(self.metadata.read_text())
        package = next(p for p in metadata["packages"] if p["name"] == "tidepool-extract-cmd")
        for name in ("build_products_frontend", "build_products_ownership", "response_cleanup"):
            source = f"tests/{name}.rs"
            self.write("tidepool/extract-cmd/" + source,
                       'const FRONTEND: &str = env!("CARGO_BIN_EXE_tidepool-extract");'
                       + ('const PROVIDER: &[u8] = include_bytes!("fixtures/service_provider.py");'
                          if name == "build_products_frontend" else ''))
            package["targets"].extend(self.package("unused", "tidepool/extract-cmd", [
                (name, "test", source),
            ])["targets"])
        self.write("tidepool/extract-cmd/tests/fixtures/service_provider.py", "raise SystemExit(0)\n")
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        for name in ("build_products_frontend", "build_products_ownership", "response_cleanup"):
            self.assertEqual(self.rule("tidepool/extract-cmd", name)["compile_env"], {
                "CARGO_BIN_EXE_tidepool-extract": "$(location //tidepool/extract-cmd:tidepool-extract)",
            })
        owner = self.rule("tidepool/extract-cmd", "build_products_ownership")
        self.assertIn("TIDEPOOL_EXTRACT_WORKER", owner["resource_env"])
        self.assertIn("//build/package:compiler_deployment", owner["resources"])
        for name in ("build_products_frontend", "response_cleanup"):
            self.assertNotIn("TIDEPOOL_EXTRACT_WORKER", self.rule("tidepool/extract-cmd", name).get("resource_env", {}))
        frontend = self.rule("tidepool/extract-cmd", "build_products_frontend_ordinary_tests")
        self.assertEqual(frontend["resource_env"]["TIDEPOOL_TEST_PYTHON"], "$(exe toolchains//:python)")
        self.assertIn("toolchains//:python", frontend["resources"])
        self.assertEqual(frontend["resource_env"]["TIDEPOOL_TEST_WORKER_FIXTURE"], "$(exe :build_products_worker_fixture)")
        self.assertIn(":build_products_worker_fixture", frontend["resources"])
        unit=self.rule("tidepool/extract-cmd", "tidepool_extract_cmd_ordinary_tests")
        self.assertEqual(unit["resource_env"]["TIDEPOOL_TEST_WORKER_FIXTURE"], "$(exe :build_products_worker_fixture)")
        self.assertIn(":build_products_worker_fixture", unit["resources"])
        fixture=self.rule("tidepool/extract-cmd", "build_products_worker_fixture", "tidepool_rust_binary")
        self.assertEqual(fixture["crate_root"], "tidepool/extract-cmd/src/fixtures/build_products_worker.rs")
        self.assertEqual(fixture["deps"], [":tidepool_extract_cmd"])
        self.write("build/rust/BUCK", (GENERATOR.parents[1] / "build/rust/BUCK").read_text())
        controller=self.rule("build/rust", "configured_service_refusal_tests", "sh_test")
        self.assertEqual(controller["env"]["TIDEPOOL_TEST_WORKER_FIXTURE"],
                         "$(exe //tidepool/extract-cmd:build_products_worker_fixture)")
        self.assertIn("//tidepool/extract-cmd:build_products_worker_fixture",controller["resources"])
        self.assertNotIn("PATH",controller["env"])
        _, sources = self.groups("tidepool/extract-cmd")
        self.assertEqual(sources["build_products_frontend_sources"]["tests/fixtures/service_provider.py"],
                         "tidepool/extract-cmd/tests/fixtures/service_provider.py")
        self.assertNotIn("compile_env", self.rule("tidepool/extract-cmd", "tidepool_extract_cmd", "tidepool_rust_library"))

    def test_owned_compiler_lifecycle_declares_rooted_resources_only_for_its_case(self):
        metadata = json.loads(self.metadata.read_text())
        package = next(p for p in metadata["packages"] if p["name"] == "tidepool-extract-cmd")
        lifecycle = "owned_compiler_case_preserves_isolation_and_confirms_cleanup"
        self.write("tidepool/extract-cmd/tests/daemon_integration.rs", f"""
#[test] fn portable_case() {{}}
mod compiler_inputs {{ #[test] fn inputs() {{}} }}
mod native_fairness {{
    #[test] fn scheduling() {{}}
    mod measurements {{ #[test] fn timing() {{}} }}
}}
mod rooted_controls {{
    #[test] fn {lifecycle}() {{}}
    mod process_helpers {{ #[test] fn child() {{}} }}
}}
""")
        package["targets"].extend(self.package("unused", "tidepool/extract-cmd", [
            ("daemon_integration", "test", "tests/daemon_integration.rs"),
        ])["targets"])
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        case = self.rule("tidepool/extract-cmd", "owned_compiler_lifecycle_test", "tidepool_rust_test_cases")
        self.assertEqual(case["exact_tests"], ["rooted_controls::owned_compiler_case_preserves_isolation_and_confirms_cleanup"])
        self.assertEqual(case["expected_count"], 1)
        self.assertNotIn("ignored", case)
        self.assertTrue(case["haskell_worker"])
        self.assertIn("//build/package:compiler_service_deployment", case["resources"])
        self.assertIn("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", case["resource_env"])
        self.assertNotIn("LD_LIBRARY_PATH", case["resource_env"])
        directory = "tidepool/extract-cmd"
        contract = self.family_contract(directory, "daemon_integration_binary")
        spec = importlib.util.spec_from_file_location("daemon_contract", self.root / "build/rust/execution-contract.py")
        owner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(owner)
        cases = {
            "portable_case": "portable",
            "compiler_inputs::inputs": "pure",
            "native_fairness::scheduling": "pure",
            "native_fairness::measurements::timing": "measurements",
            f"rooted_controls::{lifecycle}": "rooted",
            "rooted_controls::process_helpers::child": "process_helpers",
        }
        self.assertEqual(owner.validate_discovery(contract, cases), cases)
        self.assertEqual(case["execution_family"], cases[case["exact_tests"][0]])
        for family in set(cases.values()):
            rule = self.rule(directory, f"daemon_integration_{family}_tests", "tidepool_rust_test_cases")
            self.assertEqual(rule["execution_family"], family)
            self.assertEqual(rule["execution_contract"], case["execution_contract"])
            rooted = family in ("rooted", "measurements", "process_helpers")
            self.assertEqual("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG" in rule.get("resource_env", {}), rooted)
            self.assertEqual("//build/package:compiler_service_deployment" in rule.get("resources", []), rooted)
        buck = self.root / "tidepool/extract-cmd/BUCK"
        declaration = next(line + '\n' for line in buck.read_text().splitlines() if line.startswith('load("//build/rust:defs.bzl"'))
        self.assertIn(declaration, buck.read_text())
        buck.write_text(buck.read_text().replace(declaration, ""))
        with self.assertRaisesRegex(AssertionError, "generated Rust rule must have its Buck load"):
            self.rules("tidepool/extract-cmd")

    def test_integration_executable_input_without_a_binary_owner_refuses_publication(self):
        metadata = json.loads(self.metadata.read_text())
        package = next(p for p in metadata["packages"] if p["name"] == "tidepool-extract-cmd")
        self.write("tidepool/extract-cmd/tests/missing.rs",
                   'const FRONTEND: Option<&str> = option_env!("CARGO_BIN_EXE_missing");')
        package["targets"].extend(self.package("unused", "tidepool/extract-cmd", [
            ("missing", "test", "tests/missing.rs"),
        ])["targets"])
        self.metadata.write_text(json.dumps(metadata))
        self.write("tidepool/extract-cmd/BUCK", "retained graph\n")
        result = self.generate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("has no binary owner", result.stderr)
        self.assertEqual((self.root / "tidepool/extract-cmd/BUCK").read_text(), "retained graph\n")

    def test_fixture_loader_cohort_has_no_compiler_or_browser_resources(self):
        self.write("bridge/testing/src/lib.rs", "pub fn fixtures() {}\n")
        result = self.generate("--package", "tidepool-testing")
        self.assertEqual(result.returncode, 0, result.stderr)
        cohort = self.rule("bridge/testing", "testing_fixture_resource_tests", "tidepool_rust_test_cases")
        self.assertEqual(cohort["expected_count"], 3)
        self.assertEqual(cohort["binary"], ":tidepool_testing_unit_tests_binary")
        self.assertNotIn("haskell_worker", cohort)
        self.assertNotIn("resource_env", cohort)
        self.assertNotIn("resources", cohort)
        self.assertEqual(cohort["exact_tests"][-1],
                         "fixtures::tests::fixture_names_refuse_absolute_and_parent_components")

    def test_generic_targets_do_not_require_host_workspace_or_browser_resources(self):
        # A generic consumer has no Exomonad workspace or gitlink. Generation
        # must succeed and keep its lib, utilities and tests outside host inputs.
        subprocess.run(["git", "update-index", "--force-remove", ".exomonad/workspace"],
                       cwd=self.root, check=True)
        result = self.generate("--package", "tidepool")
        self.assertEqual(result.returncode, 0, result.stderr)
        rules = self.rules("bridge/facade")
        for name, kind in (("tidepool", "tidepool_rust_library"),
                           ("tidepool-stamp", "tidepool_rust_binary"),
                           ("tidepool-compile-report", "tidepool_rust_binary")):
            self.rule("bridge/facade", name, kind)
        inputs = self.rule("bridge/facade", "tidepool_build_source_tree", "tidepool_facade_build_inputs")
        self.assertEqual(inputs["haskell_sources"], "//bridge/haskell:stdlib_embedded_sources")
        self.assertNotIn("workspace_sources", inputs)
        self.assertNotIn("workspace_gitlink", inputs)
        for name, (_, arguments) in rules.items():
            encoded = json.dumps(arguments)
            for forbidden in ("//web:", "//exomonad/", "browser", "workspace_gitlink",
                              "facade_scaffold_sources", "facade_embedded_sources", "harness"):
                self.assertNotIn(forbidden, encoded, name)
        self.assertFalse((self.root / "exomonad/host/BUCK").exists())
        self.assertFalse((self.root / "build/native-workspace-gitlink.json").exists())


    def test_original_source_proof_control_has_counted_worker_execution_owner(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        group = self.rule("tidepool/toolchain", "toolchain_source_proof_pairing_test",
                          "tidepool_rust_test_cases")
        self.assertEqual(group["binary"], ":tidepool_toolchain_unit_tests_binary")
        self.assertEqual(group["exact_tests"], [
            "artifacts::source_proof_pairing_tests::source_selected_receipt_pairs_prior_program_support_with_actual_original_proof",
            "declaration_context::native_availability_tests::complete_snapshot_recovery_keeps_proof_only_native_offer_scopes",
            "declaration_context::native_availability_tests::candidate_reuse_keeps_full_availability_separate_from_withdrawn_demand",
            "declaration_context::native_availability_tests::authored_fallback_does_not_requalify_unrelated_selected_published_owner",
            "declaration_context::native_availability_tests::retained_template_capture_uses_selected_canonical_with_historical_custody",
            "declaration_context::native_availability_tests::retained_template_capture_preserves_normalized_input_modes_with_broader_proof_custody",
        ])
        self.assertEqual(group["expected_count"], 6)
        self.assertNotIn("ignored", group)
        self.assertIs(group["haskell_worker"], True)
        for resource in (
            "//build/package:compiler_service_deployment",
            "//bridge/haskell:facade_embedded_sources",
        ):
            self.assertIn(resource, group["resources"])
        for variable in ("TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT", "TIDEPOOL_EXTRACT",
                         "TIDEPOOL_EXTRACT_WORKER", "TIDEPOOL_PRELUDE_DIR"):
            self.assertIn(variable, group["resource_env"])


    def test_generated_haskell_source_exports_preserve_compiler_filenames(self):
        self.write("exomonad/actor/Cargo.toml", "[package]\nname = 'exomonad-actor'\n")
        self.write("exomonad/actor/src/lib.rs", "pub fn actor() {}\n")
        self.write("exomonad/actor/src/fixtures/quoted-agent-provider.hs", "module QuotedProvider where\n")
        package = self.package("exomonad-actor", "exomonad/actor", [
            ("exomonad_actor", "lib", "src/lib.rs"),
        ])
        metadata = json.loads(self.metadata.read_text())
        metadata["packages"].append(package)
        metadata["workspace_members"].append(package["id"])
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate("--package", "exomonad-host", "--package", "exomonad-actor")
        self.assertEqual(result.returncode, 0, result.stderr)
        exports = [self.rule("exomonad/host", "workspace_pinned_check_source", "export_file"),
                   self.rule("exomonad/actor", "quoted_agent_provider_fixture", "export_file")]
        exports.extend(self.rule("tidepool/runtime", f"activation_input_{name}_fixture", "export_file")
                       for name in ("function", "receiver", "resident_original", "resident_request", "resident_shadow"))
        for export in exports:
            with self.subTest(source=export["src"]):
                self.assertTrue(export["out"].endswith(".hs"))
                self.assertEqual(Path(export["out"]).name, Path(export["src"]).name)

    def test_generated_include_inventory_preserves_source_and_data_names(self):
        tree = ast.parse(GENERATOR.read_text())
        owners = [node for node in tree.body if isinstance(node, ast.If) and any(
            isinstance(value, ast.Constant) and value.value == "def declare_rust_test_inputs():"
            for value in ast.walk(node))]
        self.assertEqual(len(owners), 1)
        inputs = {"lib/Original.lhs", "test/Cycle.hs-boot", "test/LiterateCycle.lhs-boot", "test/Data.json"}
        environment = dict(selected={"fixture"}, SUPPORTED_PACKAGES={"fixture"},
                           HASKELL_RUST_INPUTS=inputs, outputs={}, ROOT=self.root,
                           json=json, pathlib=pathlib)
        exec(compile(ast.Module(body=owners, type_ignores=[]), str(GENERATOR), "exec"), environment)
        exports = []
        emitted = environment["outputs"][self.root / "bridge/haskell/rust_inputs.bzl"]
        rules = {"load": lambda *args: None, "export_file": lambda **rule: exports.append(rule)}
        exec(compile(emitted, "rust_inputs.bzl", "exec"), rules)
        rules["declare_rust_test_inputs"]()
        self.assertEqual({rule["src"] for rule in exports}, inputs)
        for rule in exports:
            self.assertEqual(rule["out"], Path(rule["src"]).name)

    def test_codegen_emits_native_units_and_all_registered_integration_tests(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        buck, groups = self.groups("tidepool/codegen")
        binary = self.rule("tidepool/codegen", "native_md5_link", "tidepool_rust_isolated_test")
        self.assertEqual(binary["crate_root"], "tidepool/codegen/tests/native_md5_link.rs")
        self.assertIn(":tidepool_codegen", binary["deps"])
        self.assertIn("tests/native_md5_link.rs", groups["native_md5_link_sources"])
        self.assertIn("prepared_control", buck)
        self.assertIn("tidepool_codegen_unit_tests", buck)
        self.assertIn("tidepool_codegen_unit_tests_sources", groups)
        for name in ("tidepool_codegen", "tidepool_codegen_unit_tests",
                     "native_md5_link", "prepared_control"):
            with self.subTest(target=name):
                target = self.rule("tidepool/codegen", name)
                self.assertEqual(target["named_deps"]["prepared_md5_native"],
                                 ":prepared_md5_native")

    def test_protocol_roster_owns_generated_module_inputs_even_without_source_copies(self):
        self.write("tidepool/runtime/src/generated/mod.rs", "// stale source copy\n")
        self.write("tidepool/runtime/src/generated/forks.rs",
                   'const STALE: &str = include_str!("missing-obsolete-input.txt");\n')
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        _buck, groups = self.groups("tidepool/runtime")
        for name in ("tidepool_runtime_sources", "tidepool_runtime_unit_tests_sources"):
            mapping = groups[name]
            self.assertNotIn("src/generated/mod.rs", mapping)
            self.assertNotIn("src/generated/forks.rs", mapping)
            self.assertNotIn("tidepool/runtime/src/generated/forks.rs", mapping.values())
            self.assertEqual(mapping["//bridge/protocol:generated[tidepool_runtime_src_generated_mod_rs]"],
                             "tidepool/runtime/src/generated/mod.rs")
        snapshots = self.rule("tidepool/runtime", "protocol_snapshot_sources", "filegroup")
        mapping = eval(compile(ast.Expression(snapshots["srcs"]), "snapshot inputs", "eval"),
                       {"glob": lambda patterns: sorted({str(path.relative_to(self.root / "tidepool/runtime"))
                           for pattern in patterns for path in (self.root / "tidepool/runtime").glob(pattern)})})
        self.assertEqual(mapping, {
            "tidepool/runtime/src/generated/forks.rs": "src/generated/forks.rs",
            "tidepool/runtime/src/generated/mod.rs": "src/generated/mod.rs",
        })

    def test_all_integration_suites_use_existing_counted_isolated_runner(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        buck, _groups = self.groups("tidepool/heap")
        for name in ("gc_unit", "raw_scan_validation"):
            wrapper = self.rule("tidepool/heap", name, "tidepool_rust_isolated_test")
            self.assertEqual(wrapper["crate_root"], "tidepool/heap/tests/" + name + ".rs")
            self.assertEqual(wrapper["srcs_filegroup"], ":" + name + "_sources")

    def test_checked_in_prepared_program_cannot_reenter_compile_time_inputs(self):
        control = self.generate()
        self.assertEqual(control.returncode, 0, control.stderr)
        self.write("bridge/haskell/test-prepared-stg/fixtures/future.cbor", "immutable program")
        self.write("tidepool/repr/src/lib.rs", 'const PROGRAM: &[u8] = include_bytes!("../../../bridge/haskell/test-prepared-stg/fixtures/future.cbor");\n')
        result = self.generate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("prepared program bytes must be declared runtime resources", result.stderr)

    def test_extract_frontend_binary_is_generated_from_its_cargo_target(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        buck, groups = self.groups("tidepool/extract-cmd")
        binary = self.rule("tidepool/extract-cmd", "tidepool-extract", "tidepool_rust_binary")
        self.assertEqual(binary["crate_root"], "tidepool/extract-cmd/src/main.rs")
        self.assertEqual(
            groups["tidepool-extract_sources"]["src/main.rs"],
            "tidepool/extract-cmd/src/main.rs",
        )

    def test_registered_runtime_test_sources_stay_out_of_production_inputs(self):
        self.write("tidepool/runtime/src/lib.rs", "mod session;\n")
        self.write("tidepool/runtime/src/session/mod.rs", "#[cfg(test)]\nmod turn_scaling_tests;\n")
        self.write("tidepool/runtime/src/session/turn_scaling_tests.rs",
                   'const SOURCE: &str = include_str!("fixtures/compiled-cell-simple.hs");\n')
        self.write("tidepool/runtime/src/session/fixtures/compiled-cell-simple.hs", "pure 42\n")
        self.write("tidepool/runtime/src/session/ordinary.rs",
                   'const SOURCE: &str = include_str!("fixtures/unreviewed.hs");\n')
        self.write("tidepool/runtime/src/session/fixtures/unreviewed.hs", "unknown input\n")
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        _, groups = self.groups("tidepool/runtime")
        production = groups["tidepool_runtime_sources"]
        unit = groups["tidepool_runtime_unit_tests_sources"]
        for path in ("src/session/turn_scaling_tests.rs",
                     "src/session/fixtures/compiled-cell-simple.hs"):
            self.assertNotIn(path, production)
            self.assertIn(path, unit)
        self.assertIn("src/session/ordinary.rs", production)
        self.assertIn("src/session/fixtures/unreviewed.hs", production)
        service = self.rule("tidepool/runtime", "runtime_world_owner_controls", "tidepool_rust_test_cases")
        self.assertEqual(service["binary"], ":tidepool_runtime_unit_tests")
        selected = service["exact_tests"]
        self.assertTrue(selected)
        self.assertEqual(len(selected), len(set(selected)))
        self.assertTrue(all(name.startswith("session::resident::activation_input_tests::")
                            for name in selected))
        self.assertEqual(service["expected_count"], len(selected))
        self.assertEqual(service["execution_family"], "owned")
        self.assertNotIn("case_compiler_modes", service)

    def test_registered_inline_toolchain_fixture_stays_in_unit_inputs(self):
        self.write("tidepool/toolchain/src/declaration_join.rs",
                   '#[cfg(test)]\nmod authored_tests {\n'
                   'const SOURCE: &str = include_str!("../tests/fixtures/owned-declaration/G1.hs");\n}\n')
        self.write("tidepool/toolchain/tests/fixtures/owned-declaration/G1.hs", "module G1 where\n")
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        _, groups = self.groups("tidepool/toolchain")
        path = "tests/fixtures/owned-declaration/G1.hs"
        self.assertNotIn(path, groups["tidepool_toolchain_sources"])
        self.assertIn(path, groups["tidepool_toolchain_unit_tests_sources"])

    def test_cancellation_measurement_fixture_is_kept_in_the_shared_test_binary(self):
        self.write("exomonad/host/src/actor_host.rs", "#[cfg(test)]\nmod m1_host_tests;\n")
        self.write("exomonad/host/src/actor_host/m1_host_tests.rs",
                   '#[path = "m1_cancel_performance.rs"]\nmod cancel_performance;\n')
        self.write("exomonad/host/src/actor_host/m1_cancel_performance.rs",
                   'const SOURCE: &str = include_str!("m1_cancel_cell.hs");\n')
        self.write("exomonad/host/src/actor_host/m1_cancel_cell.hs", "sleep (seconds 300)\n")
        self.write("build/test-fixtures.json", json.dumps({
            "schema": 1, "kind": "haskell-test-fixtures",
            "files": ["exomonad/host/src/actor_host/m1_cancel_cell.hs"],
        }))
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        _, groups = self.groups("exomonad/host")
        for path in ("src/actor_host/m1_cancel_performance.rs", "src/actor_host/m1_cancel_cell.hs"):
            self.assertIn(path, groups["exomonad_host_unit_tests_sources"])
            # Each real test target may own test-only inputs; no production
            # consumer may carry the measurement fixture into its source map.
            for name, (kind, arguments) in self.rules("exomonad/host").items():
                if "srcs_filegroup" not in arguments:
                    continue
                is_test = kind in ("tidepool_rust_test", "tidepool_rust_isolated_test") or "--test" in arguments.get("rustc_flags", [])
                if not is_test:
                    self.assertNotIn(path, groups[arguments["srcs_filegroup"].removeprefix(":")], name)

    def test_retired_agent_is_not_a_native_root(self):
        result = self.generate("--package", "exomonad-agent")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unsupported: exomonad-agent", result.stderr)

    def test_facade_refuses_missing_or_malformed_gitlink_before_publication(self):
        control = self.generate("--package", "exomonad-host")
        self.assertEqual(control.returncode, 0, control.stderr)
        descriptor = self.root / "build/native-workspace-gitlink.json"
        self.assertEqual(json.loads(descriptor.read_text()), {
            "schema": 1, "path": ".exomonad/workspace", "mode": "160000",
            "revision": self.workspace_revision,
        })
        previous = {path: path.read_bytes() for path in self.root.rglob("BUCK")}
        previous[descriptor] = descriptor.read_bytes()
        blob = subprocess.check_output(["git", "hash-object", "-w", "--stdin"],
                                       cwd=self.root, input="regular file", text=True).strip()
        for case in ("missing", "regular_file", "unmerged"):
            with self.subTest(case=case):
                subprocess.run(["git", "update-index", "--force-remove", ".exomonad/workspace"],
                               cwd=self.root, check=True)
                if case == "regular_file":
                    subprocess.run(["git", "update-index", "--add", "--cacheinfo", "100644",
                                    blob, ".exomonad/workspace"], cwd=self.root, check=True)
                elif case == "unmerged":
                    subprocess.run(["git", "update-index", "--index-info"], cwd=self.root, check=True,
                                   input=f"160000 {self.workspace_revision} 1\t.exomonad/workspace\n", text=True)
                refused = self.generate("--package", "exomonad-host")
                self.assertNotEqual(refused.returncode, 0)
                self.assertIn("native facade needs one recorded .exomonad/workspace gitlink" if case == "missing"
                              else "native facade needs an unambiguous stage-0 workspace gitlink", refused.stderr)
                for path, contents in previous.items():
                    self.assertEqual(path.read_bytes(), contents, path)
        subprocess.run(["git", "update-index", "--force-remove", ".exomonad/workspace"],
                       cwd=self.root, check=True)
        subprocess.run(["git", "update-index", "--add", "--cacheinfo", "160000",
                        self.workspace_revision, ".exomonad/workspace"], cwd=self.root, check=True)
        recovered = self.generate("--package", "exomonad-host", "--check")
        self.assertEqual(recovered.returncode, 0, recovered.stderr)

    def test_skill_directory_file_outside_the_projection_fails_generation(self):
        tree = ast.parse(GENERATOR.read_text())
        definition = next(
            node for node in tree.body
            if isinstance(node, ast.Assign)
            and any(isinstance(target, ast.Name) and target.id == "RUNTIME_SOURCE_PROJECTIONS"
                    for target in node.targets)
        )
        environment = {}
        exec(compile(ast.Module(body=[definition], type_ignores=[]), str(GENERATOR), "exec"), environment)
        projection = environment["RUNTIME_SOURCE_PROJECTIONS"][
            ("exomonad-host", "exomonad_host_unit_tests")]
        for relative in projection:
            self.write(relative, "skill\n")
        control = self.generate("--package", "exomonad-host")
        self.assertEqual(control.returncode, 0, control.stderr)
        self.write(".exomonad/workspace/skills/exomonad-command/references/unprojected.md",
                   "silently dropped\n")
        refused = self.generate("--package", "exomonad-host")
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("undeclared=", refused.stderr)
        self.assertIn("references/unprojected.md", refused.stderr)

    def test_binary_sources_preserve_module_layouts_and_their_includes(self):
        package = "tidepool/extract-cmd"
        self.write(f"{package}/src/main.rs", (
            'pub mod helper;\nmod tree;\n#[path = "bin/cli.rs"] mod cli;\n'
            '#[cfg(test)]\n#[path = "bin/support.rs"]\nmod support;\nfn main() {}\n'
        ))
        self.write(f"{package}/src/helper.rs", "pub fn answer() -> i32 { 42 }\n")
        self.write(f"{package}/src/tree/mod.rs", "mod child;\n")
        self.write(f"{package}/src/tree/child.rs", 'const VALUE: &str = include_str!("value.txt");\n')
        self.write(f"{package}/src/tree/value.txt", "nested module input\n")
        self.write(f"{package}/src/bin/cli.rs", 'const INPUT: &[u8] = include_bytes!("cli.txt");\n')
        self.write(f"{package}/src/bin/cli.txt", "binary module input\n")
        self.write(f"{package}/src/bin/support.rs", 'const FIXTURE: &str = include_str!("support.txt");\n')
        self.write(f"{package}/src/bin/support.txt", "test input\n")
        self.write(f"{package}/src/bin/other.rs", "fn main() {}\n")
        self.write("build/protocol/outputs.txt", f"{package}/src/generated/mod.rs\n")

        result = self.generate("--package", "tidepool-extract-cmd")
        self.assertEqual(result.returncode, 0, result.stderr)
        _, groups = self.groups(package)
        production = {
            "Cargo.toml", "src/main.rs", "src/helper.rs", "src/tree/mod.rs",
            "src/tree/child.rs", "src/tree/value.txt", "src/bin/cli.rs", "src/bin/cli.txt",
        }
        self.assertEqual(set(groups["tidepool-extract_sources"]), production)
        self.assertEqual(set(groups["tidepool-extract_unit_tests_sources"]),
                         production | {"src/bin/support.rs", "src/bin/support.txt"})

    def test_unresolved_binary_modules_refuse_publication(self):
        package = "bridge/facade"
        self.write(f"{package}/src/bin/tidepool-stamp.rs", "mod missing;\nfn main() {}\n")
        self.write(f"{package}/BUCK", "retained graph\n")
        result = self.generate("--package", "tidepool")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unresolved binary modules for tidepool:tidepool-stamp", result.stderr)
        self.assertEqual((self.root / package / "BUCK").read_text(), "retained graph\n")

    def test_host_production_omits_reviewed_test_helpers_and_fixtures(self):
        package = "exomonad/host"
        self.write(f"{package}/src/actor_host/recipe_checks.rs",
                   '#[cfg(test)] mod tests { const TEST: &str = include_str!("fixtures/recipe_assertion_coverage.hs"); }\n')
        fixture = "src/actor_host/fixtures/recipe_assertion_coverage.hs"
        self.write(f"{package}/{fixture}", "module Recipe where\n")
        self.write("build/test-fixtures.json", json.dumps({
            "schema": 1, "kind": "haskell-test-fixtures", "files": [f"{package}/{fixture}"],
        }))
        self.write(f"{package}/src/actor_host/production_tests.rs", "pub fn run() {}\n")
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        _, groups = self.groups(package)
        library = set(groups["exomonad_host_sources"])
        tests = set(groups["exomonad_host_unit_tests_sources"])
        helpers = {
            "src/actor_host/command_test_support.rs", "src/actor_host/hosted_test_context.rs",
            "src/actor_host/m1_browser_process.rs", "src/actor_host/m1_browser_runner.rs",
            "src/actor_host/harness_usecase_performance.rs", "src/actor_host/scripted_three_actor_performance.rs",
        }
        self.assertLessEqual(helpers | {fixture}, tests - library)
        self.assertIn("src/actor_host/production_tests.rs", library)
        unit = self.rule(package, "exomonad_host_unit_tests", "tidepool_rust_binary")
        self.assertLessEqual({f"{package}/{path}" for path in helpers}, set(unit["required_test_modules"]))

    def test_later_validation_failure_preserves_every_existing_graph(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        previous = {path: path.read_bytes() for path in self.root.rglob("BUCK")}
        self.assertNotIn(b"new_source.rs", previous[self.root / "tidepool/repr/BUCK"])
        self.write("tidepool/repr/src/new_source.rs", "pub fn added() {}\n")
        # Repr renders before atomic-write in this metadata. Its changed graph
        # must not publish if the later package has an invalid input closure.
        self.write("bridge/atomic-write/src/lib.rs", 'const MISSING: &str = include_str!("missing.txt");\n')

        result = self.generate()

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing compile-time input", result.stderr)
        for path, contents in previous.items():
            self.assertEqual(path.read_bytes(), contents, path)
        self.assertEqual(set(self.root.rglob("BUCK")), set(previous))
        self.assertFalse(list(self.root.rglob(".BUCK.*.tmp")))

    def test_assets_buildscript_declares_embedded_sources_and_out_dir(self):
        self.write("exomonad/assets/build.rs",
                   'mod scaffold_gitlink { include!("src/scaffold_gitlink.rs"); }\nfn main() {}\n')
        self.write("exomonad/assets/src/scaffold_gitlink.rs",
                   'const DECLARED: &str = include_str!("revision.txt");\n')
        self.write("exomonad/assets/src/revision.txt", "declared revision\n")
        metadata = json.loads(self.metadata.read_text())
        assets = next(p for p in metadata["packages"] if p["name"] == "exomonad-assets")
        host = next(p for p in metadata["packages"] if p["name"] == "exomonad-host")
        host["dependencies"].append({
            "name": "exomonad-assets", "rename": None, "kind": None,
            "target": None, "optional": False, "uses_default_features": True,
            "features": [], "req": "*",
        })
        host_node = next(n for n in metadata["resolve"]["nodes"] if n["id"] == host["id"])
        host_node["deps"].append({
            "name": "exomonad_assets", "pkg": assets["id"],
            "dep_kinds": [{"kind": None, "target": None}],
        })
        toolchain = next(p for p in metadata["packages"] if p["name"] == "tidepool-toolchain")
        assets["dependencies"].append({
            "name": "tidepool-toolchain", "rename": None, "kind": "build",
            "target": None, "optional": False, "uses_default_features": True,
            "features": [], "req": "*",
        })
        node = next(n for n in metadata["resolve"]["nodes"] if n["id"] == assets["id"])
        node["deps"].append({
            "name": "tidepool_toolchain", "pkg": toolchain["id"],
            "dep_kinds": [{"kind": "build", "target": None}],
        })
        registry = "registry+https://github.com/rust-lang/crates.io-index"
        third_party = self.root / "third-party/rust/Cargo.toml"
        with third_party.open("a") as output:
            for name, version in [("serde", "1.0.229"), ("serde_json", "1.0.151")]:
                output.write(f'{name} = {{ version = "={version}" }}\n')
                package_id = f"{registry}#{name}@{version}"
                metadata["packages"].append({
                    "id": package_id, "name": name, "version": version, "source": registry,
                })
                for kind in (None, "build"):
                    assets["dependencies"].append({
                        "name": name, "rename": None, "kind": kind, "target": None,
                        "optional": False, "uses_default_features": True,
                        "features": ["derive"] if name == "serde" else [], "req": f"={version}",
                    })
                node["deps"].append({
                    "name": name, "pkg": package_id,
                    "dep_kinds": [{"kind": kind, "target": None} for kind in (None, "build")],
                })
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate("--package", "exomonad-host", "--package", "exomonad-assets")
        self.assertEqual(result.returncode, 0, result.stderr)
        buck, groups = self.groups("exomonad/assets")
        manifest = self.rule("exomonad/host", "host_cargo_manifest", "export_file")
        self.assertEqual(manifest["src"], "Cargo.toml")
        build_rule = self.rule("exomonad/assets", "tidepool_build_script", "tidepool_rust_binary")
        self.assertIn("//tidepool/toolchain:tidepool_toolchain", build_rule["deps"])
        library_rule = self.rule("exomonad/assets", "exomonad_assets", "tidepool_rust_library")
        self.assertNotIn("//tidepool/toolchain:tidepool_toolchain", library_rule.get("deps", []))
        for name in ("serde", "serde_json"):
            self.assertIn(f"//third-party/rust:{name}", build_rule["deps"])
            self.assertIn(f"//third-party/rust:{name}", library_rule["deps"])
        self.assertEqual(build_rule["crate_root"], "exomonad/assets/build.rs")
        self.assertEqual(groups["tidepool_build_script_sources"]["build.rs"], "exomonad/assets/build.rs")
        for path in ("src/scaffold_gitlink.rs", "src/revision.txt"):
            self.assertEqual(groups["tidepool_build_script_sources"][path], "exomonad/assets/" + path)
        run = self.rule("exomonad/assets", "tidepool_build_script_run", "tidepool_buildscript_run")
        self.assertEqual(run["env"]["TIDEPOOL_EMBED_HASKELL"], "1")
        self.assertEqual(run["env"]["TIDEPOOL_BUILD_SOURCE_ROOT"], ".")
        inputs = self.rule("exomonad/assets", "tidepool_build_source_tree", "exomonad_assets_build_inputs")
        self.assertEqual(inputs["workspace_gitlink"], "//build/rust:workspace_gitlink")
        self.assertEqual(inputs["haskell_sources"], "//bridge/haskell:facade_embedded_sources")
        self.assertEqual(inputs["workspace_sources"], "//exomonad/examples/workspace:facade_scaffold_sources")
        out_dir = "$(location :tidepool_build_script_run[out_dir])"
        self.assertEqual(library_rule["env"]["OUT_DIR"], out_dir)
        unit = self.rule("exomonad/assets", "exomonad_assets_unit_tests", "tidepool_rust_isolated_test")
        self.assertEqual(unit["compile_env"]["OUT_DIR"], out_dir)
        self.assertIn("EXOMONAD_WORKSPACE_GITLINK", self.family_for_rule("exomonad/assets", unit)["resource_env"])
        self.assertIn("//exomonad/prompts:base_prompt", groups["exomonad_assets_sources"])
        host_rules, host_groups = self.groups("exomonad/host")
        host_lib = self.rule("exomonad/host", "exomonad_host", "tidepool_rust_library")
        self.assertIn("//exomonad/assets:exomonad_assets", host_lib["deps"])
        self.assertNotIn("//exomonad/prompts:base_prompt", host_groups["exomonad_host_sources"])
        self.assertNotIn("tidepool_build_script", host_rules)
        for _, arguments in host_rules.values():
            for field in ("env", "compile_env"):
                self.assertNotIn("OUT_DIR", arguments.get(field, {}))
        self.assertFalse(any("codex-shoal-protocol" in dependency
                             for rules in (buck, host_rules) for _, arguments in rules.values()
                             for dependency in arguments.get("deps", []) + list(arguments.get("named_deps", {}).values())))
        self.assertIn("src/lib.rs", host_groups["exomonad_host_sources"])
        self.assertIn("src/lib.rs", groups["exomonad_assets_sources"])
        previous = {path: path.read_bytes() for path in self.root.rglob("BUCK")}
        for name in ("serde", "serde_json"):
            with self.subTest(missing_build_edge=name):
                edge = next(edge for edge in node["deps"] if edge["name"] == name)
                edge["dep_kinds"] = [{"kind": None, "target": None}]
                self.metadata.write_text(json.dumps(metadata))
                refused = self.generate("--package", "exomonad-assets", "--no-default-features", "exomonad-assets")
                self.assertNotEqual(refused.returncode, 0)
                self.assertIn(f"missing or ambiguous resolved dependency {name} in exomonad-assets", refused.stderr)
                for path, contents in previous.items():
                    self.assertEqual(path.read_bytes(), contents, path)
                edge["dep_kinds"].append({"kind": "build", "target": None})

    def test_assets_buildscript_refuses_missing_rust_include_before_publication(self):
        control = self.generate("--package", "exomonad-assets")
        self.assertEqual(control.returncode, 0, control.stderr)
        descriptor = self.root / "build/native-workspace-gitlink.json"
        previous = {path: path.read_bytes() for path in self.root.rglob("BUCK")}
        previous[descriptor] = descriptor.read_bytes()
        self.write("exomonad/assets/build.rs", 'include!("missing.rs");\n')
        refused = self.generate("--package", "exomonad-assets")
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("missing compile-time input", refused.stderr)
        for path, contents in previous.items():
            self.assertEqual(path.read_bytes(), contents, path)

    def test_facade_action_surface_keeps_nix_policy_out_of_path_resources(self):
        metadata = json.loads(self.metadata.read_text())
        facade = next(package for package in metadata["packages"] if package["name"] == "exomonad-host")
        facade["targets"].append({
            "name": "exomonad_action_surface", "kind": ["test"], "edition": "2021",
            "src_path": str(self.root / "exomonad/host/tests/exomonad_action_surface.rs"),
        })
        self.metadata.write_text(json.dumps(metadata))
        self.write("exomonad/host/tests/exomonad_action_surface.rs", "#[test] fn row() {}\n")
        result = self.generate("--package", "exomonad-host", "--no-default-features", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        group = self.rule("exomonad/host", "exomonad_action_surface", "tidepool_rust_isolated_test")
        self.assertEqual(self.family_for_rule("exomonad/host", group)["env"], {"TIDEPOOL_KEEP_TEST_LOGS": "1", "EXOMONAD_NIX_OFFLINE": "1"})
        self.assertNotIn("EXOMONAD_NIX_OFFLINE", group["resource_env"])
        self.assertEqual(group["resource_env"]["EXOMONAD_NIX_BIN"],
                         "$(location toolchains//:exomonad_runtime_tools)/bin/nix")

    def test_public_run_map_reader_uses_the_normal_library_without_runtime_resources(self):
        metadata = json.loads(self.metadata.read_text())
        package = self.package("exomonad-run-map", "exomonad/run-map", [
            ("exomonad_run_map", "lib", "src/lib.rs"),
            ("run_map", "test", "tests/run_map.rs"),
        ])
        metadata["packages"].append(package)
        metadata["workspace_members"].append(package["id"])
        self.metadata.write_text(json.dumps(metadata))
        self.write("exomonad/run-map/Cargo.toml", "[package]\nname = 'exomonad-run-map'\n")
        self.write("exomonad/run-map/src/lib.rs", "pub struct Limits;\n")
        source = "#[test] fn partial_map() { let _ = exomonad_run_map::Limits; }\n"
        self.write("exomonad/run-map/tests/run_map.rs", source)
        result = self.generate("--package", "exomonad-host", "--package", "exomonad-run-map")
        self.assertEqual(result.returncode, 0, result.stderr)
        group = self.rule("exomonad/run-map", "run_map", "tidepool_rust_isolated_test")
        family = self.family_for_rule("exomonad/run-map", group)
        self.assertEqual(family["compiler"], "none")
        self.assertEqual(family["isolation"], "process")
        self.assertEqual(group.get("resources", []), [])
        self.assertEqual(group.get("resource_env", {}), {})
        self.assertFalse(group.get("haskell_worker", False))
        self.assertIn(":exomonad_run_map", group["deps"])
        integration = self.rule("exomonad/run-map", "run_map_sources", "rust_filegroup")
        self.assertEqual(set(integration["mapped_srcs"]), {"Cargo.toml", "tests/run_map.rs"})
        library = self.rule("exomonad/run-map", "exomonad_run_map_sources", "rust_filegroup")
        self.assertNotIn("tests/run_map.rs", library["mapped_srcs"])

    def test_public_protocol_driver_uses_one_bundle_without_outer_compiler(self):
        metadata = json.loads(self.metadata.read_text())
        facade = next(package for package in metadata["packages"] if package["name"] == "exomonad-host")
        facade["targets"].append({
            "name": "host_protocol_acceptance", "kind": ["test"], "edition": "2021",
            "src_path": str(self.root / "exomonad/host/tests/host_protocol_acceptance.rs"),
        })
        self.metadata.write_text(json.dumps(metadata))
        self.write("exomonad/host/tests/host_protocol_acceptance.rs", '#[path = "support/host_protocol/provider_http.rs"] mod provider_http;\n#[test] fn public_history() {}\n')
        self.write("exomonad/host/tests/support/host_protocol/provider_http.rs", "pub struct Provider;\n")
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        group = self.rule("exomonad/host", "host_protocol_acceptance", "tidepool_rust_isolated_test")
        family = self.family_for_rule("exomonad/host", group)
        self.assertEqual(family["compiler"], "none")
        self.assertEqual(family["isolation"], "delegated")
        self.assertEqual(set(group["resources"]), {"//build/package:local_runtime", "//exomonad/examples/persona:seed", "toolchains//:jev_sources"})
        self.assertEqual(group["resource_env"], {
            "EXOMONAD_TEST_RUNTIME_BUNDLE": "$(location //build/package:local_runtime)",
            "EXOMONAD_PERSONA_SEED": "$(location //exomonad/examples/persona:seed)",
            "TIDEPOOL_JEV_SOURCE_DIR": "$(location toolchains//:jev_sources)",
        })
        self.assertNotIn(":exomonad_host", group.get("deps", []))
        self.assertEqual(group["timeout"], 900)
        self.assertEqual(group["jobs"], 1)
        self.assertIn("exomonad/host/tests/support/host_protocol/provider_http.rs", group["required_test_modules"])

    def test_workspace_check_declares_the_compiler_used_by_its_child_cli(self):
        metadata = json.loads(self.metadata.read_text())
        integrations = ("exomonad_workspace_check", "exomonad_namespace_entry")
        cli = self.package("exomonad-cli", "exomonad/cli", [
            ("exomonad", "bin", "src/bin/exomonad.rs"),
            *((target, "test", f"tests/{target}.rs") for target in integrations),
        ])
        metadata["packages"].append(cli)
        metadata["workspace_members"].append(cli["id"])
        self.metadata.write_text(json.dumps(metadata))
        self.write("exomonad/cli/Cargo.toml", "[package]\nname = 'exomonad-cli'\n")
        self.write("exomonad/cli/src/bin/exomonad.rs", "fn main() {}\n")
        for target in integrations:
            self.write(f"exomonad/cli/tests/{target}.rs",
                       '#[test] fn check() { let _ = env!("CARGO_BIN_EXE_exomonad"); }\n')
        result = self.generate("--package", "exomonad-cli")
        self.assertEqual(result.returncode, 0, result.stderr)
        for target in integrations:
            rule = self.rule("exomonad/cli", target, "tidepool_rust_isolated_test")
            self.assertEqual(rule["compile_env"], {"CARGO_BIN_EXE_exomonad": "$(location //exomonad/cli:exomonad)"})
            self.assertIn("toolchains//:exomonad_runtime_tools", rule["resources"])
            self.assertIn("//build/rust:workspace_git_bundle", rule["resources"])
        namespace = self.rule("exomonad/cli", "exomonad_namespace_entry", "tidepool_rust_isolated_test")
        self.assertNotIn("TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT", namespace["resource_env"])
        group = self.rule("exomonad/cli", "exomonad_workspace_check", "tidepool_rust_isolated_test")
        for name, value in {
            "TIDEPOOL_EXTRACT": "$(exe //tidepool/extract-cmd:tidepool-extract)",
            "TIDEPOOL_EXTRACT_WORKER": "$(exe //bridge/haskell:tidepool_extract_bin)",
            "TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT": "$(location //build/package:compiler_service_deployment)/compiler-deployment.json",
            "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG": "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin",
        }.items():
            self.assertEqual(group["resource_env"][name], value)
        self.assertIn("//build/package:compiler_service_deployment", group["resources"])
        self.assertNotIn("//build/package:compiler_deployment", group["resources"])
        self.assertNotIn("//build/package:tidepool_extract_runtime_libraries", group["resources"])
        for name in ("LD_LIBRARY_PATH", "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES"):
            self.assertNotIn(name, group["resource_env"])
        self.assertNotIn("case_compiler_modes", group)


    def test_toolchain_declaration_join_declares_matched_ghc_and_consumer(self):
        toolchain = self.package('tidepool-toolchain', 'tidepool/toolchain', [
            ('tidepool_toolchain', 'lib', 'src/lib.rs'),
            ('declaration_join_worker', 'test', 'tests/declaration_join_worker.rs'),
        ])
        metadata = json.loads(self.metadata.read_text())
        metadata['packages'].append(toolchain)
        metadata['workspace_members'].append(toolchain['id'])
        metadata['resolve']['nodes'].append({'id': toolchain['id'], 'deps': []})
        self.metadata.write_text(json.dumps(metadata))
        self.write('tidepool/toolchain/Cargo.toml', "[package]\nname = 'tidepool-toolchain'\n")
        self.write('tidepool/toolchain/src/lib.rs', 'pub fn toolchain() {}\n')
        self.write('tidepool/toolchain/tests/declaration_join_worker.rs', '#[test] fn join() {}\n')
        result = self.generate('--package', 'tidepool-toolchain')
        self.assertEqual(result.returncode, 0, result.stderr)
        rule = self.rule('tidepool/toolchain', 'declaration_join_worker')
        self.assertEqual(rule['resource_env']['TIDEPOOL_GHC'], '$(exe toolchains//:ghc)')
        self.assertEqual(rule['resource_env']['TIDEPOOL_JOIN_PROOF_BIN'],
                         '$(exe //bridge/haskell:declaration_join_consumer)')
        self.assertIn('//bridge/haskell:declaration_join_consumer', rule['resources'])
        self.assertIn('toolchains//:ghc', rule['resources'])


    def test_facade_unit_root_uses_embedded_profile_support_and_browser_resources(self):
        metadata = json.loads(self.metadata.read_text())
        facade = next(package for package in metadata["packages"] if package["name"] == "exomonad-host")
        support = next(package for package in metadata["packages"] if package["name"] == "tidepool-testing")
        facade["dependencies"].append({
            "name": "tidepool-testing", "rename": None, "kind": "dev",
            "target": None, "optional": False, "uses_default_features": True,
            "features": [], "req": "*",
        })
        next(node for node in metadata["resolve"]["nodes"] if node["id"] == facade["id"])["deps"].append({
            "name": "tidepool_testing", "pkg": support["id"],
            "dep_kinds": [{"kind": "dev", "target": None}],
        })
        self.metadata.write_text(json.dumps(metadata))
        self.write("exomonad/host/src/actor_host.rs", "#[cfg(test)] mod m1_host_tests;\n")
        self.write("exomonad/host/src/actor_host/m1_host_tests.rs", "#[path = \"m1_browser_runner.rs\"] mod browser_runner; #[test] fn browser_gate() {}\n")
        self.write("exomonad/host/src/actor_host/m1_browser_runner.rs", "pub fn run() {}\n")
        self.write("exomonad/host/src/actor_host/test_campaign.rs", "pub struct TestCampaign;\n")
        self.write("exomonad/host/src/exomonad.rs", '''
const AGENT_SPEC: &str = include_str!("../../../exomonad/examples/workspace/.exomonad/AgentSpec.hs");
const JEV_OPERATORS: &str = include_str!("../../../.exomonad/workspace/Jev/Operators.hs");
const REVIEW_PROMPT: &str = include_str!("../../../exomonad/examples/workspace/.exomonad/prompts/review.md");
''')
        self.write("bridge/testing/src/lib.rs", "pub struct TestSupport;\n")
        self.write(".exomonad/workspace/Jev/Operators.hs", "module Jev.Operators where\n")
        self.write("exomonad/examples/workspace/.exomonad/AgentSpec.hs", "module AgentSpec where\n")
        self.write("exomonad/examples/workspace/.exomonad/prompts/review.md", "review prompt\n")
        self.write("build/test-fixtures.json", json.dumps({
            "schema": 1, "kind": "haskell-test-fixtures",
            "files": [".exomonad/workspace/Jev/Operators.hs",
                      "exomonad/examples/workspace/.exomonad/AgentSpec.hs"],
        }))

        result = self.generate("--package", "exomonad-host", "--no-default-features", "exomonad-host")

        self.assertEqual(result.returncode, 0, result.stderr)
        facade_buck, groups = self.groups("exomonad/host")
        unit_rule = self.rule("exomonad/host", "exomonad_host_unit_tests", "tidepool_rust_binary")
        for source in (
            "src/actor_host/m1_host_tests.rs", "src/actor_host/m1_browser_runner.rs",
            "src/actor_host/test_campaign.rs", "src/exomonad.rs",
        ):
            self.assertIn(source, groups["exomonad_host_unit_tests_sources"])
        self.assertIn("//bridge/testing:tidepool_testing", unit_rule["deps"])
        self.assertEqual(unit_rule["rustc_flags"], ["--test"])
        self.assertNotIn("resources", unit_rule)
        for runtime_only in ("TIDEPOOL_EXTRACT", "TIDEPOOL_BROWSER"):
            self.assertNotIn(runtime_only, unit_rule.get("env", {}))
        self.assertNotIn("//web:dist", unit_rule["deps"])
        self.assertEqual(groups["exomonad_host_unit_tests_sources"]["//exomonad/examples/workspace:facade_agent_spec"],
                         "exomonad/examples/workspace/.exomonad/AgentSpec.hs")
        self.assertEqual(groups["exomonad_host_unit_tests_sources"]["//exomonad/examples/workspace:facade_review_prompt"],
                         "exomonad/examples/workspace/.exomonad/prompts/review.md")

    def test_transitive_reindeer_target_uses_unique_locked_source_identity(self):
        metadata = json.loads(self.metadata.read_text())
        runtime = next(p for p in metadata["packages"] if p["name"] == "tidepool-runtime")
        resolved_id = (
            "registry+https://github.com/rust-lang/crates.io-index"
            "#tokio-tungstenite@0.29.0"
        )
        runtime["dependencies"].append({
            "name": "tokio-tungstenite", "rename": None, "kind": None,
            "target": None, "optional": False, "uses_default_features": True,
            "features": [], "req": "=0.29.0",
        })
        metadata["packages"].append({
            "id": resolved_id, "name": "tokio-tungstenite", "version": "0.29.0",
            "source": "registry+https://github.com/rust-lang/crates.io-index",
        })
        node = next(n for n in metadata["resolve"]["nodes"] if n["id"] == runtime["id"])
        node["deps"].append({
            "name": "tokio_tungstenite", "pkg": resolved_id,
            "dep_kinds": [{"kind": None, "target": None}],
        })
        self.metadata.write_text(json.dumps(metadata))
        self.write("Cargo.lock", """version = 4

[[package]]
name = "tokio-tungstenite"
version = "0.29.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
""")
        self.write("third-party/rust/BUCK", 'cargo.rust_library(\n    name = "tokio-tungstenite-0.29",\n)\n')

        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        runtime_buck, _ = self.groups("tidepool/runtime")
        self.assertIn("//third-party/rust:tokio-tungstenite-0.29", self.rule("tidepool/runtime", "tidepool_runtime")["deps"])

        lock = self.root / "Cargo.lock"
        lock.write_text(lock.read_text() + """
[[package]]
name = "tokio-tungstenite"
version = "0.29.0"
source = "git+https://example.invalid/tokio-tungstenite?rev=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa#aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
""")
        result = self.generate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("source-ambiguous Reindeer target", result.stderr)

    def test_compile_fail_contract_registers_declared_metadata_and_valid_control(self):
        for package, library, stem in (
            ("tidepool/runtime", "tidepool_runtime", "machine_lease_double_borrow"),
            ("tidepool/toolchain", "tidepool_toolchain", "native_group_issuer_is_not_artifact"),
        ):
            with self.subTest(package=package):
                self.write(f"{package}/tests/compile_fail/{stem}.rs", "fn main() {}\n")
                self.write(f"{package}/tests/compile_fail/{stem}.stderr", "error[E0499]: borrow\n")
                self.write(f"{package}/tests/compile_pass/{stem}.rs", "fn main() {}\n")
                result = self.generate()
                self.assertEqual(result.returncode, 0, result.stderr)
                contract = self.rule(package, f"compile_fail_{stem}", "rust_compile_fail")
                self.assertEqual(contract["dependencies"][library], f":{library}")
                self.assertEqual(contract["control"], f"tests/compile_pass/{stem}.rs")
                self.assertFalse(any("trybuild" in value for value in contract["dependencies"].values()))
                (self.root / f"{package}/tests/compile_pass/{stem}.rs").unlink()
                refused = self.generate()
                self.assertNotEqual(refused.returncode, 0)
                self.assertIn("needs pinned diagnostic and valid control", refused.stderr)
                self.write(f"{package}/tests/compile_pass/{stem}.rs", "fn main() {}\n")




    def test_library_test_fixture_ownership_precedes_external_input_lookup(self):
        fixtures = declared_generator_list("LIBRARY_TEST_FIXTURES")
        toolchain_fixtures = fixtures[("tidepool-toolchain", "tidepool_toolchain")]
        self.write("tidepool/toolchain/src/lib.rs", "pub mod outer {\n#[cfg(test)]\nmod checks {\n"
                   + "\n".join(f'const FIXTURE_{index}: &[u8] = include_bytes!("../../../{relative}");'
                               for index, relative in enumerate(sorted(toolchain_fixtures)))
                   + "\n}\n}\n")
        self.write("build/package/owned_service_report.py", "codec = True\n")
        self.write("bridge/haskell/src/Tidepool/ExtractRequest.hs", "module Tidepool.ExtractRequest where\n")
        self.write("bridge/haskell/src/Tidepool/WorkerServer.hs", "module Tidepool.WorkerServer where\n")
        self.write("tidepool/extract-cmd/src/lib.rs", '''
pub mod outer {
    pub const WORKER: &str = include_str!("../../../bridge/haskell/src/Tidepool/WorkerServer.hs");
    #[cfg(test)]
    mod checks {
        mod nested {
            const REQUEST: &str = include_str!("../../../bridge/haskell/src/Tidepool/ExtractRequest.hs");
            const CODEC: &[u8] = include_bytes!("../../../build/package/owned_service_report.py");
        }
    }
}
''')
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        for directory, library, excluded in (
            ("tidepool/toolchain", "tidepool_toolchain", toolchain_fixtures),
            ("tidepool/extract-cmd", "tidepool_extract_cmd",
             {"bridge/haskell/src/Tidepool/ExtractRequest.hs", "build/package/owned_service_report.py"}),
        ):
            with self.subTest(library=library):
                _, groups = self.groups(directory)
                production = set(groups[library + "_sources"].values())
                tests = set(groups[library + "_unit_tests_sources"].values())
                self.assertTrue(excluded.isdisjoint(production), production & excluded)
                self.assertTrue(excluded.issubset(tests), excluded - tests)
        _, extract = self.groups("tidepool/extract-cmd")
        for name in ("tidepool_extract_cmd_sources", "tidepool_extract_cmd_unit_tests_sources"):
            self.assertIn("bridge/haskell/src/Tidepool/WorkerServer.hs", extract[name].values())

    def test_toolchain_unit_target_declares_current_and_legacy_join_fixtures(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        runner = self.rule("tidepool/toolchain", "tidepool_toolchain_owned_tests", "tidepool_rust_test_cases")
        self.assertEqual(runner['resource_env']['TIDEPOOL_CATALOG_TEST_PYTHON'], '$(exe toolchains//:python)')
        self.assertEqual(runner['resource_env']['TIDEPOOL_CATALOG_QUALIFICATION_SCRIPT'],
                         '$(location //build/package:qualification_script)')
        self.assertIn('toolchains//:python', runner['resources'])
        self.assertIn('//build/package:qualification_script', runner['resources'])
        _, groups = self.groups("tidepool/toolchain")
        unit = groups["tidepool_toolchain_unit_tests_sources"]
        self.assertEqual(
            {source: mapped for source, mapped in unit.items() if source.startswith("//bridge/haskell:declaration_")},
            {
                "//bridge/haskell:declaration_join_v2_cbor_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v2.cbor",
                "//bridge/haskell:declaration_join_v2_json_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v2.json",
                "//bridge/haskell:declaration_inventory_v2_cbor_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v2.cbor",
                "//bridge/haskell:declaration_inventory_v2_json_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v2.json",
                "//bridge/haskell:declaration_join_v3_cbor_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v3.cbor",
                "//bridge/haskell:declaration_join_v3_json_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v3.json",
                "//bridge/haskell:declaration_join_typed_v3_cbor_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v3.cbor",
                "//bridge/haskell:declaration_join_typed_v3_json_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v3.json",
                "//bridge/haskell:declaration_join_v4_cbor_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v4.cbor",
                "//bridge/haskell:declaration_join_v5_json_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v5.json",
                "//bridge/haskell:declaration_join_typed_v4_cbor_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v4.cbor",
                "//bridge/haskell:declaration_join_typed_v5_json_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v5.json",
                "//bridge/haskell:declaration_inventory_v3_cbor_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v3.cbor",
                "//bridge/haskell:declaration_inventory_v3_json_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v3.json",
            },
        )

    def test_test_module_obligations_do_not_depend_on_current_source_reachability(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        runtime = self.rule("tidepool/runtime", "tidepool_runtime_unit_tests", "tidepool_rust_binary")
        self.assertIn("tidepool/runtime/src/session/registry_properties.rs",
                      runtime["required_test_modules"])
        extractor = self.rule("tidepool/extract-cmd", "tidepool_extract_cmd_unit_tests",
                              "tidepool_rust_isolated_test")
        fixture = "tidepool/extract-cmd/src/fixtures/build_products_worker.rs"
        self.assertIn(fixture, extractor["test_fixtures"])
        self.assertNotIn(fixture, extractor["required_test_modules"])
        binary = self.rule("tidepool/extract-cmd", "tidepool-extract_unit_tests",
                           "tidepool_rust_isolated_test")
        self.assertEqual(binary["required_test_modules"], ["tidepool/extract-cmd/src/main.rs"])

    def test_retained_view_families_use_the_installed_node_helper(self):
        metadata = json.loads(self.metadata.read_text())
        helper = "exomonad-view-helper"
        for package, directory, test in (
            ("exomonad-node", "exomonad/node", "overlay_rotation"),
            ("exomonad-worktree", "exomonad/worktree", "worktree"),
        ):
            targets = [(package.replace("-", "_"), "lib", "src/lib.rs"),
                       (test, "test", f"tests/{test}.rs")]
            if package == "exomonad-node":
                targets.append((helper, "bin", f"src/bin/{helper}.rs"))
            metadata["workspace_members"].append(package)
            fixture = self.package(package, directory, targets)
            for target in fixture["targets"]:
                if target["name"] == helper:
                    target["test"] = False
            metadata["packages"].append(fixture)
            self.write(f"{directory}/Cargo.toml", f"[package]\nname = '{package}'\n")
            for _, kind, source in targets:
                self.write(f"{directory}/{source}", "#[test] fn view() {}" if kind == "test" else "")
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate("--package", "exomonad-node", "--package", "exomonad-worktree")
        self.assertEqual(result.returncode, 0, result.stderr)

        runtime = self.rule(GENERATOR.parent.parent / "build/package", "local_runtime", "local_runtime")
        self.assertEqual(runtime["view_helper"], f"//exomonad/node:{helper}")
        binaries = {name: rule for name, (kind, rule) in self.rules("exomonad/node").items()
                    if kind == "tidepool_rust_binary"}
        self.assertEqual(set(binaries), {helper})
        binary = binaries[helper]
        self.assertIn(":exomonad_node", binary["deps"])
        self.assertEqual(binary["crate_root"], f"exomonad/node/src/bin/{helper}.rs")
        consumers = [self.rule("exomonad/worktree", "worktree")]
        for family in ("ordinary", "delegated", "measurements"):
            consumers.append(self.rule("exomonad/node", f"overlay_rotation_{family}_tests"))
        for consumer in consumers:
            self.assertEqual(consumer["companion_executables"], {helper: runtime["view_helper"]})

    def test_delegated_command_resource_target_requires_four_ignored_cases(self):
        metadata = json.loads(self.metadata.read_text())
        metadata['workspace_members'].append('exomonad-node')
        metadata['packages'].append(self.package('exomonad-node', 'exomonad/node', [
            ('exomonad_node', 'lib', 'src/lib.rs'),
            ('command_resources', 'test', 'tests/command_resources.rs')]))
        self.metadata.write_text(json.dumps(metadata))
        self.write('exomonad/node/Cargo.toml', "[package]\nname = 'exomonad-node'\n")
        self.write('exomonad/node/src/lib.rs', '')
        self.write('exomonad/node/tests/command_resources.rs', '#[test] fn delegated() {}')
        result = self.generate('--package', 'exomonad-node')
        self.assertEqual(result.returncode, 0, result.stderr)
        generated = self.rule('exomonad/node', 'command_resources', 'tidepool_rust_isolated_test')
        self.assertNotIn("ignored", generated)
        self.assertEqual(self.family_for_rule('exomonad/node', generated)['isolation'], 'delegated')
        self.assertNotIn('expected_count', generated)
        self.assertEqual(self.family_for_rule('exomonad/node', generated)['isolation'], 'delegated')

    def test_manual_fingerprint_retains_execution_and_declared_source_resources(self):
        metadata = json.loads(self.metadata.read_text())
        package = next(p for p in metadata['packages'] if p['name'] == 'tidepool-extract-cmd')
        package['targets'].append({'name': 'retained_fingerprint', 'kind': ['test'],
            'src_path': str(self.root / 'tidepool/extract-cmd/tests/retained_fingerprint.rs'),
            'edition': '2021'})
        self.metadata.write_text(json.dumps(metadata))
        self.write('tidepool/extract-cmd/tests/retained_fingerprint.rs', '#[test] fn probe() {}')
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        generated = self.rule('tidepool/extract-cmd', 'retained_fingerprint', 'tidepool_rust_isolated_test')
        self.assertEqual(self.family_for_rule('tidepool/extract-cmd', generated)['env']['TIDEPOOL_TIMING'], '1')
        self.assertEqual(generated['resource_env']['TIDEPOOL_FINGERPRINT_FIXTURE_ROOT'],
                         '$(location :retained_fingerprint_fixtures)')
        self.assertIn('TIDEPOOL_PRELUDE_DIR', generated['resource_env'])
        self.assertTrue(generated['haskell_worker'])

    def test_catalog_resources_reach_the_generated_delegated_child_command(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        generated = self.rule("tidepool/toolchain", "tidepool_toolchain_owned_tests",
                              "tidepool_rust_test_cases")
        wrappers = []
        namespace, _ = profile_rules("fast-dev")
        namespace.update({
            "rust_optimization_level": lambda *_: "1",
            "rust_binary": lambda **_: None,
            "sh_test": lambda **arguments: wrappers.append(arguments),
            "read_root_config": lambda *_: "/declared/compiler",
            "test_source_requirements": lambda **_kwargs: None,
        })
        namespace["tidepool_rust_test_cases"](**generated)
        wrapper = wrappers.pop()
        args = wrapper["args"]
        declared = [args[index + 1] for index, value in enumerate(args)
                    if value == "--resource-env"]
        environment = dict(wrapper["env"])
        expected = {
            "TIDEPOOL_CATALOG_TEST_PYTHON": sys.executable,
            "TIDEPOOL_CATALOG_QUALIFICATION_SCRIPT": str(
                GENERATOR.parents[1] / "build/package/qualification.py"),
        }
        environment.update(expected)
        environment.update({
            "TIDEPOOL_TEST_SYSTEMD_RUN": sys.executable,
            "TIDEPOOL_TEST_SYSTEMCTL": sys.executable,
            "UNDECLARED_RESOURCE": "/ambient/resource",
        })
        runner_path = GENERATOR.parents[1] / "build/rust/isolated-libtest.py"
        spec = importlib.util.spec_from_file_location("catalog_resource_runner", runner_path)
        runner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(runner)
        record = {}
        command, _ = runner.delegated_command(
            ["/declared/libtest"], 300, "app.slice", record,
            environment=environment, declared_resources=declared)
        for key, value in expected.items():
            self.assertNotIn(key, generated.get("env", {}))
            self.assertIn(key, declared)
            self.assertIn("--setenv=" + key + "=" + value, command)
            self.assertIn(key, record["environment_names"])
        self.assertNotIn("UNDECLARED_RESOURCE", record["environment_names"])

    def test_source_tree_preserves_fixture_layout_and_target_inputs(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        buck, groups = self.groups("tidepool/repr")
        self.assertEqual(self.rule("tidepool/repr", "tidepool_repr")["crate_root"], "tidepool/repr/src/lib.rs")
        integration_rule = self.rule("tidepool/repr", "repr", "tidepool_rust_isolated_test")
        self.assertEqual(integration_rule["crate_root"], "tidepool/repr/tests/suites/repr.rs")
        self.assertEqual(integration_rule["srcs_filegroup"], ":repr_sources")
        lib = groups["tidepool_repr_sources"]
        unit = groups["tidepool_repr_unit_tests_sources"]
        integration = groups["repr_sources"]
        fault = "bridge/atomic-write/tests/fixtures/directory_fault.c"
        self.assertEqual(lib["src/lib.rs"], "tidepool/repr/src/lib.rs")
        self.assertEqual(integration["//bridge/atomic-write:directory_fault_fixture"], fault)
        self.assertNotIn("src/lib.rs", integration)
        self.assertNotIn("tests/execution_schema_contract.rs", lib)
        for group in groups.values():
            for source, mapped in group.items():
                actual = self.root / (mapped if source.startswith("//") else "tidepool/repr/" + source)
                self.assertTrue(actual.is_file(), source)
                self.assertTrue((self.root / mapped).is_file(), mapped)
                if actual.suffix != ".rs":
                    continue
                for relative in re.findall(r'include_(?:str|bytes)!\s*\(\s*"([^"]+)"', actual.read_text()):
                    expected = (self.root / mapped).parent.joinpath(relative).resolve().relative_to(self.root)
                    self.assertIn(expected.as_posix(), group.values())

    def test_integration_roots_have_independent_source_closures(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        _, heap_groups = self.groups("tidepool/heap")
        gc = heap_groups["gc_unit_sources"]
        raw = heap_groups["raw_scan_validation_sources"]
        self.assertEqual(set(gc), {"Cargo.toml", "tests/gc_unit.rs"})
        self.assertEqual(set(raw), {"Cargo.toml", "tests/raw_scan_validation.rs"})
        _, atomic_groups = self.groups("bridge/atomic-write")
        self.assertEqual(set(atomic_groups["strict_directory_sources"]),
                         {"Cargo.toml", "tests/strict_directory.rs"})
        _, repr_groups = self.groups("tidepool/repr")
        self.assertEqual(set(repr_groups["repr_sources"]), {
            "Cargo.toml", "tests/suites/repr.rs", "tests/execution_schema_codec.rs",
            "tests/execution_schema_contract.rs", "tests/extend_checked_equivalence.rs",
            "tests/metadata_strictness.rs", "tests/strict_jsonl_directory.rs",
            "//bridge/atomic-write:directory_fault_fixture",
        })
        # A new #[path] sibling belongs only to the root that imports it.
        self.write("tidepool/heap/tests/future.rs", "#[test] fn future() {}\n")
        self.write("tidepool/heap/tests/gc_unit.rs", '#[path = "future.rs"] mod future;\n')
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        _, heap_groups = self.groups("tidepool/heap")
        self.assertIn("tests/future.rs", heap_groups["gc_unit_sources"])
        self.assertNotIn("tests/future.rs", heap_groups["raw_scan_validation_sources"])
        (self.root / "tidepool/repr/tests/metadata_strictness.rs").unlink()
        result = self.generate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("native source ownership refused", result.stderr)
        self.assertIn("tidepool-repr: cannot resolve every module for target repr", result.stderr)

    def test_rejects_missing_and_outside_repository_inputs(self):
        source = self.root / "tidepool/repr/src/lib.rs"
        for literal, expected in [
            ("missing.cbor", "missing compile-time input"),
            (str(self.base / "outside.cbor"), "compile-time input outside repository"),
        ]:
            with self.subTest(literal=literal):
                (self.base / "outside.cbor").write_text("outside")
                source.write_text(f'const BAD: &[u8] = include_bytes!("{literal}");\n')
                result = self.generate()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(expected, result.stderr)

    def test_regeneration_is_deterministic_and_check_detects_drift(self):
        first = self.generate()
        self.assertEqual(first.returncode, 0, first.stderr)
        paths = [self.root / "tidepool/repr/BUCK", self.root / "bridge/atomic-write/BUCK"]
        original = [path.read_bytes() for path in paths]
        second = self.generate()
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual([path.read_bytes() for path in paths], original)
        check = self.generate("--check")
        self.assertEqual(check.returncode, 0, check.stderr)
        paths[0].write_bytes(original[0] + b"\n# stale\n")
        check = self.generate("--check")
        self.assertNotEqual(check.returncode, 0)
        self.assertIn("stale or missing Buck target graph", check.stderr)

    def test_unsupported_target_selector_fails_even_for_shared_resolved_package(self):
        metadata = json.loads(self.metadata.read_text())
        package = metadata["packages"][0]
        dependency = {"name": "libc", "rename": None, "kind": None,
                      "target": "cfg(windows)", "req": "0.2"}
        package["dependencies"].append(dependency)
        metadata["packages"].append({"id": "libc-id", "name": "libc"})
        metadata["resolve"]["nodes"][0]["deps"].append({
            "name": "libc", "pkg": "libc-id", "dep_kinds": [
                {"kind": None, "target": "cfg(windows)"},
                {"kind": None, "target": "cfg(unix)"},
            ]})
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unsupported Linux dependency selector", result.stderr)

    def test_local_development_features_refuse_before_any_graph_publication(self):
        control = self.generate()
        self.assertEqual(control.returncode, 0, control.stderr)
        previous = (self.root / "tidepool/repr/BUCK").read_bytes()
        metadata = json.loads(self.metadata.read_text())
        package = next(p for p in metadata["packages"] if p["name"] == "tidepool-repr")
        package["dependencies"].append({
            "name": "tidepool-heap", "rename": "heap_fixture", "kind": "dev",
            "target": None, "optional": False, "uses_default_features": False,
            "features": ["test-support"],
        })
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unsupported local Cargo feature(s) test-support", result.stderr)
        self.assertIn("package tidepool-heap; native root tidepool-repr", result.stderr)
        self.assertIn("tidepool-repr --dev:heap_fixture--> tidepool-heap", result.stderr)
        self.assertEqual((self.root / "tidepool/repr/BUCK").read_bytes(), previous)

    def test_workspace_resolve_features_do_not_change_first_party_configuration(self):
        metadata = json.loads(self.metadata.read_text())
        node = next(n for n in metadata["resolve"]["nodes"] if n["id"] == "tidepool-repr")
        node["features"] = ["test-support"]
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        buck = (self.root / "tidepool/repr/BUCK").read_text()
        self.assertNotIn("test-support", self.rule("tidepool/repr", "tidepool_repr")["features"])

    def test_registry_dependency_labels_follow_resolved_package_versions(self):
        metadata = json.loads(self.metadata.read_text())
        package = next(p for p in metadata["packages"] if p["name"] == "tidepool-repr")
        versions = [("0.10.9", "sha2-old"), ("0.11.0", "sha2-new")]
        edges = []
        for index, (version, package_id) in enumerate(versions):
            metadata["packages"].append({
                "id": package_id, "name": "sha2", "version": version,
                "source": "registry+https://github.com/rust-lang/crates.io-index",
            })
            alias = None if index == 0 else "sha2_new"
            package["dependencies"].append({
                "name": "sha2", "rename": alias, "kind": None, "target": None,
                "optional": False, "uses_default_features": True, "features": [],
            })
            edges.append({
                "name": (alias or "sha2"), "pkg": package_id,
                "dep_kinds": [{"kind": None, "target": None}],
            })
        node = next(n for n in metadata["resolve"]["nodes"] if n["id"] == package["id"])
        node["deps"].extend(edges)
        self.metadata.write_text(json.dumps(metadata))

        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        buck, _ = self.groups("tidepool/repr")
        deps = self.rule("tidepool/repr", "tidepool_repr")["deps"]
        self.assertIn("//third-party/rust:sha2-0_10_9", deps)
        self.assertEqual(self.rule("tidepool/repr", "tidepool_repr")["named_deps"]["sha2_new"], "//third-party/rust:sha2-0_11_0")
        self.assertNotIn("//third-party/rust:sha2", deps)

    def test_workspace_default_can_be_suppressed_without_emitting_that_package(self):
        result = self.generate("--no-default-features", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse((self.root / "exomonad/host/BUCK").exists())


if __name__ == "__main__":
    unittest.main()
