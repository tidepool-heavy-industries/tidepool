#!/usr/bin/env python3
"""Regenerate native Buck Rust targets from the locked Cargo workspace metadata."""

import argparse
import importlib.util
import json
import os
import pathlib
import re
import stat
import subprocess
import sys
import tempfile
import tomllib
from dataclasses import dataclass, field
from enum import Enum
from copy import deepcopy

from buck2_cargo_features import (
    CRATES_IO_SOURCE,
    supports_native_facade_build_dependency,
    NATIVE_PACKAGES,
    reject_local_feature_requests,
    FeatureSelectionError,
    effective_feature_selection,
    metadata_feature_args,
    parse_locked_git_source,
    reject_forbidden_closure,
    resolve as resolve_cargo_features,
)
from native_test_aliases import ALIASES
from test_source_ownership import TEST_ONLY_FIXTURES, TEST_ONLY_MODULES, TEST_ONLY_SOURCES, integration_target_sources, registration_errors


def cargo_dependency_key(dependency):
    return dependency["rename"] or dependency["name"]

ROOT = pathlib.Path(__file__).resolve().parent.parent
HASKELL_RUST_INPUTS = set()
HASKELL_TEST_FIXTURES = {}
arguments = argparse.ArgumentParser(description=__doc__)
arguments.add_argument("--package", action="append", required=True, help="Cargo package to generate (repeatable)")
arguments.add_argument(
    "--no-default-features", action="append", default=[], metavar="PACKAGE",
    help="generate this package with Cargo defaults disabled (repeatable)",
)
arguments.add_argument(
    "--features", action="append", default=[], metavar="PACKAGE=FEATURES",
    help="add comma-separated Cargo features to this package (repeatable)",
)
arguments.add_argument("--check", action="store_true", help="check generated BUCK files without rewriting them")
options = arguments.parse_args()
selected = set(options.package)
if selected & {"exomonad-host", "tidepool-runtime", "exomonad-actor"}:
    selected.add("tidepool-testing")
SUPPORTED_PACKAGES = NATIVE_PACKAGES
# Every executable suite uses the existing counted, process-isolated runner.
# Shared harness owners publish their named execution groups separately.
GENERATED_BIN_NAMES = {
    "tidepool-protocol-gen": "tidepool_protocol_gen",
    "tidepool-effects-gen": "tidepool_effects_gen",
}
unsupported = selected - SUPPORTED_PACKAGES
if unsupported:
    raise SystemExit(
        "native Buck generation is currently supported only for "
        f"{', '.join(sorted(SUPPORTED_PACKAGES))}; unsupported: "
        f"{', '.join(sorted(unsupported))}"
    )


def parse_feature_options(workspace_packages):
    no_default = set(options.no_default_features)
    feature_overrides = {}
    for value in options.features:
        package_name, separator, raw_features = value.partition("=")
        if not separator or not package_name or not raw_features:
            raise SystemExit(f"invalid --features value {value!r}; expected PACKAGE=FEATURE[,FEATURE...]")
        features = [feature for feature in raw_features.split(",") if feature]
        if len(features) != len(set(features)):
            raise SystemExit(f"duplicate Cargo feature in --features {value!r}")
        feature_overrides.setdefault(package_name, set()).update(features)
    try:
        return effective_feature_selection(
            ROOT, workspace_packages, no_default, feature_overrides
        )
    except FeatureSelectionError as error:
        raise SystemExit(str(error)) from error

metadata_command = [
    "cargo", "metadata", "--locked", "--format-version", "1",
    "--filter-platform", "x86_64-unknown-linux-gnu",
]
baseline = json.loads(subprocess.check_output(metadata_command, cwd=ROOT))
registration_failures = registration_errors(baseline, ROOT)
if registration_failures:
    raise SystemExit("native source ownership refused:\n" + "\n".join(registration_failures))
baseline_local = {
    package["name"]: package for package in baseline["packages"]
    if package["id"] in baseline["workspace_members"]
}
workspace_packages = set(baseline_local)
unknown = selected - set(baseline_local)
if unknown:
    raise SystemExit(f"unknown Cargo workspace package(s): {', '.join(sorted(unknown))}")
NO_DEFAULT_FEATURES, FEATURE_OVERRIDES = parse_feature_options(workspace_packages)
metadata_command.extend(["--no-default-features"])
metadata_command.extend(metadata_feature_args(baseline, NO_DEFAULT_FEATURES, FEATURE_OVERRIDES))
metadata = json.loads(subprocess.check_output(metadata_command, cwd=ROOT))
packages = {package["name"]: package for package in metadata["packages"]}
local = {
    name: package
    for name, package in packages.items()
    if package["id"] in metadata["workspace_members"]
}
resolved_nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
try:
    reject_forbidden_closure(
        metadata, selected | NO_DEFAULT_FEATURES | set(FEATURE_OVERRIDES)
    )
    reject_local_feature_requests(metadata, selected | set(FEATURE_OVERRIDES), NO_DEFAULT_FEATURES, FEATURE_OVERRIDES)
except FeatureSelectionError as error:
    raise SystemExit(str(error)) from error


def feature_plan(package):
    try:
        features, dependencies, forwarded = resolve_cargo_features(
            package,
            FEATURE_OVERRIDES.get(package["name"], set()),
            package["name"] not in NO_DEFAULT_FEATURES,
            resolved_node=None,
        )
    except FeatureSelectionError as error:
        raise SystemExit(str(error)) from error
    return features, dependencies, forwarded


def package_dir(package):
    return pathlib.Path(package["manifest_path"]).parent.relative_to(ROOT).as_posix()


def target_name(package, kind):
    return next(
        target["name"]
        for target in package["targets"]
        if kind in target["kind"] or (kind == "lib" and "proc-macro" in target["kind"])
    )


def dependency_label(dependency, resolved_package):
    name = dependency["name"]
    if resolved_package["source"] is None:
        if name not in local or local[name]["id"] != resolved_package["id"]:
            raise SystemExit(f"resolved local dependency mismatch for {name}")
        target = target_name(local[name], "lib")
        directory = package_dir(local[name])
        return (":" if directory == CURRENT_DIR else "//" + directory + ":") + target
    source = resolved_package["source"]
    if source != CRATES_IO_SOURCE:
        try:
            parse_locked_git_source(source)
        except ValueError as error:
            raise SystemExit(str(error)) from error
    manifest_path = ROOT / "third-party/rust/Cargo.toml"
    if not manifest_path.is_file():
        raise SystemExit("missing generated third-party/rust/Cargo.toml; regenerate Reindeer inputs")
    manifest = tomllib.loads(manifest_path.read_text())
    identity = (resolved_package["name"], "=" + resolved_package["version"], source)
    aliases = []
    for alias, spec in manifest.get("dependencies", {}).items():
        package_name = spec.get("package", alias)
        dependency_source = CRATES_IO_SOURCE
        if "git" in spec:
            revision = spec.get("rev", "")
            try:
                repository, revision = parse_locked_git_source(
                    f"git+{spec['git']}?rev={revision}#{revision}"
                )
            except ValueError as error:
                raise SystemExit(str(error)) from error
            dependency_source = f"git+{repository}?rev={revision}#{revision}"
        if (package_name, spec.get("version"), dependency_source) == identity:
            aliases.append(alias)
    if len(aliases) == 1:
        return "//third-party/rust:" + aliases[0]
    if len(aliases) > 1:
        raise SystemExit(
            f"ambiguous Reindeer public dependency alias for "
            f"{resolved_package['name']} {resolved_package['version']}"
        )

    # Transitive dependencies have no direct manifest alias. Reindeer names
    # their package rule by the semver compatibility line; use that rule only
    # when the lock contains one exact source identity for this name/version.
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    locked = [
        package for package in lock["package"]
        if package["name"] == resolved_package["name"]
        and package["version"] == resolved_package["version"]
        and package.get("source") == source
    ]
    same_version = [
        package for package in lock["package"]
        if package["name"] == resolved_package["name"]
        and package["version"] == resolved_package["version"]
    ]
    if len(locked) != 1 or len(same_version) != 1:
        raise SystemExit(
            f"missing or source-ambiguous Reindeer target for "
            f"{resolved_package['name']} {resolved_package['version']}"
        )
    major, minor, *_ = resolved_package["version"].split(".")
    version_line = major if major != "0" else major + "." + minor
    target = resolved_package["name"] + "-" + version_line
    buck = (ROOT / "third-party/rust/BUCK").read_text()
    if not re.search(r'^\s*name = "' + re.escape(target) + r'",\s*$', buck, re.MULTILINE):
        raise SystemExit(
            f"missing Reindeer target {target} for {resolved_package['name']} "
            f"{resolved_package['version']}"
        )
    return "//third-party/rust:" + target


def linux_dependency(package, dependency):
    # Filtered Cargo resolution provides exact package identities, renames and
    # features. Cargo still retains some inactive dep_kinds on shared packages,
    # so admit only the platform selector present in this Linux native slice.
    target = dependency["target"]
    if target not in (None, "cfg(unix)"):
        raise SystemExit(f"unsupported Linux dependency selector in {package['name']}: {target}")
    cargo_name = (dependency["rename"] or dependency["name"]).replace("-", "_")
    kind = dependency["kind"]
    matches = [
        edge for edge in resolved_nodes[package["id"]]["deps"]
        if edge["name"] == cargo_name
        and any(item["kind"] == kind and item["target"] == target for item in edge["dep_kinds"])
    ]
    if len(matches) != 1:
        raise SystemExit(f"missing or ambiguous resolved dependency {cargo_name} in {package['name']}")
    resolved_package = next(p for p in metadata["packages"] if p["id"] == matches[0]["pkg"])
    if resolved_package["name"] != dependency["name"]:
        raise SystemExit(f"resolved dependency mismatch for {cargo_name} in {package['name']}")
    return resolved_package


def dependency_sets(package, enabled_dependencies, forwarded_features, include_dev=False, include_build=False):
    deps = []
    named = {}
    for dependency in package["dependencies"]:
        if dependency["kind"] == "build":
            codegen_native = (
                package["name"] == "tidepool-codegen"
                and dependency["name"] == "cc"
                and dependency["rename"] is None
                and dependency["target"] is None
            )
            facade_native = supports_native_facade_build_dependency(package["name"], dependency)
            if codegen_native:
                continue
            if not facade_native:
                raise SystemExit(f"Unmodeled build dependency in {package['name']}: {dependency['name']}")
            if not include_build:
                continue
        if dependency["kind"] == "dev" and not include_dev:
            continue
        dependency_key = cargo_dependency_key(dependency)
        if dependency.get("optional", False) and dependency_key not in enabled_dependencies:
            continue
        resolved_package = linux_dependency(package, dependency)
        label = dependency_label(dependency, resolved_package)
        if dependency["rename"]:
            named[dependency["rename"].replace("-", "_")] = label
        elif label not in deps:
            deps.append(label)
    return sorted(deps), dict(sorted(named.items()))


def render_strings(values, indent=4):
    return "\n".join(" " * indent + json.dumps(value) + "," for value in values)


LIBRARY_TEST_FIXTURES = {
    ("tidepool-extract-cmd", "tidepool-extract"): {
        "build/package/owned_service_report.py",
    },
    ("tidepool-extract-cmd", "tidepool_extract_cmd"): {
        "bridge/haskell/src/Tidepool/ExtractRequest.hs",
        "bridge/haskell/src/Tidepool/Logging.hs",
        "bridge/haskell/src/Tidepool/Timing.hs",
        "bridge/haskell/src/Tidepool/GhcPipeline.hs",
        "build/package/owned_service_report.py",
    },
    ("tidepool-toolchain", "tidepool_toolchain"): {
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v2.cbor",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v2.json",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v2.cbor",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v2.json",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v3.cbor",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v3.json",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v4.cbor",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v5.json",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v4.cbor",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v5.json",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v3.cbor",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v3.json",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v3.cbor",
        "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v3.json",
    },
    # Keep test-only compiler sources out of the runtime library action.
    ("tidepool-runtime", "tidepool_runtime"): {
        "bridge/haskell/src/Tidepool/Session.hs",
    },
}

# Runtime directory reads that no include_str! or fixture_source reaches.
# The facade unit test walks the repository skill directory to compare the
# scaffolded workspace against this source projection, so every file it reads
# must be declared even though no compiled source names it.
RUNTIME_SOURCE_PROJECTIONS = {
    ("exomonad-host", "exomonad_host_unit_tests"): (
        ".exomonad/workspace/skills/exomonad-agent-spec/SKILL.md",
        ".exomonad/workspace/skills/exomonad-agent-work/SKILL.md",
        ".exomonad/workspace/skills/exomonad-cleanup/SKILL.md",
        ".exomonad/workspace/skills/exomonad-command/SKILL.md",
        ".exomonad/workspace/skills/exomonad-command/references/hosted-tools.md",
        ".exomonad/workspace/skills/exomonad-define-actors/SKILL.md",
        ".exomonad/workspace/skills/exomonad-jev/SKILL.md",
        ".exomonad/workspace/skills/exomonad-jev/references/recent-changes.md",
        ".exomonad/workspace/skills/exomonad-project-work/SKILL.md",
        ".exomonad/workspace/skills/exomonad-review/SKILL.md",
        ".exomonad/workspace/skills/exomonad-workbench/SKILL.md",
    ),
}

# A projection that names a directory root owns its whole file tree: the facade
# test reads every file under the root, so one the tuple omits is silently
# absent from its sandbox and never compared. Refuse that gap at generation.
RUNTIME_SOURCE_PROJECTION_ROOTS = {
    ("exomonad-host", "exomonad_host_unit_tests"): ".exomonad/workspace/skills",
}


def validate_runtime_source_projection(root_relative, projection):
    root = ROOT / root_relative
    if not root.is_dir():
        return
    declared = set(projection)
    actual = {
        path.relative_to(ROOT).as_posix()
        for path in root.rglob("*")
        if path.is_file() and ".git" not in path.parts
    }
    undeclared = sorted(actual - declared)
    missing = sorted(declared - actual)
    if undeclared or missing:
        raise SystemExit(
            f"skill source projection does not cover {root_relative}: "
            f"undeclared={undeclared} missing={missing}"
        )

# Each module is declared behind #[cfg(test)] in prepared_program.rs.
CODEGEN_TEST_ONLY_SOURCES = {
    "apply_tests.rs", "bytes_tests.rs", "caller_result_tests.rs",
    "double_to_int_tests.rs", "entry_tests.rs", "foreign_apply_tests.rs",
    "freer_boundary_tests.rs", "lifetime_tests.rs", "no_success_tests.rs",
    "retention_tests.rs", "settlement_tests.rs", "tests.rs",
}

def protocol_output_paths():
    manifest = ROOT / "build/protocol/outputs.txt"
    if not manifest.is_file():
        raise SystemExit("missing schema-owned build/protocol/outputs.txt")
    paths = manifest.read_text().splitlines()
    names = set()
    for path in paths:
        parsed = pathlib.PurePosixPath(path)
        if not path or parsed.is_absolute() or ".." in parsed.parts or parsed.as_posix() != path:
            raise SystemExit(f"invalid generated protocol output path {path!r}")
        name = path.replace("/", "_").replace(".", "_")
        if name in names:
            raise SystemExit(f"duplicate generated protocol subtarget {name}")
        names.add(name)
    if not paths:
        raise SystemExit("protocol output roster must not be empty")
    return paths


def generated_protocol_label(path):
    return "//bridge/protocol:generated[" + path.replace("/", "_").replace(".", "_") + "]"


