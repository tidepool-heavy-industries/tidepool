"""Schedule fixed live trial slots and account for each attempt exactly once."""
from collections import Counter
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
import fcntl
import hashlib
import importlib
import json
import os
from pathlib import Path
import random
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import traceback
from uuid import UUID

SCENARIOS = ("diamond", "nested", "callable", "declaration", "shared_worker")
BLOCKS = 6
DEADLINE = 30 * 60
CLI = Path(__file__).resolve().parents[1] / "qualify-agent-sharing.py"


def read(path):
    return json.loads(path.read_bytes())


def write(path, value):
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as stream:
        json.dump(value, stream, indent=2, allow_nan=False)
        stream.write("\n")
    os.replace(stream.name, path)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def clean_source(repo=None):
    repo = (repo or CLI.parents[1]).resolve(strict=True)
    top = subprocess.check_output(["git", "rev-parse", "--show-toplevel"], cwd=repo, text=True).strip()
    if Path(top).resolve() != repo:
        raise ValueError("workload checkout must be the Git worktree root")
    if subprocess.check_output(["git", "--no-replace-objects", "status", "--porcelain",
                                "--untracked-files=all", "--ignore-submodules=none"], cwd=repo):
        raise ValueError("qualification requires a clean source checkout")
    return subprocess.check_output(["git", "--no-replace-objects", "rev-parse", "HEAD"], cwd=repo, text=True).strip()


def check_workload(checkout, selection):
    if clean_source(checkout) != selection["source"]:
        raise ValueError("workload checkout differs from the frozen source revision")
    if not Path(selection["entrypoint"]).resolve(strict=True).is_relative_to(checkout / "buck-out"):
        raise ValueError("workload checkout does not own the frozen production package")
    scripts = checkout / "scripts"
    paths = ["scripts/qualify-agent-sharing.py", "scripts/agent_sharing", "scripts/deepseek-usage-report.py"]
    listing = subprocess.check_output(["git", "--no-replace-objects", "ls-tree", "-rz",
                                       selection["source"], "--", *paths], cwd=checkout)
    tracked = set()
    for row in listing.split(b"\0"):
        if not row:
            continue
        metadata, name = row.split(b"\t", 1)
        mode, kind, blob = metadata.split()
        path = checkout / os.fsdecode(name)
        if mode not in (b"100644", b"100755") or kind != b"blob" or path.resolve() != path:
            raise ValueError(f"invalid frozen workload file: {path}")
        contents = path.read_bytes()
        actual = hashlib.sha1(b"blob " + str(len(contents)).encode() + b"\0" + contents).hexdigest()
        if actual != blob.decode():
            raise ValueError(f"workload file differs from frozen Git bytes: {path}")
        tracked.add(path)
    for path in (scripts / "agent_sharing").rglob("*"):
        if (path.is_file() and "__pycache__" not in path.parts and path not in tracked):
            raise ValueError(f"untracked frozen workload file: {path}")


def build_receipt(receipt):
    source = clean_source()
    path = subprocess.check_output([
        "bash", "scripts/buck2-run.sh", "build", "--local-only", "-c", "remote.enabled=false",
        "-c", "tidepool.profile=production", "--show-full-simple-output", "//build/package:local_runtime",
    ], cwd=CLI.parents[1], text=True).strip()
    runtime = Path(path).resolve(strict=True)
    descriptor = runtime / "share/exomonad/runtime-inputs.json"
    data = read(descriptor)
    if data["profile"] != "production" or Path(data["root"]) != runtime or source != clean_source():
        raise ValueError("build did not retain a production package on the selected revision")
    workspace = subprocess.check_output(["git", "rev-parse", "HEAD:.exomonad/workspace"],
                                        cwd=CLI.parents[1], text=True).strip()
    if read(runtime / "share/exomonad/workspace-gitlink.json")["revision"] != workspace:
        raise ValueError("built workspace differs from the source gitlink")
    programs = {key: digest(Path(record["path"])) for key, record in data["programs"].items()}
    if programs != {key: record["sha256"] for key, record in data["programs"].items()}:
        raise ValueError("built program digest differs from its descriptor")
    receipt.parent.mkdir(parents=True, exist_ok=True)
    retained = receipt.with_name(f"runtime-{digest(descriptor)}.json")
    shutil.copyfile(descriptor, retained)
    new_receipt = {"source": source, "workspace": workspace, "descriptor": str(retained),
                   "sha256": digest(retained), "programs": programs, "entrypoint": str(runtime / "bin/exomonad")}
    if receipt.exists() and read(receipt) != new_receipt:
        raise ValueError("choose a new receipt path for a different build")
    write(receipt, new_receipt)


