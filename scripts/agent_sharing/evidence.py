"""Offline verification of one admitted production agent-sharing run."""
import hashlib
from importlib import import_module
import json
import os
from pathlib import Path
import re
import tempfile
from uuid import UUID

from . import autonomy
from .campaign import SCENARIOS
from .identity import u64

PROGRAMS = {"host": "exomonad", "frontend": "tidepool-extract",
            "worker": "tidepool-extract-worker", "view_helper": "exomonad-view-helper"}
CLEANUP_FLAGS = ("host_service_stopped", "host_lease_released", "compiler_retired", "tmux_removed")
INVALID = (ValueError, KeyError, TypeError, IndexError, AttributeError)
EVIDENCE_ERRORS = (OSError, ModuleNotFoundError, *INVALID)


class StaleEvidence(ValueError):
    """An identified artifact belongs to a different admission."""


class UnavailableEvidence(ValueError):
    """An operation ended before the required evidence could be issued."""


class FailedHostRun(ValueError):
    """The issued terminal receipt records a failure after root admission."""


def require(condition, message):
    if not condition:
        raise ValueError(message)


def match(actual, expected, name):
    if actual != expected:
        raise StaleEvidence(f"{name} differs from the admitted identity")


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON field {key!r}")
        result[key] = value
    return result


def parse(path, data):
    value = json.loads(data, object_pairs_hook=unique_object)
    require(isinstance(value, dict), f"{path.name} must contain an object")
    return value


def read(path):
    return parse(path, path.read_bytes())


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def absolute(value, field):
    require(isinstance(value, str) and Path(value).is_absolute() and ".." not in Path(value).parts,
            f"{field} must be an absolute path")
    return Path(value)


def owned(run_root, path):
    require(path.resolve().is_relative_to(run_root.resolve()), f"{path.name} escapes the run root")
    return path


def schema(record):
    require(type(record["schema"]) is int and record["schema"] == 1, "unsupported evidence schema")


def validate_admission(record):
    schema(record)
    require(record["scenario"] in SCENARIOS, "unknown scenario")
    require(str(UUID(record["run_id"])) == record["run_id"], "invalid run identity")
    for field in ("source", "workspace"):
        require(re.fullmatch("[0-9a-f]{40}", record[field]), f"invalid {field} revision")
    require(set(record["programs"]) == PROGRAMS.keys(), "expected four admitted programs")
    for value in [record["sha256"], record["workspace_bundle_sha256"], *record["programs"].values()]:
        require(re.fullmatch("[0-9a-f]{64}", value), "invalid admission digest")
    for field in ("descriptor", "run_root", "workspace_path"):
        absolute(record[field], field)


def lifecycle(root, operation, admitted):
    return lifecycle_value(read(root / (operation + ".json")), operation, admitted)


def lifecycle_value(record, operation, admitted):
    schema(record)
    require(record["kind"] == "exomonad-lifecycle" and record["operation"] == operation,
            f"expected {operation} lifecycle receipt")
    result = record["result"]
    if result["outcome"] == "failed":
        return result
    require(result["outcome"] == "succeeded", f"{operation} did not succeed")
    value = result["value"]
    require(value["kind"] == {"init": "started", "stop": "stopped"}[operation],
            f"expected completed {operation}")
    match(value["run_id"], admitted["run_id"], f"{operation} run")
    match(value["run_root"], admitted["run_root"], f"{operation} run root")
    return value


def started_generation(start, admitted):
    match(start["workspace"], admitted["workspace_path"], "started workspace")
    match(start["status"]["workspace"], admitted["workspace_path"], "started status workspace")
    match(start["status"]["run_id"], admitted["run_id"], "started status run")
    generation = start["status"]["host_generation"]
    require(type(generation) is int and 0 < generation < 2**64, "invalid original host generation")
    return generation


def check_authored_workspace(trial, admitted):
    revision = admitted.get("authored_workspace")
    if revision is None:
        raise UnavailableEvidence("admission did not retain the staged workspace revision")
    require(isinstance(revision, str) and re.fullmatch("[0-9a-f]{40}", revision),
            "invalid staged workspace revision")
    match(trial["workspace"], revision, "staged workspace revision")


