#!/usr/bin/env python3
"""Select declared Buck targets; test discovery and execution belong to their runners."""
import argparse
from functools import partial
import importlib.util
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
COHORTS = (
    "suite", "project-work-candidate", "agent-watch-await-settled",
    "recovered-base-contract", "formatting-execution-contract",
    "formatting-dependency-shadow", "fingerprint-execution-contract",
    "time-intrinsic-contract", "containers-contract", "bignum-contract",
    "usertypes-contract", "text-contract",
)
QUICK_PACKAGES = (
    "tidepool-repr", "tidepool-heap", "tidepool-bignum", "tidepool-effect",
    "tidepool-bridge", "tidepool-bridge-derive", "tidepool-bridge-effects",
    "tidepool-codegen",
)
PROFILES = ("fast-dev", "debug", "production")
TARGET_KINDS = ("libraries", "binaries", "integration")
_CONTRACT_SPEC = importlib.util.spec_from_file_location(
    "native_execution_contract", ROOT / "build/rust/execution-contract.py")
execution_contract = importlib.util.module_from_spec(_CONTRACT_SPEC)
_CONTRACT_SPEC.loader.exec_module(execution_contract)


def roster():
    data = json.loads((ROOT / "build/native-targets.json").read_text())
    if data.get("schema") != 1 or not isinstance(data.get("packages"), dict):
        raise ValueError("unsupported native target roster; regenerate the complete graph")
    if not isinstance(data.get("execution_families"), dict) or not isinstance(data.get("retired_aliases"), dict):
        raise ValueError("native execution families are missing; regenerate the complete graph")
    return data


def package_target(packages, package, kind, target=None):
    if package not in packages:
        raise ValueError(f"unsupported native package {package!r}")
    if kind not in TARGET_KINDS:
        raise ValueError(f"unsupported native target kind {kind!r}")
    targets = packages[package][kind]
    if target is None:
        if len(targets) != 1:
            raise ValueError(f"{package}: expected one {kind} target; available: {sorted(targets)}")
        target = next(iter(targets))
    if target not in targets:
        raise ValueError(f"{package}: unsupported {kind} target {target!r}; available: {sorted(targets)}")
    return targets[target]


def canonical_label(label):
    if not isinstance(label, str):
        raise ValueError(f"invalid native target label {label!r}")
    return label.removeprefix("root") if label.startswith("root//") else label


def family_registry(data):
    """Validate generated projections without inventing test identities."""
    registry = {}
    production_binaries = {canonical_label(target["build"])
                           for package in data["packages"].values()
                           for target in package["binaries"].values()}
    selected_targets = set()
    alias_targets = set()
    for binary, entry in data["execution_families"].items():
        if canonical_label(binary) in production_binaries:
            raise ValueError(f"{binary}: test executable names a production binary")
        contract = execution_contract.validate_contract(entry["contract"])
        if contract["binary"] != binary or set(entry["targets"]) != set(contract["families"]):
            raise ValueError(f"{binary}: incomplete canonical family targets")
        for name, target in entry["targets"].items():
            if target["disposition"] != contract["families"][name]["disposition"]:
                raise ValueError(f"{binary}/{name}: family disposition disagrees with contract")
            label = canonical_label(target["target"])
            if label in production_binaries:
                raise ValueError(f"{label}: execution family target names a production binary")
            if label in selected_targets or label in alias_targets:
                raise ValueError(f"duplicate canonical family target {label!r}")
            selected_targets.add(label)
        for label, alias in entry.get("aliases", {}).items():
            normalized = canonical_label(label)
            if normalized in production_binaries:
                raise ValueError(f"{label}: execution alias names a production binary")
            if normalized in selected_targets or normalized in alias_targets:
                raise ValueError(f"duplicate family or alias target {label!r}")
            alias_targets.add(normalized)
            family = execution_contract.resolve_family(contract, alias["family"])
            tests = alias["tests"]
            if (not isinstance(tests, list) or not tests
                    or any(not isinstance(name, str) or not execution_contract.family_matches(family, name)
                           for name in tests) or len(set(tests)) != len(tests)):
                raise ValueError(f"{label}: invalid selection-only family alias")
        registry[binary] = {**entry, "contract": contract}
    return registry