def schedule(seed):
    rng = random.Random(seed)
    slots = []
    for block in range(1, BLOCKS + 1):
        cases = list(SCENARIOS)
        rng.shuffle(cases)
        for i, scenario in enumerate(cases, 1):
            slots.append({"slot": f"{block:02d}-{i}-{scenario}", "block": block, "scenario": scenario})
    return slots


def drive(scenario, root):
    module = importlib.import_module(f"agent_sharing.scenarios.{scenario}.driver")
    module.run(root)


def drive_before(scenario, root, remaining):
    if remaining <= 0:
        raise TimeoutError("workflow deadline reached at admission")
    with (root / "driver.log").open("xb") as stream:
        with subprocess.Popen(
            [sys.executable, "-B", str(CLI), "drive", scenario, str(root)],
            stdout=stream, stderr=subprocess.STDOUT, start_new_session=True,
        ) as process:
            try:
                return process.wait(timeout=remaining)
            except BaseException:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                process.wait()
                raise


def check_selection(admission, selection, slot):
    for field, selected in (("source", "source"), ("sha256", "descriptor_sha256"),
                            ("workspace", "workspace"), ("config_sha256", "config_sha256")):
        if field not in admission or selected not in selection or admission[field] != selection[selected]:
            raise ValueError(f"{slot}: admission {field} differs from frozen campaign selection")


def check_recorded_pass(result, run_id, scenario):
    if not result["passed"]:
        return
    key = result["slot"]
    verified = result.get("verification")
    if (run_id is None or not isinstance(verified, dict) or verified.get("passed") is not True
            or verified.get("status") != "passed" or verified.get("semantic") != "passed"
            or verified.get("run_id") != run_id or verified.get("scenario") != scenario
            or verified.get("autonomous") is not True or verified.get("cleanup") != "confirmed"
            or result.get("cleanup") != "confirmed" or result.get("capacity_released") is not True):
        raise ValueError(f"{key}: pass lacks matching verified autonomous result and cleanup")
    if not isinstance(verified.get("observed"), dict) or not verified["observed"]:
        raise ValueError(f"{key}: pass lacks a recorded scenario observation")
    generation = verified.get("host_generation")
    stop = result.get("attempt_stop")
    if (type(generation) is not int or not 0 < generation < 2**64 or not isinstance(stop, dict)
            or stop.get("outcome") != "confirmed" or stop.get("run_id") != run_id
            or type(stop.get("host_generation")) is not int or stop["host_generation"] != generation):
        raise ValueError(f"{key}: pass lacks matching recorded verification and stop generations")