def runtime_evidence(root, admitted):
    expected = admitted["programs"]
    descriptor = Path(admitted["descriptor"])
    contents = descriptor.read_bytes()
    match(hashlib.sha256(contents).hexdigest(), admitted["sha256"], "package descriptor")
    package = parse(descriptor, contents)
    trial = read(root / "trial.json")
    check_authored_workspace(trial, admitted)
    for field, source in (("scenario", "scenario"), ("base", "source"), ("pin", "workspace"),
                          ("runtime_descriptor_sha256", "sha256"),
                          ("workspace_bundle_sha256", "workspace_bundle_sha256")):
        match(trial[field], admitted[source], f"trial {field}")

    start = lifecycle(root, "init", admitted)
    if start.get("outcome") == "failed":
        raise UnavailableEvidence("startup did not issue a completed host admission")
    run_root = Path(admitted["run_root"])
    runtime_path = owned(run_root, run_root / "runtime-inputs.json")
    match(start["runtime_inputs"], str(runtime_path), "started runtime inputs")
    runtime = read(runtime_path)
    match(runtime["run_root"], str(run_root), "retained runtime root")
    for record, kind, bundle_path in ((package, "exomonad-local-runtime", "share/exomonad/workspace.bundle"),
                                      (runtime, "exomonad-run-runtime", "runtime/workspace.bundle")):
        schema(record)
        require(record["kind"] == kind and record["profile"] == "production", f"expected production {kind}")
        match({name: row["sha256"] for name, row in record["programs"].items()}, expected, f"{kind} programs")
        match(record["inventory"][bundle_path]["sha256"], admitted["workspace_bundle_sha256"], f"{kind} bundle")
    for name, binary in PROGRAMS.items():
        path = owned(run_root, run_root / "bin" / binary)
        match(runtime["programs"][name]["path"], str(path), f"run-owned {name} path")
        match(digest(path), expected[name], f"run-owned {name} bytes")
    match(digest(owned(run_root, run_root / "runtime/workspace.bundle")),
          admitted["workspace_bundle_sha256"], "run-owned workspace bundle bytes")
    return started_generation(start, admitted)


def latest_generation(run_root):
    # An absent run directory cannot witness an unissued epoch.
    run_root.stat()
    try:
        epoch = read(owned(run_root, run_root / "host-incarnation.json"))
    except FileNotFoundError:
        return None
    require(set(epoch) == {"version", "last_incarnation"} and type(epoch["version"]) is int and epoch["version"] == 1,
            "invalid host incarnation record")
    generation = epoch["last_incarnation"]
    require(type(generation) is int and 0 < generation < 2**64, "invalid last issued host generation")
    return generation


def stop_action(stop, run_root):
    if stop.get("outcome") == "failed":
        cleanup = stop["cleanup"]
        if cleanup["outcome"] == "failed" and cleanup.get("compiler_owner"):
            owned(run_root, absolute(cleanup["compiler_owner"], "failed cleanup compiler owner"))
            return "failed", None
        return "unknown", None
    cleanup = stop["cleanup"]
    owned(run_root, absolute(cleanup["compiler_owner"], "stopped compiler owner"))
    flags = [cleanup[key] for key in CLEANUP_FLAGS]
    require(all(type(flag) is bool for flag in flags), "invalid stop cleanup flags")
    if not all(flags):
        return "failed", None
    return "confirmed", cleanup.get("host_shutdown_receipt")


def read_shutdown(admitted, generation, path):
    run_root = Path(admitted["run_root"])
    path = owned(run_root, absolute(path, "host shutdown receipt"))
    match(path, run_root / "host-shutdown" / f"{generation}.json", "last issued shutdown receipt")
    receipt = read(path)
    schema(receipt)
    match(receipt["run"], admitted["run_id"], "host shutdown run")
    require(type(receipt["host_generation"]) is int, "invalid host shutdown generation")
    match(receipt["host_generation"], generation, "host shutdown generation")
    termination = receipt["termination"]
    require(termination in ("intentional_drain", "natural_completion", "root_preparation_failed",
                            "host_run_failed", "intentional_drain_failed"),
            "unknown host termination")
    cleanup = receipt["cleanup"]
    require(set(receipt) == {"schema", "run", "host_generation", "termination", "cleanup"}
            and set(cleanup) == {"forest", "applications", "settlement"}, "invalid host shutdown fields")
    applications = [component_status(cleanup[k]) for k in ("applications", "settlement")]
    return termination, forest_status(cleanup["forest"], termination), applications