def family_commands(entry):
    return ", ".join("just test-native " + target["target"] for target in entry["targets"].values()
                     if target["disposition"] != "support_process")


def selected_family(entry, name=None):
    try:
        family = execution_contract.resolve_family(entry["contract"], name, public_execution=True)
    except ValueError as error:
        commands = family_commands(entry)
        if not commands:
            raise
        raise ValueError(f"{error}; use {commands}") from error
    return family


def package_family(registry, target):
    binary = target.get("test_build")
    if binary not in registry:
        raise ValueError(f"{binary}: missing canonical execution family contract")
    return registry[binary]


def ordinary_family_labels(entries):
    labels = set()
    for entry in entries:
        for target in entry["targets"].values():
            if target["disposition"] == "ordinary":
                labels.add(target["target"])
            else:
                command = ("just test-native " + target["target"] if target["disposition"] == "manual_measurement"
                           else target["target"] + " (owning parent process only)")
                print(f"{target['disposition']} not executed / not qualified: {command}; "
                      "case count requires actual libtest discovery", file=sys.stderr)
    return sorted(labels)


def native_family_selection(data, registry, label):
    label = canonical_label(label)
    if label in data["retired_aliases"]:
        commands = data["retired_aliases"][label]
        raise ValueError(f"retired native target {label}; use " + ", ".join("just test-native " + target for target in commands))
    for binary, entry in registry.items():
        for name, target in entry["targets"].items():
            if label == canonical_label(target["target"]):
                return entry, selected_family(entry, name), None, target["target"]
        for alias_label, alias in entry.get("aliases", {}).items():
            if label == canonical_label(alias_label):
                return entry, selected_family(entry, alias["family"]), alias["tests"], alias_label
        if label == canonical_label(binary):
            family = selected_family(entry)
            return entry, family, None, entry["targets"][family["name"]]["target"]
    for package in data["packages"].values():
        for kind in TARGET_KINDS:
            for target in package[kind].values():
                if label in (canonical_label(target.get("test", "")),
                             canonical_label(target.get("test_build", ""))):
                    entry = package_family(registry, target)
                    family = selected_family(entry)
                    return entry, family, None, entry["targets"][family["name"]]["target"]
    return None


def compile_labels(packages, selected, *, kinds=TARGET_KINDS, with_tests=True):
    """Resolve production and test consumers from the generated Cargo roster."""
    labels = set()
    for name in selected or sorted(packages):
        if name not in packages:
            raise ValueError(f"unsupported native package {name!r}")
        package = packages[name]
        if set(package) - {"directory", *TARGET_KINDS}:
            raise ValueError(f"{name}: unsupported native target kind; regenerate the complete graph")
        for kind in kinds:
            for target_name, target in package[kind].items():
                required = {"test", "test_build"} if kind == "integration" else {"build"}
                if "test" in target or "test_build" in target:
                    required.update(("test", "test_build"))
                if not required <= target.keys():
                    raise ValueError(f"{name}/{kind}/{target_name}: missing native target labels {sorted(required - target.keys())}; regenerate the complete graph")
                for key in required:
                    label = target[key]
                    if not isinstance(label, str):
                        raise ValueError(f"{name}/{kind}/{target_name}: invalid {key} label {label!r}")
                    directory, separator, target_label = label.removeprefix("//").partition(":")
                    if not label.startswith("//") or not directory or not separator or not target_label:
                        raise ValueError(f"{name}/{kind}/{target_name}: invalid {key} label {label!r}")
                if "build" in target:
                    labels.add(target["build"])
                if with_tests and "test_build" in target:
                    labels.add(target["test_build"])
    if not labels:
        raise ValueError("no declared native consumers selected")
    return sorted(labels)


def typecheck_labels(packages, selectors, *, with_unit_tests=False):
    """Check the library or, for binary-only packages, the executables."""
    labels = set()
    explicit = set()
    for selector in selectors:
        if selector in packages:
            kind = "libraries" if packages[selector]["libraries"] else "binaries"
            labels.update(compile_labels(packages, [selector], kinds=(kind,), with_tests=with_unit_tests))
        else:
            explicit.add(canonical_label(selector))
    if explicit:
        unknown = explicit.difference(compile_labels(packages, []))
        if unknown:
            raise ValueError(f"unknown Rust packages or build labels {sorted(unknown)}. "
                             "Use just check-plan PACKAGE to list build labels")
    return [f"{label}[check]" for label in sorted(labels | explicit)]