def protocol_snapshot_owner(path):
    if path.startswith("bridge/haskell/"):
        return "bridge/haskell"
    owner, separator, _ = path.partition("/src/")
    if not separator:
        raise SystemExit(f"protocol snapshot has no owning source package: {path}")
    return owner


def protocol_snapshot_rules(directory):
    paths = [path for path in protocol_output_paths()
             if protocol_snapshot_owner(path) == directory]
    if not paths:
        return ""
    patterns = sorted({pathlib.PurePosixPath(path).parent.relative_to(directory).as_posix() + "/*"
                       for path in paths})
    return "\n".join([
        "filegroup(", '    name = "protocol_snapshot_sources",',
        "    srcs = {" + json.dumps(directory + "/") + " + source: source for source in glob(" + json.dumps(patterns) + ")},",
        '    visibility = ["PUBLIC"],', ")", "",
    ])


def generated_producer_rules(package_name):
    if package_name == "tidepool-protocol":
        paths = protocol_output_paths()
        name, generator = "generated", ":tidepool_protocol_gen"
    elif package_name == "tidepool-mcp":
        paths = ["Tidepool/Effects/Core.hs", "Tidepool/Effects/Authored.hs", "Tidepool/Effects.hs"]
        name, generator = "effects_generated", ":tidepool_effects_gen"
    else:
        return ""
    rules = "\n".join([
        "protocol_generated(", f"    name = {json.dumps(name)},",
        f"    generator = {json.dumps(generator)},", "    outputs = [",
        render_strings(paths, 8), "    ],", '    visibility = ["PUBLIC"],', ")", "",
    ])
    if package_name == "tidepool-protocol":
        owners = sorted({protocol_snapshot_owner(path) for path in paths})
        rules += "\n".join([
            "native_source_snapshot(", '    name = "snapshot_sources",',
            "    trees = [",
            '        ("//build/protocol:snapshot_roster", ""),',
            *[f'        ("//{owner}:protocol_snapshot_sources", ""),' for owner in owners],
            "    ],", '    visibility = ["PUBLIC"],', ")", "",
            "protocol_snapshots_check(", '    name = "snapshots_check",',
            '    generated = ":generated",', '    snapshots = ":snapshot_sources",',
            '    visibility = ["PUBLIC"],', ")", "",
        ])
    return rules


def register_test_fixture(included, external_labels):
    """Keep authored test bytes in runtime resources with their owning labels."""
    relative = included.relative_to(ROOT).as_posix()
    if not included.is_file() or not included.resolve().is_relative_to(ROOT):
        raise SystemExit(f"missing or outside-repository Haskell test fixture: {relative}")
    native_owners = sorted(
        (package_dir(package) for package in local.values()
         if package["name"] in SUPPORTED_PACKAGES), key=len, reverse=True,
    )
    owner = next((directory for directory in native_owners
                  if relative.startswith(directory + "/")), None)
    if owner:
        source = relative.removeprefix(owner + "/")
        # Hex encoding is injective even when filenames differ only by punctuation.
        name = "haskell_test_fixture_" + source.encode().hex()
        label = "//" + owner + ":" + name
    elif relative.startswith(".exomonad/workspace/"):
        source = relative.removeprefix(".exomonad/workspace/")
        label = "toolchains//:workspace_git_resource[source_" + source.replace("/", "_").replace(".", "_").replace("-", "_") + "]"
    elif relative.startswith("exomonad/examples/workspace/.exomonad/"):
        source = relative.removeprefix("exomonad/examples/workspace/.exomonad/")
        label = "//exomonad/examples/workspace:authored_haskell_" + source.replace("/", "_").replace(".", "_").replace("-", "_")
    elif relative.startswith("exomonad/examples/persona/.exomonad/"):
        source = relative.removeprefix("exomonad/examples/persona/.exomonad/")
        label = "//exomonad/examples/persona:authored_haskell_" + source.replace("/", "_").replace(".", "_").replace("-", "_")
    elif relative in external_labels:
        label = external_labels[relative]
    elif relative.startswith("bridge/haskell/"):
        source = relative.removeprefix("bridge/haskell/")
        HASKELL_RUST_INPUTS.add(source)
        label = "//bridge/haskell:rust_input_" + source.replace("/", "_").replace(".", "_").replace("-", "_")
    else:
        raise SystemExit(f"no owning Buck export for Haskell test fixture: {relative}")
    HASKELL_TEST_FIXTURES[relative] = label




EXTERNAL_SOURCE_LABELS = {
    "Cargo.lock": "//:workspace_cargo_lock",
    "build/package/owned_service_report.py": "//build/package:owned_service_report_source",
    "bridge/handlers/src/lib.rs": "//bridge/handlers:handler_library_source",
    "bridge/atomic-write/tests/fixtures/directory_fault.c": "//bridge/atomic-write:directory_fault_fixture",
    "exomonad/actor/src/fixtures/quoted-agent-provider.hs": "//exomonad/actor:quoted_agent_provider_fixture",
    "tidepool/runtime/src/session/fixtures/activation-input-function.hs": "//tidepool/runtime:activation_input_function_fixture",
    "tidepool/runtime/src/session/fixtures/activation-input-receiver.hs": "//tidepool/runtime:activation_input_receiver_fixture",
    "tidepool/runtime/src/session/fixtures/activation-input-resident-original.hs": "//tidepool/runtime:activation_input_resident_original_fixture",
    "tidepool/runtime/src/session/fixtures/activation-input-resident-request.hs": "//tidepool/runtime:activation_input_resident_request_fixture",
    "tidepool/runtime/src/session/fixtures/activation-input-resident-shadow.hs": "//tidepool/runtime:activation_input_resident_shadow_fixture",
    "bridge/haskell/src/Tidepool/ExtractRequest.hs": "//bridge/haskell:extract_request_source",
    "bridge/haskell/src/Tidepool/Logging.hs": "//bridge/haskell:logging_source",
    "bridge/haskell/src/Tidepool/Timing.hs": "//bridge/haskell:timing_source",
    "bridge/haskell/src/Tidepool/WorkerServer.hs": "//bridge/haskell:worker_server_source",
    "bridge/haskell/src/Tidepool/GhcPipeline.hs": "//bridge/haskell:ghc_pipeline_source",
    "bridge/haskell/src/Tidepool/Session.hs": "//bridge/haskell:session_source",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v2.cbor": "//bridge/haskell:declaration_join_v2_cbor_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v2.json": "//bridge/haskell:declaration_join_v2_json_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v2.cbor": "//bridge/haskell:declaration_inventory_v2_cbor_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v2.json": "//bridge/haskell:declaration_inventory_v2_json_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v3.cbor": "//bridge/haskell:declaration_join_v3_cbor_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v3.json": "//bridge/haskell:declaration_join_v3_json_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v3.cbor": "//bridge/haskell:declaration_join_typed_v3_cbor_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v3.json": "//bridge/haskell:declaration_join_typed_v3_json_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v4.cbor": "//bridge/haskell:declaration_join_v4_cbor_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-v5.json": "//bridge/haskell:declaration_join_v5_json_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v4.cbor": "//bridge/haskell:declaration_join_typed_v4_cbor_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/join-typed-v5.json": "//bridge/haskell:declaration_join_typed_v5_json_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v3.cbor": "//bridge/haskell:declaration_inventory_v3_cbor_fixture",
    "bridge/haskell/test-cell-splitter/fixtures/declaration-join/inventory-v3.json": "//bridge/haskell:declaration_inventory_v3_json_fixture",
    "bridge/haskell/actors/Tidepool/Actors/Role.hs": "//bridge/haskell:actor_role_source",
    "bridge/haskell/examples/model-turns/ContextWorkflow.hs": "//bridge/haskell:context_workflow_example",
    "exomonad/examples/persona/.exomonad/config.argon.toml": "//exomonad/examples/persona:argon_config",
    "exomonad/examples/persona/.exomonad/prompts/base.md": "//exomonad/examples/persona:authored_prompt_base_md",
    "exomonad/examples/persona/.exomonad/prompts/agent.md": "//exomonad/examples/persona:authored_prompt_agent_md",
    "exomonad/examples/persona/.exomonad/prompts/api-guide.md": "//exomonad/examples/persona:authored_prompt_api_guide_md",
    "exomonad/examples/persona/.exomonad/prompts/references/companion-compositions.md": "//exomonad/examples/persona:authored_prompt_references_companion_compositions_md",
    "exomonad/examples/persona/.exomonad/prompts/references/typesafe-compositions.md": "//exomonad/examples/persona:authored_prompt_references_typesafe_compositions_md",
    "exomonad/examples/persona/.exomonad/prompts/typesafe-ai-LICENSE.md": "//exomonad/examples/persona:authored_prompt_typesafe_ai_LICENSE_md",
    "exomonad/prompts/base.md": "//exomonad/prompts:base_prompt",
    "exomonad/prompts/api-guide.md": "//exomonad/prompts:api_guide_prompt",
    "exomonad/prompts/root.md": "//exomonad/prompts:root_prompt",
    "exomonad/prompts/recreated-root.md": "//exomonad/prompts:recreated_root_prompt",
    "exomonad/prompts/worktree-agent.md": "//exomonad/prompts:worktree_agent_prompt",
    "exomonad/prompts/readonly-agent.md": "//exomonad/prompts:readonly_agent_prompt",
    "exomonad/prompts/scaffolding-agent.md": "//exomonad/prompts:scaffolding_agent_prompt",
    "exomonad/prompts/integration-agent.md": "//exomonad/prompts:integration_agent_prompt",
    "exomonad/prompts/haskell-tool-instructions.md": "//exomonad/prompts:haskell_tool_instructions",
    "exomonad/prompts/docs/reflect.md": "//exomonad/prompts:doc_reflect",
    "exomonad/examples/workspace/.exomonad/AgentSpec.hs": "//exomonad/examples/workspace:facade_agent_spec",
    "exomonad/examples/workspace/.exomonad/prompts/review.md": "//exomonad/examples/workspace:facade_review_prompt",
    ".exomonad/workspace/Jev/Operators.hs": "//:facade_test_jev_operators",
    ".exomonad/workspace/checks/progress-route-producer.hs": "//:facade_doc__exomonad_workspace_checks_progress_route_producer_hs",
    ".exomonad/workspace/checks/progress-route-questions.hs": "//:facade_doc__exomonad_workspace_checks_progress_route_questions_hs",
    ".exomonad/workspace/checks/progress-route.hs": "//:facade_doc__exomonad_workspace_checks_progress_route_hs",
    ".exomonad/workspace/checks/project_decision_consumer.hs": "//:facade_doc__exomonad_workspace_checks_project_decision_consumer_hs",
    ".exomonad/workspace/checks/project_decision_return.hs": "//:facade_doc__exomonad_workspace_checks_project_decision_return_hs",
    ".exomonad/workspace/checks/project_delivery_setup.hs": "//:facade_doc__exomonad_workspace_checks_project_delivery_setup_hs",
    ".exomonad/workspace/checks/project_design_question.hs": "//:facade_doc__exomonad_workspace_checks_project_design_question_hs",
    ".exomonad/workspace/checks/project_plan_incorporation.hs": "//:facade_doc__exomonad_workspace_checks_project_plan_incorporation_hs",
    ".exomonad/workspace/checks/project_review_questions.hs": "//:facade_doc__exomonad_workspace_checks_project_review_questions_hs",
    ".exomonad/workspace/checks/project_review_repair.hs": "//:facade_doc__exomonad_workspace_checks_project_review_repair_hs",
    ".exomonad/workspace/checks/project_review_start.hs": "//:facade_doc__exomonad_workspace_checks_project_review_start_hs",
    ".exomonad/workspace/checks/route-reply-setup.hs": "//:facade_doc__exomonad_workspace_checks_route_reply_setup_hs",
    ".exomonad/workspace/checks/route-reply-worker.hs": "//:facade_doc__exomonad_workspace_checks_route_reply_worker_hs",
    ".exomonad/workspace/skills/exomonad-cleanup/SKILL.md": "//:actor_skill_exomonad_cleanup",
    ".exomonad/workspace/skills/exomonad-project-work/SKILL.md": "//:actor_skill_exomonad_project_work",
    ".exomonad/workspace/skills/exomonad-review/SKILL.md": "//:actor_skill_exomonad_review",
    ".exomonad/workspace/skills/exomonad-command/SKILL.md": "//:actor_skill_exomonad_command",
    ".exomonad/workspace/skills/exomonad-command/references/hosted-tools.md": "//:facade_doc__exomonad_workspace_skills_exomonad_command_references_hosted_tools_md",
    ".exomonad/workspace/skills/exomonad-define-actors/SKILL.md": "//:actor_skill_exomonad_define_actors",
    ".exomonad/workspace/skills/exomonad-agent-spec/SKILL.md": "//:actor_skill_exomonad_agent_spec",
    ".exomonad/workspace/skills/exomonad-jev/SKILL.md": "//:facade_doc__exomonad_workspace_skills_exomonad_jev_SKILL_md",
    ".exomonad/workspace/skills/exomonad-jev/references/recent-changes.md": "//:facade_doc__exomonad_workspace_skills_exomonad_jev_references_recent_changes_md",
    ".exomonad/workspace/skills/exomonad-workbench/SKILL.md": "//:facade_doc__exomonad_workspace_skills_exomonad_workbench_SKILL_md",
    "exomonad/examples/workspace/.exomonad/prompts/task.md": "//exomonad/examples/workspace:facade_task_prompt",
    "exomonad/examples/workspace/.exomonad/skills/exomonad-workbench/SKILL.md": "//exomonad/examples/workspace:facade_workbench_skill",
    '.exomonad/workspace/skills/exomonad-agent-work/SKILL.md': '//:facade_doc__exomonad_workspace_skills_exomonad_agent_work_SKILL_md',
    'exomonad/prompts/agent.md': '//exomonad/prompts:agent_prompt',
}