def component_status(component):
    status = component["outcome"]
    if status == "unconfirmed":
        require(set(component) == {"outcome", "detail"} and isinstance(component["detail"], str),
                "invalid unconfirmed cleanup component")
    else:
        require(status in ("confirmed", "unsupported") and set(component) == {"outcome"},
                "invalid cleanup component outcome")
    return status


def forest_status(forest, termination):
    require(isinstance(forest, list), "invalid host forest cleanup")
    if termination == "root_preparation_failed":
        require(not forest, "root preparation failed after claimed forest admission")
        return "confirmed"
    resources = [row for row in forest if row["outcome"] == "run_resources"]
    require(1 <= len(resources) <= 2 and forest[-len(resources):] == resources,
            "admitted forest lacks its terminal run resource observation")
    components = []
    actors = set()
    for row in forest[:-len(resources)]:
        kind = row["outcome"]
        actor = (u64(row["actor"]["id"], wire=False), u64(row["actor"]["incarnation"], wire=False))
        require(actor not in actors, "duplicate forest actor observation")
        actors.add(actor)
        if kind == "settled":
            require(set(row) == {"outcome", "actor", "hook", "realm", "children"}, "invalid settled actor fields")
            components.extend(component_status(row[k]) for k in ("hook", "realm", "children"))
        elif kind == "failed":
            require(set(row) == {"outcome", "actor", "detail"} and isinstance(row["detail"], str),
                    "invalid failed actor observation")
            components.append("failed")
        else:
            require(kind == "timed_out" and set(row) == {"outcome", "actor"}, "invalid actor cleanup outcome")
            components.append("failed")
    require(all(set(row) == {"outcome", "cleanup"} for row in resources), "invalid run resource fields")
    resource_states = [component_status(row["cleanup"]) for row in resources]
    if len(resources) == 2:
        require(resource_states == ["confirmed", "unconfirmed"] and all(x == "confirmed" for x in components),
                "invalid run control retirement failure")
    if "failed" in components:
        return "failed"
    return "confirmed" if all(x == "confirmed" for x in components + resource_states) else "unknown"


def issued_shutdown(admitted, generation, path):
    if path is None:
        return "unknown", None
    termination, forest, applications = read_shutdown(admitted, generation, path)
    if forest != "confirmed":
        return forest, None
    if applications != ["confirmed", "confirmed"]:
        return "unknown", None
    return "confirmed", termination


def stop_evidence(root, admitted):
    return _stop_at_latest_generation(root, admitted, latest_generation(Path(admitted["run_root"])))


def capacity_evidence(root, admitted):
    """Identify the exact stop that released this embedded host slot."""
    run_root = Path(admitted["run_root"])
    generation = latest_generation(run_root)
    report = root / "stop.json"
    contents = report.read_bytes()
    stop = lifecycle_value(parse(report, contents), "stop", admitted)
    cleanup = stop["cleanup"]
    launch = read(owned(run_root, run_root / "launch.json"))
    match(launch["version"], 2, "launch schema")
    match(launch["run_id"], admitted["run_id"], "launch run")
    match(launch["workspace"], str(root / "workspace"), "launch workspace")
    match(launch["session"], read(root / "trial.json")["session"], "launch session")
    resources = launch.get("run_resources")
    if resources is not None:
        match(resources["run_id"], admitted["run_id"], "selected run slice")
    pointer = owned(run_root, run_root / "compiler-owner.json")
    compiler = read(pointer)
    match(compiler["version"], 1, "compiler owner schema")
    owner = str(UUID(compiler["owner"]))
    match(owned(run_root, absolute(cleanup["compiler_owner"], "retired compiler owner")),
          run_root / "compiler-owners" / owner, "retired compiler owner")
    if stop.get("outcome") == "failed":
        primary = stop["primary"]
        require(primary["kind"] == "cleanup" and primary["stage"] == "host_cleanup"
                and cleanup["outcome"] == "failed" and cleanup["stage"] == "host_cleanup",
                "stop failed outside host application cleanup")
        require(generation is not None, "no issued generation for the failed stop")
        stages = ["host_stop", "host_release", "compiler_retirement", "tmux_removal"]
        if resources is not None:
            stages = ["resource_observation", *stages, "run_slice_retirement"]
        match(cleanup["confirmed_stages"], stages, "physically released shutdown stages")
        termination, forest, applications = read_shutdown(admitted, generation, cleanup["host_shutdown_receipt"])
        require(termination != "root_preparation_failed" and forest == "confirmed", "run resources are not confirmed released")
        require(applications != ["confirmed", "confirmed"], "shutdown contradicts failed host cleanup")
        settlement = "failed"
    else:
        settlement, _ = _stop_at_latest_generation(root, admitted, generation)
        if settlement != "confirmed":
            raise UnavailableEvidence("owner did not confirm trial cleanup")
        match(cleanup.get("run_slice_retired"), resources["slice"] if resources is not None else None,
              "retired run slice")
    match(report.read_bytes(), contents, "stop report during capacity observation")
    match(read(pointer), compiler, "compiler owner during capacity observation")
    match(latest_generation(run_root), generation, "host generation during capacity observation")
    return {"outcome": "released", "run_id": admitted["run_id"], "host_generation": generation,
            "settlement": settlement, "stop_sha256": hashlib.sha256(contents).hexdigest()}


