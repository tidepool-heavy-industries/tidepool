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
            "join-v4.cbor", "join-v4.json", "join-typed-v4.cbor", "join-typed-v4.json",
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
            self.package("exomonad-host", "exomonad/host", [
                ("tidepool_build_script", "custom-build", "build.rs"),
                ("exomonad_host", "lib", "src/lib.rs"),

                ("exomonad", "bin", "src/bin/exomonad.rs"),
                ("exomonad-view-helper", "bin", "src/view_helper.rs"),
                ("tidepool-compile-report", "bin", "src/compile_report_main.rs"),
            ]),
            self.package("tidepool-testing", "bridge/testing", [
                ("tidepool_testing", "lib", "src/lib.rs"),
            ]),
            self.package("exomonad-agent", "exomonad/agent", [
                ("exomonad_agent", "lib", "src/lib.rs"),
            ])]
        self.write("exomonad/host/build.rs", "fn main() {}\n")
        for source in ("src/lib.rs", "src/main.rs", "src/bin/exomonad.rs", "src/view_helper.rs",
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
        pure = self.rule("exomonad/host", "facade_process_tests")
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
        target = self.rule("tidepool/extract-cmd", "tidepool_extract_cmd_unit_tests")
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
        frontend = self.rule("tidepool/extract-cmd", "build_products_frontend")
        self.assertEqual(frontend["resource_env"]["TIDEPOOL_TEST_PYTHON"], "$(exe toolchains//:python)")
        self.assertIn("toolchains//:python", frontend["resources"])
        self.assertEqual(frontend["resource_env"]["TIDEPOOL_TEST_WORKER_FIXTURE"], "$(exe :build_products_worker_fixture)")
        self.assertIn(":build_products_worker_fixture", frontend["resources"])
        unit=self.rule("tidepool/extract-cmd", "tidepool_extract_cmd_unit_tests")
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
        self.write("tidepool/extract-cmd/tests/daemon_integration.rs",
                   '#[test] #[ignore] fn owned_compiler_case_preserves_isolation_and_confirms_cleanup() {}')
        package["targets"].extend(self.package("unused", "tidepool/extract-cmd", [
            ("daemon_integration", "test", "tests/daemon_integration.rs"),
        ])["targets"])
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        case = self.rule("tidepool/extract-cmd", "owned_compiler_lifecycle_test", "tidepool_rust_test_cases")
        self.assertEqual(case["exact_tests"], ["owned_compiler_case_preserves_isolation_and_confirms_cleanup"])
        self.assertEqual(case["expected_count"], 1)
        self.assertTrue(case["ignored"])
        self.assertTrue(case["haskell_worker"])
        self.assertIn("//build/package:compiler_service_deployment", case["resources"])
        self.assertIn("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", case["resource_env"])
        self.assertNotIn("LD_LIBRARY_PATH", case["resource_env"])
        self.assertNotIn("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", self.rule(
            "tidepool/extract-cmd", "daemon_integration")["resource_env"])
        buck = self.root / "tidepool/extract-cmd/BUCK"
        declaration = 'load("//build/rust:defs.bzl", "tidepool_rust_test_cases")\n'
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

    def test_facade_source_fixture_cohort_declares_sources_without_compiler_inputs(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        cohort = self.rule("exomonad/host", "facade_source_fixture_tests", "tidepool_rust_test_cases")
        self.assertEqual(cohort["binary"], ":exomonad_host_unit_tests")
        # Workspace capture uses these embedded libraries, so the native test
        # cannot depend on the source-backed development checkout fallback.
        producer = self.rule("exomonad/host", "tidepool_build_script_run", "tidepool_buildscript_run")
        self.assertEqual(producer["env"]["TIDEPOOL_EMBED_HASKELL"], "1")
        self.assertTrue(producer["first_party"])
        binary = self.rule("exomonad/host", "exomonad_host_unit_tests", "tidepool_rust_binary")
        self.assertEqual(binary["env"]["OUT_DIR"], "$(location :tidepool_build_script_run[out_dir])")
        self.assertEqual(cohort["exact_tests"], [
            "actor_host::tests::driver_sources_keep_policy_private_and_preserve_explicit_public_modules",
        ])
        self.assertEqual(cohort["expected_count"], 1)
        self.assertEqual(cohort["resources"], [
            "//bridge/testing:haskell_test_fixtures", "//bridge/haskell:facade_embedded_sources",
        ])
        self.assertEqual(cohort["resource_env"], {
            "TIDEPOOL_TEST_FIXTURE_ROOT": "$(location //bridge/testing:haskell_test_fixtures)",
            "TIDEPOOL_PRELUDE_DIR": "$(location //bridge/haskell:facade_embedded_sources)/lib",
        })
        self.assertNotIn("haskell_worker", cohort)
        self.assertNotIn("env", cohort)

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
        self.assertIs(group["ignored"], True)
        self.assertIs(group["haskell_worker"], True)
        for resource in (
            "//build/package:compiler_service_deployment",
            "//bridge/haskell:facade_embedded_sources",
        ):
            self.assertIn(resource, group["resources"])
        for variable in ("TIDEPOOL_COMPILER_DEPLOYMENT", "TIDEPOOL_EXTRACT",
                         "TIDEPOOL_EXTRACT_WORKER", "TIDEPOOL_PRELUDE_DIR"):
            self.assertIn(variable, group["resource_env"])

    def test_toolchain_index_view_cohort_uses_shared_binary_without_compiler_resources(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        cohort = self.rule("tidepool/toolchain", "toolchain_compiler_free_index_view_tests",
                           "tidepool_rust_test_cases")
        self.assertEqual(cohort["binary"], ":tidepool_toolchain_unit_tests_binary")
        selected = declared_generator_list("TOOLCHAIN_COMPILER_FREE_TESTS")
        self.assertTrue(selected)
        self.assertEqual(len(selected), len(set(selected)))
        self.assertEqual(cohort["expected_count"], len(selected))
        self.assertEqual(cohort["exact_tests"], selected)
        self.assertNotIn("env", cohort)
        self.assertNotIn("resources", cohort)
        self.assertNotIn("resource_env", cohort)
        self.assertNotIn("haskell_worker", cohort)

        broad = self.rule("tidepool/toolchain", "tidepool_toolchain_unit_tests",
                          "tidepool_rust_isolated_test")
        self.assertIs(broad["haskell_worker"], True)
        self.assertIn("//build/package:compiler_deployment", broad["resources"])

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
        self.assertEqual(service["case_compiler_modes"], {
            name: "owned-resident" for name in service["exact_tests"]
        })
        self.assertEqual(service["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", service["resources"])
        self.assertNotIn("//build/package:compiler_deployment", service["resources"])
        for generic_loader in ("LD_LIBRARY_PATH", "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES"):
            self.assertNotIn(generic_loader, service["resource_env"])
            self.assertNotIn(generic_loader, service["env"])

    def test_owned_check_admission_is_isolated_from_direct_fixture_runners(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        cases = [
            "exomonad::compiler_service::tests::issued_check_endpoint_requires_exact_rooted_identity",
            "actor_host::tests::runtime_driver_excludes_workspace_but_check_and_init_validate_configured_spec",
        ]
        focused = self.rule("exomonad/host", "facade_owned_compiler_admission_tests", "tidepool_rust_test_cases")
        self.assertEqual(focused["exact_tests"], cases)
        self.assertEqual(focused["expected_count"], 2)
        self.assertTrue(focused["ignored"])
        self.assertEqual(focused["case_compiler_modes"], {case: "owned-resident" for case in cases})
        self.assertEqual(focused["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", focused["resources"])
        for name in ("exomonad_host_unit_tests_all", "facade_outer_restart_test", "facade_outer_restart_positive_test"):
            direct = self.rule("exomonad/host", name, "tidepool_rust_test_cases")
            for case in cases:
                self.assertNotIn(case, direct.get("case_compiler_modes", {}))
            for resource in ("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", "TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT"):
                self.assertNotIn(resource, direct["resource_env"])

    def test_fresh_compiler_owner_environment_owns_its_rooted_service(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        focused = self.rule("exomonad/host", "facade_compiler_owner_environment_test", "tidepool_rust_test_cases")
        self.assertEqual(focused["exact_tests"], [
            "exomonad::tests::fresh_compiler_owner_clears_poisoned_tmux_coordinates_and_keeps_strict_refusal",
        ])
        self.assertEqual(focused["expected_count"], 1)
        self.assertTrue(focused["ignored"])
        self.assertNotIn("case_compiler_modes", focused)
        self.assertEqual(focused["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("toolchains//:exomonad_runtime_tools", focused["resources"])
        self.assertIn("//build/package:compiler_service_deployment", focused["resources"])

    def test_host_binding_controls_use_the_declared_compiler_service(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        service = self.rule("tidepool/runtime", "runtime_host_binding_tests", "tidepool_rust_test_cases")
        tests = ["session::resident::activation_input_tests::" + name for name in (
            "activation_input_reservation_refuses_visible_names_without_recompiling",
            "activation_input_committed_binding_owns_interface_and_scope_releases_root_once",
            "activation_input_mount_fences_owner_epoch_visibility_and_consumed_reservations",
        )]
        self.assertEqual(service["binary"], ":tidepool_runtime_unit_tests")
        self.assertEqual(service["exact_tests"], tests)
        self.assertEqual(service["expected_count"], 3)
        self.assertEqual(service["jobs"], 1)
        self.assertEqual(service["case_compiler_modes"], {name: "owned-resident" for name in tests})
        self.assertEqual(service["resource_env"]["TIDEPOOL_COMPILER_DEPLOYMENT"],
                         "$(location //build/package:compiler_service_deployment)/compiler-deployment.json")
        self.assertEqual(service["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", service["resources"])
        self.assertNotIn("//build/package:compiler_deployment", service["resources"])
        self.assertNotIn("//build/package:tidepool_extract_runtime_libraries", service["resources"])
        for generic_loader in ("LD_LIBRARY_PATH", "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES"):
            self.assertNotIn(generic_loader, service["resource_env"])
            self.assertNotIn(generic_loader, service["env"])

    def test_package_source_history_owns_service_and_keeps_fixture_out_of_production(self):
        self.write("tidepool/runtime/src/lib.rs", "mod session;\n")
        self.write("tidepool/runtime/src/session/mod.rs",
                   "#[cfg(test)]\nmod activation_input_tests;\n")
        self.write("tidepool/runtime/src/session/activation_input_tests.rs",
                   "mod finite_source_world_history;\n")
        module = "src/session/activation_input_tests/finite_source_world_history.rs"
        fixture = "tests/fixtures/PackageCafIsolation.hs"
        self.write("tidepool/runtime/" + module,
                   'const SOURCE: &str = include_str!("../../../tests/fixtures/PackageCafIsolation.hs");\n')
        self.write("tidepool/runtime/" + fixture, "module PackageCafIsolation where\n")
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        _, groups = self.groups("tidepool/runtime")
        for path in (module, fixture):
            self.assertNotIn(path, groups["tidepool_runtime_sources"])
            self.assertIn(path, groups["tidepool_runtime_unit_tests_sources"])
        service = self.rule("tidepool/runtime", "runtime_package_source_history_test", "tidepool_rust_test_cases")
        test = "session::resident::activation_input_tests::finite_source_world_history::finite_source_original_feeds_public_world_cells_after_prior_cutoff"
        self.assertEqual(service["exact_tests"], [test])
        self.assertEqual(service["expected_count"], 1)
        self.assertTrue(service["ignored"])
        self.assertEqual(service["case_compiler_modes"], {test: "owned-resident"})
        self.assertEqual(service["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", service["resources"])
        self.assertNotIn("//build/package:compiler_deployment", service["resources"])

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
        metadata = json.loads(self.metadata.read_text())
        facade = next(package for package in metadata["packages"] if package["name"] == "exomonad-host")
        binary = next(target for target in facade["targets"] if target["name"] == "exomonad")
        binary["src_path"] = str(self.root / "exomonad/host/src/bin/exomonad.rs")
        self.metadata.write_text(json.dumps(metadata))
        self.write("exomonad/host/src/main.rs", "pub mod helper;\nmod tree;\nfn main() {}\n")
        self.write("exomonad/host/src/helper.rs", "pub fn answer() -> i32 { 42 }\n")
        self.write("exomonad/host/src/tree/mod.rs", "mod child;\n")
        self.write("exomonad/host/src/tree/child.rs", 'const VALUE: &str = include_str!("value.txt");\n')
        self.write("exomonad/host/src/tree/value.txt", "nested module input\n")
        self.write("exomonad/host/src/bin/exomonad.rs", "mod sibling;\nfn main() {}\n")
        self.write("exomonad/host/src/bin/sibling.rs", 'const VALUE: &str = include_str!("sibling.txt");\n')
        self.write("exomonad/host/src/bin/sibling.txt", "binary module input\n")

        result = self.generate("--package", "exomonad-host")

        self.assertEqual(result.returncode, 0, result.stderr)
        _, groups = self.groups("exomonad/host")
        for group, sources in {
            "exomonad_host_sources": (
                "src/helper.rs", "src/tree/mod.rs", "src/tree/child.rs", "src/tree/value.txt",
            ),
            "exomonad_sources": (
                "src/bin/exomonad.rs", "src/bin/sibling.rs", "src/bin/sibling.txt",
            ),
        }.items():
            for source in sources:
                self.assertIn(source, groups[group])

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

    def test_facade_buildscript_declares_embedded_sources_and_out_dir(self):
        self.write("exomonad/host/build.rs",
                   'mod scaffold_gitlink { include!("src/exomonad/scaffold_gitlink.rs"); }\nfn main() {}\n')
        self.write("exomonad/host/src/exomonad/scaffold_gitlink.rs",
                   'const DECLARED: &str = include_str!("revision.txt");\n')
        self.write("exomonad/host/src/exomonad/revision.txt", "declared revision\n")
        metadata = json.loads(self.metadata.read_text())
        facade = next(p for p in metadata["packages"] if p["name"] == "exomonad-host")
        toolchain = next(p for p in metadata["packages"] if p["name"] == "tidepool-toolchain")
        facade["dependencies"].append({
            "name": "tidepool-toolchain", "rename": None, "kind": "build",
            "target": None, "optional": False, "uses_default_features": True,
            "features": [], "req": "*",
        })
        node = next(n for n in metadata["resolve"]["nodes"] if n["id"] == facade["id"])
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
                    facade["dependencies"].append({
                        "name": name, "rename": None, "kind": kind, "target": None,
                        "optional": False, "uses_default_features": True,
                        "features": ["derive"] if name == "serde" else [], "req": f"={version}",
                    })
                node["deps"].append({
                    "name": name, "pkg": package_id,
                    "dep_kinds": [{"kind": kind, "target": None} for kind in (None, "build")],
                })
        self.metadata.write_text(json.dumps(metadata))
        result = self.generate("--package", "exomonad-host", "--no-default-features", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        buck, groups = self.groups("exomonad/host")
        manifest = self.rule("exomonad/host", "host_cargo_manifest", "export_file")
        self.assertEqual(manifest["src"], "Cargo.toml")
        build_rule = self.rule("exomonad/host", "tidepool_build_script", "tidepool_rust_binary")
        self.assertIn("//tidepool/toolchain:tidepool_toolchain", build_rule["deps"])
        library_rule = self.rule("exomonad/host", "exomonad_host", "tidepool_rust_library")
        self.assertNotIn("//tidepool/toolchain:tidepool_toolchain", library_rule.get("deps", []))
        for name in ("serde", "serde_json"):
            self.assertIn(f"//third-party/rust:{name}", build_rule["deps"])
            self.assertIn(f"//third-party/rust:{name}", library_rule["deps"])
        self.assertEqual(build_rule["crate_root"], "exomonad/host/build.rs")
        self.assertEqual(groups["tidepool_build_script_sources"]["build.rs"], "exomonad/host/build.rs")
        for path in ("src/exomonad/scaffold_gitlink.rs", "src/exomonad/revision.txt"):
            self.assertEqual(groups["tidepool_build_script_sources"][path], "exomonad/host/" + path)
        run = self.rule("exomonad/host", "tidepool_build_script_run", "tidepool_buildscript_run")
        self.assertEqual(run["env"]["TIDEPOOL_EMBED_HASKELL"], "1")
        self.assertEqual(run["env"]["TIDEPOOL_BUILD_SOURCE_ROOT"], ".")
        inputs = self.rule("exomonad/host", "tidepool_build_source_tree", "exomonad_host_build_inputs")
        self.assertEqual(inputs["workspace_gitlink"], "//build/rust:workspace_gitlink")
        self.assertEqual(inputs["haskell_sources"], "//bridge/haskell:facade_embedded_sources")
        self.assertEqual(inputs["workspace_sources"], "//exomonad/examples/workspace:facade_scaffold_sources")
        self.assertEqual(sum(arguments.get("env", {}).get("OUT_DIR") ==
                             "$(location :tidepool_build_script_run[out_dir])"
                             for _, arguments in buck.values()), 5)
        self.assertFalse(any("codex-shoal-protocol" in dependency
                             for _, arguments in buck.values()
                             for dependency in arguments.get("deps", []) + list(arguments.get("named_deps", {}).values())))
        self.assertIn("src/lib.rs", groups["exomonad_host_sources"])
        previous = {path: path.read_bytes() for path in self.root.rglob("BUCK")}
        for name in ("serde", "serde_json"):
            with self.subTest(missing_build_edge=name):
                edge = next(edge for edge in node["deps"] if edge["name"] == name)
                edge["dep_kinds"] = [{"kind": None, "target": None}]
                self.metadata.write_text(json.dumps(metadata))
                refused = self.generate("--package", "exomonad-host", "--no-default-features", "exomonad-host")
                self.assertNotEqual(refused.returncode, 0)
                self.assertIn(f"missing or ambiguous resolved dependency {name} in exomonad-host", refused.stderr)
                for path, contents in previous.items():
                    self.assertEqual(path.read_bytes(), contents, path)
                edge["dep_kinds"].append({"kind": "build", "target": None})

    def test_facade_buildscript_refuses_missing_rust_include_before_publication(self):
        control = self.generate("--package", "exomonad-host")
        self.assertEqual(control.returncode, 0, control.stderr)
        descriptor = self.root / "build/native-workspace-gitlink.json"
        previous = {path: path.read_bytes() for path in self.root.rglob("BUCK")}
        previous[descriptor] = descriptor.read_bytes()
        self.write("exomonad/host/build.rs", 'include!("missing.rs");\n')
        refused = self.generate("--package", "exomonad-host")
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
        self.assertEqual(group["env"], {"TIDEPOOL_KEEP_TEST_LOGS": "1", "EXOMONAD_NIX_OFFLINE": "1"})
        self.assertNotIn("EXOMONAD_NIX_OFFLINE", group["resource_env"])
        self.assertEqual(group["resource_env"]["EXOMONAD_NIX_BIN"],
                         "$(location toolchains//:exomonad_runtime_tools)/bin/nix")

    def test_workspace_check_declares_the_compiler_used_by_its_child_cli(self):
        metadata = json.loads(self.metadata.read_text())
        facade = next(package for package in metadata["packages"] if package["name"] == "exomonad-host")
        facade["targets"].append({
            "name": "exomonad_workspace_check", "kind": ["test"], "edition": "2021",
            "src_path": str(self.root / "exomonad/host/tests/exomonad_workspace_check.rs"),
        })
        self.metadata.write_text(json.dumps(metadata))
        self.write("exomonad/host/tests/exomonad_workspace_check.rs", "#[test] fn check() {}\n")
        result = self.generate("--package", "exomonad-host", "--no-default-features", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        group = self.rule("exomonad/host", "exomonad_workspace_check", "tidepool_rust_isolated_test")
        for name, value in {
            "TIDEPOOL_EXTRACT": "$(exe //tidepool/extract-cmd:tidepool-extract)",
            "TIDEPOOL_EXTRACT_WORKER": "$(exe //bridge/haskell:tidepool_extract_bin)",
            "TIDEPOOL_COMPILER_DEPLOYMENT": "$(location //build/package:compiler_service_deployment)/compiler-deployment.json",
            "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG": "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin",
        }.items():
            self.assertEqual(group["resource_env"][name], value)
        self.assertIn("//build/package:compiler_service_deployment", group["resources"])
        self.assertNotIn("//build/package:compiler_deployment", group["resources"])
        self.assertNotIn("//build/package:tidepool_extract_runtime_libraries", group["resources"])
        for name in ("LD_LIBRARY_PATH", "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES"):
            self.assertNotIn(name, group["resource_env"])
        self.assertNotIn("case_compiler_modes", group)

    def test_recipe_assertion_checks_use_rooted_compiler_owners(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        group = self.rule("exomonad/host", "facade_recipe_assertion_checks", "tidepool_rust_test_cases")
        self.assertEqual(group["exact_tests"], [
            "actor_host::recipe_checks::tests::configured_checks_require_counted_assertions_after_confirmed_cleanup",
            "actor_host::recipe_checks::tests::recipe_preparation_uses_one_runtime_source_transaction",
            "actor_host::recipe_checks::prepared_contract_tests::prepared_recipe_receipts_and_assertions_execute_all_eight_cases",
        ])
        self.assertEqual(group["expected_count"], 3)
        self.assertEqual(group["case_compiler_modes"], dict.fromkeys(group["exact_tests"], "owned-resident"))
        self.assertEqual(group["resource_env"]["TIDEPOOL_COMPILER_DEPLOYMENT"],
                         "$(location //build/package:compiler_service_deployment)/compiler-deployment.json")
        self.assertEqual(group["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", group["resources"])
        self.assertNotIn("//build/package:compiler_deployment", group["resources"])
        self.assertNotIn("//build/package:tidepool_extract_runtime_libraries", group["resources"])
        for name in ("LD_LIBRARY_PATH", "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES"):
            self.assertNotIn(name, group["resource_env"])

    def test_actor_skill_discovery_consumes_the_recorded_workspace_bundle(self):
        actor = self.package('exomonad-actor', 'exomonad/actor', [
            ('exomonad_actor', 'lib', 'src/lib.rs'),
        ])
        metadata = json.loads(self.metadata.read_text())
        metadata['packages'].append(actor)
        metadata['workspace_members'].append(actor['id'])
        metadata['resolve']['nodes'].append({'id': actor['id'], 'deps': []})
        self.metadata.write_text(json.dumps(metadata))
        self.write('exomonad/actor/Cargo.toml', "[package]\nname = 'exomonad-actor'\n")
        self.write('exomonad/actor/src/lib.rs', '#[test] fn discovery() {}\n')
        result = self.generate('--package', 'exomonad-actor')
        self.assertEqual(result.returncode, 0, result.stderr)
        group = self.rule('exomonad/actor', 'exomonad_actor_unit_tests_all', 'tidepool_rust_test_cases')
        self.assertEqual(group['resource_env']['EXOMONAD_WORKSPACE_GITLINK'],
                         '$(location //build/rust:workspace_gitlink)')
        self.assertEqual(group['resource_env']['EXOMONAD_WORKSPACE_GIT_BUNDLE'],
                         '$(location //build/rust:workspace_git_bundle)')
        self.assertEqual(group['resource_env']['TIDEPOOL_WORKSPACE_TEST_GIT'],
                         '$(location toolchains//:exomonad_runtime_tools)/bin/git')
        self.assertNotIn('//exomonad/examples/workspace:shipped_skills', group['resources'])

    def test_actor_compiler_owner_cases_declare_owned_resident_mode(self):
        actor = self.package('exomonad-actor', 'exomonad/actor', [
            ('exomonad_actor', 'lib', 'src/lib.rs'),
        ])
        metadata = json.loads(self.metadata.read_text())
        metadata['packages'].append(actor)
        metadata['workspace_members'].append(actor['id'])
        metadata['resolve']['nodes'].append({'id': actor['id'], 'deps': []})
        self.metadata.write_text(json.dumps(metadata))
        self.write('exomonad/actor/Cargo.toml', "[package]\nname = 'exomonad-actor'\n")
        self.write('exomonad/actor/src/lib.rs', '#[test] fn compiler_owner() {}\n')
        result = self.generate('--package', 'exomonad-actor')
        self.assertEqual(result.returncode, 0, result.stderr)
        group = self.rule('exomonad/actor', 'exomonad_actor_unit_tests_all', 'tidepool_rust_test_cases')
        self.assertEqual(group['case_compiler_modes'], {
            name: 'owned-resident'
            for name in [
                'resident_actor::child_launch::tests::child_factory_requires_clean_uncancelled_preparation_before_runtime_adoption',
                'request::sources::tests::route_registration_keeps_original_activation_authority',
                'request::sources::tests::dynamic_request_connection_receives_settlement_and_detaches_on_drop',
                'resident_actor::retirement_controls_tests::late_workspace_install_observes_retained_exact_terminal',
                'resident_actor::retirement_controls_tests::cancellation_cleanup_refusal_rolls_back_claim_and_retirement_keeps_uncertainty',
                'resident_actor::source_slots_tests::source_registration_slots_preserve_independent_callbacks_and_deferred_input',
                'resident_workbench::request_tests::explicit_replacement_fence_refuses_changed_dispatch_and_retired_actor',
                'resident_workbench::request_tests::explicit_installer_keeps_capture_and_replacement_leases_without_recompiling',
                'resident_workbench::request_tests::durable_sleep_binding_observes_real_retraction_request_and_clean_end',
                'resident_workbench::request_tests::tool_installation_preserves_durable_child_private_admission',
                'resident_workbench::request_tests::fused_checked_start_keeps_one_checkout_across_adoption_and_native_start',
                'resident_actor::owned_workbench::model_tests::notebook_zero_hole_task_loss_closes_private_stage_on_idle_and_busy_machine',
                'resident_actor::owned_workbench::model_tests::notebook_handoff_transfers_exact_successor_before_private_terminal_cleanup',
                'resident_actor::owned_workbench::model_tests::notebook_lost_entry_retains_original_private_payload_and_preserves_successor',
                'resident_workbench::request_tests::planned_cell_defers_declaration_until_its_admitted_item',
                'resident_workbench::request_tests::actual_publisher_checkout_loss_reaches_reload_as_unconfirmed',
                'resident_workbench::request_tests::dropping_the_task_that_holds_an_armed_parked_hole_guard_aborts_the_hole',
                'resident_workbench::request_tests::private_input_retirement_refusal_retains_original_cleanup_owner',
                'resident_workbench::request_tests::public_host_input_acceptance_and_abandonment_preserve_owned_bindings',
                'resident_actor::commands::retention_tests::native_abort_refusals_and_unselected_waits_keep_original_outcomes',
                'resident_workbench::request_tests::reconstructed_parked_abort_observes_existing_child_teardown',
                'resident_workbench::request_tests::reconstructed_public_host_cleanup_observes_existing_child_teardown',
                'resident_workbench::request_tests::retired_source_private_inputs_retire_through_cleanup_checkout',
                'resident_workbench::request_tests::retiring_a_child_session_defers_then_completes_once_custody_clears',
                'request::activation::phase_properties::generated_run_fences_preserve_publication_receipts',
                'request::activation::phase_properties::request_activation_phase_support_covers_contract_partitions',
                'resident_actor::activation_publication_tests::durable_cancellation_before_native_claim_preserves_public_owner_and_second_activation',
                'resident_actor::activation_publication_tests::durable_fatal_preview_preserves_original_public_surface',
                'resident_actor::activation_publication_tests::cancellation_during_original_preview_refuses_initial_provider_installation',
                'resident_actor::activation_publication_tests::cancellation_during_original_preview_refuses_later_request_activation',
                'resident_actor::activation_publication_tests::terminal_request_during_original_preview_retires_unpublished_input',
                'resident_actor::activation_publication_tests::actor_retirement_during_original_preview_retires_unpublished_input',
                'resident_actor::activation_publication_tests::fatal_original_preview_retires_input_and_staged_tool_installation',
                'resident_actor::activation_publication_tests::durable_late_cancellation_retains_committed_input_and_suppresses_provider',
                'resident_actor::activation_publication_tests::ephemeral_late_cancellation_retains_committed_input_and_suppresses_provider',
                'resident_actor::activation_publication_tests::durable_waiter_drop_settles_native_request_before_join_delivery',
                'resident_actor::activation_publication_tests::ephemeral_waiter_drop_settles_native_request_before_join_delivery',
                'resident_actor::activation_publication_tests::durable_statement_refusal_releases_request_fence_after_waiter_drop',
                'resident_actor::activation_publication_tests::durable_commit_error_keeps_provider_and_request_fenced_after_waiter_drop',
                'resident_actor::provider_owner_tests::commit_error_fences_provider_and_sibling_owners_until_authenticated_reopen',
                'resident_actor::owned_workbench::publication_tests::prepared_publication_observing_a_sibling_fence_requires_recovery',
                'resident_actor::owned_workbench::publication_tests::prepared_publication_observing_a_sibling_fence_preserves_recovery_during_cancellation',
                'resident_workbench::display_callback_tests::retained_display_runs_after_private_admission_settles_and_current_scope_changes',
                'resident_workbench::display_callback_tests::expansion_fences_immediate_handler_before_callback_input',
                'resident_workbench::display_callback_tests::filesystem_errors_retain_expandable_display',
                'resident_workbench::request_tests::scope_live_closure_survives_body_realm_retirement',
                'resident_workbench::request_tests::green_callback_uses_issued_parent_item_after_parent_return',
            ]
        })
        self.assertEqual(group['resource_env']['TIDEPOOL_COMPILER_DEPLOYMENT'],
                         '$(location //build/package:compiler_deployment)')
        self.assertEqual(group['resource_env']['TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT'],
                         '$(location //build/package:compiler_service_deployment)/compiler-deployment.json')
        self.assertIn('TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG', group['resource_env'])
        self.assertIn('//build/package:compiler_service_deployment', group['resources'])
        rooted = self.rule('exomonad/actor', 'actor_compiler_world_queries_test',
                           'tidepool_rust_test_cases')
        self.assertEqual(rooted['binary'], group['binary'])
        self.assertEqual(rooted['exact_tests'], [
            'resident_workbench::request_tests::public_module_world_hot_queries_skip_retained_history_preparation',
            'resident_workbench::request_tests::public_module_world_retains_source_domain_and_invalidates_runtime_base',
        ])
        self.assertEqual(rooted['expected_count'], 2)
        self.assertTrue(rooted['ignored'])
        self.assertEqual(rooted['case_compiler_modes'], {
            name: 'owned-resident' for name in rooted['exact_tests']
        })
        self.assertEqual(rooted['resource_env']['TIDEPOOL_COMPILER_DEPLOYMENT'],
                         '$(location //build/package:compiler_service_deployment)/compiler-deployment.json')
        self.assertEqual(rooted['resource_env']['TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'],
                         '$(location //build/package:compiler_service_deployment)/compiler-service-source.bin')
        self.assertIn('//build/package:compiler_service_deployment', rooted['resources'])
        self.assertNotIn('//build/package:compiler_deployment', rooted['resources'])
        self.assertNotIn('LD_LIBRARY_PATH', rooted['resource_env'])
        self.assertNotIn('LD_LIBRARY_PATH', rooted['env'])
        self.assertNotIn('TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES', rooted['resource_env'])
        self.assertNotIn('//build/package:tidepool_extract_runtime_libraries', rooted['resources'])
        self.assertNotIn('LD_LIBRARY_PATH', group['resource_env'])
        self.assertNotIn('//build/package:tidepool_extract_runtime_libraries', group['resources'])
        self.assertNotIn('TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256', rooted['env'])
        retirement = self.rule('exomonad/actor', 'actor_generation_retirement_owner_tests',
                               'tidepool_rust_test_cases')
        self.assertEqual(retirement['binary'], group['binary'])
        self.assertEqual(retirement['exact_tests'], [
            'resident_workbench::request_tests::actual_retirement_reservation_refuses_foreign_target_before_cutoff',
            'resident_workbench::request_tests::captured_a_publication_refusal_survives_lost_body_delivery',
            'resident_workbench::request_tests::actual_retirement_owner_loss_after_reservation_retains_frozen_candidate',
            'resident_workbench::request_tests::actual_retirement_owner_loss_retains_candidate_before_publisher_disposal_panic',
            'resident_workbench::request_tests::actual_retirement_owner_loss_before_send_keeps_original_open',
            'resident_workbench::request_tests::actual_retirement_queued_owner_loss_keeps_original_open',
            'resident_workbench::request_tests::actual_retirement_handler_panic_retains_frozen_candidate',
            'resident_workbench::request_tests::actual_retirement_waiter_loss_retains_frozen_candidate',
            'resident_workbench::request_tests::actual_retirement_owner_loss_after_capture_retains_guarded_membership',
            'resident_workbench::request_tests::actual_retirement_publication_body_refusal_retains_same_guard',
            'resident_workbench::request_tests::actual_retirement_linked_publication_worker_settles_cancelled_body',
            'resident_workbench::request_tests::actual_retirement_native_recovery_consumes_same_linked_publication_result',
            'resident_workbench::request_tests::actual_unstarted_retirement_settlement_rejects_crossed_receipts_and_partial_reopen',
        ])
        self.assertEqual(retirement['expected_count'], 13)
        self.assertTrue(retirement['ignored'])
        self.assertEqual(retirement['case_compiler_modes'], {
            name: 'owned-resident' for name in retirement['exact_tests']
        })
        self.assertEqual(retirement['resource_env'], rooted['resource_env'])
        self.assertEqual(retirement['resources'], rooted['resources'])
        refusal = self.rule('exomonad/actor', 'actor_generation_publication_refusal_tests',
                            'tidepool_rust_test_cases')
        self.assertEqual(refusal['binary'], retirement['binary'])
        self.assertEqual(refusal['exact_tests'], [
            'resident_workbench::request_tests::actual_retirement_publication_body_refusal_retains_same_guard',
        ])
        self.assertEqual(refusal['expected_count'], 1)
        self.assertTrue(refusal['ignored'])
        self.assertEqual(refusal['case_compiler_modes'], {
            name: 'owned-resident' for name in refusal['exact_tests']
        })
        self.assertEqual(refusal['resource_env'], rooted['resource_env'])
        self.assertEqual(refusal['resources'], rooted['resources'])
        unstarted = self.rule('exomonad/actor', 'actor_generation_unstarted_publication_tests',
                              'tidepool_rust_test_cases')
        self.assertEqual(unstarted['binary'], retirement['binary'])
        self.assertEqual(unstarted['exact_tests'], [
            'resident_workbench::request_tests::actual_unstarted_retirement_settlement_rejects_crossed_receipts_and_partial_reopen',
        ])
        self.assertEqual(unstarted['expected_count'], 1)
        self.assertTrue(unstarted['ignored'])
        self.assertEqual(unstarted['case_compiler_modes'], {
            name: 'owned-resident' for name in unstarted['exact_tests']
        })
        self.assertEqual(unstarted['resource_env'], rooted['resource_env'])
        self.assertEqual(unstarted['resources'], rooted['resources'])
        capture = self.rule('exomonad/actor', 'actor_generation_retirement_capture_tests',
                            'tidepool_rust_test_cases')
        self.assertEqual(capture['binary'], retirement['binary'])
        self.assertEqual(capture['exact_tests'], [
            'resident_workbench::request_tests::actual_retirement_owner_loss_after_capture_retains_guarded_membership',
        ])
        self.assertEqual(capture['expected_count'], 1)
        self.assertTrue(capture['ignored'])
        self.assertEqual(capture['case_compiler_modes'], {
            name: 'owned-resident' for name in capture['exact_tests']
        })
        reservation = self.rule('exomonad/actor', 'actor_generation_retirement_reservation_tests',
                                'tidepool_rust_test_cases')
        self.assertEqual(reservation['binary'], retirement['binary'])
        self.assertEqual(reservation['exact_tests'], [
            'resident_workbench::request_tests::actual_retirement_reservation_refuses_foreign_target_before_cutoff',
        ])
        self.assertEqual(reservation['expected_count'], 1)
        self.assertTrue(reservation['ignored'])
        self.assertEqual(reservation['case_compiler_modes'], {
            name: 'owned-resident' for name in reservation['exact_tests']
        })
        self.assertEqual(reservation['resource_env'], rooted['resource_env'])
        self.assertEqual(reservation['resources'], rooted['resources'])
        delivery_loss = self.rule('exomonad/actor', 'actor_generation_retirement_delivery_loss_tests',
                                  'tidepool_rust_test_cases')
        self.assertEqual(delivery_loss['binary'], retirement['binary'])
        self.assertEqual(delivery_loss['exact_tests'], [
            'resident_workbench::request_tests::captured_a_publication_refusal_survives_lost_body_delivery',
        ])
        self.assertEqual(delivery_loss['expected_count'], 1)
        self.assertTrue(delivery_loss['ignored'])
        self.assertEqual(delivery_loss['case_compiler_modes'], {
            name: 'owned-resident' for name in delivery_loss['exact_tests']
        })
        self.assertEqual(delivery_loss['resource_env'], rooted['resource_env'])
        self.assertEqual(delivery_loss['resources'], rooted['resources'])
        self.assertTrue(delivery_loss['haskell_worker'])
        protocol = self.rule('exomonad/actor', 'actor_generation_publication_protocol_tests',
                             'tidepool_rust_test_cases')
        self.assertEqual(protocol['binary'], rooted['binary'])
        self.assertEqual(protocol['exact_tests'], [
            'resident_workbench::request_tests::actual_publication_transport_return_controls_source_restoration',
        ])
        self.assertEqual(protocol['expected_count'], 1)
        self.assertTrue(protocol['ignored'])
        self.assertEqual(protocol['case_compiler_modes'], {
            protocol['exact_tests'][0]: 'owned-resident',
        })
        self.assertEqual(protocol['resource_env'], rooted['resource_env'])
        self.assertEqual(protocol['resources'], rooted['resources'])
        self.assertTrue(protocol['haskell_worker'])
        initial = self.rule('exomonad/actor', 'actor_initial_publication_protocol_tests',
                            'tidepool_rust_test_cases')
        self.assertEqual(initial['binary'], rooted['binary'])
        self.assertEqual(initial['exact_tests'], [
            'resident_workbench::request_tests::actual_initial_cancelled_body_preserves_its_owned_obligations',
        ])
        self.assertEqual(initial['expected_count'], 1)
        self.assertTrue(initial['ignored'])
        self.assertEqual(initial['case_compiler_modes'], {
            initial['exact_tests'][0]: 'owned-resident',
        })
        self.assertEqual(initial['resource_env'], rooted['resource_env'])
        self.assertEqual(initial['resources'], rooted['resources'])
        self.assertTrue(initial['haskell_worker'])
        publication = self.rule('exomonad/actor', 'actor_world_declaration_publication_test',
                                'tidepool_rust_test_cases')
        self.assertEqual(publication['binary'], rooted['binary'])
        self.assertEqual(publication['exact_tests'], [
            'resident_workbench::request_tests::world_declaration_publication_retains_operand_after_failed_later_cell',
        ])
        self.assertEqual(publication['expected_count'], 1)
        self.assertTrue(publication['ignored'])
        self.assertEqual(publication['case_compiler_modes'], {
            publication['exact_tests'][0]: 'owned-resident',
        })
        self.assertEqual(publication['resource_env'], rooted['resource_env'])
        self.assertEqual(publication['resources'], rooted['resources'])
        self.assertTrue(publication['haskell_worker'])
        durable = self.rule('exomonad/actor', 'actor_world_durable_generation_history_test',
                            'tidepool_rust_test_cases')
        self.assertEqual(durable['binary'], rooted['binary'])
        self.assertEqual(durable['exact_tests'], [
            'resident_workbench::request_tests::quoted_source_original_survives_coherent_generation_replacement',
        ])
        self.assertEqual(durable['expected_count'], 1)
        self.assertTrue(durable['ignored'])
        self.assertEqual(durable['case_compiler_modes'], {
            durable['exact_tests'][0]: 'owned-resident',
        })
        self.assertEqual(durable['resource_env'], rooted['resource_env'])
        self.assertEqual(durable['resources'], rooted['resources'])
        self.assertTrue(durable['haskell_worker'])
        self.assertEqual(capture['resource_env'], rooted['resource_env'])
        self.assertEqual(capture['resources'], rooted['resources'])
        worker = self.rule('exomonad/actor', 'actor_generation_retirement_worker_tests',
                           'tidepool_rust_test_cases')
        self.assertEqual(worker['binary'], retirement['binary'])
        self.assertEqual(worker['exact_tests'], [
            'resident_workbench::request_tests::actual_retirement_linked_publication_worker_settles_cancelled_body',
            'resident_workbench::request_tests::actual_retirement_native_recovery_consumes_same_linked_publication_result',
        ])
        self.assertEqual(worker['expected_count'], 2)
        self.assertTrue(worker['ignored'])
        self.assertEqual(worker['case_compiler_modes'], {
            name: 'owned-resident' for name in worker['exact_tests']
        })
        self.assertEqual(worker['resource_env'], rooted['resource_env'])
        self.assertEqual(worker['resources'], rooted['resources'])

    def test_actor_notebook_cohort_declares_rooted_world_resources_for_every_selected_case(self):
        actor = self.package('exomonad-actor', 'exomonad/actor', [
            ('exomonad_actor', 'lib', 'src/lib.rs'),
            ('actor', 'test', 'tests/suites/actor.rs'),
        ])
        metadata = json.loads(self.metadata.read_text())
        metadata['packages'].append(actor)
        metadata['workspace_members'].append(actor['id'])
        metadata['resolve']['nodes'].append({'id': actor['id'], 'deps': []})
        self.metadata.write_text(json.dumps(metadata))
        self.write('exomonad/actor/Cargo.toml', "[package]\nname = 'exomonad-actor'\n")
        self.write('exomonad/actor/src/lib.rs', 'pub fn actor() {}\n')
        self.write('exomonad/actor/tests/suites/actor.rs', '#[test] fn integration() {}\n')
        result = self.generate('--package', 'exomonad-actor')
        self.assertEqual(result.returncode, 0, result.stderr)
        cohort = self.rule('exomonad/actor', 'actor_notebook_contract_tests',
                           'tidepool_rust_test_cases')
        self.assertEqual(cohort['binary'], ':actor_binary')
        selected = cohort['exact_tests']
        self.assertTrue(selected)
        self.assertEqual(len(selected), len(set(selected)))
        self.assertTrue(all(name.startswith('resident_local_actor::') for name in selected))
        self.assertEqual(cohort['expected_count'], len(selected))
        acknowledgement = self.rule('exomonad/actor', 'actor_notebook_acknowledgement_test',
                                    'tidepool_rust_test_cases')
        self.assertTrue(set(acknowledgement['exact_tests']).issubset(selected))
        rooted = self.rule('exomonad/actor', 'actor_world_cell_input_test',
                           'tidepool_rust_test_cases')
        self.assertTrue(cohort['ignored'])
        self.assertEqual(cohort['case_compiler_modes'], {
            name: 'owned-resident' for name in cohort['exact_tests']
        })
        self.assertEqual(cohort['env'], {**rooted['env'], 'TIDEPOOL_ACTOR_TEST_TRACE': '1'})
        for field in ('resource_env', 'resources', 'haskell_worker'):
            self.assertEqual(cohort[field], rooted[field], field)
        self.assertIs(cohort['haskell_worker'], True)
        self.assertEqual(cohort['jobs'], 1)
        self.assertEqual(cohort['timeout'], 600)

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

    def test_facade_recipe_sources_are_declared_in_focused_and_aggregate_execution(self):
        result = self.generate("--package", "exomonad-host")
        self.assertEqual(result.returncode, 0, result.stderr)
        compiler_sources = {
            "TIDEPOOL_EFFECTS_SOURCE_ROOT": "$(location //bridge/mcp:effects_generated)",
            "TIDEPOOL_PRELUDE_DIR": "$(location //bridge/haskell:facade_embedded_sources)/lib",
            "TIDEPOOL_HASKELL_ACTORS_DIR": "$(location //bridge/haskell:facade_embedded_sources)/actors",
            "TIDEPOOL_COMPILER_DEPLOYMENT": "$(location //build/package:compiler_deployment)",
            "TIDEPOOL_EXTRACT": "$(exe //tidepool/extract-cmd:tidepool-extract)",
            "TIDEPOOL_EXTRACT_WORKER": "$(exe //bridge/haskell:tidepool_extract_bin)",
            "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES": "$(location //build/package:tidepool_extract_runtime_libraries)",
            "LD_LIBRARY_PATH": "$(location //build/package:tidepool_extract_runtime_libraries)",
        }
        ordinary_controls = {
            "TIDEPOOL_KEEP_TEST_LOGS": "1",
            "EXOMONAD_NIX_OFFLINE": "1",
        }
        wrappers = []
        definitions = GENERATOR.parents[1] / "build/rust/defs.bzl"
        namespace = {
            "sh_test": lambda **arguments: wrappers.append(arguments),
            "read_root_config": lambda *_: "/declared/compiler",
        }
        exec("\n".join(line for line in definitions.read_text().splitlines()
                       if not line.startswith("load(")), namespace)
        runner_path = GENERATOR.parents[1] / "build/rust/isolated-libtest.py"
        spec = importlib.util.spec_from_file_location("recipe_resource_runner", runner_path)
        runner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(runner)
        for name in ("facade_prepared_recipe_contract_test",
                     "facade_recipe_source_capture_test", "exomonad_host_unit_tests_all"):
            with self.subTest(target=name):
                group = self.rule("exomonad/host", name, "tidepool_rust_test_cases")
                self.assertEqual(group["binary"], ":exomonad_host_unit_tests")
                self.assertIs(group["haskell_worker"], True)
                self.assertEqual(group["env"], ordinary_controls)
                self.assertFalse(set(group["env"]) & set(group["resource_env"]))
                for variable, path in compiler_sources.items():
                    self.assertEqual(group["resource_env"][variable], path)
                for label in ("//bridge/mcp:effects_generated",
                              "//bridge/haskell:facade_embedded_sources",
                              "//build/package:compiler_deployment",
                              "//build/package:tidepool_extract_runtime_libraries"):
                    self.assertIn(label, group["resources"])
                if name == "facade_prepared_recipe_contract_test":
                    self.assertNotIn("TIDEPOOL_RECIPE_WORKSPACE", group["resource_env"])
                else:
                    self.assertEqual(group["resource_env"]["TIDEPOOL_RECIPE_WORKSPACE"],
                                     "$(location //exomonad/examples/workspace:facade_test_sources)/.exomonad")
                    self.assertIn("//exomonad/examples/workspace:facade_test_sources", group["resources"])
                if name == "exomonad_host_unit_tests_all":
                    self.assertNotIn("exact_tests", group)
                    self.assertIn("TIDEPOOL_BROWSER_DRIVER", group["resource_env"])
                else:
                    self.assertEqual(group["expected_count"], 1)
                    self.assertNotIn("TIDEPOOL_BROWSER_DRIVER", group["resource_env"])
                    self.assertNotIn("//web:dist", group["resources"])
                namespace["tidepool_rust_test_cases"](**group)
                wrapper = wrappers.pop()
                args = wrapper["args"]
                declared = [args[index + 1] for index, value in enumerate(args)
                            if value == "--resource-env"]
                environment = dict(wrapper["env"])
                expected = {key: str(self.root / key) for key in compiler_sources}
                if name != "facade_prepared_recipe_contract_test":
                    expected["TIDEPOOL_RECIPE_WORKSPACE"] = str(self.root / "workspace")
                environment.update(expected)
                environment.update({
                    "TIDEPOOL_TEST_SYSTEMD_RUN": sys.executable,
                    "TIDEPOOL_TEST_SYSTEMCTL": sys.executable,
                    "UNDECLARED_RESOURCE": "/ambient/resource",
                })
                record = {}
                command, _ = runner.delegated_command(
                    ["/declared/libtest"], 300, "app.slice", record,
                    environment=environment, declared_resources=declared)
                for key, value in expected.items():
                    self.assertIn(key, declared)
                    self.assertIn("--setenv=" + key + "=" + value, command)
                    self.assertIn(key, record["environment_names"])
                self.assertNotIn("UNDECLARED_RESOURCE", record["environment_names"])
        service = self.rule("exomonad/host", "facade_stateful_lifecycle_tests", "tidepool_rust_test_cases")
        self.assertEqual(service["expected_count"], len(service["exact_tests"]))
        self.assertEqual(set(service["case_compiler_modes"]), set(service["exact_tests"]))
        self.assertEqual(set(service["case_compiler_modes"].values()), {"owned-resident"})
        self.assertNotIn("LD_LIBRARY_PATH", service["resource_env"])
        self.assertNotIn("TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES", service["resource_env"])
        self.assertIn("TIDEPOOL_RECIPE_WORKSPACE", service["resource_env"])
        self.assertNotIn("TIDEPOOL_BROWSER_DRIVER", service["resource_env"])
        namespace["tidepool_rust_test_cases"](**service)
        wrapper = wrappers.pop()
        args = wrapper["args"]
        declared = [args[index + 1] for index, value in enumerate(args) if value == "--resource-env"]
        runner.validate_owned_compiler_resources(declared)
        binary = self.rule("exomonad/host", "exomonad_host_unit_tests", "tidepool_rust_binary")
        self.assertFalse(set(binary.get("env", {})) & set(compiler_sources))
        self.assertNotIn("resources", binary)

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
        cases = {}
        for name in ("facade_process_tests", "facade_host_tests", "facade_host_raw_test",
                     "facade_root_startup_source_test", "facade_root_declaration_recovery_test",
                     "facade_failure_prefix_test",
                     "facade_reload_supersession_test",
                     "facade_introspection_service_test",
                     "facade_late_output_test", "facade_browser_test", "exomonad_host_unit_tests_all"):
            cases[name] = self.rule("exomonad/host", name, "tidepool_rust_test_cases")
            self.assertEqual(cases[name]["binary"], ":exomonad_host_unit_tests")
            self.assertEqual(cases[name]["jobs"], 1)
        process = cases["facade_process_tests"]
        self.assertEqual(process["expected_count"], 6)
        self.assertEqual(process["resource_env"]["TIDEPOOL_TEST_BASH"], "$(exe toolchains//:bash)")
        self.assertEqual(process["resource_env"]["TIDEPOOL_TEST_SLEEP"], "$(exe toolchains//:sleep)")
        for heavyweight in ("TIDEPOOL_EXTRACT", "TIDEPOOL_BROWSER", "PLAYWRIGHT_BROWSERS_PATH"):
            self.assertNotIn(heavyweight, process["resource_env"])
        for browser_resource in ("//web:dist", "toolchains//:playwright_browsers",
                                 "//build/testing/browser:driver_bundle"):
            self.assertNotIn(browser_resource, process["resources"])
        host = cases["facade_host_tests"]
        recovery = cases["facade_root_declaration_recovery_test"]
        recovery_selector = "actor_host::root_declaration_recovery::tests::cold_root_readback_requires_the_exact_persisted_actor_incarnation"
        self.assertEqual(recovery["exact_tests"], [recovery_selector])
        self.assertEqual(recovery["expected_count"], 1)
        self.assertEqual(recovery["case_compiler_modes"], {recovery_selector: "owned-resident"})
        self.assertEqual(recovery["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", recovery["resources"])
        supersession = cases["facade_reload_supersession_test"]
        self.assertEqual(supersession["exact_tests"], [
            "actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_binding_without_trailing_units",
            "actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_declaration_without_trailing_units",
            "actor_host::coherent_reload_acceptance_tests::reload_rejects_bound_result_without_trailing_units",
            "actor_host::coherent_reload_acceptance_tests::bindingless_reload_rejects_trailing_effects_without_replaying_reload",
        ])
        self.assertEqual(supersession["expected_count"], 4)
        self.assertEqual(supersession["jobs"], 1)
        self.assertEqual(supersession["case_compiler_modes"], {
            name: "owned-resident" for name in supersession["exact_tests"]
        })
        self.assertEqual(supersession["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", supersession["resources"])
        prefix = cases["facade_failure_prefix_test"]
        self.assertEqual(prefix["exact_tests"], [
            "actor_host::native_prefix_publication_tests::notebook_failed_cells_preserve_public_state_and_receipts",
        ])
        self.assertEqual(prefix["expected_count"], 1)
        self.assertEqual(prefix["case_compiler_modes"], {
            name: "owned-resident" for name in prefix["exact_tests"]
        })
        self.assertEqual(prefix["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", prefix["resources"])
        self.assertNotIn("//build/package:compiler_deployment", prefix["resources"])
        terminal = self.rule("exomonad/host", "facade_terminal_transfer_test", "tidepool_rust_test_cases")
        terminal_selector = "actor_host::terminal_transfer_tests::request_local_reply_helper_settles_exact_request_and_keeps_actor_live"
        self.assertEqual(terminal["exact_tests"], [terminal_selector])
        self.assertEqual(terminal["expected_count"], 1)
        self.assertEqual(terminal["case_compiler_modes"], {terminal_selector: "owned-resident"})
        self.assertEqual(terminal["resource_env"]["TIDEPOOL_COMPILER_DEPLOYMENT"],
                         "$(location //build/package:compiler_service_deployment)/compiler-deployment.json")
        self.assertEqual(terminal["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", terminal["resources"])
        self.assertNotIn("//build/package:compiler_deployment", terminal["resources"])
        startup = cases["facade_root_startup_source_test"]
        self.assertEqual(startup["exact_tests"], [
            "actor_host::startup_context_acceptance_tests::released_root_startup_already_owns_its_source_generation",
        ])
        self.assertEqual(startup["expected_count"], 1)
        self.assertFalse(startup["ignored"])
        self.assertEqual(startup["case_compiler_modes"], {
            name: "owned-resident" for name in startup["exact_tests"]
        })
        self.assertEqual(startup["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", startup["resources"])
        self.assertNotIn("//build/package:compiler_deployment", startup["resources"])
        service = cases["facade_introspection_service_test"]
        self.assertEqual(service["exact_tests"], [
            "actor_host::documentation_tests::published_introspection_example_returns_structured_declaration",
        ])
        self.assertEqual(service["expected_count"], 1)
        self.assertFalse(service["ignored"])
        self.assertEqual(service["case_compiler_modes"], {
            name: "owned-resident" for name in service["exact_tests"]
        })
        self.assertEqual(service["resource_env"]["TIDEPOOL_COMPILER_DEPLOYMENT"],
                         "$(location //build/package:compiler_service_deployment)/compiler-deployment.json")
        self.assertEqual(service["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                         "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
        self.assertIn("//build/package:compiler_service_deployment", service["resources"])
        self.assertNotIn("//build/package:compiler_deployment", service["resources"])
        for generic_loader in ("LD_LIBRARY_PATH", "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES"):
            self.assertNotIn(generic_loader, service["resource_env"])
            self.assertNotIn(generic_loader, service["env"])
        self.assertNotIn("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG_SHA256", service["env"])
        self.assertEqual(host["expected_count"], 3)
        self.assertIs(host["haskell_worker"], True)
        self.assertIn("TIDEPOOL_EXTRACT_WORKER", host["resource_env"])
        self.assertEqual(host["resource_env"]["TIDEPOOL_PRELUDE_DIR"], "$(location //bridge/haskell:facade_embedded_sources)/lib")
        self.assertEqual(host["env"], {"TIDEPOOL_KEEP_TEST_LOGS": "1", "EXOMONAD_NIX_OFFLINE": "1"})
        self.assertEqual(host["resource_env"]["PATH"], "$(location toolchains//:exomonad_runtime_tools)/bin")
        self.assertEqual(cases["exomonad_host_unit_tests_all"]["resource_env"]["PATH"], "$(location toolchains//:exomonad_runtime_tools)/bin")
        self.assertEqual(host["resource_env"]["EXOMONAD_NIX_BIN"], "$(location toolchains//:exomonad_runtime_tools)/bin/nix")
        self.assertIn("toolchains//:exomonad_runtime_tools", host["resources"])
        for variable, tool in (("EXOMONAD_OFFLINE_RUSTC", "rustc"), ("EXOMONAD_OFFLINE_CC", "cc")):
            self.assertEqual(cases["exomonad_host_unit_tests_all"]["resource_env"][variable], "$(exe toolchains//:" + tool + ")")
            self.assertIn("toolchains//:" + tool, cases["exomonad_host_unit_tests_all"]["resources"])
            self.assertNotIn(variable, process["resource_env"])
        for browser_variable in ("TIDEPOOL_BROWSER_DRIVER", "PLAYWRIGHT_BROWSERS_PATH"):
            self.assertNotIn(browser_variable, host["resource_env"])
        for browser_resource in ("toolchains//:playwright_browsers", "//build/testing/browser:driver_bundle"):
            self.assertNotIn(browser_resource, host["resources"])
        raw_host = cases["facade_host_raw_test"]
        self.assertEqual(raw_host["exact_tests"], [
            "actor_host::m1_host_tests::production_host_retains_http_haskell_commands_and_reconnects_without_replay",
        ])
        self.assertEqual(raw_host["expected_count"], 1)
        self.assertEqual(raw_host["resource_env"]["TIDEPOOL_EXTRACT_WORKER"], "$(exe //bridge/haskell:tidepool_extract_bin)")
        self.assertEqual(raw_host["resource_env"]["EXOMONAD_EMBEDDED_ASSET_ROOT"], "$(location //web:dist)/web")
        for resource in ("//bridge/haskell:facade_embedded_sources", "//web:dist", "toolchains//:test_tools_closure"):
            self.assertIn(resource, raw_host["resources"])
        self.assertNotIn("TIDEPOOL_BROWSER_DRIVER", raw_host["resource_env"])
        self.assertEqual(cases["facade_late_output_test"]["expected_count"], 1)
        browser = cases["facade_browser_test"]
        self.assertEqual(browser["expected_count"], 1)
        self.assertIs(browser["ignored"], True)
        self.assertEqual(browser["resource_env"]["EXOMONAD_EMBEDDED_ASSET_ROOT"], "$(location //web:dist)/web")
        self.assertEqual(browser["resource_env"]["TIDEPOOL_BROWSER_DRIVER"], "$(location //build/testing/browser:driver_bundle)/driver.mjs")
        self.assertEqual(browser["resource_env"]["TIDEPOOL_BROWSER_NODE"], "$(exe toolchains//:browser_node)")
        self.assertEqual(browser["resource_env"]["PLAYWRIGHT_BROWSERS_PATH"], "$(location toolchains//:playwright_browsers)")
        self.assertIn("toolchains//:browser_test_closure", browser["resources"])
        self.assertFalse(any("codex-shoal-protocol" in dependency
                             for _, arguments in facade_buck.values()
                             for dependency in arguments.get("deps", []) + list(arguments.get("named_deps", {}).values())))
        support_buck, support_groups = self.groups("bridge/testing")
        self.rule("bridge/testing", "tidepool_testing", "tidepool_rust_library")
        self.assertIn("src/lib.rs", support_groups["tidepool_testing_sources"])
        self.assertIn(
            "//:facade_test_jev_operators",
            groups["exomonad_host_unit_tests_sources"],
        )
        # Workspace fixtures arrive as one declared directory, preserving both
        # AgentSpec and prompt paths for their include_str relative layout.
        self.assertEqual(groups["exomonad_host_unit_tests_sources"]["//exomonad/examples/workspace:facade_test_sources"],
                         "exomonad/examples/workspace")
        for relative in (".exomonad/AgentSpec.hs", ".exomonad/prompts/review.md"):
            self.assertTrue((self.root / "exomonad/examples/workspace" / relative).is_file())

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

    def test_runtime_semantic_cases_keep_resident_mode_through_generic_selection(self):
        result = self.generate("--package", "tidepool-runtime")
        self.assertEqual(result.returncode, 0, result.stderr)
        cohort = self.rule("tidepool/runtime", "runtime_typed_segment_semantic_tests",
                           "tidepool_rust_test_cases")
        generic = self.rule("tidepool/runtime", "tidepool_runtime_unit_tests_all",
                            "tidepool_rust_test_cases")
        selected = cohort["exact_tests"]
        opacity_cases = {"session::turn::scaling_tests::typed_segment_tests::" + suffix for suffix in (
            "native_class_default_keeps_its_captured_seed_after_shadowing",
            "native_class_default_calls_its_explicit_sibling_after_shadowing",
            "native_inline_specialized_function_keeps_its_strict_historical_capture",
        )}
        self.assertTrue(opacity_cases <= set(selected))
        self.assertTrue(selected)
        self.assertEqual(len(selected), len(set(selected)))
        self.assertEqual(cohort["expected_count"], len(selected))
        self.assertEqual(cohort["case_compiler_modes"], {
            name: "owned-resident" for name in selected
        })
        for name in selected:
            with self.subTest(case=name):
                self.assertEqual(generic["case_compiler_modes"].get(name),
                                 cohort["case_compiler_modes"][name])
        self.assertEqual(generic["binary"], cohort["binary"])
        self.assertEqual(generic["case_compiler_modes"].get(
            "session::persistent::package_runtime_tests::staged_program_facts_survive_support_race_and_refused_publication"
        ), "owned-resident")
        self.assertNotIn(
            "session::persistent::package_runtime_tests::refused_install_retains_primary_and_uncertain_abort_separately",
            generic["case_compiler_modes"],
        )
        for rule in (generic, cohort):
            self.assertIs(rule["haskell_worker"], True)
            self.assertEqual(rule["resource_env"]["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"],
                             "$(location //build/package:compiler_service_deployment)/compiler-service-source.bin")
            self.assertIn("//build/package:compiler_service_deployment", rule["resources"])

    def test_runtime_residency_cases_own_their_rooted_compiler_service(self):
        metadata = json.loads(self.metadata.read_text())
        runtime = next(package for package in metadata["packages"] if package["name"] == "tidepool-runtime")
        runtime["targets"].extend(self.package("tidepool-runtime", "tidepool/runtime", [
            ("session", "test", "tests/suites/session.rs"),
        ])["targets"])
        self.metadata.write_text(json.dumps(metadata))
        self.write("tidepool/runtime/tests/suites/session.rs",
                   '#[path = "../prepared_residency.rs"] mod prepared_residency;\n')
        self.write("tidepool/runtime/tests/prepared_residency.rs", "#[test] fn resident() {}\n")
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        cohort = self.rule("tidepool/runtime", "runtime_prepared_residency_admission_tests", "tidepool_rust_test_cases")
        self.assertEqual(cohort["binary"], ":session_binary")
        self.assertEqual(cohort["expected_count"], 9)
        self.assertEqual(len(set(cohort["exact_tests"])), 9)
        self.assertIn("prepared_residency::root_installation_checks_the_original_source_gate_before_mutation",
                      cohort["exact_tests"])
        self.assertEqual(cohort["case_compiler_modes"],
                         dict.fromkeys(cohort["exact_tests"], "owned-resident"))
        self.assertEqual(cohort["resource_env"]["TIDEPOOL_COMPILER_DEPLOYMENT"],
                         "$(location //build/package:compiler_service_deployment)/compiler-deployment.json")
        self.assertIn("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", cohort["resource_env"])
        self.assertNotIn("LD_LIBRARY_PATH", cohort["resource_env"])

        generic = self.rule("tidepool/runtime", "session", "tidepool_rust_isolated_test")
        self.assertEqual(generic["case_compiler_modes"], {
            **cohort["case_compiler_modes"],
            "checked_quoter_program::fresh_checked_program_retains_reexported_quoter_across_slots_cold_and_warm": "owned-resident",
            "held_world_bash::held_world_literal_bash_preserves_scope_and_bytes": "owned-resident",
            "held_world_bash::held_world_literal_bash_refuses_same_named_workspace_provider": "owned-resident",
        })
        self.assertIn("TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT", generic["resource_env"])
        self.assertIn("TIDEPOOL_COMPILER_DEPLOYMENT", generic["resource_env"])
        self.assertIn("TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG", generic["resource_env"])

    def test_runtime_tests_separate_native_admission_from_compiler_resources(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        runtime, groups = self.groups("tidepool/runtime")
        self.rule("tidepool/runtime", "tidepool_runtime", "tidepool_rust_library")
        self.assertNotIn("bridge/haskell/src/Tidepool/Session.hs", groups["tidepool_runtime_sources"].values())
        self.assertEqual(
            groups["tidepool_runtime_unit_tests_sources"]["//bridge/haskell:session_source"],
            "bridge/haskell/src/Tidepool/Session.hs",
        )
        self.rule("tidepool/runtime", "tidepool_runtime_unit_tests", "tidepool_rust_binary")
        unit = self.rule("tidepool/runtime", "tidepool_runtime_unit_tests_all", "tidepool_rust_test_cases")
        self.assertEqual(unit["resource_env"]["TIDEPOOL_HASKELL_ACTORS_DIR"],
                         "$(location //bridge/haskell:facade_embedded_sources)/actors")
        self.assertIn("//bridge/haskell:facade_embedded_sources", unit["resources"])
        self.assertEqual(set(unit["resource_env"]), {
            "TIDEPOOL_COMPILER_DEPLOYMENT",
            "TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT", "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG",
            "TIDEPOOL_EXTRACT", "TIDEPOOL_EXTRACT_WORKER",
            "TIDEPOOL_FREER_RESUME_FIXTURE_DIR", "TIDEPOOL_FREER_RETENTION_FIXTURE_DIR",
            "TIDEPOOL_HASKELL_ACTORS_DIR", "TIDEPOOL_M3_FIXTURE_DIR", "TIDEPOOL_PRELUDE_DIR",
            "TIDEPOOL_GHC",
        })
        self.assertEqual(unit["env"], {
            "TIDEPOOL_KEEP_TEST_LOGS": "1",
        })
        self.assertFalse(set(unit["resource_env"]) & set(unit["env"]))
        admission = self.rule("tidepool/runtime", "runtime_admission_tests", "tidepool_rust_test_cases")
        self.assertEqual(admission["binary"], ":tidepool_runtime_unit_tests")
        selected = admission["exact_tests"]
        self.assertTrue(selected)
        self.assertEqual(len(selected), len(set(selected)))
        self.assertEqual(admission["expected_count"], len(selected))
        self.assertNotIn("haskell_worker", admission)
        self.assertNotIn("TIDEPOOL_EXTRACT", admission.get("env", {}))
        self.assertFalse(any(label.startswith("//web:") for label in admission.get("resources", [])))
        for name in ("runtime_checked_cache_test", "runtime_checked_original_test"):
            checked = self.rule("tidepool/runtime", name, "tidepool_rust_test_cases")
            self.assertEqual(checked["expected_count"], 1)
            self.assertIs(checked["haskell_worker"], True)
            self.assertEqual(checked["resource_env"]["TIDEPOOL_COMPILER_DEPLOYMENT"], "$(location //build/package:compiler_deployment)")
            self.assertEqual(checked["resource_env"]["TIDEPOOL_PRELUDE_DIR"], "$(location //bridge/haskell:facade_embedded_sources)/lib")
        self.assertNotIn("runtime_compiled_cell_fixture_test", runtime)
        for name, (kind, arguments) in runtime.items():
            if kind == "tidepool_rust_test_cases" and arguments.get("haskell_worker"):
                self.assertIn("TIDEPOOL_PRELUDE_DIR", arguments["resource_env"], name)
                self.assertIn("TIDEPOOL_COMPILER_DEPLOYMENT", arguments["resource_env"], name)
                self.assertFalse(set(arguments["env"]) & set(arguments["resource_env"]), name)
                self.assertEqual(arguments["env"]["TIDEPOOL_KEEP_TEST_LOGS"], "1", name)
        self.assertIs(self.rule("tidepool/bridge-derive", "tidepool_bridge_derive")["proc_macro"], True)

    def test_toolchain_unit_target_declares_legacy_and_v4_join_fixtures(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        runner = self.rule("tidepool/toolchain", "tidepool_toolchain_unit_tests", "tidepool_rust_isolated_test")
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
                "//bridge/haskell:declaration_join_v4_json_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v4.json",
                "//bridge/haskell:declaration_join_typed_v4_cbor_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v4.cbor",
                "//bridge/haskell:declaration_join_typed_v4_json_fixture": "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v4.json",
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

    def test_toolchain_declares_resident_admission_and_live_input_history_modes(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        generated = self.rule("tidepool/toolchain", "tidepool_toolchain_unit_tests",
                              "tidepool_rust_isolated_test")
        expected_modes = {
            'module_candidates::publication_refusal_tests::refused_completed_output_keeps_candidate_store_empty_before_valid_followup': 'owned-resident',
            'artifacts::module_product_tests::retained_entry_known_preparation_refusal_allows_same_original_foreground':
            'owned-resident',
            'artifacts::source_proof_pairing_tests::source_selected_receipt_pairs_prior_program_support_with_actual_original_proof': 'owned-resident',
            'declaration_context::native_availability_tests::complete_snapshot_recovery_keeps_proof_only_native_offer_scopes': 'owned-resident',
            'declaration_context::native_availability_tests::candidate_reuse_keeps_full_availability_separate_from_withdrawn_demand': 'owned-resident',
            'declaration_context::native_availability_tests::authored_fallback_does_not_requalify_unrelated_selected_published_owner': 'owned-resident',
            'declaration_context::native_availability_tests::retained_template_capture_uses_selected_canonical_with_historical_custody': 'owned-resident',
            'declaration_context::native_availability_tests::retained_template_capture_preserves_normalized_input_modes_with_broader_proof_custody': 'owned-resident',
        }
        expected_modes.update({name: 'owned-resident' for name in (
            'declaration_join::authored_tests::authored_source_consumer_refuses_recovered_identity_without_admission',
            'certified_products::tests::native_request_history::actual_source_handoff_preserves_sealed_native_dependency',
            'certified_products::tests::promotion_import_history::retained_core_promotion_rekeys_nonempty_source_import_history',
            'declaration_context::tests::exact_product_binding_preserves_lexical_evidence_and_request_identity',
            'declaration_context::tests::generated_source_owner_accepts_separate_projection_receipts_and_checks_every_snapshot',
            'declaration_context::tests::terminal_output_source_scope_keeps_required_owners_and_canonical_identity',
            'artifact_inventory::compiler_projection::acquisition_tests::authored_promotion_preserves_actual_offered_acquisition',
            'artifact_inventory::compiler_projection::acquisition_tests::completed_output_keeps_actual_world_producer_beside_equal_canonical_private_offer',
            'artifact_inventory::tests::bound_projection_rebinding_preserves_issuing_none_override',
            'artifact_inventory::tests::independent_native_admission_does_not_inherit_global_source_witness',
            'artifact_inventory::tests::current_cohort_preserves_incoming_original_beside_equal_prior_authority',
            'artifact_inventory::tests::source_witness_histories_follow_selected_issuer',
            'artifact_inventory::tests::native_inventory_reuse_preserves_each_owners_source_admission_witness',
            'artifact_inventory::tests::artifact_subset_materialization_preserves_selected_custody_and_bounded_warm_reads',
        )})
        for target in (
            'toolchain_output_context_publication_test',
            'toolchain_output_publication_evidence_test',
            'toolchain_retained_output_proof_test',
        ):
            cohort = self.rule('tidepool/toolchain', target, 'tidepool_rust_test_cases')
            self.assertTrue(cohort['exact_tests'])
            self.assertEqual(cohort['expected_count'], len(cohort['exact_tests']))
            self.assertEqual(len(set(cohort['exact_tests'])), len(cohort['exact_tests']))
            self.assertTrue(cohort['ignored'])
            self.assertEqual(cohort['jobs'], 1)
            modes = {name: 'owned-resident' for name in cohort['exact_tests']}
            self.assertEqual(cohort['case_compiler_modes'], modes)
            expected_modes.update(modes)
        self.assertEqual(generated['case_compiler_modes'], expected_modes)

        self.assertEqual(generated['resource_env']['TIDEPOOL_COMPILER_DEPLOYMENT'],
                         '$(location //build/package:compiler_deployment)')
        self.assertEqual(generated['resource_env']['TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT'],
                         '$(location //build/package:compiler_service_deployment)/compiler-deployment.json')
        self.assertNotIn('LD_LIBRARY_PATH', generated['resource_env'])
        history = self.rule("tidepool/toolchain", "toolchain_source_proof_pairing_test",
                            "tidepool_rust_test_cases")
        self.assertEqual(history['case_compiler_modes'], {
            'artifacts::source_proof_pairing_tests::source_selected_receipt_pairs_prior_program_support_with_actual_original_proof':
            'owned-resident',
            'declaration_context::native_availability_tests::complete_snapshot_recovery_keeps_proof_only_native_offer_scopes': 'owned-resident',
            'declaration_context::native_availability_tests::candidate_reuse_keeps_full_availability_separate_from_withdrawn_demand': 'owned-resident',
            'declaration_context::native_availability_tests::authored_fallback_does_not_requalify_unrelated_selected_published_owner': 'owned-resident',
            'declaration_context::native_availability_tests::retained_template_capture_uses_selected_canonical_with_historical_custody': 'owned-resident',
            'declaration_context::native_availability_tests::retained_template_capture_preserves_normalized_input_modes_with_broader_proof_custody': 'owned-resident'})
        self.assertNotIn('TIDEPOOL_TEST_TRACE_PROFILE', history['env'])
        for target in ('toolchain_source_proof_pairing_test', 'toolchain_accepted_join_custody_test',
                       'toolchain_retained_entry_refusal_test'):
            native = self.rule('tidepool/toolchain', target, 'tidepool_rust_test_cases')
            self.assertEqual(native['expected_count'], 6 if target == 'toolchain_source_proof_pairing_test' else 1)
            if target == 'toolchain_retained_entry_refusal_test':
                self.assertFalse(native.get('ignored', False))
            self.assertEqual(native['case_compiler_modes'],
                             {name: 'owned-resident' for name in native['exact_tests']})
            self.assertEqual(native['resource_env']['TIDEPOOL_COMPILER_DEPLOYMENT'],
                             '$(location //build/package:compiler_service_deployment)/compiler-deployment.json')
        for _, native in self.rules('tidepool/toolchain').values():
            if 'owned-resident' not in native.get('case_compiler_modes', {}).values():
                continue
            for resource in ('TIDEPOOL_EXTRACT', 'TIDEPOOL_EXTRACT_WORKER',
                             'TIDEPOOL_COMPILER_DEPLOYMENT', 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'):
                self.assertIn(resource, native['resource_env'])
            for loader in ('LD_LIBRARY_PATH', 'TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES'):
                self.assertNotIn(loader, native.get('env', {}))
                self.assertNotIn(loader, native['resource_env'])
        reference = self.rule("tidepool/toolchain", "toolchain_world_reference_history_test",
                              "tidepool_rust_test_cases")
        self.assertEqual(reference['env']['TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES'], '0')
        for name in ["toolchain_world_value_selection_test", "toolchain_world_produced_value_prefix_test",
                     "toolchain_world_native_seal_test", "toolchain_world_original_seal_test",
                     "toolchain_world_mixed_seal_test", "toolchain_world_lifetime_test"]:
            other = self.rule("tidepool/toolchain", name, "tidepool_rust_test_cases")
            self.assertNotIn('TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES', other['env'])

    def test_every_generated_owned_case_declares_service_resources(self):
        actor = self.package('exomonad-actor', 'exomonad/actor', [
            ('exomonad_actor', 'lib', 'src/lib.rs'),
        ])
        metadata = json.loads(self.metadata.read_text())
        metadata['packages'].append(actor)
        metadata['workspace_members'].append(actor['id'])
        self.metadata.write_text(json.dumps(metadata))
        self.write('exomonad/actor/Cargo.toml', "[package]\nname = 'exomonad-actor'\n")
        self.write('exomonad/actor/src/lib.rs', '#[test] fn compiler_owner() {}\n')
        result = self.generate('--package', 'exomonad-actor', '--package', 'exomonad-host')
        self.assertEqual(result.returncode, 0, result.stderr)
        owned = set()
        for source in self.root.rglob('BUCK'):
            package = source.parent.relative_to(self.root).as_posix()
            for target, (_, rule) in self.rules(package).items():
                if 'owned-resident' not in rule.get('case_compiler_modes', {}).values():
                    continue
                owned.add((package, target))
                with self.subTest(package=package, target=target):
                    resources = rule.get('resource_env', {})
                    for name in ('TIDEPOOL_EXTRACT', 'TIDEPOOL_EXTRACT_WORKER',
                                 'TIDEPOOL_COMPILER_DEPLOYMENT', 'TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG'):
                        self.assertIn(name, resources)
                    for name in ('LD_LIBRARY_PATH', 'TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES'):
                        self.assertNotIn(name, resources)
                        self.assertNotIn(name, rule.get('env', {}))
                    if target.endswith('_unit_tests_all') or target == 'tidepool_toolchain_unit_tests':
                        self.assertEqual(resources['TIDEPOOL_COMPILER_DEPLOYMENT'],
                                         '$(location //build/package:compiler_deployment)')
                        self.assertEqual(resources['TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT'],
                                         '$(location //build/package:compiler_service_deployment)/compiler-deployment.json')
        for package, target in (('tidepool/runtime', 'tidepool_runtime_unit_tests_all'),
                                ('exomonad/actor', 'exomonad_actor_unit_tests_all'),
                                ('tidepool/toolchain', 'tidepool_toolchain_unit_tests'),
                                ('exomonad/host', 'facade_introspection_service_test')):
            self.assertIn((package, target), owned)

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
        self.assertTrue(generated['ignored'])
        self.assertTrue(generated['delegated_service'])
        self.assertEqual(generated['expected_count'], 4)
        self.assertEqual(generated['jobs'], 1)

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
        self.assertEqual(generated['env']['TIDEPOOL_TIMING'], '1')
        self.assertEqual(generated['resource_env']['TIDEPOOL_FINGERPRINT_FIXTURE_ROOT'],
                         '$(location :retained_fingerprint_fixtures)')
        self.assertIn('TIDEPOOL_PRELUDE_DIR', generated['resource_env'])
        self.assertTrue(generated['haskell_worker'])

    def test_catalog_resources_reach_the_generated_delegated_child_command(self):
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        generated = self.rule("tidepool/toolchain", "tidepool_toolchain_unit_tests",
                              "tidepool_rust_isolated_test")
        wrappers = []
        namespace, _ = profile_rules("fast-dev")
        namespace.update({
            "rust_optimization_level": lambda *_: "1",
            "rust_binary": lambda **_: None,
            "sh_test": lambda **arguments: wrappers.append(arguments),
            "read_root_config": lambda *_: "/declared/compiler",
            "test_source_requirements": lambda **_kwargs: None,
        })
        namespace["tidepool_rust_isolated_test"](**generated)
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