def source_inputs(package, target, features=(), test_target=False):
    directory = ROOT / CURRENT_DIR
    generated_paths = [path for path in protocol_output_paths()
                       if path.startswith(CURRENT_DIR + "/src/generated/")
                       and path.endswith(".rs")]
    source_root = pathlib.Path(target["src_path"]).resolve()
    sources = {directory / "Cargo.toml"}
    external = {}
    test_only = (TEST_ONLY_SOURCES.get(package["name"], frozenset())
                 if not test_target
                 else frozenset())
    if source_root.is_relative_to(directory / "src"):
        sources.update((directory / "src").rglob("*.rs"))
        sources = {source for source in sources
                   if source.relative_to(ROOT).as_posix() not in test_only}
        facade_unit_test = package["name"] == "exomonad-host" and target["name"].endswith("_unit_tests")
        if package["name"] == "exomonad-host" and not facade_unit_test:
            sources = {
                source for source in sources
                if source.name != "tests.rs"
                and not source.stem.endswith("_tests")
                and source.stem != "test_campaign"
            }
        if "lib" in target["kind"] or "proc-macro" in target["kind"]:
            binary_roots = {
                pathlib.Path(candidate["src_path"]).resolve()
                for candidate in package["targets"] if "bin" in candidate["kind"]
            }
            sources = {
                source for source in sources
                if source.resolve() not in binary_roots
            }
        if package["name"] == "tidepool-codegen" and target["name"] == "tidepool_codegen":
            for filename in CODEGEN_TEST_ONLY_SOURCES:
                source = directory / "src/prepared_program" / filename
                if not source.is_file():
                    raise SystemExit(f"missing declared codegen test-only source {source}")
                sources.discard(source)
    else:
        # The shared module walker owns each integration root and its #[path]
        # children. Unknown declarations refuse generation rather than widening
        # a target to every test source or losing a sibling module.
        if "test" in target["kind"]:
            graph, unknown = integration_target_sources([target])
            if unknown:
                raise SystemExit(f"unresolved integration modules for {package['name']}:{target['name']}")
            sources.update(graph)
        else:
            sources.add(source_root)
    # Snapshot contents cannot contribute sources or include dependencies to a
    # native action. The producer roster owns this directory's complete closure.
    if generated_paths:
        sources = {source for source in sources
                   if not source.is_relative_to(directory / "src/generated")}
    includes = re.compile(r'include(?:_(?:str|bytes))?!\s*\(\s*"([^\"]+)"')
    pending = [path for path in sources if path.suffix == ".rs"]
    external_labels = EXTERNAL_SOURCE_LABELS
    projection_key = (package["name"], target["name"])
    projection = RUNTIME_SOURCE_PROJECTIONS.get(projection_key, ())
    projection_root = RUNTIME_SOURCE_PROJECTION_ROOTS.get(projection_key)
    if projection_root is not None:
        validate_runtime_source_projection(projection_root, projection)
    for repo_relative in projection:
        external[external_labels[repo_relative]] = repo_relative
    while pending:
        source = pending.pop()
        contents = source.read_text()
        if test_target:
            # fixture_source paths are repository relative, unlike include_str!.
            for relative in re.findall(r'\bfixture_source\s*\(\s*"([^\"]+)"', contents):
                parsed = pathlib.PurePosixPath(relative)
                if (parsed.is_absolute() or ".." in parsed.parts or parsed.as_posix() != relative
                        or "\\" in relative or parsed.suffix != ".hs"):
                    raise SystemExit(f"invalid Haskell test fixture path: {relative!r}")
                register_test_fixture(ROOT / relative, external_labels)
        relatives = list(includes.findall(contents))
        for relative in relatives:
            included = pathlib.Path(os.path.abspath(source.parent / relative))
            if not included.resolve().is_relative_to(ROOT):
                raise SystemExit(f"compile-time input outside repository {included} from {source}")
            if test_target and package["name"] in {"exomonad-host", "exomonad-actor"} and included.suffix == ".hs":
                # Compile-time includes and runtime reads share one fixture roster.
                register_test_fixture(included, external_labels)
            if included.is_relative_to(ROOT) and included.relative_to(ROOT).as_posix() in test_only:
                continue
            if (
                package["name"] == "exomonad-host"
                and not target["name"].endswith("_unit_tests")
                and included.is_relative_to(ROOT)
                and included.relative_to(ROOT).as_posix().startswith((
                    ".exomonad/workspace/",
                    "exomonad/examples/workspace/.exomonad/",
                ))
            ):
                # These include_str! references occur only in tests omitted by
                # this library/binary target slice; the user workspace is not a
                # source input to the shipped facade.
                continue
            if not included.is_file():
                raise SystemExit(f"missing compile-time input {included} from {source}")
            if included.is_relative_to(directory):
                if included not in sources:
                    sources.add(included)
                    if included.suffix == ".rs":
                        pending.append(included)
                continue
            if not included.is_relative_to(ROOT):
                raise SystemExit(f"compile-time input outside repository {included} from {source}")
            repo_relative = included.relative_to(ROOT).as_posix()
            if repo_relative.startswith(".exomonad/workspace/") and repo_relative not in external_labels:
                if included.suffix not in {".hs", ".hs-boot"}:
                    raise SystemExit(f"no declared canonical workspace input owner: {repo_relative}")
                workspace_relative = repo_relative.removeprefix(".exomonad/workspace/")
                label = "toolchains//:workspace_git_resource[source_" + workspace_relative.replace("/", "_").replace(".", "_").replace("-", "_") + "]"
                external[label] = repo_relative
                continue
            # An external input owner does not make test-only bytes production inputs.
            if repo_relative in LIBRARY_TEST_FIXTURES.get((package["name"], target["name"]), set()):
                continue
            if repo_relative in external_labels:
                external[external_labels[repo_relative]] = repo_relative
                continue
            if test_target and (
                repo_relative.startswith("exomonad/examples/workspace/.exomonad/prompts/")
                or repo_relative in {
                    "exomonad/examples/workspace/flake.nix",
                    "exomonad/examples/workspace/flake.lock",
                    "exomonad/examples/workspace/.exomonad/WORKBENCH.md",
                }
            ):
                external["//exomonad/examples/workspace:facade_scaffold_sources"] = "exomonad/examples/workspace"
                continue
            if repo_relative.startswith("bridge/haskell/") and repo_relative not in external_labels:
                relative = repo_relative.removeprefix("bridge/haskell/")
                if included.suffix == ".cbor" and relative.startswith(("test-prepared-stg/fixtures/", "test-execution-schema-encode/fixtures/")):
                    raise SystemExit(f"prepared program bytes must be declared runtime resources, not compile-time inputs: {repo_relative}")
                HASKELL_RUST_INPUTS.add(relative)
                external["//bridge/haskell:rust_input_" + relative.replace("/", "_").replace(".", "_").replace("-", "_")] = repo_relative
                continue
            if repo_relative not in external_labels:
                raise SystemExit(f"no Buck file input target for {repo_relative} (from {source})")
            external[external_labels[repo_relative]] = repo_relative
    mapped = {
        source.relative_to(directory).as_posix(): source.relative_to(ROOT).as_posix()
        for source in sources
    }
    mapped.update(external)
    # Schema output paths define the source closure, including outputs that do
    # not yet exist in the checkout. Checked-in generated copies are not inputs
    # to native Rust compilation.
    if generated_paths:
        # The producer roster is complete. A removed generated effect must not
        # survive as an ordinary source input through an obsolete snapshot.
        for path in generated_paths:
            mapped[generated_protocol_label(path)] = path
    return dict(sorted(mapped.items(), key=lambda item: item[1]))


PREPARED_FIXTURE_RESOURCES = {
    "M3": ("TIDEPOOL_M3_FIXTURE_DIR", "//bridge/haskell:m3_vertical_prepared"),
    "Resume": ("TIDEPOOL_FREER_RESUME_FIXTURE_DIR", "//bridge/haskell:freer_resume_prepared"),
    "Retention": ("TIDEPOOL_FREER_RETENTION_FIXTURE_DIR", "//bridge/haskell:freer_retention_prepared"),
    "TypedReceive": ("TIDEPOOL_TYPED_RECEIVE_FIXTURE_DIR", "//bridge/haskell:typed_receive_prepared"),
}


@dataclass
class RuntimeInputs:
    env: dict[str, str] = field(default_factory=dict)
    resource_env: dict[str, str | None] = field(default_factory=dict)
    resources: list[str] = field(default_factory=list)
    haskell_worker: bool = False
    companion_executables: dict[str, str] = field(default_factory=dict)


def test_runtime_inputs(package_name, target_name, unit=False):
    if package_name == "exomonad-host" and target_name == "run_map" and not unit:
        return RuntimeInputs()
    inputs = RuntimeInputs()
    env = inputs.env
    resource_env = inputs.resource_env
    resources = inputs.resources
    fixture_names = []
    if package_name == "exomonad-worktree" and target_name == "worktree":
        inputs.companion_executables["exomonad-view-helper"] = "//exomonad/node:view_helper_fixture"
    if package_name == "exomonad-node" and target_name == "overlay_rotation":
        inputs.companion_executables["exomonad-view-helper"] = ":view_helper_fixture"
    if package_name == "tidepool-atomic-write" and target_name == "strict_directory":
        resource_env["TIDEPOOL_DIRECTORY_FAULT_LIBRARY"] = "$(location :directory_fault_shared)"
        resources.append(":directory_fault_shared")
    if package_name == "tidepool-repr" and target_name == "repr":
        resource_env["TIDEPOOL_DIRECTORY_FAULT_LIBRARY"] = "$(location //bridge/atomic-write:directory_fault_shared)"
        resources.append("//bridge/atomic-write:directory_fault_shared")
    if package_name == "tidepool-extract-cmd" and (unit or target_name == "build_products_frontend"):
        resource_env["TIDEPOOL_TEST_BASH"] = "$(exe toolchains//:bash)"
        resource_env["TIDEPOOL_TEST_PYTHON"] = "$(exe toolchains//:python)"
        resource_env["TIDEPOOL_TEST_WORKER_FIXTURE"] = "$(exe :build_products_worker_fixture)"
        resources.extend(["toolchains//:bash", "toolchains//:python", ":build_products_worker_fixture"])
    if package_name == "tidepool-extract-cmd" and target_name == "no_open_coded_extract_spawns":
        resource_env["TIDEPOOL_WORKSPACE_SOURCE_ROOT"] = "$(location //build/rust:native_qualification_sources)"
        resources.append("//build/rust:native_qualification_sources")
    if package_name == "tidepool-extract-cmd" and target_name == "retained_fingerprint":
        resource_env["TIDEPOOL_FINGERPRINT_FIXTURE_ROOT"] = "$(location :retained_fingerprint_fixtures)"
        env["TIDEPOOL_TIMING"] = "1"
        resources.append(":retained_fingerprint_fixtures")
    if package_name == "tidepool-bignum" and target_name == "show_double_oracle":
        resource_env["TIDEPOOL_GHC"] = "$(exe toolchains//:ghc)"
        resource_env["TIDEPOOL_DOUBLE_ORACLE_SOURCE"] = "$(location :show_double_oracle_source)"
        resources.extend(["toolchains//:ghc", ":show_double_oracle_source"])
    if package_name in {"exomonad-host", "exomonad-actor"}:
        resource_env["TIDEPOOL_TEST_FIXTURE_ROOT"] = "$(location //bridge/testing:haskell_test_fixtures)"
        resources.append("//bridge/testing:haskell_test_fixtures")
    if package_name == "tidepool-codegen" and unit:
        fixture_names = ["Resume", "Retention"]
    elif package_name == "tidepool-runtime":
        if unit or target_name in {"session", "prepared_execution"}:
            fixture_names = ["M3", "Resume", "Retention"]
        if not unit and target_name in {"session", "prepared_execution"}:
            fixture_names.append("TypedReceive")
        elif target_name == "prepared_resident_composite":
            fixture_names = ["Resume"]
    for name in fixture_names:
        variable, label = PREPARED_FIXTURE_RESOURCES[name]
        resource_env[variable] = "$(location " + label + ")"
        resources.append(label)
    if (
        package_name in {"tidepool-toolchain", "tidepool-runtime", "tidepool-testing", "tidepool-handlers", "exomonad-actor"}
        or (package_name == "tidepool-extract-cmd" and not unit
            and target_name in {"daemon_integration", "transaction_integration", "build_products_ownership", "retained_fingerprint"})
        or (package_name == "exomonad-host" and target_name in {
            "facade_prepared_recipe_contract_test", "facade_recipe_source_capture_test",
            "exomonad_action_surface", "exomonad_workspace_check",
        })
        or (package_name == "tidepool-mcp" and not unit and target_name == "mcp")
    ):
        inputs.haskell_worker = True
        resource_env.update({
            "TIDEPOOL_COMPILER_DEPLOYMENT": "$(location //build/package:compiler_deployment)",
            "TIDEPOOL_EXTRACT": "$(exe //tidepool/extract-cmd:tidepool-extract)",
            "TIDEPOOL_EXTRACT_WORKER": "$(exe //bridge/haskell:tidepool_extract_bin)",
            "TIDEPOOL_PRELUDE_DIR": "$(location //bridge/haskell:facade_embedded_sources)/lib",
            "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES": "$(location //build/package:tidepool_extract_runtime_libraries)",
            "LD_LIBRARY_PATH": "$(location //build/package:tidepool_extract_runtime_libraries)",
        })
        env["TIDEPOOL_KEEP_TEST_LOGS"] = "1"
        resources.extend(["//build/package:compiler_deployment", "//bridge/haskell:facade_embedded_sources", "//build/package:tidepool_extract_runtime_libraries"])
    if package_name == "tidepool-runtime" and not unit and target_name in {"session", "prepared_execution"}:
        resource_env["TIDEPOOL_NATIVE_JSON_SOURCE_DIR"] = "$(location //bridge/haskell:native_json_test_sources)"
        resources.append("//bridge/haskell:native_json_test_sources")
    if package_name == "tidepool-runtime" and unit:
        resource_env["TIDEPOOL_HASKELL_ACTORS_DIR"] = "$(location //bridge/haskell:facade_embedded_sources)/actors"
        resource_env["TIDEPOOL_GHC"] = "$(exe toolchains//:ghc)"
        resources.append("toolchains//:ghc")
    if package_name == "tidepool-extract-cmd" and target_name == "daemon_integration":
        resource_env["TIDEPOOL_RETAINED_IMPORT_FIXTURE_DIR"] = "$(location //bridge/haskell:retained_import_test_sources)"
        resources.append("//bridge/haskell:retained_import_test_sources")
    if package_name == "exomonad-host" and target_name in {
        "facade_prepared_recipe_contract_test", "facade_recipe_source_capture_test",
    }:
        resource_env["TIDEPOOL_HASKELL_ACTORS_DIR"] = "$(location //bridge/haskell:facade_embedded_sources)/actors"
        resource_env["TIDEPOOL_EFFECTS_SOURCE_ROOT"] = "$(location //bridge/mcp:effects_generated)"
        resources.append("//bridge/mcp:effects_generated")
        if target_name == "facade_recipe_source_capture_test":
            resource_env["TIDEPOOL_RECIPE_WORKSPACE"] = "$(location //exomonad/examples/workspace:facade_test_sources)/.exomonad"
            resources.append("//exomonad/examples/workspace:facade_test_sources")
    if package_name == "tidepool-toolchain" and target_name == "declaration_join_worker":
        resource_env["TIDEPOOL_GHC"] = "$(exe toolchains//:ghc)"
        resource_env["TIDEPOOL_JOIN_PROOF_BIN"] = "$(exe //bridge/haskell:declaration_join_consumer)"
        resources.extend(["toolchains//:ghc", "//bridge/haskell:declaration_join_consumer"])
    if package_name == "tidepool-toolchain" and target_name == "prepared_fixture":
        resource_env["TIDEPOOL_PREPARED_FIXTURE_COMPILER"] = "$(exe //tidepool/toolchain:prepared-fixture)"
        resources.append("//tidepool/toolchain:prepared-fixture")
    if package_name == "tidepool-toolchain" and unit:
        resource_env["TIDEPOOL_CATALOG_TEST_PYTHON"] = "$(exe toolchains//:python)"
        resource_env["TIDEPOOL_CATALOG_QUALIFICATION_SCRIPT"] = "$(location //build/package:qualification_script)"
        resources.extend(["toolchains//:python", "//build/package:qualification_script"])
    if package_name == "exomonad-host" and target_name == "exomonad_action_surface":
        resource_env["TIDEPOOL_HASKELL_ACTORS_DIR"] = "$(location //bridge/haskell:facade_embedded_sources)/actors"
    if package_name == "exomonad-node" and unit:
        resource_env["EXOMONAD_INBOX_DIRECTORY_FAULT_LIBRARY"] = "$(location :inbox_directory_fault_shared)"
        resources.append(":inbox_directory_fault_shared")
    if package_name == "exomonad-actor":
        resource_env["TIDEPOOL_HASKELL_ACTORS_DIR"] = "$(location //bridge/haskell:facade_embedded_sources)/actors"
    if package_name == "exomonad-actor" and unit:
        resource_env["TIDEPOOL_JEV_SOURCE_DIR"] = "$(location toolchains//:jev_sources)"
        resources.append("toolchains//:jev_sources")
        resource_env["TIDEPOOL_JEV_WORKSPACE_DIR"] = "$(location //exomonad/examples/workspace:facade_test_sources)/.exomonad"
        resources.append("//exomonad/examples/workspace:facade_test_sources")
    if package_name == "exomonad-worktree" and not unit and target_name == "worktree":
        for variable, name in (
            ("EXOMONAD_BINDING_DIRECTORY_FAULT_LIBRARY", "binding_directory_fault"),
            ("EXOMONAD_JOURNAL_FAULT_LIBRARY", "journal_fault"),
        ):
            resource_env[variable] = "$(location :" + name + "_shared)"
            resources.append(":" + name + "_shared")
    if package_name == "tidepool-protocol":
        resource_env["RUSTFMT"] = "$(exe toolchains//:rustfmt)"
        resources.append("toolchains//:rustfmt")
    if package_name == "exomonad-host":
        resource_env["EXOMONAD_WORKSPACE_GITLINK"] = "$(location //build/rust:workspace_gitlink)"
        resource_env["EXOMONAD_WORKSPACE_GIT_BUNDLE"] = "$(location //build/rust:workspace_git_bundle)"
        resource_env["PATH"] = "$(location toolchains//:exomonad_runtime_tools)/bin"
        resource_env["EXOMONAD_NIX_BIN"] = "$(location toolchains//:exomonad_runtime_tools)/bin/nix"
        env["EXOMONAD_NIX_OFFLINE"] = "1"
        resources.append("//build/rust:workspace_gitlink")
        resources.append("//build/rust:workspace_git_bundle")
        resources.append("toolchains//:exomonad_runtime_tools")
    inputs.resources = sorted(set(resources))
    return inputs