def slot_evidence(campaign, slot, selection):
    key, scenario = slot["slot"], slot["scenario"]
    root = campaign / "trials" / key
    path = campaign / "admissions" / f"{key}.json"
    admission = read(path) if path.exists() else None
    run_id = None
    if path.exists():
        if not isinstance(admission, dict):
            raise ValueError(f"{key}: invalid external admission")
        check_selection(admission, selection, key)
        run_id = admission.get("run_id")
        if (not isinstance(run_id, str) or str(UUID(run_id)) != run_id or admission.get("scenario") != scenario
                or admission.get("workspace_path") != str((root / "workspace").resolve())
                or not root.is_dir()):
            raise ValueError(f"{key}: admission differs from scheduled slot")
    result_path = root / "result.json"
    result = read(result_path) if result_path.exists() else None
    if result_path.exists():
        if not isinstance(result, dict):
            raise ValueError(f"{key}: invalid stored result")
        if any(type(result.get(k)) is not type(slot[k]) or result[k] != slot[k]
               for k in ("slot", "block", "scenario")):
            raise ValueError(f"{key}: result differs from scheduled slot")
        if result.get("run_id") != run_id:
            raise ValueError(f"{key}: result run differs from external admission")
        passed = result.get("passed")
        if type(passed) is not bool or passed != (result.get("status") == "passed"):
            raise ValueError(f"{key}: inconsistent pass status")
        check_recorded_pass(result, run_id, scenario)
    return run_id, result


def campaign_evidence(campaign, selection, *, expected_slots=None):
    slots = selection["slots"]
    if slots != (schedule(selection["seed"]) if expected_slots is None else expected_slots):
        raise ValueError("campaign slots differ from its seeded schedule")
    owners = {}
    results = {}
    for slot in slots:
        run_id, result = slot_evidence(campaign, slot, selection)
        key = slot["slot"]
        if run_id is not None:
            if run_id in owners:
                raise ValueError(f"{key} and {owners[run_id]} share admitted run {run_id}")
            owners[run_id] = key
        results[key] = result
    return results


def run_slot(campaign, slot, entry, config, selection):
    from .evidence import preserve_attempt_stop, verify_trial
    from .host import start, stop
    from .observations import observe

    key, scenario = slot["slot"], slot["scenario"]
    root = campaign / "trials" / key
    result_path = root / "result.json"
    admission_path = campaign / "admissions" / f"{key}.json"
    if result_path.exists():
        run_id, previous = slot_evidence(campaign, slot, selection)
        admitted = read(admission_path) if run_id else None
        stop(root, entry, admitted=admitted)
        if admitted:
            previous = reported_attempt(root, admitted, previous)
        # The stored verdict describes the original attempt. The latest stop
        # receipt establishes current capacity independently of that verdict.
        return {**previous, "capacity_released": True}
    resumed = root.exists()
    root.mkdir(mode=0o700, exist_ok=True)
    start_time = time.time()
    deadline = time.monotonic() + DEADLINE
    if not resumed:
        write(root / "attempt.json", {**slot, "started": start_time})
    attempt = read(root / "attempt.json") if (root / "attempt.json").exists() else {}
    result = {**slot, "passed": False, "status": "interrupted" if resumed else "launch_failed",
              "cleanup": "unknown", "started": attempt.get("started", start_time)}
    admission = None
    try:
        if resumed:
            if admission_path.exists():
                admission = read(admission_path)
        else:
            admission = start(root, scenario, entry, config, package=campaign / "package.json",
                              deadline=deadline, config_sha256=selection["config_sha256"])
            write(admission_path, admission)
            check_selection(admission, selection, key)
            write(root / "execution.json", {"schema": 1, "run_id": admission["run_id"],
                  "scenario": scenario, "autonomous": True, "interventions": []})
            result["status"] = "driver_error"
            rc = drive_before(scenario, root, deadline - time.monotonic())
            result["driver_exit"] = rc
            if rc == 124:
                result["status"] = "timeout"
            elif rc == 2:
                result["status"] = "incomplete_turn"
            elif rc == 0:
                result["status"] = "pending_verification"
    except (TimeoutError, subprocess.TimeoutExpired):
        result["status"] = "timeout"
    except Exception:
        (root / "attempt-error.log").write_text(traceback.format_exc())
    finally:
        work_finished = time.monotonic()
        try:
            proof = stop(root, entry, admitted=admission)
            if not admission and proof and proof["outcome"] == "host_not_admitted":
                result["host_capacity"] = proof
            result["capacity_released"] = True
        except Exception:
            (root / "stop-error.log").write_text(traceback.format_exc())
    finished = time.time()
    if not resumed and work_finished > deadline:
        result["status"] = "timeout"
    if admission:
        preserve_attempt_stop(root)
        from .autonomy import capture
        try:
            capture(root, admission["run_id"])
        except Exception:
            (root / "autonomy-error.log").write_text(traceback.format_exc())
        result["run_id"] = admission["run_id"]
        try:
            verified = verify_trial(root, admission_path)
            result["attempt_stop"] = original_settlement(root, admission)
            if verified["passed"] and result["attempt_stop"]["outcome"] != "confirmed":
                verified = {**verified, "passed": False, "status": "unverified"}
            result["verification"] = verified
            result["cleanup"] = verified["cleanup"]
            if result["status"] == "pending_verification" or (
                result["status"] == "driver_error" and verified["status"] in ("wrong_result", "intervened")
            ):
                result["status"] = verified["status"]
                result["passed"] = verified["passed"]
        except Exception:
            (root / "verify-error.log").write_text(traceback.format_exc())
            if result["status"] == "pending_verification":
                result["status"] = "invalid"
        try:
            result["observations"] = observe(root, admission["run_id"])
        except Exception:
            (root / "observation-error.log").write_text(traceback.format_exc())
            result["observations"] = {"scope": "unavailable"}
    if not (root / "init.log").exists() and not (root / "init.json").exists():
        result["cleanup"] = "not_started"
    result["elapsed_seconds"] = round(finished - result["started"], 3)
    write(result_path, result)
    print(f"{key} {result['status']} ({result['elapsed_seconds']}s)", file=sys.stderr, flush=True)
    return result


