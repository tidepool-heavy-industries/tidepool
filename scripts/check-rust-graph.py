#!/usr/bin/env python3
"""Check authored first-party Rust BUCK declarations against locked Cargo metadata."""

import ast
import json
import re
from pathlib import Path
import subprocess
import sys
import tomllib

import buck2_cargo_features as cargo
import test_source_ownership as ownership


ROOT = Path(__file__).resolve().parents[1]
LIB = "tidepool_rust_library"
BIN = "tidepool_rust_binary"
TEST = "tidepool_rust_test"
PROTOCOL_DRIVER_CRATES = {"axum", "futures-util", "reqwest", "serde_json", "tempfile", "tokio", "toml", "uuid"}


def read_rules(path):
    """Read literal declarations without evaluating Starlark or loading Buck."""
    rules = {}
    for statement in ast.parse(path.read_text(), filename=str(path)).body:
        if not isinstance(statement, ast.Expr) or not isinstance(statement.value, ast.Call):
            continue
        call = statement.value
        if not isinstance(call.func, ast.Name) or call.func.id == "load":
            continue
        macro = call.func.id
        attrs = {}
        for kw in call.keywords:
            value = kw.value
            try:
                if (kw.arg == "requirements_json" and isinstance(value, ast.Call)
                        and ast.unparse(value.func) == "json.encode" and len(value.args) == 1 and not value.keywords):
                    attrs[kw.arg] = json.dumps(ast.literal_eval(value.args[0]))
                elif macro == "filegroup" and isinstance(value, ast.DictComp):
                    attrs[kw.arg] = value  # unrelated fixture glob
                else:
                    attrs[kw.arg] = ast.literal_eval(value)
            except ValueError as error:
                raise ValueError(f"{path}:{value.lineno}: expected literal {macro}.{kw.arg}") from error
        name = attrs.get("name", macro)
        if name in rules:
            raise ValueError(f"{path}: duplicate Buck target {name}")
        rules[name] = macro, attrs
    return rules


def expect(owner, field, actual, expected):
    if actual != expected:
        if isinstance(expected, set):
            detail = f"missing {sorted(expected - actual)}, unexpected {sorted(actual - expected)}"
        else:
            detail = f"expected {expected!r}, found {actual!r}"
        raise ValueError(f"{owner}: {field}: {detail}")


def directory(root, package):
    return Path(package["manifest_path"]).parent.relative_to(root).as_posix()


def library(package):
    return next((t["name"] for t in package["targets"] if t["kind"][0] in ("lib", "proc-macro")), None)


def check_lints(root):
    path = root / "build/rust/lints.bzl"
    workspace = tomllib.loads((root / "Cargo.toml").read_text())["workspace"]
    expected = {level: [] for level in ("allow", "warn", "deny", "forbid")}
    for namespace, lints in workspace.get("lints", {}).items():
        for name, setting in lints.items():
            if isinstance(setting, dict):
                if setting.get("priority", 0):
                    raise ValueError(f"{path}: unsupported Cargo lint priority for {name}")
                setting = setting["level"]
            if setting not in expected:
                raise ValueError(f"{path}: unsupported Cargo lint level {setting!r} for {name}")
            expected[setting].append(name if namespace == "rust" else f"{namespace}::{name}")
    actual = {}
    for stmt in ast.parse(path.read_text(), filename=str(path)).body:
        if not (isinstance(stmt, ast.Assign) and len(stmt.targets) == 1 and isinstance(stmt.targets[0], ast.Name)):
            raise ValueError(f"{path}:{stmt.lineno}: expected literal lint assignments")
        key = stmt.targets[0].id
        if key in actual:
            raise ValueError(f"{path}: duplicate lint assignment {key}")
        actual[key] = ast.literal_eval(stmt.value)
    expect(path, "workspace lints", actual, {"NATIVE_LINT_" + k.upper(): sorted(v) for k, v in expected.items()})