def rooted_runtime_inputs(base):
    inputs = deepcopy(base)
    for key in ("LD_LIBRARY_PATH", "TIDEPOOL_EXTRACT_RUNTIME_LIBRARIES"):
        inputs.resource_env.pop(key, None)
    deployment = "//build/package:compiler_service_deployment"
    inputs.resource_env["TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT"] = "$(location " + deployment + ")/compiler-deployment.json"
    inputs.resource_env["TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"] = "$(location " + deployment + ")/compiler-service-source.bin"
    inputs.resource_env.pop("TIDEPOOL_COMPILER_DEPLOYMENT", None)
    inputs.resources = [resource for resource in inputs.resources if resource not in (
        "//build/package:tidepool_extract_runtime_libraries", "//build/package:compiler_deployment")]
    inputs.resources.append(deployment)
    return inputs


def cold_worker_inputs(base):
    inputs = rooted_runtime_inputs(base)
    inputs.env.update({"TIDEPOOL_TEST_COMPILER_ROTATE_AFTER": "1", "TIDEPOOL_TEST_TRACE_PROFILE": "full"})
    return inputs


def runtime_arguments(inputs: RuntimeInputs):
    lines = []
    if inputs.env:
        lines.append("    env = {")
        lines.extend(f"        {json.dumps(key)}: {json.dumps(value)}," for key, value in sorted(inputs.env.items()))
        lines.append("    },")
    if inputs.resources:
        lines.extend(["    resources = [", render_strings(inputs.resources, 8), "    ],"])
    if inputs.resource_env:
        lines.append("    resource_env = {")
        lines.extend(f"        {json.dumps(key)}: {'None' if value is None else json.dumps(value)}," for key, value in sorted(inputs.resource_env.items()))
        lines.append("    },")
    if inputs.haskell_worker:
        lines.append("    haskell_worker = True,")
    if inputs.companion_executables:
        lines.append("    companion_executables = " + repr(inputs.companion_executables) + ",")
    return "\n".join(lines)


class CompilerOwnership(Enum):
    NONE = "none"
    PORTABLE = "portable"
    ROOTED = "rooted"
    OWNED_ROOTED = "owned-rooted"


class FamilyDisposition(Enum):
    ORDINARY = "ordinary"
    MANUAL = "manual_measurement"
    SUPPORT = "support_process"


@dataclass
class TestFamily:
    compiler: CompilerOwnership
    inputs: RuntimeInputs
    members: dict
    disposition: FamilyDisposition = FamilyDisposition.ORDINARY
    delegated: bool = False
    timeout: int = 600
    case_timeouts: dict[str, int] = field(default_factory=dict)

    def requirement(self):
        caller_paths = {key for key, value in self.inputs.resource_env.items() if value is None}
        if caller_paths and (caller_paths != {"TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT"}
                             or self.disposition != FamilyDisposition.MANUAL):
            raise ValueError("caller workspace paths require their named manual family")
        keys = set(self.inputs.resource_env) | {"TIDEPOOL_TEST_SYSTEMD_RUN", "TIDEPOOL_TEST_SYSTEMCTL"}
        result = {
            "compiler": self.compiler.value,
            "isolation": "delegated" if self.delegated else "process",
            "resource_env": sorted(keys),
            "env": dict(self.inputs.env),
            "disposition": self.disposition.value,
            "members": self.members,
        }
        if self.delegated:
            result["service_slice"] = "tidepool-completion-build.slice"
        if self.case_timeouts:
            result["case_timeouts"] = self.case_timeouts
        return result


FAMILY_BINARIES = {}
FAMILY_BASE_TARGETS = set()
FAMILY_ROSTER = {}
RETIRED_ALIASES = {}
_contract_spec = importlib.util.spec_from_file_location("native_execution_contract", ROOT / "build/rust/execution-contract.py")
_contract_owner = importlib.util.module_from_spec(_contract_spec)
_contract_spec.loader.exec_module(_contract_owner)


def contract_label(binary):
    return binary.removeprefix(":") + "_execution_contract"


def pure_inputs():
    return RuntimeInputs()


def host_inputs(*, browser=False):
    inputs = test_runtime_inputs("exomonad-host", "", unit=True)
    inputs.haskell_worker = True
    inputs.env.update(EXOMONAD_NIX_OFFLINE="1", TIDEPOOL_KEEP_TEST_LOGS="1")
    inputs.resource_env.update({
        "TIDEPOOL_GHC": "$(exe toolchains//:ghc)",
        "TIDEPOOL_TEST_BASH": "$(exe toolchains//:bash)",
        "TIDEPOOL_TEST_SLEEP": "$(exe toolchains//:sleep)",
        "TIDEPOOL_EXTRACT": "$(exe //tidepool/extract-cmd:tidepool-extract)",
        "TIDEPOOL_EXTRACT_WORKER": "$(exe //bridge/haskell:tidepool_extract_bin)",
        "TIDEPOOL_PRELUDE_DIR": "$(location //bridge/haskell:facade_embedded_sources)/lib",
        "TIDEPOOL_HASKELL_ACTORS_DIR": "$(location //bridge/haskell:facade_embedded_sources)/actors",
        "TIDEPOOL_EFFECTS_SOURCE_ROOT": "$(location //bridge/mcp:effects_generated)",
        "TIDEPOOL_RECIPE_WORKSPACE": "$(location //exomonad/examples/workspace:facade_test_sources)/.exomonad",
        "EXOMONAD_PERSONA_SEED": "$(location //exomonad/examples/persona:seed)",
        "EXOMONAD_EMBEDDED_ASSET_ROOT": "$(location //web:dist)/web",
        "EXOMONAD_OFFLINE_RUSTC": "$(exe toolchains//:rustc)",
        "EXOMONAD_OFFLINE_CC": "$(exe toolchains//:cc)",
    })
    inputs.resources.extend([
        "toolchains//:ghc", "toolchains//:test_tools_closure", "toolchains//:rustc", "toolchains//:cc",
        "//bridge/haskell:facade_embedded_sources", "//bridge/mcp:effects_generated",
        "//exomonad/examples/workspace:facade_test_sources", "//web:dist",
    ])
    if browser:
        inputs.resource_env.update({
            "TIDEPOOL_BROWSER_DRIVER": "$(location //build/testing/browser:driver_bundle)/driver.mjs",
            "TIDEPOOL_BROWSER_NODE": "$(exe toolchains//:browser_node)",
            "PLAYWRIGHT_BROWSERS_PATH": "$(location toolchains//:playwright_browsers)",
        })
        inputs.resources.extend(["//build/testing/browser:driver_bundle", "toolchains//:browser_test_closure", "toolchains//:playwright_browsers"])
    return rooted_runtime_inputs(inputs)


def host_pure_inputs():
    return RuntimeInputs(resource_env={
        "TIDEPOOL_TEST_BASH": "$(exe toolchains//:bash)",
        "TIDEPOOL_TEST_SLEEP": "$(exe toolchains//:sleep)",
        "EXOMONAD_WORKSPACE_GITLINK": "$(location //build/rust:workspace_gitlink)",
        "EXOMONAD_WORKSPACE_GIT_BUNDLE": "$(location //build/rust:workspace_git_bundle)",
        "PATH": "$(location toolchains//:exomonad_runtime_tools)/bin",
    }, resources=["toolchains//:test_tools_closure", "toolchains//:exomonad_runtime_tools", "//build/rust:workspace_gitlink", "//build/rust:workspace_git_bundle"])