def frozen_inputs(package_path, config, seed, workload_checkout=None):
    package = read(package_path)
    source = clean_source(workload_checkout)
    if package["source"] != source:
        raise ValueError("campaign requires the clean source revision selected by the build receipt")
    descriptor = Path(package["descriptor"])
    entry = Path(package["entrypoint"]).resolve(strict=True)
    active = entry.parents[1] / "share/exomonad/runtime-inputs.json"
    if digest(descriptor) != package["sha256"] or digest(active) != package["sha256"]:
        raise ValueError("production descriptor differs from the supplied build receipt")
    policy = {"deadline_seconds": DEADLINE, "slots": schedule(seed)}
    if workload_checkout is not None:
        check_workload(workload_checkout, package)
        policy = workload_call(workload_checkout, package["source"], "policy", seed)
    return {"schema": 1, "source": source, "workspace": package["workspace"], "descriptor_sha256": package["sha256"],
            "config_sha256": digest(config), "entrypoint": str(entry),
            "seed": seed, **policy}


def check_campaign_package(campaign, selection):
    retained = read(campaign / "package.json")
    descriptor = campaign / "package-descriptor.json"
    if (any(selection[key] != retained[key] for key in ("source", "workspace", "entrypoint"))
            or retained["descriptor"] != str(descriptor)
            or retained["sha256"] != selection["descriptor_sha256"] or digest(descriptor) != retained["sha256"]):
        raise ValueError("retained package differs from the frozen campaign")
    return retained


