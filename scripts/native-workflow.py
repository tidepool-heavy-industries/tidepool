#!/usr/bin/env python3
"""Resolve human package names to declared Buck targets and forward one request."""
import argparse
from functools import partial
import json
from pathlib import Path
import re
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
COHORTS = (
    "suite", "project-work-candidate", "agent-watch-await-settled",
    "recovered-base-contract", "formatting-execution-contract",
    "formatting-dependency-shadow", "fingerprint-execution-contract",
    "time-intrinsic-contract", "containers-contract", "bignum-contract",
    "usertypes-contract", "text-contract",
)
PROFILES = ("fast-dev", "debug", "production")
QUICK = (
    "//tidepool/repr:tidepool_repr_unit_tests",
    "//tidepool/heap:tidepool_heap_unit_tests",
    "//tidepool/bignum:tidepool_bignum_unit_tests",
    "//tidepool/effect:tidepool_effect_unit_tests",
    "//tidepool/bridge:tidepool_bridge_unit_tests",
    "//tidepool/bridge-effects:tidepool_bridge_effects_unit_tests",
    "//tidepool/codegen:tidepool_codegen_ordinary_tests",
)
PRODUCTS = {"tidepool_library", "tidepool_binary"}
COMPILABLE = PRODUCTS | {"tidepool_test_binary", "tidepool_helper"}
TEST_KINDS = {"tidepool_ordinary", "tidepool_alias", "tidepool_manual_measurement",
              "tidepool_support_process", "haskell_component_suite"}
LABEL = re.compile(r"//[A-Za-z0-9_./-]*:[A-Za-z0-9_.+-]+")


def packages():
    members = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["members"]
    result = {}
    for member in members:
        name = tomllib.loads((ROOT / member / "Cargo.toml").read_text())["package"]["name"]
        if name in result:
            raise ValueError(f"ambiguous package {name}")
        result[name] = f"//{member}:"
    return result


def invocation(command, profile):
    return ["bash", "scripts/buck2-run.sh", command,
            *([] if command == "uquery" else ["--local-only"]),
            "-c", "remote.enabled=false", "-c", f"tidepool.profile={profile}"]


def query(patterns, profile):
    result = subprocess.run([
        *invocation("uquery", profile), "--json", "--output-attribute",
        "^(labels|test_rule_timeout_ms|buck.type)$", "set(" + " ".join(patterns) + ")",
    ], cwd=ROOT, check=True, text=True, stdout=subprocess.PIPE)
    return {key.removeprefix("root"): attrs for key, attrs in json.loads(result.stdout).items()}


def buck(command, labels, *, profile, extra=(), preemptible=False, details=False):
    if not labels:
        raise ValueError("no declared targets selected")
    args = invocation(command, profile)
    if preemptible:
        args.extend(["--preemptible", "ondifferentstate"])
    if details:
        args.append("--print-passing-details")
    args.extend(labels)
    if extra:
        args.extend(["--", *extra])
    return subprocess.call(args, cwd=ROOT)


def select(selectors, profile):
    """Query just the requested packages. An exact label never expands its package."""
    workspace = packages() if not selectors or any(":" not in s for s in selectors) else {}
    patterns = []
    for selector in selectors or workspace:
        pattern = workspace.get(selector) or selector.removeprefix("root")
        if selector not in workspace and not LABEL.fullmatch(pattern):
            raise ValueError(f"unknown package or invalid Buck label {selector!r}")
        patterns.append(pattern)
    targets = query(patterns, profile)
    for pattern in patterns:
        package = pattern.endswith(":")
        matches = {k: v for k, v in targets.items() if (k.startswith(pattern) if package else k == pattern)}
        if not matches:
            raise ValueError(f"no targets found for {pattern}")
        yield pattern, package, matches


def tags(attrs):
    return set(attrs.get("labels", []))


def build_targets(selectors, profile):
    # Keep Buck output selection and explicit subtargets intact while resolving
    # package names and choosing actual artifacts for ordinary library labels.
    options, raw, names = [], [], []
    args = iter(selectors)
    for arg in args:
        if arg in ("--out", "-j", "--num-threads"):
            destination = next(args, None)
            if not destination:
                raise ValueError(f"{arg} needs a value")
            options.extend([arg, destination])
        elif arg.startswith("-"):
            options.append(arg)
        elif arg.startswith(("//", "root//")) and ("[" in arg or arg.endswith((":", "..."))):
            raw.append(arg)
        else:
            names.append(arg)
    if not names and not raw:
        raise ValueError("build requires packages or labels")
    return options + raw + (compilation("build", names, profile) if names else [])


def compilation(command, selectors, profile):
    labels = {}
    for pattern, package, targets in select(selectors, profile):
        selected = []
        for label, attrs in targets.items():
            kinds = tags(attrs)
            if command == "compile-tests":
                if "tidepool_test_binary" in kinds:
                    selected.append(label)
                elif not package:
                    selected.extend(label.partition(":")[0] + tag.split("=", 1)[1]
                                    for tag in kinds if tag.startswith("test_binary="))
            elif command == "lint":
                if kinds & COMPILABLE:
                    selected.append(label + "_lint")
            elif kinds & (PRODUCTS if package else COMPILABLE):
                if command == "check":
                    selected.append(label + "_check")
                else:
                    selected.append(label + ("[static_pic]" if "tidepool_library" in kinds else ""))
            elif command == "build" and not package:
                selected.append(label)
        if not selected:
            raise ValueError(f"{pattern} has no targets for {command}")
        labels.update(dict.fromkeys(selected))
    return list(labels)