def unit_families(package, target):
    base = test_runtime_inputs(package, target, unit=True)
    if package == "exomonad-host":
        pure = ["haskell_sources", "model_turn", "operator", "run_map",
                "actor_host::embedded_policy::tests",
                "actor_host::embedded_policy::operation_settlement_tests",
                "actor_host::model_free::tests",
                "actor_host::scripted_three_actor_performance::roster_tests"]
        hosted_modules = [
            'actor_host::agent_spec_tests',
            'actor_host::application_supervisor',
            'actor_host::background_command_example_tests',
            'actor_host::call_timing_tests',
            'actor_host::cell_compile_cost_tests',
            'actor_host::cell_context',
            'actor_host::cell_model',
            'actor_host::coherent_reload_acceptance_tests',
            'actor_host::command_jobs_tests',
            'actor_host::command_test_support',
            'actor_host::commands',
            'actor_host::context_transaction_acceptance_tests',
            'actor_host::context_wire',
            'actor_host::custody_tests',
            'actor_host::deepseek_offline_acceptance',
            'actor_host::display_output',
            'actor_host::documentation_tests',
            'actor_host::effect_vocabulary',
            'actor_host::embedded_agent_spec_tests',
            'actor_host::embedded_captured_unfold_tests',
            'actor_host::embedded_checkpoint_children_survive_later_failure_tests',
            'actor_host::embedded_checkpoint_children_tests',
            'actor_host::embedded_checkpoint_release_tests',
            'actor_host::embedded_command_tests',
            'actor_host::embedded_context',
            'actor_host::embedded_harness',
            'actor_host::embedded_idle_retirement_tests',
            'actor_host::embedded_notification_tests',
            'actor_host::embedded_policy::operation_settlement_tests::installed_owner_tests',
            'actor_host::embedded_pending_compaction_tests',
            'actor_host::embedded_policy::installed_owner_tests',
            'actor_host::embedded_projection',
            'actor_host::embedded_recovery_tests',
            'actor_host::embedded_reflect',
            'actor_host::embedded_reflect_tests',
            'actor_host::embedded_service',
            'actor_host::embedded_shutdown_tests',
            'actor_host::form_output',
            'actor_host::fresh_child_tests',
            'actor_host::host_incarnation',
            'actor_host::hosted_test_context',
            'actor_host::hosted_tools_tests',
            'actor_host::invocation_lifetime_tests',
            'actor_host::jev_recording_reload_tests',
            'actor_host::jev_tests',
            'actor_host::m1_host_tests',
            'actor_host::native_prefix_publication_tests',
            'actor_host::observation_budget_tests',
            'actor_host::operation_identity_oracle',
            'actor_host::operation_observation',
            'actor_host::ordinary_demand_history_tests',
            'actor_host::overlay_resource',
            'actor_host::persona_file_tools_acceptance_tests',
            'actor_host::prepared_display_tests',
            'actor_host::prepared_runtime_acceptance',
            'actor_host::prompt_catalog',
            'actor_host::recipe_checks',
            'actor_host::researcher_acceptance_tests',
            'actor_host::root_declaration_recovery',
            'actor_host::run_auth',
            'actor_host::scaffold_admission_tests',
            'actor_host::scripted_recursive_acceptance',
            'actor_host::scripted_three_actor_performance',
            'actor_host::source_reload_tests',
            'actor_host::startup_context_acceptance_tests',
            'actor_host::startup_persona_acceptance_tests',
            'actor_host::terminal_transfer_tests',
            'actor_host::test_campaign',
            'actor_host::tests',
            'actor_host::workspace_admission_tests',
            'actor_host::workspace_cleanup',
        ]
        # Source inspection usually reads retained files. This history also
        # compiles the candidate through the resident preparation service.
        owned_source_cases = [
            "exomonad::source::tests::coherent_candidate_single_compile_checks_added_deleted_and_warmed_modules",
        ]
        owned_exomonad = ["exomonad::compiler_service", "exomonad::workspace::tests", "exomonad::workspace::source_capture_tests", "exomonad::production_restart_acceptance_tests"]
        measurements = [
            "actor_host::agent_spec_tests::measurements", "actor_host::command_jobs_tests::measurements",
            "actor_host::cell_compile_cost_tests", "actor_host::context_transaction_acceptance_tests::harness_usecase_performance",
            "actor_host::m1_host_tests::cancel_performance", "actor_host::m1_host_tests::eight_actor_performance",
            "actor_host::m1_host_tests::warm_cell_performance", "actor_host::ordinary_demand_history_tests",
            "actor_host::scripted_three_actor_performance",
        ]
        live = ["actor_host::jev_tests::live_tests"]
        support = ["actor_host::embedded_recovery_tests::process_helpers", "exomonad::production_restart_acceptance_tests::process_helpers", "exomonad::host_shutdown::tests::process_helpers"]
        browser = ["actor_host::m1_host_tests::browser_tests"]
        launch_inputs_cases = [
            "actor_host::test_campaign::shared_launch_admission_preserves_selection_and_refuses_lost_history",
            "actor_host::test_campaign::scripted_catalog_creation_carries_host_settings_into_frozen_inputs",
        ]
        launch_inputs = host_pure_inputs()
        launch_inputs.resource_env["EXOMONAD_EMBEDDED_ASSET_ROOT"] = "$(location //web:dist)/web"
        launch_inputs.resources.append("//web:dist")
        latency_cases = [
            "actor_host::m1_host_tests::warm_cell_performance::production_engine_store_display_attribution_smoke_minimal",
            "actor_host::m1_host_tests::warm_cell_performance::production_engine_store_warm_display_cells_50_minimal",
            "actor_host::m1_host_tests::eight_actor_performance::production_engine_store_eight_actors_distinct_cells_minimal",
            "actor_host::m1_host_tests::eight_actor_performance::production_engine_store_eight_actors_sequential_cells_minimal",
        ]
        latency_inputs = host_inputs()
        latency_inputs.env["TIDEPOOL_TEST_TRACE_PROFILE"] = "minimal"
        measurement_inputs = host_inputs()
        measurement_inputs.env["TIDEPOOL_TEST_TRACE_PROFILE"] = "full"
        return {
            "pure": TestFamily(CompilerOwnership.NONE, host_pure_inputs(), {"modules": pure, "exclude_modules": ["actor_host::embedded_policy::operation_settlement_tests::installed_owner_tests"]}),
            "launch_inputs": TestFamily(CompilerOwnership.NONE, launch_inputs, {"exact": launch_inputs_cases}),
            "hosted": TestFamily(CompilerOwnership.OWNED_ROOTED, host_inputs(), {"modules": [*hosted_modules, *owned_exomonad], "exact": owned_source_cases, "exclude_exact": launch_inputs_cases, "exclude_modules": [*measurements, *live, "actor_host::embedded_recovery_tests::process_helpers", "exomonad::production_restart_acceptance_tests::process_helpers", *browser]}, delegated=True,
                case_timeouts={
                    # The rejected candidate and repaired handoff took 266s and 335s
                    # in production, before the separate source preflight. Allow cold
                    # compiler setup and slower profiles for this paired history.
                    "actor_host::documentation_tests::recipe_checks_reject_a_candidate_only_defect_and_accept_its_repair": 1200,
                    # Three real host processes, cold checkpoints and seven native Haskell calls.
                    # The fresh calls and first cold admission alone take over 520s in fast-dev.
                    "exomonad::production_restart_acceptance_tests::outer_host_stop_and_crash_restore_accepted_source_and_selected_account_without_replay": 1200,
                    # Sixteen sequential notebook calls and two HTTP form gates took 629s.
                    "actor_host::scripted_recursive_acceptance::production_shared_worker_isolates_simultaneous_request_owners_and_replay": 1200,
                }),
            "cli": TestFamily(CompilerOwnership.ROOTED, host_inputs(), {"modules": ["exomonad"], "exclude_exact": owned_source_cases, "exclude_modules": [*owned_exomonad, "exomonad::host_shutdown::tests::process_helpers", "exomonad::tests::measurements"]}, delegated=True),
            "browser": TestFamily(CompilerOwnership.OWNED_ROOTED, host_inputs(browser=True), {"modules": browser}, delegated=True, timeout=900),
            "measurements": TestFamily(CompilerOwnership.OWNED_ROOTED, measurement_inputs, {"modules": measurements, "exclude_modules": ["actor_host::scripted_three_actor_performance::roster_tests"], "exclude_exact": latency_cases}, FamilyDisposition.MANUAL, True, 1800),
            "latency_measurements": TestFamily(CompilerOwnership.OWNED_ROOTED, latency_inputs, {"exact": latency_cases}, FamilyDisposition.MANUAL, True, 1800),
            "storage_measurements": TestFamily(CompilerOwnership.NONE, host_pure_inputs(), {"modules": ["exomonad::tests::measurements"]}, FamilyDisposition.MANUAL),
            "live": TestFamily(CompilerOwnership.OWNED_ROOTED, host_inputs(), {"modules": live}, FamilyDisposition.MANUAL, True, 900),
            "process_helpers": TestFamily(CompilerOwnership.ROOTED, host_inputs(), {"modules": support}, FamilyDisposition.SUPPORT, True),
        }
    if package == "tidepool-runtime":
        observer = "session::turn::scaling_tests::cell_request_observer_tests"
        pure = ["failclass", "render", "span_blocking", "session::render", "session::binding_table", observer]
        compiler_free = [
            "session::turn::tests::runtime_classification_refuses_unknown_or_mismatched_deployment_before_worker_body",
            "session::turn::tests::classify_block_empty_items_short_circuits_without_spawning",
            "session::turn::tests::run_turn_does_not_retry_template_after_configured_endpoint_failure",
        ]
        metadata = "session::inspection::tests::qualified_info_and_browse_share_one_checked_target"
        hidden_join = "session::resident::world_cell_test_support::source_hidden_join::paired_join_compiles_source_hidden_checked_bind_in_fresh_worker"
        fresh = "session::resident::exact_recovery_acceptance_tests"
        child = fresh + "::process_helpers"
        fresh_parent = fresh + "::exact_publication_recovery_in_fresh_worker_preserves_originals_checked_shadows_and_raw_retraction_refusal"
        compiler_free.extend(fresh + "::" + case for case in (
            "recovered_owner_validation_checks_the_current_domain_without_minting_scopes",
            "recovered_owner_validation_retains_and_revalidates_the_actual_run_authority",
            "owned_domain_attachment_refuses_foreign_run_and_artifact_directory",
            "initial_public_owner_survives_restart_before_first_cell",
        ))
        active_only = "session::resident::activation_input_tests::world_disposal_history"
        active_inputs = rooted_runtime_inputs(base)
        active_inputs.env.update({"TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES": "0", "TIDEPOOL_TEST_TRACE_PROFILE": "full"})
        world_components = "session::turn::scaling_tests::typed_segment_tests::world_component_controls"
        dependency_work = [
            "session::turn::scaling_tests::checked_cell_retained_policy_reuses_finalized_dependencies",
            "session::turn::tests::empty_checked_context_reuses_immutable_support_and_invalidates_changed_source",
        ]
        world_component_inputs = rooted_runtime_inputs(base)
        world_component_inputs.env["TIDEPOOL_TEST_TRACE_PROFILE"] = "full"
        direct_measurements = "session::turn::scaling_tests::direct_measurements"
        durable_measurements = "session::turn::scaling_tests::durable_measurements"
        packet_replay = "session::turn::compiler_packet_replay"
        durable_inputs = rooted_runtime_inputs(base)
        durable_inputs.resource_env["TIDEPOOL_PERFORMANCE_WORKSPACE_ROOT"] = None
        return {
            "pure": TestFamily(CompilerOwnership.NONE, pure_inputs(), {"modules": pure, "exact": compiler_free}),
            "direct": TestFamily(CompilerOwnership.PORTABLE, base, {"exact": [metadata]}),
            "cold_workers": TestFamily(CompilerOwnership.OWNED_ROOTED, cold_worker_inputs(base), {"exact": [hidden_join]}, delegated=True),
            "owned": TestFamily(CompilerOwnership.OWNED_ROOTED, rooted_runtime_inputs(base), {"modules": ["session", "retained_core_receive_tests", "tests"], "exclude_exact": [*dependency_work, *compiler_free, metadata, hidden_join, fresh_parent], "exclude_modules": ["session::render", "session::binding_table", observer, child, active_only, world_components, direct_measurements, durable_measurements, packet_replay]}, delegated=True),
            "active_only": TestFamily(CompilerOwnership.OWNED_ROOTED, active_inputs, {"modules": [active_only]}, delegated=True),
            "world_component": TestFamily(CompilerOwnership.OWNED_ROOTED, world_component_inputs, {"modules": [world_components], "exact": dependency_work}, delegated=True),
            "direct_measurements": TestFamily(CompilerOwnership.PORTABLE, base, {"modules": [direct_measurements]}, FamilyDisposition.MANUAL),
            "durable_measurements": TestFamily(CompilerOwnership.OWNED_ROOTED, durable_inputs, {"modules": [durable_measurements]}, FamilyDisposition.MANUAL, True),
            "packet_replay": TestFamily(CompilerOwnership.OWNED_ROOTED, rooted_runtime_inputs(base), {"modules": [packet_replay]}, FamilyDisposition.MANUAL),
            "fresh_process": TestFamily(CompilerOwnership.OWNED_ROOTED, cold_worker_inputs(base), {"exact": [fresh_parent]}, delegated=True),
            "process_helpers": TestFamily(CompilerOwnership.OWNED_ROOTED, cold_worker_inputs(base), {"modules": [child]}, FamilyDisposition.SUPPORT, True),
        }
    if package == "exomonad-actor":
        pure = ["after_tool", "call_timing", "capabilities", "descriptor", "identity", "lineage", "mailbox", "model_permissions", "notification", "prompt_catalog", "role", "status_tool", "tool_contract", "typed_request", "wait", "workbench_display", "resident_actor::commands::render::tests"]
        owned = ["agent_spec", "cell_context", "cell_model", "command_jobs", "conversation", "forms", "initial_context", "initial_context_properties", "interactive_session", "jev", "kernel", "local_actor", "mount", "recovery", "request", "request_effect", "request_reply_tool", "resident_actor", "resident_interactive", "resident_tools", "resident_workbench", "runtime_observation", "start", "termination"]
        pure_cases = [
            "resident_actor::command_settlement::tests::terminal_readiness_precedes_capture_and_retains_cleanup_snapshot",
            "resident_actor::command_settlement::tests::settlement_starter_survives_an_already_claimed_owner_notice",
            "recovery::tests::observed_read_leaves_a_live_journal_and_its_torn_tail_untouched",
            "resident_actor::owned_workbench::model_tests::closed_notebook_realm_cleanup_preserves_forward_and_entry_fences",
        ]
        return {
            "pure": TestFamily(CompilerOwnership.NONE, pure_inputs(), {"modules": pure, "exact": pure_cases}),
            "owned": TestFamily(CompilerOwnership.OWNED_ROOTED, rooted_runtime_inputs(base), {"modules": owned, "exclude_exact": pure_cases, "exclude_modules": ["resident_actor::commands::render::tests"]}, delegated=True),
        }
    if package == "tidepool-extract-cmd":
        helper = "process::tests::process_helpers"
        modules = ["daemon", "diagnostics", "endpoint", "frontend", "native_demand", "package_source", "process", "request", "resources", "service", "tests"]
        return {
            "ordinary": TestFamily(CompilerOwnership.NONE, base, {"modules": modules, "exclude_modules": [helper]}),
            "process_helpers": TestFamily(CompilerOwnership.NONE, pure_inputs(), {"modules": [helper]}, FamilyDisposition.SUPPORT),
        }
    if package == "tidepool-handlers":
        live = ["handlers::llm::tests::live_tests", "handlers::jev::tests::live_tests", "handlers::web::tests::live_tests"]
        jit = [
            "tests::test_jit_console_kv_family",
            "handlers::entropy::tests::test_jit_entropy_family",
            "handlers::exec::tests::test_jit_exec_family",
            "handlers::fs::tests::test_jit_fs_repo_root_family",
            "handlers::fs::tests::test_jit_fs_read_glob_tempdir_family",
            "handlers::git::tests::test_jit_git_family",
            "handlers::http::tests::test_jit_http_family",
            "handlers::llm::tests::test_jit_llm_structured_family",
            "handlers::time::tests::test_jit_time_family",
        ]
        return {
            "ordinary": TestFamily(CompilerOwnership.NONE, pure_inputs(), {
                "modules": ["handlers", "tests"], "exclude_modules": live, "exclude_exact": jit,
            }),
            "owned": TestFamily(CompilerOwnership.OWNED_ROOTED, rooted_runtime_inputs(base), {"exact": jit}),
            "live": TestFamily(CompilerOwnership.PORTABLE, base, {"modules": live}, FamilyDisposition.MANUAL),
        }
    if package == "tidepool-codegen":
        manual = "prepared_program::foreign_apply_tests::measurements"
        modules = ["binding_table", "descriptor_bridge", "entry_abi", "execution_cpu", "host_fns", "machine_state", "native_stack", "old_space", "pipeline", "prepared_program", "resource_ledger", "stack_map", "suspension"]
        cpu_measurements = [
            manual + "::execution_cpu_budget_paired_overhead",
            manual + "::execution_cpu_budget_interval_sweep",
        ]
        resume_env, resume_resource = PREPARED_FIXTURE_RESOURCES["Resume"]
        compiler_measurement_inputs = RuntimeInputs(
            resource_env={resume_env: "$(location " + resume_resource + ")"},
            resources=[resume_resource],
        )
        return {
            "ordinary": TestFamily(CompilerOwnership.NONE, base, {"modules": modules, "exclude_modules": [manual]}),
            "measurements": TestFamily(CompilerOwnership.NONE, compiler_measurement_inputs,
                {"modules": [manual], "exclude_exact": cpu_measurements}, FamilyDisposition.MANUAL),
            "cpu_measurements": TestFamily(CompilerOwnership.NONE, pure_inputs(),
                {"exact": cpu_measurements}, FamilyDisposition.MANUAL),
        }
    if package == "exomonad-node":
        manual = ["host_command::tests::measurements", "command_resources::tests::measurements"]
        modules = ["copy_admission", "host_command", "inbox", "mount_namespace", "network", "process_boundary", "process_supervisor", "systemd_slice", "tmux", "command_resources"]
        helpers = ["systemd_slice::run_resources::tests::process_helpers"]
        return {
            "ordinary": TestFamily(CompilerOwnership.NONE, base, {"modules": modules, "exclude_modules": manual + helpers}),
            "process_helpers": TestFamily(CompilerOwnership.NONE, base, {"modules": helpers}, FamilyDisposition.SUPPORT),
            "measurements": TestFamily(CompilerOwnership.NONE, base, {"modules": manual}, FamilyDisposition.MANUAL),
        }
    if package == "tidepool-testing":
        return {"ordinary": TestFamily(CompilerOwnership.NONE, pure_inputs(), {"all": True})}
    if package == "tidepool-toolchain":
        owned_modules = [
            "activation_preview", "artifact_inventory", "artifacts", "cache", "cell_plan",
            "certified_products", "checked_cell", "compile_input", "compiler_world", "host_work",
            "declaration_context", "declaration_join", "diag", "digest", "exact_context",
            "execution_source", "failclass", "module_candidates", "owned_input_arena", "paths",
            "prepared_artifact", "recovery_artifacts", "source_bundle", "timing", "toolchain",
            "turn_observations",
        ]
        helpers = [
            "module_candidates::fixture_packets::process_helpers",
            "module_candidates::fixture_packets::codec",
            "recovery_artifacts::tests::process_helpers",
        ]
        manual = [
            "certified_products::tests::measurements", "recovery_artifacts::tests::measurements",
            "module_candidates::codec_measurement", "module_candidates::tests::retained_diagnostics",
            "checked_cell::tests::external_vectors",
        ]
        packet_helpers = "module_candidates::fixture_packets::packet_helpers"
        packet_inputs = RuntimeInputs(
            env={"TIDEPOOL_KEEP_TEST_LOGS": "1"},
            resource_env={key: value for key, value in rooted_runtime_inputs(base).resource_env.items()
                          if key in {"TIDEPOOL_EXTRACT", "TIDEPOOL_EXTRACT_WORKER", "TIDEPOOL_PRELUDE_DIR", "TIDEPOOL_COMPILER_SERVICE_DEPLOYMENT", "TIDEPOOL_COMPILER_SERVICE_SOURCE_CONFIG"}},
            resources=["//build/package:compiler_service_deployment", "//bridge/haskell:facade_embedded_sources"],
            haskell_worker=True,
        )
        activation_renderer_cases = ["artifacts::module_product_tests::activation_renderer_preserves_ordinary_input_group_issuers"]
        compiler_free_modules = ["declaration_context::type_import_properties"]
        compiler_free = [
            "artifacts::typed_site_tests::observed_compiler_cannot_compile_without_configured_deployment",
            "artifacts::typed_site_tests::safe_refusal_rederives_producer_and_build_products_identity",
        ]
        source_boot_case = "module_candidates::tests::real_worker_source_boot_products_reuse_and_refuse_changed_boot"
        source_boot_inputs = cold_worker_inputs(base)
        source_boot_resources = "//bridge/haskell:source_boot_cache_fixtures"
        source_boot_inputs.resource_env["TIDEPOOL_SOURCE_BOOT_FIXTURES"] = "$(location " + source_boot_resources + ")"
        source_boot_inputs.resources.append(source_boot_resources)
        activation_renderer_inputs = rooted_runtime_inputs(base)
        activation_renderer_inputs.resource_env.update({
            "TIDEPOOL_EFFECTS_SOURCE_ROOT": "$(location //bridge/mcp:effects_generated)",
            "TIDEPOOL_HASKELL_ACTORS_DIR": "$(location //bridge/haskell:facade_embedded_sources)/actors",
        })
        activation_renderer_inputs.resources.append("//bridge/mcp:effects_generated")
        active_only = "artifacts::world_value_selection_tests::active_only"
        active_inputs = rooted_runtime_inputs(base)
        active_inputs.env["TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES"] = "0"
        world_growth = "artifacts::module_product_tests::captured_growth_measurements"
        return {
            "pure": TestFamily(CompilerOwnership.NONE, pure_inputs(), {"modules": compiler_free_modules, "exact": compiler_free}),
            "owned": TestFamily(CompilerOwnership.OWNED_ROOTED, rooted_runtime_inputs(base),
                                {"modules": owned_modules, "exclude_exact": [*activation_renderer_cases, *compiler_free, source_boot_case], "exclude_modules": [*helpers, *manual, *compiler_free_modules, active_only, packet_helpers, world_growth]}),
            "cold_workers": TestFamily(CompilerOwnership.OWNED_ROOTED, source_boot_inputs, {"exact": [source_boot_case]}),
            "world_growth_measurements": TestFamily(CompilerOwnership.OWNED_ROOTED, rooted_runtime_inputs(base),
                {"modules": [world_growth]}, FamilyDisposition.MANUAL),
            "activation_renderer": TestFamily(CompilerOwnership.OWNED_ROOTED, activation_renderer_inputs,
                                               {"exact": activation_renderer_cases}),
            "active_only": TestFamily(CompilerOwnership.OWNED_ROOTED, active_inputs, {"modules": [active_only]}),
            "process_helpers": TestFamily(CompilerOwnership.NONE, pure_inputs(), {"modules": helpers}, FamilyDisposition.SUPPORT),
            "packet_helpers": TestFamily(CompilerOwnership.OWNED_ROOTED, packet_inputs, {"modules": [packet_helpers]}, FamilyDisposition.SUPPORT),
            "retained_diagnostics": TestFamily(CompilerOwnership.NONE, pure_inputs(), {"modules": manual}, FamilyDisposition.MANUAL),
        }
    compiler = CompilerOwnership.PORTABLE if base.haskell_worker else CompilerOwnership.NONE
    return {"ordinary": TestFamily(compiler, base, {"all": True})}