def buck(command, labels, extra=(), *, profile="fast-dev", print_passing_details=False):
    if not labels:
        raise ValueError("no declared targets selected")
    if profile not in PROFILES:
        raise ValueError(f"unsupported native profile {profile!r}")
    if print_passing_details and command != "test":
        raise ValueError("passing details require a Buck test invocation")
    args = ["bash", str(ROOT / "scripts/buck2-run.sh"), command,
            "--local-only", "-c", "remote.enabled=false",
            "-c", f"tidepool.profile={profile}"]
    if print_passing_details:
        args.append("--print-passing-details")
    args.extend(labels)
    if extra:
        # sh_test RunInfo preserves its declared environment and resources.
        # `buck2 test -- ...` instead supplies arguments to the test executor.
        args.extend(["--", *extra])
    print(f"Tidepool native profile: {profile}", file=sys.stderr, flush=True)
    return subprocess.call(args, cwd=ROOT)


def execute_tests_with_fresh_corpus(labels, profile, *, print_passing_details=False):
    execute = partial(buck, "test", profile=profile, print_passing_details=print_passing_details)
    fresh = "//bridge/haskell:corpus_suite_test"
    if fresh not in labels:
        return execute(labels)

    # The bundled sh_test does not pass its rule timeout to the OSS executor.
    # Its --timeout applies to every label in one invocation.
    metadata = subprocess.run(
        ["bash", str(ROOT / "scripts/buck2-run.sh"), "uquery", "-c", "remote.enabled=false",
         "-c", f"tidepool.profile={profile}", "--json", "--output-attribute", "^test_rule_timeout_ms$", fresh],
        cwd=ROOT, check=True, text=True, stdout=subprocess.PIPE)
    timeout_ms = json.loads(metadata.stdout)["root" + fresh]["test_rule_timeout_ms"]
    if type(timeout_ms) is not int or timeout_ms <= 0:
        raise ValueError(f"{fresh}: invalid declared rule timeout {timeout_ms!r}")
    fresh_status = execute([fresh], ["--timeout", str((timeout_ms + 999) // 1000)])
    others = [label for label in labels if label != fresh]
    other_status = execute(others) if others else 0
    return fresh_status or other_status


def validate_libtest_arguments(arguments, family, alias=None):
    """The runner owns option syntax and compiler/isolation requirements."""
    if any(value.startswith("test(") for value in arguments):
        raise ValueError("nextest expressions are retired; use --exact FULL_NAME --expected-count N")
    spec = importlib.util.spec_from_file_location(
        "isolated_libtest", ROOT / "build/rust/isolated-libtest.py")
    runner = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(runner)
    options = runner.parse_args(arguments, require_binary=False)
    if (options.execution_contract is not None or options.execution_family is not None
            or options.resource_env or options.declared_exact or options.declared_count is not None):
        raise ValueError("execution contract, family, bindings and declared aliases belong to the target")
    runner.validate_family_resources(family, family["resource_env"],
        foreground_jobs=options.foreground_jobs, preparation_jobs=options.preparation_jobs,
        compiler_workers=options.compiler_workers, compiler_lanes=options.compiler_lanes)
    if options.transaction_gc_diagnostic:
        runner.validate_transaction_gc(family, options.trace_profile, options.retain_artifacts)
    runner.retained_workspace_binding(family, options.retained_workspace)
    for name in options.exact_names or []:
        if not execution_contract.family_matches(family, name) or (alias is not None and name not in alias):
            raise ValueError(f"exact test {name!r} is outside selected family or alias")
    if options.exact_names and options.expected_count != len(options.exact_names):
        raise ValueError("expected count does not match the explicit exact selection")
    if (alias is not None and options.exact_names is None and options.ignored is None
            and options.expected_count is not None and options.expected_count != len(alias)):
        raise ValueError("expected count does not match the declared alias selection")
    for name in options.case_timeouts:
        if (not execution_contract.family_matches(family, name) or (alias is not None and name not in alias)
                or (options.exact_names is not None and name not in options.exact_names)):
            raise ValueError(f"case timeout {name!r} is outside selected family or alias")
    return options


def check_haskell_test_projection(label):
    # Cabal components are declared by bridge/haskell/components.bzl. The Rust
    # family roster has no Haskell entries, and reading that generated graph
    # cannot establish its own freshness. Gate its owning package directly.
    if canonical_label(label).partition(":")[0] != "//bridge/haskell":
        return 0
    # No output lease is held here. The authoritative metadata bootstrap owns
    # and releases its lease before the selected test command starts.
    return subprocess.call([sys.executable, str(ROOT / "scripts/buck2-haskell-components.py"),
                            "--check"], cwd=ROOT)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=PROFILES, default="fast-dev",
                        help="native compiler profile (default: fast-dev)")
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("test-lib", "test-target", "test-bin", "test-list"):
        child = commands.add_parser(name)
        child.add_argument("package")
        if name in ("test-target", "test-bin"):
            child.add_argument("target")
        if name == "test-list":
            child.add_argument("kind", choices=("libraries", "binaries", "integration"))
            child.add_argument("target", nargs="?")
        else:
            child.add_argument("arguments", nargs=argparse.REMAINDER)
    native = commands.add_parser("test-native")
    native.add_argument("target")
    native.add_argument("arguments", nargs=argparse.REMAINDER)
    for name in ("suite", "suite-plan"):
        commands.add_parser(name).add_argument("package")
    commands.add_parser("quick")
    typecheck = commands.add_parser("typecheck")
    typecheck.add_argument("--with-unit-tests", action="store_true", help="include unit harnesses of selected packages")
    typecheck.add_argument("packages_or_labels", nargs="+")
    for name in ("check", "check-plan"):
        commands.add_parser(name).add_argument("packages", nargs="*")
    commands.add_parser("lint")
    commands.add_parser("g3-contracts")
    commands.add_parser("verify")
    commands.add_parser("fixtures-check").add_argument("cohorts", nargs="*")
    options = parser.parse_args(argv)
    execute = partial(buck, profile=options.profile)
    if options.command == "g3-contracts":
        # Explicit during migration coexistence; join lint after the deletion gate.
        return execute("build", ["//scripts:g3_contract_check"])
    data = roster()
    packages = data["packages"]
    registry = family_registry(data)
    if options.command == "test-native":
        arguments = options.arguments[1:] if options.arguments[:1] == ["--"] else options.arguments
        selection = native_family_selection(data, registry, options.target)
        if selection is None:
            projection_status = check_haskell_test_projection(options.target)
            if projection_status:
                return projection_status
            return execute("run", [options.target], arguments)
        _, family, alias, target = selection
        validate_libtest_arguments(arguments, family, alias)
        return execute("run", [target], arguments)
    if options.command == "typecheck":
        labels = typecheck_labels(packages, options.packages_or_labels, with_unit_tests=options.with_unit_tests)
        print("Rust typecheck targets:\n" + "\n".join(labels), file=sys.stderr, flush=True)
        return execute("build", labels)
    if options.command in ("check", "check-plan"):
        labels = compile_labels(packages, options.packages)
        if options.command == "check-plan":
            print("\n".join(labels))
            return 0
        print("Native compile consumers:\n" + "\n".join(labels), file=sys.stderr, flush=True)
        return execute("build", labels)
    if options.command in ("test-lib", "test-target", "test-bin", "test-list"):
        kind = getattr(options, "kind", {"test-lib": "libraries", "test-target": "integration", "test-bin": "binaries"}.get(options.command))
        target = package_target(packages, options.package, kind, getattr(options, "target", None))
        if options.command == "test-list":
            return execute("run", [target["test_build"]], ["--list", "--format", "terse"])
        extra = options.arguments
        if extra[:1] == ["--"]:
            extra = extra[1:]
        entry = package_family(registry, target)
        family = selected_family(entry)
        validate_libtest_arguments(extra, family)
        label = entry["targets"][family["name"]]["target"]
        return execute("run" if extra else "test", [label], extra)
    if options.command in ("suite", "suite-plan"):
        if options.package not in packages:
            raise ValueError(f"unsupported native package {options.package!r}")
        labels = ordinary_family_labels(package_family(registry, target)
            for target in packages[options.package]["integration"].values())
        if not labels:
            raise ValueError(f"{options.package}: no registered integration targets")
        if options.command == "suite-plan":
            print("\n".join(labels))
            return 0
        return execute("test", labels)
    if options.command == "quick":
        compile_labels(packages, QUICK_PACKAGES)
        targets = [package_target(packages, name, "libraries") for name in QUICK_PACKAGES]
        compile_only = sorted(target["build"] for target in targets if "test" not in target)
        tests = ordinary_family_labels(package_family(registry, target) for target in targets if "test" in target)
        if not tests:
            raise ValueError("quick has no registered executable suites")
        compile_status = 0
        if compile_only:
            print("Quick compile-only targets:", *compile_only, sep="\n", file=sys.stderr)
            compile_status = execute("build", compile_only)
        test_status = execute("test", tests)
        return compile_status or test_status
    if options.command == "fixtures-check":
        selected = options.cohorts or list(COHORTS)
        unknown = set(selected) - set(COHORTS)
        if unknown or len(set(selected)) != len(selected):
            raise ValueError(f"unknown or duplicate cohorts {selected!r}; available: {', '.join(COHORTS)}")
        labels = ["//bridge/haskell:corpus_" + cohort.replace("-", "_") + "_test" for cohort in selected]
        probe_status = execute("build", ["//bridge/haskell:probe_opacity"])
        test_status = execute_tests_with_fresh_corpus(labels, options.profile, print_passing_details=True)
        return probe_status or test_status
    if options.command == "lint":
        return execute("build", ["//build/rust:native_checks"])
    test_labels = set(ordinary_family_labels(registry.values()))
    if options.command == "verify":
        snapshot_status = execute("build", ["//bridge/protocol:snapshots_check"])
        if snapshot_status:
            return snapshot_status
        test_labels.update("//bridge/haskell:corpus_" + cohort.replace("-", "_") + "_test" for cohort in COHORTS)
        test_labels.update((
            "//tidepool/toolchain:compile_fail_canonical_digest_is_not_source_admission",
            "//tidepool/toolchain:compile_fail_source_admission_issuer_is_private",
            "//tidepool/toolchain:compile_fail_certified_product_has_no_digest_admission",
            "//tidepool/toolchain:compile_fail_native_group_issuer_is_not_artifact",
            "//tidepool/toolchain:compile_fail_native_group_issuer_fields_are_private",
            "//tidepool/toolchain:compile_fail_display_requires_completed_original",
            "//tidepool/runtime:compile_fail_compiler_cell_requires_settled",
            "//tidepool/runtime:compile_fail_compiler_cell_program_requires_runtime_settlement",
            "//tidepool/runtime:compile_fail_compiler_renderer_requires_settled",
            "//tidepool/runtime:compile_fail_compiler_settled_consumed_once",
            "//tidepool/runtime:compile_fail_compiler_settled_no_reassociation",
            "//tidepool/runtime:compile_fail_machine_lease_double_borrow",
            "//tidepool/runtime:compile_fail_root_borrow_release",
            "//tidepool/runtime:compile_fail_root_borrow_collection",
            "//tidepool/runtime:compile_fail_request_receiver_from_root",
            "//tidepool/runtime:compile_fail_managed_node_cross_builder",
            "//tidepool/runtime:compile_fail_managed_node_consumed",
        ))
        # Suite ownership is declared by generated native rules; query the graph
        # rather than maintaining or parsing a second component inventory.
        discovery = subprocess.run(
            ["bash", str(ROOT / "scripts/buck2-run.sh"), "uquery", "-c", "remote.enabled=false",
             "-c", f"tidepool.profile={options.profile}",
             'attrfilter(labels, haskell_component_suite, //bridge/haskell:)'],
            cwd=ROOT, check=True, text=True, stdout=subprocess.PIPE)
        suites = discovery.stdout.splitlines()
        if not suites or any(not label.startswith("root//bridge/haskell:") for label in suites):
            raise ValueError("native Haskell suite discovery returned no valid owning targets")
        test_labels.update(suites)
        check_status = execute("build", ["//build/rust:native_checks", "//bridge/haskell:probe_opacity"])
        test_status = execute_tests_with_fresh_corpus(sorted(test_labels), options.profile)
        return check_status or test_status
    raise ValueError(f"unsupported command {options.command}")


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, KeyError, OSError, json.JSONDecodeError) as error:
        print(f"native workflow: {error}", file=sys.stderr)
        sys.exit(2)