def workload_call(checkout, revision, operation, subject, slot_inputs=None, config=None):
    # A fresh interpreter keeps the frozen package's absolute and relative
    # imports together, including its host launcher, drivers and verifiers.
    code = """
import json, sys
from pathlib import Path
sys.path.insert(0, str(Path.cwd() / 'scripts'))
from agent_sharing import campaign
operation, subject, slot_inputs, config = json.load(sys.stdin)
if operation == 'policy':
    json.dump(dict(slots=campaign.schedule(int(subject)), deadline_seconds=campaign.DEADLINE), sys.stdout)
elif operation == 'report':
    json.dump(campaign.report(Path(subject)), sys.stdout)
elif operation == 'verify':
    from agent_sharing.evidence import verify_trial
    json.dump(verify_trial(Path(subject), Path(config)), sys.stdout)
elif operation == 'slot':
    slot, selection = slot_inputs
    campaign.run_slot(Path(subject), slot, Path(selection['entrypoint']), Path(config), selection)
else:
    raise ValueError(operation)
"""
    # The original driver starts its own Python child. Apply the same import
    # boundary there and leave both the checkout and its existing bytecode alone.
    with tempfile.TemporaryDirectory() as temporary:
        snapshot = Path(temporary) / "workload"
        cache = str(Path(temporary) / "pycache")
        # Drivers may import helpers long after admission. Read them from one
        # private Git tree even if the operator's checkout subsequently moves.
        subprocess.run(["git", "--no-replace-objects", "clone", "-q", "--shared", "--local", "--no-tags",
                        "--single-branch", "--no-checkout", checkout, snapshot], check=True)
        subprocess.run(["git", "--no-replace-objects", "restore", "--source", revision,
                        "--worktree", "--", "scripts"], cwd=snapshot, check=True)
        env = {key: value for key, value in os.environ.items() if not key.startswith("PYTHON")}
        env.update(PYTHONDONTWRITEBYTECODE="1", PYTHONNOUSERSITE="1", PYTHONPYCACHEPREFIX=cache)
        result = subprocess.run([sys.executable, "-I", "-S", "-B", "-X", f"pycache_prefix={cache}", "-c", code],
                                cwd=snapshot, env=env, input=json.dumps([operation, str(subject), slot_inputs,
                                str(config) if config else None]), text=True,
                                stdout=None if operation == "slot" else subprocess.PIPE, check=True)
    if operation != "slot":
        return json.loads(result.stdout)


def run_frozen_slot(checkout, campaign, slot, config, selection):
    from .evidence import capacity_evidence
    from .host import stop
    check_workload(checkout, selection)
    check_campaign_package(campaign, selection)
    key = slot["slot"]
    root = campaign / "trials" / key
    run_id, original = slot_evidence(campaign, slot, selection)
    completed = original is not None
    if not completed:
        workload_call(checkout, selection["source"], "slot", campaign, (slot, selection), config)
        run_id, original = slot_evidence(campaign, slot, selection)
        if original is None:
            raise ValueError(f"{key}: frozen workload did not publish its original result")
    admission = read(campaign / "admissions" / (key + ".json")) if run_id else None
    if completed or not original.get("capacity_released") or admission is None:
        proof = stop(root, Path(selection["entrypoint"]), admitted=admission)
    else:
        proof = capacity_evidence(root, admission)
    if admission is not None:
        if not proof or proof["run_id"] != run_id or proof["outcome"] != "released":
            raise ValueError(f"{key}: unconfirmed host capacity")
        write(root / "capacity.json", proof)
    elif proof is not None and proof["outcome"] == "host_not_admitted":
        write(root / "prelaunch-capacity.json", proof)
    return original