def _stop_at_latest_generation(root, admitted, generation):
    run_root = Path(admitted["run_root"])
    status, path = stop_action(lifecycle(root, "stop", admitted), run_root)
    if status != "confirmed":
        return status, None
    if generation is None:
        if path is None:
            start = lifecycle(root, "init", admitted)
            if start.get("outcome") == "failed" and start["completed_action"] is None:
                match(latest_generation(run_root), None, "host generation during stop observation")
                return "confirmed", None
        return "unknown", None
    status, termination = issued_shutdown(admitted, generation, path)
    if status == "confirmed":
        match(latest_generation(run_root), generation, "host generation during stop observation")
    return status, termination


def preserve_attempt_stop(root):
    """Retain what the original attempt actually observed before a later stop can replace it."""
    archived = root / "attempt-stop.json"
    if archived.exists():
        return
    try:
        contents = (root / "stop.json").read_bytes()
    except FileNotFoundError:
        contents = b'{"kind":"unavailable","reason":"no original stop receipt"}\n'
    with tempfile.NamedTemporaryFile(dir=root) as temporary:
        temporary.write(contents)
        temporary.flush()
        os.link(temporary.name, archived)


def attempt_shutdown(root, admitted):
    """Read the stop that belongs to the original trial's issued host epoch."""
    start = lifecycle(root, "init", admitted)
    require(start.get("kind") == "started", "original host did not start")
    generation = started_generation(start, admitted)
    source = root / "attempt-stop.json"
    try:
        contents = source.read_bytes()
    except FileNotFoundError:
        source = root / "stop.json"
        contents = source.read_bytes()
    record = parse(source, contents)
    if record.get("kind") == "unavailable":
        raise UnavailableEvidence("no original stop receipt")
    stop = lifecycle_value(record, "stop", admitted)
    status, path = stop_action(stop, Path(admitted["run_root"]))
    termination = None
    if status == "confirmed":
        status, termination = issued_shutdown(admitted, generation, path)
    return status, termination, {"run_id": admitted["run_id"], "host_generation": generation,
                                "stop_receipt": source.name, "stop_sha256": hashlib.sha256(contents).hexdigest(),
                                "host_shutdown_receipt": path}


def attempt_stop(root, admitted):
    status, termination, proof = attempt_shutdown(root, admitted)
    if termination in ("host_run_failed", "intentional_drain_failed"):
        raise FailedHostRun("original host failed after root admission")
    if status != "confirmed" or termination == "root_preparation_failed":
        raise UnavailableEvidence("original attempt lacks a successful host termination")
    return {"outcome": "confirmed", **proof}


def settlement_report(root, admitted):
    latest = {"run_id": admitted["run_id"], "host_generation": None, "outcome": "unknown"}
    try:
        latest["host_generation"] = latest_generation(Path(admitted["run_root"]))
        latest["outcome"], latest["termination"] = _stop_at_latest_generation(root, admitted, latest["host_generation"])
    except EVIDENCE_ERRORS as error:
        latest["reason"] = str(error)
    return latest