def family_contract(binary, families):
    return {"schema": 1, "binary": binary,
            "families": {name: family.requirement() for name, family in families.items()}}


def register_families(package, directory, binary, families):
    label = "//" + directory + binary
    if label in FAMILY_BINARIES:
        raise SystemExit(f"duplicate test family owner: {label}")
    FAMILY_BINARIES[label] = (package, directory, binary, families)
    return label


def execution_family_arguments(binary, family_name, family):
    return "\n".join([
        "    execution_contract = " + json.dumps(":" + contract_label(binary)) + ",",
        "    execution_family = " + json.dumps(family_name) + ",",
        runtime_arguments(RuntimeInputs(resource_env=family.inputs.resource_env, resources=sorted(set(family.inputs.resources)), haskell_worker=family.inputs.haskell_worker, companion_executables=family.inputs.companion_executables)),
    ])


def unit_execution_setup(package, directory, binary, target):
    families = unit_families(package, target)
    label = register_families(package, directory, binary, families)
    shared = package in {"exomonad-host", "tidepool-runtime", "exomonad-actor"}
    if shared:
        return ""
    FAMILY_BASE_TARGETS.add((label, target))
    if len(families) != 1:
        return "    execution_contract = " + json.dumps(":" + contract_label(binary)) + ","
    family_name, family = next(iter(families.items()))
    return execution_family_arguments(binary, family_name, family)


def homogeneous_execution_setup(package, directory, binary, target, *, execution_target, unit=False):
    if package == "exomonad-host" and target == "host_protocol_acceptance":
        inputs = RuntimeInputs(resource_env={
            "EXOMONAD_TEST_RUNTIME_BUNDLE": "$(location //build/package:local_runtime)",
            "EXOMONAD_PERSONA_SEED": "$(location //exomonad/examples/persona:seed)",
            "TIDEPOOL_JEV_SOURCE_DIR": "$(location toolchains//:jev_sources)",
        }, resources=["//build/package:local_runtime", "//exomonad/examples/persona:seed", "toolchains//:jev_sources"])
        # Public init owns a 420s startup budget. Leave time for the bounded
        # 240s history and public stop before the runner's runaway safeguard.
        family = TestFamily(CompilerOwnership.NONE, inputs, {"all": True}, delegated=True, timeout=900)
        label = register_families(package, directory, binary, {"ordinary": family})
        FAMILY_BASE_TARGETS.add((label, execution_target))
        return execution_family_arguments(binary, "ordinary", family) + f"\n    jobs = 1,\n    timeout = {family.timeout},\n    test_rule_timeout_ms = {14_400_000},"
    inputs = test_runtime_inputs(package, target, unit=unit)
    compiler = CompilerOwnership.PORTABLE if inputs.haskell_worker else CompilerOwnership.NONE
    if (package, target) in {
        ("exomonad-actor", "actor"),
        ("exomonad-host", "exomonad_action_surface"),
        ("tidepool-runtime", "session"),
    }:
        compiler = CompilerOwnership.OWNED_ROOTED
        inputs = rooted_runtime_inputs(inputs)
    if package == "exomonad-host" and target == "exomonad_workspace_check":
        compiler = CompilerOwnership.ROOTED
        inputs = rooted_runtime_inputs(inputs)
    if package == "tidepool-mcp" and target == "mcp":
        surface = RuntimeInputs(
            resource_env={
                "TIDEPOOL_EFFECTS_SOURCE_ROOT": "$(location :effects_generated)",
                "TIDEPOOL_PROTOCOL_HASKELL_ROOT": "$(location //bridge/protocol:generated)/bridge/haskell/lib",
                "TIDEPOOL_PRELUDE_DIR": "$(location //bridge/haskell:facade_embedded_sources)/lib",
                "TIDEPOOL_HASKELL_ACTORS_DIR": "$(location //bridge/haskell:facade_embedded_sources)/actors",
                "TIDEPOOL_GENERATED_SURFACE_FIXTURES": "$(location :generated_surface_fixtures)",
                "TIDEPOOL_GHC": "$(exe toolchains//:ghc)",
            },
            resources=[":effects_generated", "//bridge/protocol:generated", "//bridge/haskell:facade_embedded_sources", ":generated_surface_fixtures"],
        )
        families = {
            "ordinary": TestFamily(CompilerOwnership.NONE, surface, {"modules": [
                "effect_roster_sentinel", "generated_surface_contracts", "pragma_set_consistency",
                "protocol_goldens", "protocol_schema_equivalence",
            ]}),
            "owned": TestFamily(CompilerOwnership.OWNED_ROOTED, rooted_runtime_inputs(inputs), {
                "modules": ["repro_print_unresolved", "selected_effects"],
            }),
        }
        label = register_families(package, directory, binary, families)
        FAMILY_BASE_TARGETS.add((label, execution_target))
        return "    execution_contract = " + json.dumps(":" + contract_label(binary)) + ","
    if package == "tidepool-extract-cmd" and target == "daemon_integration":
        rooted = rooted_runtime_inputs(inputs)
        families = {
            "portable": TestFamily(CompilerOwnership.PORTABLE, inputs, {"root_module": True}),
            "pure": TestFamily(CompilerOwnership.NONE, pure_inputs(), {"modules": ["native_fairness", "compiler_inputs"], "exclude_modules": ["native_fairness::measurements"]}),
            "measurements": TestFamily(CompilerOwnership.ROOTED, rooted, {"modules": ["native_fairness::measurements"]}, FamilyDisposition.MANUAL),
            "rooted": TestFamily(CompilerOwnership.ROOTED, rooted, {"modules": ["rooted_controls"], "exclude_modules": ["rooted_controls::process_helpers"]}),
            "process_helpers": TestFamily(CompilerOwnership.ROOTED, rooted, {"modules": ["rooted_controls::process_helpers"]}, FamilyDisposition.SUPPORT),
        }
        label = register_families(package, directory, binary, families)
        FAMILY_BASE_TARGETS.add((label, execution_target))
        return "    execution_contract = " + json.dumps(":" + contract_label(binary)) + ","
    if package == "tidepool-extract-cmd" and target == "build_products_frontend":
        families = {
            "ordinary": TestFamily(CompilerOwnership.NONE, inputs, {"root_module": True}),
            "process_helpers": TestFamily(CompilerOwnership.NONE, inputs, {"modules": ["process_helpers"]}, FamilyDisposition.SUPPORT),
        }
        label = register_families(package, directory, binary, families)
        FAMILY_BASE_TARGETS.add((label, execution_target))
        return "    execution_contract = " + json.dumps(":" + contract_label(binary)) + ","
    if package == "exomonad-node" and target == "overlay_rotation":
        families = {
            "ordinary": TestFamily(CompilerOwnership.NONE, inputs, {"root_module": True}),
            "delegated": TestFamily(CompilerOwnership.NONE, inputs, {"modules": ["delegated_tests"]}, delegated=True),
            "measurements": TestFamily(CompilerOwnership.NONE, inputs, {"modules": ["measurements"]}, FamilyDisposition.MANUAL),
        }
        label = register_families(package, directory, binary, families)
        FAMILY_BASE_TARGETS.add((label, execution_target))
        return "    execution_contract = " + json.dumps(":" + contract_label(binary)) + ","
    family = TestFamily(compiler, inputs, {"all": True},
                        FamilyDisposition.MANUAL if package == "tidepool-extract-cmd" and target == "retained_fingerprint" else FamilyDisposition.ORDINARY,
                        package == "exomonad-node" and target == "command_resources")
    families = {"ordinary": family}
    label = register_families(package, directory, binary, families)
    FAMILY_BASE_TARGETS.add((label, execution_target))
    return execution_family_arguments(binary, "ordinary", family)


def test_family_rules(package, directory):
    rules = []
    for label, (_package, _directory, binary, families) in sorted(FAMILY_BINARIES.items()):
        if _package != package:
            continue
        contract = _contract_owner.validate_contract(family_contract(label, families))
        if binary.removeprefix(":").endswith("_unit_tests"):
            guard_name = binary.removeprefix(":") + "_all"
            guard_args = (execution_family_arguments(binary, *next(iter(families.items())))
                          if len(families) == 1 else "    execution_contract = " + json.dumps(":" + contract_label(binary)) + ",")
            rules.append("\n".join([
                "tidepool_rust_test_cases(", "    name = " + json.dumps(guard_name) + ",",
                "    binary = " + json.dumps(binary) + ",", guard_args,
                "    jobs = 1,", "    timeout = 600,", '    visibility = ["PUBLIC"],', ")", "",
            ]))
        rules.append("\n".join([
            "test_execution_contract(", "    name = " + json.dumps(contract_label(binary)) + ",",
            "    requirements_json = " + json.dumps(json.dumps(contract, sort_keys=True)) + ",",
            '    visibility = ["PUBLIC"],', ")", "",
        ]))
        targets = {}
        for family_name, family in families.items():
            target = binary.removeprefix(":").removesuffix("_binary").removesuffix("_unit_tests") + "_" + family_name + "_tests"
            if len(families) == 1 and any(key[0] == label for key in FAMILY_BASE_TARGETS):
                target = next(key[1] for key in FAMILY_BASE_TARGETS if key[0] == label)
            else:
                rules.append("\n".join([
                    "tidepool_rust_test_cases(", "    name = " + json.dumps(target) + ",",
                    "    binary = " + json.dumps(binary) + ",", execution_family_arguments(binary, family_name, family),
                    "    jobs = 1,", "    timeout = " + str(family.timeout) + ",",
                    f"    test_rule_timeout_ms = {14_400_000},", '    visibility = ["PUBLIC"],', ")", "",
                ]))
            targets[family_name] = {"target": "//" + directory + ":" + target, "disposition": family.disposition.value}
        aliases = {}
        for alias, settings in ALIASES.get(label, {}).items():
            choices = {name for name, family in contract["families"].items()
                       if all(_contract_owner.family_matches(family, test) for test in settings)}
            if len(choices) != 1:
                owners = {name for name, family in contract["families"].items()
                          if any(_contract_owner.family_matches(family, test) for test in settings)}
                RETIRED_ALIASES["//" + directory + ":" + alias] = sorted(
                    targets[name]["target"] for name in owners
                    if families[name].disposition != FamilyDisposition.SUPPORT)
                continue
            family_name = next(iter(choices))
            family = families[family_name]
            options = {"exact_tests": settings, "expected_count": len(settings), "jobs": 1, "timeout": family.timeout, "test_rule_timeout_ms": 14_400_000}
            rules.append("\n".join([
                "tidepool_rust_test_cases(", "    name = " + json.dumps(alias) + ",",
                "    binary = " + json.dumps(binary) + ",", execution_family_arguments(binary, family_name, family),
                *("    " + key + " = " + repr(value) + "," for key, value in options.items()),
                '    visibility = ["PUBLIC"],', ")", "",
            ]))
            aliases["//" + directory + ":" + alias] = {"family": family_name, "tests": settings}
        FAMILY_ROSTER[label] = {"contract": contract, "targets": targets, "aliases": aliases}
    return rules


def integration_binary_compile_env(package, source_map):
    """Project literal Cargo executable inputs from their emitted binary owners."""
    requested = set()
    for source in source_map:
        if source.endswith(".rs") and not source.startswith(("//", ":", "root//", "toolchains//")):
            contents = (ROOT / package_dir(package) / source).read_text()
            requested.update(re.findall(
                r'\b(?:option_)?env!\s*\(\s*"CARGO_BIN_EXE_([^\"]+)"', contents,
            ))
    environment = {}
    binaries = NATIVE_TARGETS[package["name"]]["binaries"]
    for binary in sorted(requested):
        if binary not in binaries:
            raise SystemExit(f"Cargo executable input {binary!r} has no binary owner in {package['name']}")
        environment["CARGO_BIN_EXE_" + binary] = "$(location " + binaries[binary]["build"] + ")"
    return environment