def run_campaign(campaign, package_path, config, seed, *, workload_checkout=None):
    manifest = campaign / "campaign.json"
    if workload_checkout is not None and not manifest.is_file():
        raise ValueError("workload checkout recovery requires an existing frozen campaign")
    campaign.mkdir(parents=True, exist_ok=True, mode=0o700)
    with (campaign / ".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        selection = frozen_inputs(package_path, config, seed, workload_checkout)
        if manifest.exists():
            if read(manifest) != selection:
                raise ValueError("existing campaign has different frozen inputs")
        else:
            for subdir in ("trials", "admissions"):
                (campaign / subdir).mkdir(exist_ok=True)
            package = read(package_path)
            descriptor = campaign / "package-descriptor.json"
            shutil.copyfile(package["descriptor"], descriptor)
            write(campaign / "package.json", {**package, "descriptor": str(descriptor)})
            write(manifest, selection)
        if workload_checkout is not None:
            retained = check_campaign_package(campaign, selection)
            if retained != {**read(package_path), "descriptor": str(campaign / "package-descriptor.json")}:
                raise ValueError("retained campaign package differs from the frozen build receipt")
        campaign_evidence(campaign, selection, expected_slots=selection["slots"] if workload_checkout else None)
        entry = Path(selection["entrypoint"])

        def execute(slot):
            if workload_checkout is not None:
                run_frozen_slot(workload_checkout, campaign, slot, config, selection)
                return
            if clean_source() != selection["source"]:
                raise ValueError("source revision changed since campaign admission")
            result = run_slot(campaign, slot, entry, config, selection)
            if not result.get("capacity_released"):
                raise RuntimeError(f"{slot['slot']} has unconfirmed host shutdown. See its stop receipt.")

        # A crash may leave live hosts anywhere in the current block. Settle
        # every attempted slot before admitting a new one on resume.
        remaining = []
        for slot in selection["slots"]:
            if (campaign / "trials" / slot["slot"]).exists():
                execute(slot)
            else:
                remaining.append(slot)
        for block in dict.fromkeys(slot["block"] for slot in selection["slots"]):
            if frozen_inputs(package_path, config, seed, workload_checkout) != selection:
                raise ValueError("campaign inputs changed after admission")
            rows = [slot for slot in remaining if slot["block"] == block]
            with ThreadPoolExecutor(max_workers=2) as pool:
                active = {pool.submit(execute, slot) for slot in rows[:2]}
                queued = iter(rows[2:])
                while active:
                    done, active = wait(active, return_when=FIRST_COMPLETED)
                    for job in done:
                        job.result()
                    for _ in done:
                        slot = next(queued, None)
                        if slot is not None:
                            active.add(pool.submit(execute, slot))


def original_settlement(root, admission, recorded=None, verified_generation=None):
    from .evidence import EVIDENCE_ERRORS, attempt_stop, match
    try:
        proof = attempt_stop(root, admission)
        if recorded is not None:
            match(proof, recorded, "recorded original stop")
        if verified_generation is not None:
            match(proof["host_generation"], verified_generation, "original verified host generation")
        return proof
    except EVIDENCE_ERRORS as error:
        return {"run_id": admission["run_id"], "outcome": "unverified", "reason": str(error)}


def reported_attempt(root, admission, result):
    from .evidence import EVIDENCE_ERRORS, check_authored_workspace
    check_recorded_pass(result, admission["run_id"], admission["scenario"])
    proof = original_settlement(root, admission, result.get("attempt_stop"),
                                (result.get("verification") or {}).get("host_generation"))
    result = {**result, "attempt_stop": proof}
    if result["passed"]:
        try:
            check_authored_workspace(read(root / "trial.json"), admission)
        except EVIDENCE_ERRORS as error:
            result["workspace_error"] = str(error)
        if proof["outcome"] != "confirmed" or "workspace_error" in result:
            result.update(recorded_status=result["status"], status="unverified", passed=False)
    return result


def report(campaign, *, workload_checkout=None):
    from .evidence import settlement_report
    manifest = read(campaign / "campaign.json")
    if workload_checkout is not None:
        check_workload(workload_checkout, manifest)
        check_campaign_package(campaign, manifest)
        policy = workload_call(workload_checkout, manifest["source"], "policy", manifest["seed"])
        stored = campaign_evidence(campaign, manifest, expected_slots=policy["slots"])
        summary = workload_call(workload_checkout, manifest["source"], "report", campaign)
        check_workload(workload_checkout, manifest)
        for row in summary['slots']:
            root = campaign / 'trials' / row['slot']
            capacity = root / 'capacity.json'
            if not row["passed"] and not capacity.exists():
                continue
            admission = read(campaign / 'admissions' / (row['slot'] + '.json'))
            if row["passed"]:
                original = stored[row["slot"]]
                if not original or not original["passed"] or row.get("run_id") != original["run_id"]:
                    raise ValueError(f"{row['slot']}: frozen pass differs from the stored attempt")
                checked = reported_attempt(root, admission, original)
                if not checked["passed"]:
                    raise ValueError(f"{row['slot']}: frozen pass lacks original evidence: "
                                     f"{checked.get('workspace_error') or checked['attempt_stop'].get('reason')}")
            if capacity.exists():
                from .evidence import EVIDENCE_ERRORS, capacity_evidence
                try:
                    proof = capacity_evidence(root, admission)
                    if proof != read(capacity):
                        raise ValueError("recorded capacity differs from current host evidence")
                    row['latest_capacity'] = proof
                except EVIDENCE_ERRORS as error:
                    row['latest_capacity'] = {'outcome': 'unverified', 'reason': str(error)}
        return summary
    stored = campaign_evidence(campaign, manifest)
    slots = []
    totals = {case: Counter() for case in SCENARIOS}
    for slot in manifest["slots"]:
        root = campaign / "trials" / slot["slot"]
        path = root / "result.json"
        result = stored[slot["slot"]]
        if result is None:
            result = {
                **slot, "status": "unfinished" if root.exists() else "not_started", "passed": False}
        if not path.exists() and (root / "attempt.json").is_file():
            result["started"] = read(root / "attempt.json")["started"]
            result["cleanup"] = "unknown"
        diagnosis = root / "diagnosis.json"
        if diagnosis.exists():
            details = read(diagnosis)
            if (details.get("slot") != slot["slot"] or details.get("run_id") != result.get("run_id")
                or details.get("category") not in ("product_failure", "provider_failure", "infrastructure_failure",
                    "invalid_evidence", "agent_error", "unresolved") or not details.get("evidence")):
                raise ValueError(f"invalid diagnosis for {slot['slot']}")
            result["result_diagnosis"] = details
        if result.get("run_id"):
            admission = read(campaign / "admissions" / (slot["slot"] + ".json"))
            result = reported_attempt(root, admission, result)
            result["latest_cleanup"] = settlement_report(root, admission)
        slots.append(result)
        counts = totals[slot["scenario"]]
        counts["planned"] += 1
        counts["verified_autonomous_passes"] += int(result["passed"])
        counts[result["status"]] += 1
        if result.get("result_diagnosis"):
            counts["confirmed_" + result["result_diagnosis"]["category"]] += 1
        verification = result.get("verification", {})
        if verification.get("autonomous") is False:
            counts["operator_interventions"] += 1
        metrics = result.get("observations", {})
        if isinstance(metrics.get("compile_rejections"), int) and metrics["compile_rejections"] > 0:
            counts["trials_with_compile_rejection"] += 1
        if isinstance(metrics.get("provider_failures"), int) and metrics["provider_failures"] > 0:
            counts["trials_with_provider_failure"] += 1
        if "started" in result:
            counts["attempted"] += 1
            counts["unconfirmed_cleanup"] += int(result["cleanup"] not in ("confirmed", "not_started"))
    measurements = {}
    for scenario in SCENARIOS:
        group = [row for row in slots if row["scenario"] == scenario]
        elapsed = [row["elapsed_seconds"] for row in group if "elapsed_seconds" in row]
        measured = {"elapsed_trials": len(elapsed), "median_elapsed_seconds": statistics.median(elapsed) if elapsed else None,
                    "elapsed_range_seconds": [min(elapsed), max(elapsed)] if elapsed else None}
        observations = [row["observations"] for row in group if isinstance(row.get("observations"), dict)]
        for unit in ("input_tokens", "output_tokens"):
            values = [obs[unit] for obs in observations if type(obs.get(unit)) is int]
            measured[unit] = sum(values) if values else None
            measured[unit + "_trials"] = len(values)
            measured[unit + "_requests"] = sum(obs["scope"].get(unit + "_requests", 0)
                for obs in observations if isinstance(obs.get("scope"), dict))
        issued = [obs["scope"]["issued_provider_requests"] for obs in observations
                  if isinstance(obs.get("scope"), dict) and "issued_provider_requests" in obs["scope"]]
        measured["issued_provider_requests"] = sum(issued) if issued else None
        measurements[scenario] = measured
    return {"source": manifest["source"], "outcome_scope": "original_attempt", "by_scenario": totals, "measurements": measurements, "slots": slots}