def test_command(command, selector, arguments, profile):
    if selector.startswith(("//bridge/haskell:", "root//bridge/haskell:")):
        status = check_haskell_projection()
        if status:
            return status
    (pattern, package, targets), = select([selector], profile)
    if command == "tests" and package:
        listing = [(name, sorted(tags(attrs) & TEST_KINDS)) for name, attrs in targets.items()]
        if not any(kinds for _, kinds in listing):
            raise ValueError(f"{pattern} has no test suites")
        for name, kinds in sorted(listing):
            if kinds:
                print(name, kinds[0].removeprefix("tidepool_"))
        return 0
    if package:
        targets = {k: v for k, v in targets.items() if "tidepool_ordinary" in tags(v)}
    if not targets:
        raise ValueError(f"{pattern} has no ordinary tests")
    if arguments and len(targets) != 1:
        raise ValueError("choose one test target for these options:\n" + "\n".join(targets))
    for name, attrs in targets.items():
        kinds = tags(attrs)
        if attrs["buck.type"] != "sh_test" or "tidepool_support_process" in kinds:
            raise ValueError(f"{name} is not a runnable test")
        if command == "tests":
            if not kinds & TEST_KINDS:
                raise ValueError(f"{name} does not declare a discovery protocol")
            arguments = ["--list-tests" if "haskell_component_suite" in kinds else "--list"]
        elif any(arg.split("=")[0] in {"--list", "--list-tests", "-l", "--help", "-h", "--resource-env", "--"}
                 or arg.startswith(("--execution-", "--declared-", "-h", "-l")) for arg in arguments):
            raise ValueError("use 'just tests' for discovery. Test policy belongs to the target")
    return execute_tests(targets, profile, arguments=arguments, details=True)


def execute_tests(targets, profile, *, arguments=(), details=False):
    # The OSS executor has a command-wide deadline. Keep the fresh corpus
    # separate so its longer allowance cannot extend the other suites.
    fresh = "//bridge/haskell:corpus_suite_test"
    if fresh in targets and len(targets) > 1:
        status = execute_tests({fresh: targets[fresh]}, profile, details=details)
        if status:
            return status
        targets = {k: v for k, v in targets.items() if k != fresh}
    timeouts = [v["test_rule_timeout_ms"] for v in targets.values()
                if v.get("test_rule_timeout_ms") is not None]
    if (fresh in targets and not timeouts) or any(type(t) is not int or t <= 0 for t in timeouts):
        raise ValueError("invalid declared rule timeout")
    extra = ["--timeout", str((max(timeouts) + 999) // 1000)] if timeouts else []
    if arguments:
        extra.extend(["--test-arg", *arguments])
    return buck("test", list(targets), profile=profile, extra=extra, details=details)


def check_haskell_projection():
    return subprocess.call([sys.executable, "scripts/buck2-haskell-components.py", "--check"], cwd=ROOT)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=PROFILES, default="fast-dev")
    parser.add_argument("command", choices=("build", "check", "compile-tests", "lint", "tests",
                                            "test", "quick", "verify", "fixtures-check", "g3-contracts"))
    parser.add_argument("targets", nargs=argparse.REMAINDER)
    options = parser.parse_args(argv)
    command, profile, args = options.command, options.profile, options.targets
    execute = partial(buck, profile=profile)
    if command in ("quick", "verify", "g3-contracts") and args:
        parser.error(f"{command} takes no arguments")
    if command == "build":
        return execute("build", build_targets(args, profile))
    if command in ("test", "tests"):
        if not args or (command == "tests" and len(args) != 1):
            parser.error(f"{command} requires one package or label")
        return test_command(command, args[0], args[1:], profile)
    if command in ("check", "compile-tests", "lint"):
        return execute("build", compilation(command, args, profile), preemptible=command == "check")
    if command == "g3-contracts":
        return execute("build", ["//scripts:g3_contract_check"])
    if command == "quick":
        # The derive crate has no unit harness.
        return execute("build", ["//tidepool/bridge-derive:tidepool_bridge_derive[static_pic]"]) or execute_tests(
            query(QUICK, profile), profile)
    cohorts = (args or COHORTS) if command == "fixtures-check" else COHORTS
    if set(cohorts) - set(COHORTS) or len(set(cohorts)) != len(cohorts):
        raise ValueError(f"unknown or duplicate cohorts {cohorts!r}, available: {', '.join(COHORTS)}")
    corpus = ["//bridge/haskell:corpus_" + c.replace("-", "_") + "_test" for c in cohorts]
    if command == "fixtures-check":
        return execute("build", ["//bridge/haskell:probe_opacity"]) or execute_tests(
            query(corpus, profile), profile, details=True)
    if command == "verify":
        status = check_haskell_projection() or execute("build", ["//bridge/protocol:snapshots_check"])
        if status:
            return status
        status = execute("build", compilation("lint", [], profile) + ["//bridge/haskell:probe_opacity"])
        if status:
            return status
        targets = query(["//bridge/haskell:", *packages().values()], profile)
        tests = {k: v for k, v in targets.items()
                 if tags(v) & {"tidepool_ordinary", "haskell_component_suite"}}
        if not any("haskell_component_suite" in tags(v) for v in tests.values()):
            raise ValueError("no Haskell component suites discovered")
        required = [*corpus,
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
        ]
        tests.update({name: targets[name] for name in required})
        return execute_tests(tests, profile)
    raise ValueError(f"unsupported command {command}")


if __name__ == "__main__":
    try:
        sys.exit(main())
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
    except (ValueError, KeyError, OSError) as error:
        print(f"native workflow: {error}", file=sys.stderr)
        sys.exit(2)