def render_rule(rule, name, target, package, deps, named, extra="", features=(), test_target=False):
    crate_root = target["src_path"]
    src_root = pathlib.Path(crate_root).relative_to(ROOT).as_posix()
    target_edition = next(t["edition"] for t in package["targets"] if t["src_path"] == crate_root)
    source_group = name + "_sources"
    lines = [
        "rust_filegroup(",
        "    name = " + json.dumps(source_group) + ",",
        "    mapped_srcs = {",
    ]
    source_map = source_inputs(
        package, target, features,
        test_target=test_target or rule in ("tidepool_rust_test", "tidepool_rust_isolated_test"),
    )
    if rule == "tidepool_rust_isolated_test" and "test" in target["kind"]:
        compile_env = integration_binary_compile_env(package, source_map)
        if compile_env:
            extra += "\n    compile_env = " + json.dumps(compile_env, sort_keys=True) + ","
    CURRENT_QUALIFICATION_SOURCES.update(source for source in source_map if not source.startswith(("//", ":", "root//", "toolchains//")))
    lines.extend(
        "        " + json.dumps(source) + ": " + json.dumps(mapped) + ","
        for source, mapped in source_map.items()
    )
    lines.extend([
        "    },",
        '    visibility = ["PUBLIC"],',
        ")",
        "",
        rule + "(",
        "    name = " + json.dumps(name) + ",",
        "    package_name = " + json.dumps(package["name"]) + ",",
        "    package_dir = " + json.dumps(CURRENT_DIR) + ",",
        "    version = " + json.dumps(package["version"]) + ",",
        "    crate_root = " + json.dumps(src_root) + ",",
        '    edition = "' + target_edition + '",',
        "    srcs_filegroup = " + json.dumps(":" + source_group) + ",",
    ])
    if deps:
        lines.extend(["    deps = [", render_strings(deps, 8), "    ],"])
    if named:
        lines.append("    named_deps = {")
        lines.extend("        " + json.dumps(key) + ": " + json.dumps(label) + "," for key, label in named.items())
        lines.append("    },")
    if features:
        lines.extend(["    features = [", render_strings(features, 8), "    ],"])
    if test_target or rule in ("tidepool_rust_test", "tidepool_rust_isolated_test"):
        modules = {src_root}
        fixtures = set()
        if "lib" in target["kind"] or "proc-macro" in target["kind"]:
            modules.update(TEST_ONLY_MODULES.get(package["name"], ()))
            fixtures.update(TEST_ONLY_FIXTURES.get(package["name"], ()))
            if package["name"] == "tidepool-codegen":
                modules.update(CURRENT_DIR + "/src/prepared_program/" + filename
                               for filename in CODEGEN_TEST_ONLY_SOURCES)
        elif "test" in target["kind"]:
            graph, unknown = integration_target_sources([target])
            if unknown:
                raise SystemExit(f"unresolved integration modules for {package['name']}:{target['name']}")
            modules.update(source.relative_to(ROOT).as_posix() for source in graph)
        lines.extend(["    required_test_modules = [", render_strings(sorted(modules), 8), "    ],"])
        if fixtures:
            lines.extend(["    test_fixtures = [", render_strings(sorted(fixtures), 8), "    ],"])
    if extra:
        lines.append(extra)
    lines.extend(['    visibility = ["PUBLIC"],', ")", ""])
    return "\n".join(lines)


def compile_fail_cases(package, library):
    directory = pathlib.Path(package["manifest_path"]).parent
    extra_dependencies = {
        'recovery_record_is_not_certified_product': (),
        'certified_product_has_no_digest_admission': (),
        'canonical_digest_is_not_source_admission': (),
        'source_admission_issuer_is_private': (),
        'original_draft_is_private': (),
        "retained_context_is_not_completed_execution": (),
        "original_execution_census_is_private": (),
        "native_group_issuer_is_not_artifact": (),
        "native_group_issuer_fields_are_private": (),
        "display_requires_completed_original": (),
        "type_interfaces_cannot_issue_completion": (),
        "retained_context_is_not_selected_type_interfaces": (),
        "generic_request_has_no_world_primary_advance": (),
        "frozen_execution_rejects_raw_write_selection": (),
        "frozen_execution_rejects_recovered_compiler_context": ("tidepool-toolchain",),
        "compiler_cell_requires_settled": (),
        "compiler_cell_program_requires_runtime_settlement": (),
        "compiler_renderer_requires_settled": (),
        "compiler_settled_consumed_once": (),
        "compiler_settled_no_reassociation": (),
        "machine_lease_double_borrow": (),
        "root_borrow_release": ("tidepool-codegen",),
        "request_receiver_from_root": ("frunk", "tidepool-codegen", "tidepool-mcp"),
        "root_borrow_collection": ("tidepool-codegen",),
        "managed_node_cross_builder": ("tidepool-codegen", "tidepool-repr"),
        "managed_node_consumed": ("tidepool-codegen",),
        "prepared_install_consumes_pending": (),
        "prepared_install_crossed_image": ("frunk", "tidepool-mcp"),
    }
    rules = []
    for source in sorted((directory / "tests/compile_fail").glob("*.rs")):
        if source.stem not in extra_dependencies:
            raise SystemExit(f"unregistered native compile-fail contract {source}")
        expected = source.with_suffix(".stderr")
        control = directory / "tests/compile_pass" / source.name
        if not expected.is_file() or not control.is_file():
            raise SystemExit(f"native compile-fail contract needs pinned diagnostic and valid control: {source}")
        dependencies = {library["name"].replace("-", "_"): ":" + library["name"]}
        for name in extra_dependencies[source.stem]:
            declaration = next(dep for dep in package["dependencies"] if dep["name"] == name)
            dependencies[name.replace("-", "_")] = dependency_label(
                declaration, linux_dependency(package, declaration))
        lines = ["rust_compile_fail(", f'    name = "compile_fail_{source.stem}",']
        for key, path in (("source", source), ("control", control), ("expected", expected)):
            lines.append(f"    {key} = {json.dumps(path.relative_to(directory).as_posix())},")
        lines.append("    dependencies = {")
        lines.extend(f"        {json.dumps(alias)}: {json.dumps(label)},"
                     for alias, label in sorted(dependencies.items()))
        lines.extend(["    },", '    visibility = ["PUBLIC"],', ")", ""])
        rules.append("\n".join(lines))
    return "\n".join(rules)


















# These actual World/capture cases need a resident compiler both in their
# maintained cohorts and when selected directly through `just test-lib`.

















header = '''# @generated by scripts/buck2-first-party.py from Cargo metadata.
load("//build/rust:defs.bzl", "tidepool_rust_binary", "tidepool_rust_library", "tidepool_rust_test", "tidepool_rust_isolated_test", "tidepool_rust_test_cases")
load("//build/rust:execution_contract.bzl", "test_execution_contract")
load("@prelude//:rules.bzl", "cxx_library", "export_file", "filegroup")
load("@prelude//rust:sources.bzl", "rust_filegroup")
'''

outputs = {}
NATIVE_TARGETS = {}
for package_name, package in local.items():
    if package_name not in selected:
        continue
    CURRENT_DIR = package_dir(package)
    CURRENT_QUALIFICATION_SOURCES = {"Cargo.toml", "BUCK"}
    package_features, enabled_dependencies, forwarded_features = feature_plan(package)
    has_custom_build = any("custom-build" in target["kind"] for target in package["targets"])
    if has_custom_build and package_name not in {"tidepool-codegen", "tidepool", "exomonad-host"}:
        raise SystemExit(f"{package_name} has a build.rs target; add a native Buck action before selecting it")
    rules = [header]
    if package_name in {"tidepool-protocol", "tidepool-mcp"}:
        rules.append('load("//build/protocol:defs.bzl", "protocol_generated"' +
                     (', "protocol_snapshots_check"' if package_name == "tidepool-protocol" else "") + ')\n')
    if package_name == "tidepool-protocol":
        rules.append('load("//build/rust:source_snapshot.bzl", "native_source_snapshot")\n')
    if package_name == "tidepool-codegen":
        rules.append('load("//build/rust:codegen-md5.bzl", "tidepool_codegen_md5")\n')
    if package_name == "exomonad-node":
        rules.append("""tidepool_rust_binary(
    name = "view_helper_fixture",
    package_name = "exomonad-host",
    package_dir = "exomonad/host",
    version = """ + json.dumps(package["version"]) + """,
    crate_root = "exomonad/host/src/bin/exomonad-view-helper.rs",
    edition = "2021",
    srcs_filegroup = "//exomonad/host:exomonad-view-helper_sources",
    deps = [":exomonad_node"],
    visibility = ["PUBLIC"],
)
""")
    if package_name == "tidepool-toolchain":
        rules.append('load("//build/rust:executable_resource.bzl", "runtime_executable")\n')
    if package_name in ("tidepool-runtime", "tidepool-toolchain"):
        rules.append('load("//build/rust:compile_fail.bzl", "rust_compile_fail")\n')
    if package_name in {"tidepool", "exomonad-host"}:
        rules.append('''load("//build/rust:buildscript.bzl", "tidepool_buildscript_run")
load("//build/rust:facade_build_inputs.bzl", "{source_inputs_rule}")
'''.replace("{source_inputs_rule}", "exomonad_host_build_inputs" if package_name == "exomonad-host" else "tidepool_facade_build_inputs"))
    normal_deps, normal_named = dependency_sets(package, enabled_dependencies, forwarded_features)
    dev_deps, dev_named = dependency_sets(package, enabled_dependencies, forwarded_features, include_dev=True)
    unit_deps, unit_named = dev_deps, dev_named
    if package_name == "exomonad-host":
        unit_deps, unit_named = dependency_sets(
            package, enabled_dependencies, forwarded_features, include_dev=True
        )
    if package_name == "exomonad-actor":
        unit_deps, unit_named = dependency_sets(
            package, enabled_dependencies, forwarded_features, include_dev=True
        )
    if package_name == "tidepool-runtime":
        # Compile-fail actions use declared rustc inputs instead of trybuild Cargo.
        unit_package = dict(package)
        unit_package["dependencies"] = [
            dependency for dependency in package["dependencies"]
            if not (dependency["kind"] == "dev" and dependency["name"] == "trybuild")
        ]
        unit_deps, unit_named = dependency_sets(
            unit_package, enabled_dependencies, forwarded_features, include_dev=True
        )
    if package_name == "tidepool-codegen":
        for named_dependencies in (normal_named, dev_named, unit_named):
            named_dependencies["prepared_md5_native"] = ":prepared_md5_native"
    targets = package["targets"]
    if package_name in {"tidepool", "exomonad-host"}:
        rules.append("""export_file(
    name = "{manifest_name}",
    src = "Cargo.toml",
    visibility = ["PUBLIC"],
)
""".replace("{manifest_name}", "host_cargo_manifest" if package_name == "exomonad-host" else "facade_cargo_manifest"))
        build_targets = [target for target in targets if "custom-build" in target["kind"]]
        if len(build_targets) != 1:
            raise SystemExit("facade requires exactly one Cargo build.rs target")
        build_package = dict(package)
        build_package["dependencies"] = [
            dependency for dependency in package["dependencies"] if dependency["kind"] == "build"
        ]
        build_deps, build_named = dependency_sets(
            build_package, enabled_dependencies, forwarded_features, include_build=True
        )
        rules.append(render_rule(
            "tidepool_rust_binary", "tidepool_build_script", build_targets[0],
            package, build_deps, build_named,
        ))
        source_rule = "exomonad_host_build_inputs" if package_name == "exomonad-host" else "tidepool_facade_build_inputs"
        source_args = ('    workspace_gitlink = "//build/rust:workspace_gitlink",\n'
                       '    workspace_sources = "//exomonad/examples/workspace:facade_scaffold_sources",\n'
                       if package_name == "exomonad-host" else "")
        haskell_sources = "facade_embedded_sources" if package_name == "exomonad-host" else "stdlib_embedded_sources"
        rules.append(source_rule + '''(
    name = "tidepool_build_source_tree",
    cargo_manifest = "Cargo.toml",
    haskell_sources = "//bridge/haskell:''' + haskell_sources + '''",
''' + source_args + ''')

tidepool_buildscript_run(
    name = "tidepool_build_script_run",
    first_party = True,
    package_name = "''' + package_name + '''",
    version = "''' + package["version"] + '''",
    buildscript_rule = ":tidepool_build_script",
    manifest_dir = ":tidepool_build_source_tree",
    env = {
        "TIDEPOOL_BUILD_SOURCE_ROOT": ".",
        "TIDEPOOL_EMBED_HASKELL": "1",
    },
)
''')
    NATIVE_TARGETS[package_name] = {"directory": CURRENT_DIR, "libraries": {}, "binaries": {}, "integration": {}}
    libraries = [target for target in targets if "lib" in target["kind"] or "proc-macro" in target["kind"]]
    binaries = [target for target in targets if "bin" in target["kind"]]
    tests = [target for target in targets if "test" in target["kind"]]
    for target in libraries:
        extra = "    proc_macro = True," if "proc-macro" in target["kind"] else ""
        if package_name in {"tidepool", "exomonad-host"}:
            extra = '    env = {"OUT_DIR": "$(location :tidepool_build_script_run[out_dir])"},'
        rule = render_rule("tidepool_rust_library", target["name"], target, package, normal_deps, normal_named, extra, features=package_features)
        rules.append(rule)
        NATIVE_TARGETS[package_name]["libraries"][target["name"]] = {"build": "//" + CURRENT_DIR + ":" + target["name"]}
    if package_name == "tidepool-codegen":
        rules.append("tidepool_codegen_md5()\n")
    for target in binaries:
        deps = normal_deps + ([":" + libraries[0]["name"]] if libraries else [])
        binary_name = target["name"] + "_bin" if libraries and target["name"] == libraries[0]["name"] else GENERATED_BIN_NAMES.get(target["name"], target["name"])
        extra = ""
        if package_name in {"tidepool", "exomonad-host"}:
            extra = '    env = {"OUT_DIR": "$(location :tidepool_build_script_run[out_dir])"},'
        rules.append(render_rule("tidepool_rust_binary", binary_name, target, package, deps, normal_named, extra, features=package_features))
        NATIVE_TARGETS[package_name]["binaries"][target["name"]] = {"build": "//" + CURRENT_DIR + ":" + binary_name}
    for target in binaries:
        if not target.get("test", True):
            continue
        binary_name = target["name"] + "_bin" if libraries and target["name"] == libraries[0]["name"] else GENERATED_BIN_NAMES.get(target["name"], target["name"])
        deps = dev_deps + ([":" + libraries[0]["name"]] if libraries else [])
        extra = homogeneous_execution_setup(package_name, CURRENT_DIR, ":" + binary_name + "_unit_tests_binary", target["name"], execution_target=binary_name + "_unit_tests")
        if package_name in {"tidepool", "exomonad-host"}:
            extra += '\n    compile_env = {"OUT_DIR": "$(location :tidepool_build_script_run[out_dir])"},'
        rules.append(render_rule("tidepool_rust_isolated_test", binary_name + "_unit_tests", target, package, deps, dev_named, extra, features=package_features, test_target=True))
        NATIVE_TARGETS[package_name]["binaries"][target["name"]].update({"test_build": "//" + CURRENT_DIR + ":" + binary_name + "_unit_tests_binary", "test": "//" + CURRENT_DIR + ":" + binary_name + "_unit_tests"})
    rules.append(generated_producer_rules(package_name))
    if libraries and libraries[0].get("test", True):
        library = libraries[0]
        unit_target = dict(library)
        unit_target["name"] = library["name"] + "_unit_tests"
        unit_rule = "tidepool_rust_isolated_test"
        unit_extra = ""
        shared = package_name in {"exomonad-host", "tidepool-runtime", "exomonad-actor"}
        binary = ":" + unit_target["name"] + ("" if shared else "_binary")
        unit_extra = unit_execution_setup(package_name, CURRENT_DIR, binary, unit_target["name"])
        if package_name == "tidepool":
            unit_extra += '\n    compile_env = {"OUT_DIR": "$(location :tidepool_build_script_run[out_dir])"},'
        if package_name == "exomonad-host":
            unit_rule = "tidepool_rust_binary"
            unit_extra = '''    env = {"OUT_DIR": "$(location :tidepool_build_script_run[out_dir])"},
    rustc_flags = ["--test"],'''
        if package_name in {"tidepool-runtime", "exomonad-actor"}:
            unit_rule = "tidepool_rust_binary"
            unit_extra = '    rustc_flags = ["--test"],'
        rules.append(render_rule(unit_rule, unit_target["name"], unit_target, package, unit_deps, unit_named, unit_extra, features=package_features, test_target=True))
        NATIVE_TARGETS[package_name]["libraries"][library["name"]].update({"test_build": "//" + CURRENT_DIR + ":" + unit_target["name"] + ("" if shared else "_binary"), "test": "//" + CURRENT_DIR + ":" + unit_target["name"] + ("_all" if shared else "")})
        if package_name == "tidepool-toolchain":
            rules.append('''runtime_executable(
    name = "candidate_fixture_issuer",
    executable = ":tidepool_toolchain_unit_tests_binary",
    visibility = ["PUBLIC"],
)
''')
    selected_tests = [target for target in tests if not (
        package_name == "tidepool-runtime" and target["name"] == "compile_fail"
    )]
    if package_name in ("tidepool-runtime", "tidepool-toolchain") and libraries:
        rules.append(compile_fail_cases(package, libraries[0]))
    for target in selected_tests:
        deps = dev_deps + ([":" + libraries[0]["name"]] if libraries else [])
        target_named = dev_named
        if package_name == "exomonad-host" and target["name"] == "host_protocol_acceptance":
            # This public protocol driver consumes the runtime bundle as data;
            # it never links the host implementation or its private test modules.
            protocol_package = dict(package)
            protocol_package["dependencies"] = [dependency for dependency in package["dependencies"]
                if dependency["name"] in {"axum", "futures-util", "reqwest", "serde_json", "tempfile", "tokio", "toml", "uuid"}]
            deps, target_named = dependency_sets(protocol_package, enabled_dependencies, forwarded_features, include_dev=True)
        extra = homogeneous_execution_setup(package_name, CURRENT_DIR, ":" + target["name"] + "_binary", target["name"], execution_target=target["name"], unit=False)
        rules.append(
            render_rule(
                "tidepool_rust_isolated_test",
                target["name"],
                target,
                package,
                deps,
                target_named,
                extra,
                package_features,
            )
        )
        NATIVE_TARGETS[package_name]["integration"][target["name"]] = {"test_build": "//" + CURRENT_DIR + ":" + target["name"] + "_binary", "test": "//" + CURRENT_DIR + ":" + target["name"]}
    if package_name == "tidepool-extract-cmd":
        CURRENT_QUALIFICATION_SOURCES.add("src/fixtures/build_products_worker.rs")
        rules.append('''rust_filegroup(
    name = "build_products_worker_fixture_sources",
    mapped_srcs = {"src/fixtures/build_products_worker.rs": "tidepool/extract-cmd/src/fixtures/build_products_worker.rs"},
    visibility = ["PUBLIC"],
)

tidepool_rust_binary(
    name = "build_products_worker_fixture",
    package_name = "tidepool-extract-cmd",
    package_dir = "tidepool/extract-cmd",
    version = "0.1.0",
    crate_root = "tidepool/extract-cmd/src/fixtures/build_products_worker.rs",
    edition = "2021",
    srcs_filegroup = ":build_products_worker_fixture_sources",
    deps = [":tidepool_extract_cmd"],
    visibility = ["PUBLIC"],
)
''')
    if package_name == "tidepool-extract-cmd":
        rules.append('filegroup(\n    name = "retained_fingerprint_fixtures",\n    srcs = {path[len("tests/fixtures/retained_fingerprint/"):]: path for path in glob(["tests/fixtures/retained_fingerprint/*.hs"])},\n    visibility = ["PUBLIC"],\n)\n')
    if package_name == "tidepool-bignum":
        rules.append('''export_file(
    name = "show_double_oracle_source",
    src = "tests/show_double_oracle.hs",
    out = "show_double_oracle.hs",
    visibility = ["PUBLIC"],
)
''')
    if package_name == "tidepool-handlers":
        rules.append('''export_file(
    name = "handler_library_source",
    src = "src/lib.rs",
    visibility = ["PUBLIC"],
)
''')
    if package_name == "exomonad-actor":
        rules.append('''export_file(
    name = "quoted_agent_provider_fixture",
    src = "src/fixtures/quoted-agent-provider.hs",
    out = "quoted-agent-provider.hs",
    visibility = ["PUBLIC"],
)
''')
    if package_name == "tidepool-mcp":
        rules.append('''filegroup(
    name = "generated_surface_fixtures",
    srcs = {path[len("tests/fixtures/generated-surface/"): ]: path for path in glob(["tests/fixtures/generated-surface/*.hs"])},
    visibility = ["PUBLIC"],
)
''')
    if package_name == "exomonad-host":
        rules.append('''export_file(
    name = "workspace_pinned_check_source",
    src = "src/exomonad/workspace_pinned_check.hs",
    out = "workspace_pinned_check.hs",
    visibility = ["PUBLIC"],
)

filegroup(
    name = "corpus_project_sources",
    srcs = {
        "Project/Work.hs": "src/actor_host/fixtures/project/Work.hs",
        "Project/Types.hs": "src/actor_host/fixtures/project/Types.hs",
    },
    visibility = ["PUBLIC"],
)
''')
    if package["name"] == "tidepool-runtime":
        for fixture in (
            "function", "receiver", "resident-original", "resident-request", "resident-shadow",
        ):
            rules.append(f'''export_file(
    name = "activation_input_{fixture.replace("-", "_")}_fixture",
    src = "src/session/fixtures/activation-input-{fixture}.hs",
    out = "activation-input-{fixture}.hs",
    visibility = ["PUBLIC"],
)
''')
    if package["name"] == "exomonad-node":
        CURRENT_QUALIFICATION_SOURCES.add("src/inbox/fixtures/directory_fault.c")
        rules.append('''cxx_library(
    name = "inbox_directory_fault_shared",
    _cxx_toolchain = "toolchains//:c",
    srcs = ["src/inbox/fixtures/directory_fault.c"],
    preferred_linkage = "shared",
    linker_flags = ["-ldl"],
    visibility = ["PUBLIC"],
)
''')
    if package["name"] == "exomonad-worktree":
        for name in ("binding_directory_fault", "journal_fault"):
            source = "tests/fixtures/" + name + ".c"
            CURRENT_QUALIFICATION_SOURCES.add(source)
            rules.append(f'''cxx_library(
    name = "{name}_shared",
    _cxx_toolchain = "toolchains//:c",
    srcs = ["{source}"],
    preferred_linkage = "shared",
    linker_flags = ["-ldl"],
    visibility = ["PUBLIC"],
)
''')
    if package["name"] == "tidepool-atomic-write":
        rules.append('''export_file(
    name = "directory_fault_fixture",
    src = "tests/fixtures/directory_fault.c",
    visibility = ["PUBLIC"],
)

cxx_library(
    name = "directory_fault_shared",
    _cxx_toolchain = "toolchains//:c",
    srcs = ["tests/fixtures/directory_fault.c"],
    preferred_linkage = "shared",
    linker_flags = ["-ldl"],
    visibility = ["PUBLIC"],
)
''')
    rules.extend(test_family_rules(package_name, CURRENT_DIR))
    snapshot_rules = protocol_snapshot_rules(CURRENT_DIR)
    if snapshot_rules:
        rules.append(snapshot_rules)
    rules.append("\n".join([
        "filegroup(", '    name = "native_qualification_inputs",', "    srcs = {",
        *("        " + json.dumps(CURRENT_DIR + "/" + source) + ": " + json.dumps(source) + "," for source in sorted(CURRENT_QUALIFICATION_SOURCES)),
        "    },", '    visibility = ["PUBLIC"],', ")", "",
    ]))
    output = "\n".join(rules).rstrip() + "\n"
    output_path = ROOT / CURRENT_DIR / "BUCK"
    outputs[output_path] = output

