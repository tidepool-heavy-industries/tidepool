"""Negative controls for authored first-party Rust targets."""

import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch


SCRIPTS = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("rust_graph", SCRIPTS / "check-rust-graph.py")
graph = importlib.util.module_from_spec(spec)
with patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
    spec.loader.exec_module(graph)


class RustGraph(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.cargo = self.root / "Cargo.toml"
        self.cargo.write_text('[workspace.lints.rust]\nunused = "warn"\n'
                              '[workspace.lints.clippy]\ndbg_macro = {level = "deny"}\n')
        self.lints = self.root / "build/rust/lints.bzl"
        self.lints.parent.mkdir(parents=True)
        self.lints.write_text('NATIVE_LINT_ALLOW = []\nNATIVE_LINT_WARN = ["unused"]\n'
                              'NATIVE_LINT_DENY = ["clippy::dbg_macro"]\nNATIVE_LINT_FORBID = []\n')
        self.buck = self.root / "demo/BUCK"
        fixtures = self.root / "bridge/testing/BUCK"
        fixtures.parent.mkdir(parents=True)
        fixtures.write_text('filegroup(name="haskell_test_fixtures", srcs={"sample.hs": ":fixture"})')
        self.outputs = self.root / "build/protocol/outputs.txt"
        self.outputs.parent.mkdir(parents=True)
        self.outputs.touch()
        self.manifest = self.root / "third-party/rust/Cargo.toml"
        self.manifest.parent.mkdir(parents=True)
        self.manifest.write_text('[dependencies]\nserde = {version = "=1.0.0"}\n')
        for source in ("Cargo.toml", "src/lib.rs", "tests/driver.rs", "tests/helper.rs", "build.rs"):
            path = self.buck.parent / source
            path.parent.mkdir(parents=True, exist_ok=True)
            path.touch()
        (self.buck.parent / "tests/driver.rs").write_text("mod helper;\n")
        self.package = {
            "name": "demo", "id": "demo", "source": None, "version": "1.0.0", "edition": "2021",
            "manifest_path": str(self.buck.parent / "Cargo.toml"),
            "features": {"default": ["dep:codec"]},
            "targets": [
                {"name": name, "kind": [kind], "test": kind != "custom-build", "edition": "2021",
                 "src_path": str(self.buck.parent / path)}
                for name, kind, path in (("demo", "lib", "src/lib.rs"), ("driver", "test", "tests/driver.rs"),
                                         ("build-script-build", "custom-build", "build.rs"))
            ],
            "dependencies": [],
        }
        node = {"id": "demo", "deps": []}
        for kind, rename in ((None, "codec"), ("dev", "test-kit"), ("build", None)):
            self.package["dependencies"].append({
                "kind": kind, "target": None, "name": "serde", "rename": rename, "optional": kind is None,
            })
            node["deps"].append({"name": (rename or "serde").replace("-", "_"), "pkg": "serde",
                                 "dep_kinds": [{"kind": kind, "target": None}]})
        self.metadata = {"workspace_members": ["demo"], "packages": [
            self.package, {"id": "serde", "source": graph.cargo.CRATES_IO_SOURCE,
                           "name": "serde", "version": "1.0.0"}], "resolve": {"nodes": [node]}}
        self.groups = {
            "lib": ["src/lib.rs"],
            "driver_sources": ["tests/driver.rs", "tests/helper.rs"],
            "build": ["build.rs"],
        }
        dep = "//third-party/rust:serde"
        common = {"crate_root": "demo/src/lib.rs", "srcs_filegroup": ":lib", "features": ["default"]}
        tests = {**common, "named_deps": {"codec": dep, "test_kit": dep},
                 "required_test_modules": ["demo/src/lib.rs"]}
        self.rules = {
            "demo": ("tidepool_rust_library", dict(common, named_deps={"codec": dep})),
            "demo_unit_tests": ("tidepool_rust_test", dict(tests, grouped=True)),
            "driver": ("tidepool_rust_test", dict(
                tests, deps=[":demo"], execution_family="ordinary", crate_root="demo/tests/driver.rs", srcs_filegroup=":driver_sources",
                required_test_modules=["demo/tests/driver.rs", "demo/tests/helper.rs"])),
            "tidepool_build_script": ("tidepool_rust_binary", dict(
                deps=[dep], helper=True, crate_root="demo/build.rs", srcs_filegroup=":build", features=["default"])),
        }

    def check(self, no_default=()):
        declarations = []
        for name, paths in self.groups.items():
            mapping = {path: "demo/" + path for path in ["Cargo.toml", *paths]}
            declarations.append(f"rust_filegroup(name={name!r}, mapped_srcs={mapping!r})")
        for label, (macro, attrs) in self.rules.items():
            args = ", ".join(f"{name}={value!r}" for name, value in attrs.items())
            declarations.append(f'{macro}(name={label!r}, package_name={self.package["name"]!r}, package_dir="demo", '
                                f'edition="2021", version="1.0.0", {args})')
        contents = "\n".join(declarations)
        self.buck.write_text(contents)
        try:
            return graph.check(self.root, self.metadata, no_default)
        finally:
            self.assertEqual(self.buck.read_text(), contents)

    def test_runtime_fixtures_must_appear_in_declared_resource_tree(self):
        source = self.buck.parent / "tests/helper.rs"
        source.write_text('fn read() { fixture_source("sample.hs"); }')
        self.assertEqual(self.check(), 4)
        source.write_text('fn read() { fixture_source("missing.hs"); }')
        with self.assertRaisesRegex(ValueError, "undeclared Haskell fixture 'missing.hs'"):
            self.check()

    def test_library_and_unit_can_share_a_source_group(self):
        self.assertEqual(self.check(), 4)

    def test_helpers_cannot_hide_targets_or_lose_the_worker(self):
        for label, value in (("demo", True), ("tidepool_build_script", False)):
            with patch.dict(self.rules[label][1], helper=value), self.assertRaisesRegex(ValueError, "helper"):
                self.check()
        self.package["name"] = "tidepool-extract-cmd"
        with patch.dict(graph.ownership.TEST_ONLY_SOURCES, {"tidepool-extract-cmd": frozenset()}):
            with self.assertRaisesRegex(ValueError, "Rust targets.*build_products_worker_fixture"):
                self.check()

    def test_shared_resolved_package_cannot_enable_windows_edge(self):
        self.package["dependencies"][0]["target"] = "cfg(windows)"
        self.metadata["resolve"]["nodes"][0]["deps"][0]["dep_kinds"] = [
            {"kind": None, "target": target} for target in ("cfg(unix)", "cfg(windows)")]
        with self.assertRaisesRegex(ValueError, "unsupported Linux dependency selector"):
            self.check()

    def test_raw_libtest_needs_its_own_unique_execution_family(self):
        attrs = self.rules["driver"][1]
        attrs.pop("execution_family")
        attrs["rustc_flags"] = ["--test"]
        self.rules["driver"] = ("tidepool_rust_binary", attrs)
        with self.assertRaisesRegex(ValueError, "execution owner"):
            self.check()
        self.rules["run"] = ("tidepool_rust_test_cases", {"binary": ":driver", "execution_family": "ordinary"})
        self.assertEqual(self.check(), 4)
        self.rules["duplicate"] = self.rules["run"]
        with self.assertRaisesRegex(ValueError, "execution owner"):
            self.check()

    def test_workspace_lint_level_or_namespace_drift(self):
        self.assertEqual(self.check(), 4)
        self.cargo.write_text(self.cargo.read_text().replace('"warn"', '"deny"'))
        with self.assertRaisesRegex(ValueError, "lints.bzl.*unused"):
            self.check()
        self.cargo.write_text(self.cargo.read_text().replace('"deny"', '"warn"', 1))
        self.lints.write_text(self.lints.read_text().replace("clippy::dbg_macro", "dbg_macro"))
        with self.assertRaisesRegex(ValueError, "lints.bzl.*dbg_macro"):
            self.check()

    def test_protocol_driver_needs_its_own_cargo_edges(self):
        target = self.package["targets"][1]
        target["name"] = "host_protocol_acceptance"
        self.package.update(name="exomonad-host", targets=[target])
        macro, attrs = self.rules["driver"]
        self.rules = {target["name"]: (macro, attrs)}
        attrs.update(deps=[], named_deps={})
        with self.manifest.open("a") as manifest:
            for name in ("axum", "futures-util", "reqwest", "serde_json", "tempfile", "tokio", "toml", "uuid"):
                alias = name + "-v1"
                manifest.write(f'"{alias}" = {{package = "{name}", version = "=1.0.0"}}\n')
                attrs["deps"].append("//third-party/rust:" + alias)
                self.metadata["packages"].append({"id": name, "name": name, "version": "1.0.0",
                                                    "source": graph.cargo.CRATES_IO_SOURCE})
                self.package["dependencies"].append({"name": name, "rename": None, "optional": False,
                                                     "kind": "dev", "target": None})
                self.metadata["resolve"]["nodes"][0]["deps"].append({
                    "name": name.replace("-", "_"), "pkg": name,
                    "dep_kinds": [{"kind": "dev", "target": None}]})
        with patch.dict(graph.ownership.TEST_ONLY_SOURCES, {"exomonad-host": frozenset()}):
            self.assertEqual(self.check(), 1)
            with patch.dict(attrs, deps=[]), self.assertRaisesRegex(ValueError, "dependencies.*axum"):
                self.check()
            attrs["deps"].pop()
            with self.assertRaisesRegex(ValueError, "dependencies.*uuid"):
                self.check()

    def test_shared_group_cannot_leak_test_only_modules(self):
        (self.buck.parent / "src/private_tests.rs").touch()
        self.groups["lib"].append("src/private_tests.rs")
        self.rules["demo_unit_tests"][1]["required_test_modules"].append("demo/src/private_tests.rs")
        with self.assertRaisesRegex(ValueError, "production contains test-only sources"):
            self.check()

    def test_missing_unit_or_integration_target(self):
        for label in ("demo_unit_tests", "driver"):
            with self.subTest(label=label), patch.dict(self.rules):
                self.rules.pop(label)
                with self.assertRaisesRegex(ValueError, f"Rust targets.*{label}"):
                    self.check()

    def test_package_and_target_identity(self):
        for field, value in (("version", "2.0.0"), ("edition", "2024"), ("src_path", str(self.buck))):
            record = self.package if field == "version" else self.package["targets"][0]
            with self.subTest(field=field), patch.dict(record, {field: value}):
                with self.assertRaisesRegex(ValueError, "//demo:demo: (package|edition|crate_root)"):
                    self.check()

    def test_renamed_dependency_keeps_its_crate_name(self):
        self.rules["demo"][1]["named_deps"] = {"serde": "//third-party/rust:serde"}
        with self.assertRaisesRegex(ValueError, "dependencies.*codec"):
            self.check()

    def test_normal_dev_aliases_and_build_deps_are_distinct(self):
        for label in self.rules:
            attrs = self.rules[label][1]
            with self.subTest(label=label), patch.dict(attrs, named_deps={}, deps=[]):
                with self.assertRaisesRegex(ValueError, f"{label}: dependencies"):
                    self.check()

    def test_disabled_optional_edge_is_removed_with_the_feature(self):
        with self.assertRaisesRegex(ValueError, "features"):
            self.check(no_default={"demo"})
        for _, attrs in self.rules.values():
            attrs["features"] = []
        with self.assertRaisesRegex(ValueError, "dependencies"):
            self.check(no_default={"demo"})
        for _, attrs in self.rules.values():
            attrs.get("named_deps", {}).pop("codec", None)
        self.assertEqual(self.check(no_default={"demo"}), 4)

    def test_dependency_label_must_match_locked_version(self):
        self.manifest.write_text('[dependencies]\nserde = {version = "=2.0.0"}\n')
        with self.assertRaisesRegex(ValueError, "locked Buck owner"):
            self.check()

    def test_library_source_drift(self):
        (self.buck.parent / "src/new.rs").touch()
        with self.assertRaisesRegex(ValueError, "missing sources.*new.rs"):
            self.check()

    def test_generated_protocol_input_must_have_a_producer(self):
        self.outputs.write_text("demo/src/generated/mod.rs\n")
        with self.assertRaisesRegex(ValueError, "protocol outputs.*generated/mod.rs"):
            self.check()

    def test_missing_integration_module_is_not_hidden_by_removing_its_obligation(self):
        self.groups["driver_sources"].remove("tests/helper.rs")
        self.rules["driver"][1]["required_test_modules"].remove("demo/tests/helper.rs")
        with self.assertRaisesRegex(ValueError, "integration module obligations.*helper.rs"):
            self.check()

    def test_deleted_binary_input(self):
        (self.buck.parent / "build.rs").unlink()
        with self.assertRaisesRegex(ValueError, "stale source mapping build.rs"):
            self.check()