def dependency_labels(root, packages, members):
    labels = {key: f"//{directory(root, p)}:{library(p)}"
              for key, p in packages.items() if key in members and library(p)}
    manifest = tomllib.loads((root / "third-party/rust/Cargo.toml").read_text())
    aliases = {}
    for alias, spec in manifest["dependencies"].items():
        source = cargo.CRATES_IO_SOURCE
        if "git" in spec:
            source = f"git+{spec['git']}?rev={spec['rev']}#{spec['rev']}"
        identity = (spec.get("package", alias), spec["version"], source)
        if identity in aliases:
            raise ValueError(f"ambiguous Reindeer aliases for {identity}")
        aliases[identity] = "//third-party/rust:" + alias
    for key, p in packages.items():
        identity = (p["name"], "=" + p["version"], p["source"])
        if identity in aliases:
            labels[key] = aliases[identity]
    return labels


def dependencies(package, node, active, labels):
    """Resolve each direct edge by its Cargo alias, dependency kind and platform."""
    result = {None: set(), "build": set(), "dev": set()}
    for dep in package["dependencies"]:
        alias = cargo.dependency_key(dep)
        if dep["optional"] and alias not in active:
            continue
        if dep["target"] not in (None, "cfg(unix)"):
            raise ValueError(f"{package['name']}: unsupported Linux dependency selector for {alias}: {dep['target']}")
        kind = dep["kind"]
        if kind == "build" and package["name"] == "tidepool-codegen":
            # The native MD5 action replaces build.rs and its cc dependency.
            expect(package["name"], "native build dependency",
                   (dep["name"], dep["rename"], dep["target"]), ("cc", None, None))
            continue
        name = alias.replace("-", "_")
        ids = [edge["pkg"] for edge in node["deps"] if edge["name"] == name
               and {"kind": kind, "target": dep["target"]} in edge["dep_kinds"]]
        if len(ids) != 1 or ids[0] not in labels:
            raise ValueError(f"{package['name']}: no unique locked Buck owner for {kind or 'normal'} {alias}")
        result[kind].add((name if dep["rename"] else "", labels[ids[0]]))
    if package["name"] == "tidepool-codegen":
        result[None].add(("prepared_md5_native", ":prepared_md5_native"))
    return result


def targets(package):
    """Pair Cargo roots with their ordinary and optional libtest compilations."""
    for target in package["targets"]:
        kind = target["kind"][0]
        name = target["name"]
        if kind in ("example", "bench"):
            continue
        if kind == "custom-build":
            if package["name"] != "tidepool-codegen":
                yield "tidepool_build_script", BIN, target
            continue
        if kind == "bin":
            if name == library(package):
                name += "_bin"
            elif name in ("tidepool-protocol-gen", "tidepool-effects-gen"):
                name = name.replace("-", "_")
            yield name, BIN, target
        elif kind in ("lib", "proc-macro"):
            yield name, LIB, target
        elif kind == "test":
            yield name, TEST, target
            continue
        else:
            raise ValueError(f"{package['name']}: unsupported Cargo target kind {kind}")
        if target["test"]:
            yield name + "_unit_tests", TEST, target
    if package["name"] == "tidepool-extract-cmd":
        # Cargo embeds this worker as fixture data. Buck compiles it separately.
        yield "build_products_worker_fixture", BIN, {
            "kind": ["native-worker"], "edition": package["edition"],
            "src_path": Path(package["manifest_path"]).parent / "src/fixtures/build_products_worker.rs",
        }