# Runtime fixture exports are emitted after all source walks, so a consumer may
# discover bytes owned by a package generated earlier in this invocation.
def fixture_resource_outputs(complete=True):
    for relative, label in sorted(HASKELL_TEST_FIXTURES.items()):
        owner, name = label.removeprefix("//").split(":", 1)
        output_path = ROOT / owner / "BUCK"
        if name.startswith("haskell_test_fixture_"):
            if output_path not in outputs:
                if complete:
                    raise SystemExit(f"fixture owner {owner} needs generation alongside its consumer")
                continue
            source = relative.removeprefix(owner + "/")
            outputs[output_path] += "\n" + "\n".join([
                "export_file(", f"    name = {json.dumps(name)},",
                f"    src = {json.dumps(source)},",
                f"    out = {json.dumps(pathlib.PurePosixPath(source).name)},",
                '    visibility = ["PUBLIC"],', ")", "",
            ])
    if complete:
        outputs[ROOT / "build/test-fixtures.json"] = json.dumps({
            "schema": 1, "kind": "haskell-test-fixtures", "files": sorted(HASKELL_TEST_FIXTURES),
        }, indent=2) + "\n"
    if ROOT / "bridge/testing/BUCK" not in outputs:
        return
    outputs[ROOT / "bridge/testing/BUCK"] += "\n" + "\n".join([
        "filegroup(", '    name = "haskell_test_fixtures",', "    srcs = {",
        *(f"        {json.dumps(relative)}: {json.dumps(label)},"
          for relative, label in sorted(HASKELL_TEST_FIXTURES.items())),
        "    },", '    visibility = ["PUBLIC"],', ")", "",
    ])

if selected == set(SUPPORTED_PACKAGES):
    fixture_resource_outputs()
else:
    manifest_path = ROOT / "build/test-fixtures.json"
    manifest = json.loads(manifest_path.read_text()) if manifest_path.is_file() else {}
    if not set(HASKELL_TEST_FIXTURES).issubset(set(manifest.get("files", []))):
        raise SystemExit("new Haskell fixture inputs need complete native graph regeneration")
    # Preserve the global roster when regenerating one resource owner. Only the
    # complete source walk may replace the manifest and retire fixture exports.
    HASKELL_TEST_FIXTURES.clear()
    for relative in manifest.get("files", []):
        register_test_fixture(ROOT / relative, EXTERNAL_SOURCE_LABELS)
    fixture_resource_outputs(complete=False)

if "exomonad-host" in selected:
    gitlink_rows = subprocess.check_output(["git", "ls-files", "--stage", "--", ".exomonad/workspace"], cwd=ROOT, text=True).splitlines()
    if len(gitlink_rows) != 1:
        raise SystemExit("native facade needs one recorded .exomonad/workspace gitlink")
    mode, revision, stage_path = gitlink_rows[0].split(" ", 2)
    if mode != "160000" or not re.fullmatch(r"[0-9a-f]{40}", revision) or stage_path != "0\t.exomonad/workspace":
        raise SystemExit("native facade needs an unambiguous stage-0 workspace gitlink")
    outputs[ROOT / "build/native-workspace-gitlink.json"] = json.dumps({"schema": 1, "path": ".exomonad/workspace", "mode": mode, "revision": revision}, indent=2) + "\n"

if selected == set(SUPPORTED_PACKAGES):
    qualification_trees = [("//" + package["directory"] + ":native_qualification_inputs", "") for package in NATIVE_TARGETS.values()]
    qualification_trees += [(label, "") for label in (
        "//:qualification_inputs", "//bridge/testing:haskell_test_fixtures", "toolchains//:qualification_inputs", "//platforms:qualification_inputs",
        "//build/rust:qualification_inputs", "//build/haskell:qualification_inputs", "//build/protocol:qualification_inputs",
        "//scripts:qualification_inputs", "//bridge/haskell:qualification_compiler_inputs",
        "//exomonad/examples/workspace:qualification_inputs", "//exomonad/prompts:qualification_inputs", "//build/package:qualification_inputs",
        "//build/testing/browser:qualification_inputs", "//nix/browser-test:qualification_inputs",
    )]
    outputs[ROOT / "build/rust/native_qualification_sources.bzl"] = "# @generated by scripts/buck2-first-party.py from the complete native source graph.\nNATIVE_QUALIFICATION_TREES = [\n" + "\n".join("    (" + json.dumps(label) + ", " + json.dumps(prefix) + ")," for label, prefix in sorted(qualification_trees)) + "\n]\n"

if selected == set(SUPPORTED_PACKAGES):
    outputs[ROOT / "build/native-targets.json"] = json.dumps({"schema": 1, "packages": dict(sorted(NATIVE_TARGETS.items())), "execution_families": FAMILY_ROSTER, "retired_aliases": RETIRED_ALIASES}, indent=2, sort_keys=True) + "\n"
    checked_targets = set()
    source_groups = set()
    for package in NATIVE_TARGETS.values():
        for kind in ("libraries", "binaries", "integration"):
            for target in package[kind].values():
                for key in ("build", "test_build"):
                    if key in target:
                        label = target[key]
                        checked_targets.add(label)
                        source_groups.add((label[:-len("_binary")] if key == "test_build" and label.endswith("_binary") else label) + "_sources")
    outputs[ROOT / "build/rust/native_check_targets.bzl"] = "# @generated by scripts/buck2-first-party.py from all native targets.\nNATIVE_CHECK_TARGETS = " + json.dumps(sorted(checked_targets), indent=4) + "\nNATIVE_CHECK_SOURCES = " + json.dumps(sorted(source_groups), indent=4) + "\n"
    lint_levels = {"allow": [], "warn": [], "deny": [], "forbid": []}
    workspace_lints = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"].get("lints", {})
    for namespace, lints in workspace_lints.items():
        for lint, setting in lints.items():
            level = setting if isinstance(setting, str) else setting["level"]
            if level not in lint_levels:
                raise SystemExit(f"unsupported workspace lint level {level}")
            lint_levels[level].append((namespace + "::" if namespace != "rust" else "") + lint)
    for level, lints in lint_levels.items():
        outputs[ROOT / "build/rust/native_check_targets.bzl"] += "NATIVE_LINT_" + level.upper() + " = " + json.dumps(sorted(lints)) + "\n"

if selected == set(SUPPORTED_PACKAGES):
    lines = ['# @generated by scripts/buck2-first-party.py from exact Rust include inputs.',
             'load("@prelude//:rules.bzl", "export_file")', '', 'def declare_rust_test_inputs():']
    for relative in sorted(HASKELL_RUST_INPUTS):
        name = "rust_input_" + relative.replace("/", "_").replace(".", "_").replace("-", "_")
        lines.append(f"    export_file(name = {json.dumps(name)}, src = {json.dumps(relative)}, out = {json.dumps(pathlib.PurePosixPath(relative).name)}, visibility = [\"PUBLIC\"])")
    if not HASKELL_RUST_INPUTS:
        lines.append("    pass")
    outputs[ROOT / "bridge/haskell/rust_inputs.bzl"] = "\n".join(lines) + "\n"
elif HASKELL_RUST_INPUTS:
    retained = ROOT / "bridge/haskell/rust_inputs.bzl"
    content = retained.read_text() if retained.is_file() else ""
    for relative in HASKELL_RUST_INPUTS:
        name = "rust_input_" + relative.replace("/", "_").replace(".", "_").replace("-", "_")
        if f"name = {json.dumps(name)}, src = {json.dumps(relative)}," not in content:
            raise SystemExit(f"new cross-package input {relative} needs complete native graph regeneration")

if options.check:
    stale = False
    for output_path, output in outputs.items():
        if not output_path.is_file() or output_path.read_text() != output:
            print(f"stale or missing Buck target graph: {output_path.relative_to(ROOT)}", file=sys.stderr)
            stale = True
    if stale:
        sys.exit(1)
else:
    # All package validation finishes before publication. Each replacement is
    # atomic; interruption between files leaves complete, reviewable graphs.
    for output_path, output in outputs.items():
        replacement = None
        try:
            with tempfile.NamedTemporaryFile(
                mode="w", encoding="utf-8", dir=output_path.parent,
                prefix=".BUCK.", suffix=".tmp", delete=False,
            ) as staged:
                replacement = pathlib.Path(staged.name)
                staged.write(output)
                mode = (
                    stat.S_IMODE(output_path.stat().st_mode)
                    if output_path.exists() else 0o644
                )
                os.fchmod(staged.fileno(), mode)
            os.replace(replacement, output_path)
        finally:
            if replacement is not None:
                replacement.unlink(missing_ok=True)