def problem(error):
    if isinstance(error, FailedHostRun):
        return "host_failed", str(error)
    if isinstance(error, StaleEvidence):
        return "stale", str(error)
    if isinstance(error, (UnavailableEvidence, FileNotFoundError, PermissionError, ModuleNotFoundError)):
        return "unavailable", str(error)
    return "invalid", str(error)


def execution_evidence(root, admitted):
    execution = read(root / "execution.json")
    schema(execution)
    for field in ("scenario", "run_id"):
        match(execution[field], admitted[field], f"execution {field}")
    require(type(execution["autonomous"]) is bool and isinstance(execution["interventions"], list),
            "invalid intervention record")
    require(execution["autonomous"] == (not execution["interventions"]), "contradictory intervention record")
    return execution


def verify_trial(root: Path, admission: Path) -> dict:
    root, admission = root.resolve(), admission.resolve()
    result = {"passed": False, "status": "invalid", "scenario": None, "run_id": None,
              "semantic": "unknown", "cleanup": "unknown", "autonomous": None}
    try:
        require(not admission.is_relative_to(root), "expected an independently held admission outside the trial")
        admitted = read(admission)
        validate_admission(admitted)
    except EVIDENCE_ERRORS as error:
        result["status"], result["reason"] = problem(error)
        return result

    result.update(scenario=admitted["scenario"], run_id=admitted["run_id"])
    issues = []
    try:
        if (root / "attempt-stop.json").exists():
            result["latest_cleanup"] = settlement_report(root, admitted)
            result["cleanup"], termination, _ = attempt_shutdown(root, admitted)
        else:
            result["cleanup"], termination = stop_evidence(root, admitted)
        if termination == "root_preparation_failed":
            issues.append(("unavailable", "latest host failed before root admission"))
        elif termination in ("host_run_failed", "intentional_drain_failed"):
            issues.append(("host_failed", "latest host failed after root admission"))
        if result["cleanup"] != "confirmed":
            issues.append(("cleanup_" + result["cleanup"], "host cleanup " + result["cleanup"]))
    except EVIDENCE_ERRORS as error:
        status, result["cleanup_reason"] = problem(error)
        issues.append(("cleanup_unknown" if status == "unavailable" else status, result["cleanup_reason"]))

    try:
        result["host_generation"] = runtime_evidence(root, admitted)
        driver = import_module(f"agent_sharing.scenarios.{admitted['scenario']}.driver")
        result["observed"] = driver.verify(root, admitted["run_id"])
        require(isinstance(result["observed"], dict), "expected a scenario observation")
        result["semantic"] = "passed"
    except AssertionError as error:
        result["semantic"] = "failed"
        issues.append(("wrong_result", str(error) or "scenario assertion failed"))
    except EVIDENCE_ERRORS as error:
        issues.append(problem(error))

    try:
        execution = execution_evidence(root, admitted)
        if execution["interventions"]:
            result.update(autonomous=False, interventions=execution["interventions"])
        owner = autonomy.assess(root, admitted["run_id"])
        require(owner["status"] in ("unassisted", "intervened"), "unexpected operator input outcome")
        match(owner["run_id"], admitted["run_id"], "operator input inventory")
        result.update(autonomous=execution["autonomous"] and owner["status"] == "unassisted", operator_inputs=owner)
    except EVIDENCE_ERRORS as error:
        issues.append(problem(error))
    if result["autonomous"] is False:
        issues.append(("intervened", "operator intervention recorded"))

    if not issues:
        try:
            original = attempt_stop(root, admitted)
            match(original["host_generation"], result["host_generation"], "verified original host generation")
        except EVIDENCE_ERRORS as error:
            issues.append(problem(error))

    if issues:
        priority = ("stale", "invalid", "wrong_result", "host_failed", "cleanup_failed", "cleanup_unknown",
                    "unavailable", "intervened")
        result["status"], result["reason"] = min(issues, key=lambda issue: priority.index(issue[0]))
    else:
        result.update(status="passed", passed=True)
    return result
