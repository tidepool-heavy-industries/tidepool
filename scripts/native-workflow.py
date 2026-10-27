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


def roster():
    data = json.loads((ROOT / "build/native-targets.json").read_text())
    if data.get("schema") != 1 or not isinstance(data.get("packages"), dict):
        raise ValueError("unsupported native target roster; regenerate the complete graph")
    return data["packages"]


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


def ordinary_test_label(target):
    disposition = target.get("execution_disposition", "ordinary")
    if disposition not in ("ordinary", "manual_measurement"):
        raise ValueError(f"unsupported native execution disposition {disposition!r}")
    if disposition == "manual_measurement":
        print(f"Manual measurement not executed / not qualified: {target['test']}; "
              "use test-target with --ignored --exact NAME --expected-count N", file=sys.stderr)
        return None
    return target.get("test")


def compile_labels(packages, selected):
    """Resolve production and test consumers from the generated Cargo roster."""
    labels = set()
    for name in selected or sorted(packages):
        if name not in packages:
            raise ValueError(f"unsupported native package {name!r}")
        package = packages[name]
        if set(package) - {"directory", *TARGET_KINDS}:
            raise ValueError(f"{name}: unsupported native target kind; regenerate the complete graph")
        for kind in TARGET_KINDS:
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
                labels.update(target[key] for key in ("build", "test_build") if key in target)
    if not labels:
        raise ValueError("no declared native consumers selected")
    return sorted(labels)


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


def validate_libtest_arguments(arguments):
    """Use the execution owner's option contract before admitting a build."""
    spec = importlib.util.spec_from_file_location(
        "isolated_libtest", ROOT / "build/rust/isolated-libtest.py")
    runner = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(runner)
    runner.parse_args(arguments, require_binary=False)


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
    for name in ("check", "check-plan"):
        commands.add_parser(name).add_argument("packages", nargs="*")
    commands.add_parser("lint")
    commands.add_parser("g3-contracts")
    commands.add_parser("verify")
    commands.add_parser("fixtures-check").add_argument("cohorts", nargs="*")
    options = parser.parse_args(argv)
    execute = partial(buck, profile=options.profile)
    if options.command == "test-native":
        arguments = options.arguments
        if arguments[:1] == ["--"]:
            arguments = arguments[1:]
        return execute("run", [options.target], arguments)
    if options.command == "g3-contracts":
        # Explicit during migration coexistence; join lint after the deletion gate.
        return execute("build", ["//scripts:g3_contract_check"])
    packages = roster()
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
        if any(value.startswith("test(") for value in extra):
            raise ValueError("nextest expressions are retired; use --exact FULL_NAME --expected-count N")
        validate_libtest_arguments(extra)
        return execute("run" if extra else "test", [target["test"]], extra)
    if options.command in ("suite", "suite-plan"):
        if options.package not in packages:
            raise ValueError(f"unsupported native package {options.package!r}")
        labels = sorted(label for target in packages[options.package]["integration"].values()
                        if (label := ordinary_test_label(target)) is not None)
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
        tests = [target["test"] for target in targets if "test" in target]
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
        test_status = execute("test", labels, print_passing_details=True)
        return probe_status or test_status
    if options.command == "lint":
        return execute("build", ["//build/rust:native_checks"])
    test_labels = set()
    for package in packages.values():
        for kind in TARGET_KINDS:
            for target in package[kind].values():
                if "test" in target and (label := ordinary_test_label(target)) is not None:
                    test_labels.add(label)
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
        test_status = execute("test", sorted(test_labels))
        return check_status or test_status
    raise ValueError(f"unsupported command {options.command}")


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, KeyError, OSError, json.JSONDecodeError) as error:
        print(f"native workflow: {error}", file=sys.stderr)
        sys.exit(2)
