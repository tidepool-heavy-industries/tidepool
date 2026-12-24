"""Seed a disposable coding task and score a reviewed solution outside it."""

import argparse
import json
import shutil
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

SEED = Path(__file__).resolve().with_name("seed")


def cases():
    # Keep the expected answers and original examples outside the working copy.
    pure, owned = json.loads((SEED / "samples.json").read_text())
    target = pure["execution"]["binary_contract"]
    name = pure["test"]
    yield "pure", True, [target, name, pure]
    yield "owned-without-diagnostics", True, [target, owned["test"], owned]
    yield "wrong-binary", False, [target + "_extra", name, pure]
    yield "partial-name", False, [target, name[:-1], pure]
    yield "missing", False, [target, name, None]
    yield "malformed", False, [target, name, []]
    for key, value in (("version", 2.0), ("passed", 1), ("execution", [])):
        yield key, False, [target, name, {**pure, key: value}]

    def execution(row, **changes):
        return [target, row["test"], {**row, "execution": {**row["execution"], **changes}}]

    yield "owned-needs-cleanup", False, execution(owned, compiler_cleanup_status="not_observed")
    for key, value in {
        "schema": True,
        "execution_family": "other",
        "status": "interrupted",
        "exit_code": 1,
        "libtest_passed": False,
        "executed_test_count": 0,
        "passed_test_count": True,
        "failed_test_count": 1,
        "ignored_test_count": 1,
        "process_cleanup_status": "not_observed",
        "hosted_cleanup_status": "unknown",
        "compiler_cleanup_status": "unknown",
        "compiler_cleanup_observation_complete": False,
    }.items():
        yield key, False, execution(pure, **{key: value})

    details = dict(pure["execution"])
    del details["diagnostic_evidence_complete"]
    details.update(
        binary_contract="//other:tests",
        hosted_cleanup_status="confirmed",
        compiler_cleanup_status="confirmed",
    )
    other = {**pure, "test": "new::case", "extra": [], "execution": details}
    yield "other-test", True, ["//other:tests", "new::case", other]
    incomplete = dict(pure["execution"])
    del incomplete["failed_test_count"]
    yield "missing-count", False, [target, name, {**pure, "execution": incomplete}]


# Only the candidate and plain JSON arguments enter the child. A timeout keeps
# a broken answer from blocking the experiment. This is not a sandbox.
RUN = """
import json, runpy, sys
accepts = runpy.run_path("evidence.py")["accepts"]
answers = []
for args in json.load(sys.stdin):
    try:
        value = accepts(*args)
        answers.append(value if type(value) is bool else None)
    except Exception:
        answers.append(None)
print(json.dumps(answers))
"""


def grade(workspace):
    names, expected, inputs = zip(*cases())
    try:
        with TemporaryDirectory() as tmp:
            shutil.copyfile(workspace / "challenge/evidence.py", Path(tmp) / "evidence.py")
            result = subprocess.run(
                [sys.executable, "-I", "-S", "-B", "-c", RUN],
                input=json.dumps(inputs), text=True, capture_output=True, check=True,
                timeout=5, cwd=tmp, env={},
            )
        answers = json.loads(result.stdout)
        if not isinstance(answers, list) or len(answers) != len(names):
            raise ValueError("invalid answer count")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        return dict(success=False, passed=0, failed=0, total=len(names), error=type(error).__name__)
    failures = [name for name, want, got in zip(names, expected, answers) if got is not want]
    return dict(
        success=not failures,
        passed=len(names) - len(failures),
        failed=len(failures),
        total=len(names),
        failures=failures,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("setup", "grade"))
    parser.add_argument("workspace", type=Path)
    args = parser.parse_args()
    if not args.workspace.is_dir():
        parser.error("workspace must be an existing directory")
    if args.action == "setup":
        target = args.workspace / "challenge"
        target.mkdir()
        for name in ("check.py", "evidence.py", "samples.json"):
            shutil.copyfile(SEED / name, target / name)
        return 0
    result = grade(args.workspace)
    print(json.dumps(result))
    return 0 if result["success"] else 1


if __name__ == "__main__":
    sys.exit(main())