def check_sources(root, package, target, owner, attrs, rules, is_test, generated):
    directory = Path(package["manifest_path"]).parent
    source_rule = attrs["srcs_filegroup"]
    macro, group = rules[source_rule.removeprefix(":")]
    expect(owner, source_rule, macro, "rust_filegroup")
    sources = group["mapped_srcs"]
    for key, path in sources.items():
        if key.startswith(("//", ":", "toolchains//", "root//")):
            continue
        if directory / key != root / path or not (directory / key).is_file():
            raise ValueError(f"{owner}: stale source mapping {key} -> {path}")
    mapped = set(sources.values())
    required = {attrs["crate_root"]}
    if "native-worker" not in target["kind"]:
        required.add(attrs["package_dir"] + "/Cargo.toml")
    package_name = package["name"]
    if target["kind"][0] in ("lib", "proc-macro"):
        # Library file groups own the package's Rust sources except binary roots,
        # producer-owned generated modules and reviewed test-only inputs.
        binaries = {Path(t["src_path"]) for t in package["targets"] if "bin" in t["kind"]}
        files = {str(path.relative_to(root)) for path in (directory / "src").rglob("*.rs")
                 if path not in binaries and not path.is_relative_to(directory / "src/generated")}
        prefix = attrs["package_dir"] + "/src/generated/"
        expected = {path for path in generated if path.startswith(prefix) and path.endswith(".rs")}
        actual = {path for key, path in sources.items() if key.startswith("//bridge/protocol:generated[")}
        expect(owner, "protocol outputs", actual, expected)
        if is_test:
            modules = ownership.TEST_ONLY_MODULES.get(package_name, frozenset())
            fixtures = ownership.TEST_ONLY_FIXTURES.get(package_name, frozenset())
            expect(owner, "unregistered test modules", modules - set(attrs["required_test_modules"]), set())
            expect(owner, "unregistered test fixtures", fixtures - set(attrs.get("test_fixtures", [])), set())
        else:
            unit = rules.get(target["name"] + "_unit_tests", (None, {}))[1]
            test_only = set(unit.get("required_test_modules", [])) - required
            test_only.update(ownership.TEST_ONLY_SOURCES.get(package_name, ()))
            expect(owner, "production contains test-only sources", mapped & test_only, set())
            files -= test_only
        required.update(files)
    elif target["kind"][0] in ("bin", "test"):
        graph, unknown = ownership.target_module_sources([target], include_tests=is_test)
        expect(owner, "unresolved modules", unknown, set())
        modules = {str(path.relative_to(root)) for path in graph}
        required.update(modules)
        if "test" in target["kind"]:
            expect(owner, "integration module obligations", set(attrs["required_test_modules"]), modules)
    if is_test:
        required.update(attrs["required_test_modules"])
        if attrs["crate_root"] not in attrs["required_test_modules"]:
            raise ValueError(f"{owner}: missing libtest crate root obligation")
    if missing := required - mapped:
        raise ValueError(f"{owner}: missing sources in {source_rule}: {sorted(missing)}")


def check_fixtures(root, files):
    # These runtime reads do not create rustc include dependencies.
    _, fixtures = read_rules(root / "bridge/testing/BUCK")["haskell_test_fixtures"]
    declared = fixtures["srcs"]
    for file in sorted(files):
        for relative in re.findall(r'\bfixture_source\s*\(\s*"([^"]+)"', (root / file).read_text()):
            path = Path(relative)
            if (path.is_absolute() or ".." in path.parts or path.as_posix() != relative
                    or "\\" in relative or path.suffix != ".hs" or relative not in declared):
                raise ValueError(f"{file}: invalid or undeclared Haskell fixture {relative!r}")


def check_test_execution(owner, label, rules):
    macro, attrs = rules[label]
    binary = ":" + label + ("_binary" if macro == TEST else "")
    direct = macro == TEST and bool(attrs.get("grouped") or attrs.get("execution_family"))
    split = [runner.get("execution_family") for kind, runner in rules.values()
             if kind == "tidepool_rust_test_cases" and runner["binary"] == binary]
    if direct == bool(split) or not all(split) or len(split) != len(set(split)):
        raise ValueError(f"{owner}: expected a unique execution owner for {binary} and each of its families")


def check(root, metadata, no_default=()):
    check_lints(root)
    members = set(metadata["workspace_members"])
    packages = {p["id"]: p for p in metadata["packages"]}
    nodes = {n["id"]: n for n in metadata["resolve"]["nodes"]}
    labels = dependency_labels(root, packages, members)
    protocol_labels = {label for key, label in labels.items() if packages[key]["name"] in PROTOCOL_DRIVER_CRATES}
    generated = (root / "build/protocol/outputs.txt").read_text().splitlines()
    errors = ownership.registration_errors(metadata, root)
    if errors:
        raise ValueError("\n".join(errors))
    count = 0
    test_sources = set()
    for key in sorted(members):
        package = packages[key]
        name = package["name"]
        path = directory(root, package)
        rules = read_rules(root / path / "BUCK")
        features, active, _ = cargo.resolve(package, enable_defaults=name not in no_default)
        deps = dependencies(package, nodes[key], active, labels)
        expected = list(targets(package))
        actual = {label for label, (macro, _) in rules.items()
                  if macro in (LIB, BIN, TEST)}
        if name == "tidepool-codegen" and "tidepool_codegen_md5" not in rules:
            raise ValueError("missing tidepool_codegen_md5 native build action")
        expect(name, "Rust targets", actual, {label for label, _, _ in expected})
        for label, role, target in expected:
            owner = f"//{path}:{label}"
            macro, attrs = rules[label]
            if macro == BIN and "--test" in attrs.get("rustc_flags", []):
                macro = TEST
            expect(owner, "rule", macro, role)
            kind = target["kind"][0]
            expect(owner, "helper", attrs.get("helper", False), kind in ("custom-build", "native-worker"))
            expect(owner, "package", (attrs["package_dir"], attrs["package_name"], attrs["version"]),
                   (path, name, package["version"]))
            expect(owner, "crate_root", attrs["crate_root"], str(Path(target["src_path"]).relative_to(root)))
            expect(owner, "edition", attrs["edition"], target["edition"])
            expect(owner, "proc_macro", attrs.get("proc_macro", False), role == LIB and kind == "proc-macro")
            expect(owner, "features", set(attrs.get("features", [])), set(features))
            edges = set(deps["build" if kind == "custom-build" else None])
            if role == TEST:
                check_test_execution(owner, label, rules)
                edges.update(deps["dev"])
            if library(package) and kind in ("bin", "test"):
                edges.add(("", ":" + library(package)))
            if kind == "native-worker":
                edges = {("", ":" + library(package))}
            declared = {("", dep) for dep in attrs.get("deps", [])}
            declared.update(attrs.get("named_deps", {}).items())
            if (name, label) == ("exomonad-host", "host_protocol_acceptance"):
                # The protocol driver selects only the external crates it needs.
                # The host itself is a runtime input and must never be linked.
                edges = {edge for edge in edges if edge[1] in protocol_labels}
            expect(owner, "dependencies", declared, edges)
            check_sources(root, package, target, owner, attrs, rules, role == TEST, generated)
            if role == TEST:
                group = rules[attrs["srcs_filegroup"].removeprefix(":")][1]
                test_sources.update(path for key, path in group["mapped_srcs"].items()
                                    if key.endswith(".rs") and not key.startswith(("//", ":")))
            count += 1
    check_fixtures(root, test_sources)
    return count


def main():
    command = ["cargo", "metadata", "--locked", "--format-version", "1",
               "--filter-platform", "x86_64-unknown-linux-gnu"]
    metadata = json.loads(subprocess.check_output(command, cwd=ROOT))
    names = {p["name"] for p in metadata["packages"] if p["id"] in metadata["workspace_members"]}
    expect("workspace", "native packages", names, set(cargo.NATIVE_PACKAGES))
    no_default, _ = cargo.effective_feature_selection(ROOT, names, (), {})
    if no_default:
        command += ["--no-default-features", *cargo.metadata_feature_args(metadata, no_default)]
        metadata = json.loads(subprocess.check_output(command, cwd=ROOT))
    cargo.reject_forbidden_closure(metadata, names)
    cargo.reject_local_feature_requests(metadata, names, no_default)
    count = check(ROOT, metadata, no_default)
    print(f"Rust graph matches {len(names)} Cargo packages and {count} Buck compilations")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, KeyError, SyntaxError, subprocess.CalledProcessError) as error:
        sys.exit(f"Rust graph check failed: {error}")
