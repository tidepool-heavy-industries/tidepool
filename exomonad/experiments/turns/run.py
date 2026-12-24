#!/usr/bin/env python3
"""Submit one coding task to a fresh, prepared Exomonad workspace."""

import argparse
import json
import os
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import time
import uuid

import timeline


def save(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


def lifecycle(path, operation, kind):
    report = json.loads(path.read_bytes())
    if (report["schema"], report["kind"], report["operation"]) != (
        1, "exomonad-lifecycle", operation
    ):
        raise ValueError(f"unexpected lifecycle report in {path}")
    result = report["result"]
    if result["outcome"] != "succeeded" or result["value"]["kind"] != kind:
        raise RuntimeError(f"{operation} failed, see {path}")
    return result["value"]


def observe(db, target, operation):
    """Read one consistent snapshot of the pinned Harness store.

    A provider response can still have outstanding tools or a running hook.
    Only the settled agent head concludes a round. Ancestors, including the
    request that consumed our input, can permanently retain phase 'pending'.
    """
    run = target["run"]
    actor = target["actor"]
    incarnation = target["incarnation"]
    with db:
        db.execute("BEGIN")
        count, = db.execute(
            """SELECT count(*) FROM requests r JOIN provider_requests p
               ON p.request_id=r.id WHERE r.embedded_run=?""", (run,)
        ).fetchone()
        row = db.execute(
            """SELECT c.state, e.delivered_request, i.state, a.head_request
               FROM embedded_bindings b JOIN agents a ON a.path=b.agent_path
               LEFT JOIN embedded_inference i USING (run_id, agent_path)
               LEFT JOIN embedded_commands c ON c.run_id=b.run_id AND c.operation_id=?
               LEFT JOIN envelopes e ON e.id=c.envelope_id AND e.recipient=b.agent_path
               WHERE b.run_id=? AND b.agent_path=? AND b.incarnation=?""",
            (operation, run, actor, incarnation),
        ).fetchone()
        if not row:
            raise RuntimeError("root binding unavailable or replaced")
        command, delivered, state, head = row
        gate = json.loads(state)["state"] if state else None
        snapshot = dict(rounds=count, command=command, delivered=delivered,
                        inference=gate, head=head)
        if command in ("refused", "unconfirmed"):
            raise RuntimeError(f"input {command}")
        if gate == "blocked":
            raise RuntimeError("root inference blocked")
        if command != "input_admitted" or not delivered or not head or gate != "idle":
            return snapshot, False
        # Walk from the exact settled head. A previous unrelated answer must
        # never satisfy a new envelope even if both are visible in the store.
        final = db.execute(
            """WITH RECURSIVE lineage(id, parent_id, round_phase) AS (
                 SELECT id, parent_id, round_phase FROM requests
                 WHERE id=:head AND branch=:actor AND embedded_run=:run
                       AND embedded_incarnation=:incarnation
                 UNION
                 SELECT r.id, r.parent_id, r.round_phase FROM requests r
                 JOIN lineage l ON r.id=l.parent_id
                 WHERE r.branch=:actor AND r.embedded_run=:run
                       AND r.embedded_incarnation=:incarnation
               )
               SELECT round_phase FROM lineage WHERE id=:head
                 AND EXISTS (SELECT 1 FROM lineage WHERE id=:delivered)
                 AND NOT EXISTS (SELECT 1 FROM requests
                                 WHERE branch=:actor AND parent_id=:head)""",
            dict(target, head=head, delivered=delivered),
        ).fetchone()
        if final and final[0] in ("cancelled", "rejected"):
            raise RuntimeError(f"round {final[0]}")
        if final != ("completed",):
            return snapshot, False

        # This disposable run owns the entire forest. A worker can be reused,
        # and a single provider round may incorporate several inputs. Compare
        # exact binding heads and envelope counts, never turns per worker.
        bindings = snapshot["bindings"] = []
        quiet = True
        for path, inc, state, tip, phase, pending, inputs, delivered in db.execute(
            """SELECT b.agent_path, b.incarnation, i.state, a.head_request, h.round_phase,
                      EXISTS (SELECT 1 FROM requests r
                              WHERE r.branch=b.agent_path AND r.parent_id IS a.head_request),
                      count(t.envelope_id), count(e.delivered_request)
               FROM embedded_bindings b JOIN agents a ON a.path=b.agent_path
               LEFT JOIN embedded_inference i USING (run_id, agent_path)
               LEFT JOIN requests h ON h.id=a.head_request AND h.branch=b.agent_path
                    AND h.embedded_run=b.run_id AND h.embedded_incarnation=b.incarnation
               LEFT JOIN embedded_inputs t USING (run_id, agent_path, incarnation)
               LEFT JOIN envelopes e ON e.id=t.envelope_id AND e.recipient=b.agent_path
               WHERE b.run_id=? GROUP BY b.agent_path, b.incarnation ORDER BY b.agent_path""",
            (run,),
        ):
            gate = json.loads(state)["state"] if state else None
            bindings.append(dict(actor=path, incarnation=inc, head=tip, phase=phase,
                                 inference=gate, pending=bool(pending), inputs=inputs,
                                 delivered=delivered))
            if gate == "blocked":
                raise RuntimeError(f"inference blocked for {path}@{inc}")
            if gate != "idle" or pending or inputs != delivered:
                quiet = False
            elif phase in ("cancelled", "rejected"):
                raise RuntimeError(f"round {phase} for {path}@{inc}")
            elif inputs and phase != "completed":
                # An unused worker can have just its initial context seed.
                quiet = False
        return snapshot, quiet


def outstanding(started, deadline, summary):
    """Sample typed request ownership without executing a notebook cell."""
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("interactive deadline exceeded before actor observation")
    command = [Path(started["run_root"]) / "bin/exomonad",
               "proxy", started["session"], "--actors", "--json"]
    reply = subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                           stderr=subprocess.PIPE, timeout=remaining, check=True)
    graph = json.loads(reply.stdout)
    root = started["status"]["phase"]["root_actor"]
    if graph["protocol_version"] != 1 or not any(
        node["actor"] == root and node["lifecycle"] == "Live" for node in graph["actors"]
    ):
        raise RuntimeError("actor graph unavailable or root replaced")
    # Both sets come from RequestRegistry. They retain queued activations,
    # replies in settlement and cancellations awaiting target acknowledgement.
    # Actor retirement itself says nothing about the outcome of a request.
    pending = summary["outstanding"] = []
    for node in graph["actors"]:
        if node["lifecycle"] is None:
            raise RuntimeError(f"unknown lifecycle for {node['actor']}")
        if node["active_requests"] or node["queued_requests"]:
            pending.append(dict(actor=node["actor"], active=node["active_requests"],
                                queued=node["queued_requests"]))
    return bool(pending)


def monitor(started, target, operation, deadline, limit, summary):
    store = Path(started["run_root"]) / "harness/store.sqlite"
    db = sqlite3.connect(store.as_uri() + "?mode=ro", uri=True, timeout=1)

    def check():
        status = json.loads(Path(started["status_path"]).read_bytes())
        if (status["run_id"] != target["run"] or
                status["phase"]["state"] in ("failed", "exited") or
                (status.get("root") or {}).get("terminal") is not None):
            raise RuntimeError("host or root unavailable")
        state, complete = observe(db, target, operation)
        summary.update(state)
        # Polling can overshoot. Count issued requests across all actors,
        # including an in-progress attempt, and allow the last one to finish.
        if state["rounds"] > limit:
            raise RuntimeError(f"observed {state['rounds']} rounds, limit {limit}")
        return state if complete else None

    try:
        next_graph = 0
        while time.monotonic() < deadline:
            candidate = check()
            if candidate and time.monotonic() >= next_graph:
                # The graph and Harness are separate observations. Bracket the
                # graph with matching snapshots. This assumes a single external
                # input and cannot fence future timers or background commands.
                if not outstanding(started, deadline, summary) and check() == candidate:
                    if time.monotonic() < deadline:
                        return
                    break
                next_graph = time.monotonic() + 1
            time.sleep(0.25)
        raise TimeoutError("interactive deadline exceeded")
    finally:
        db.close()


def submit(call, started, task, operation, target, output, deadline):
    operator = ["operator", "--socket", started["operator_socket"]]
    address = ["--run", target["run"], "--operation", operation]
    save(output / "operation.json", dict(operation=operation, target=target))
    try:
        reply = call("input.json", *operator, "input", *address,
                     "--actor", target["actor"], "--incarnation", target["incarnation"],
                     task, timeout=min(30, deadline - time.monotonic()))
        if json.loads(reply.read_bytes()) == {"command_id": operation}:
            return
    except (subprocess.SubprocessError, json.JSONDecodeError, UnicodeDecodeError):
        pass
    # A lost acknowledgement may still have admitted work. Never send again.
    reply = call("input-status.json", *operator, "input-status", *address,
                 timeout=min(30, deadline - time.monotonic()))
    record = json.loads(reply.read_bytes())
    if record["operationId"] != operation or record["command"] != {
        "action": "input", "target": target, "text": task.read_bytes().decode("utf-8")
    }:
        raise RuntimeError("unconfirmed input operation")


def capture(summary, output, trace):
    report = summary["annotations"] = dict(completed=0, gaps=[])
    final_observed = False
    with (output / "timeline.jsonl").open("x") as dest:
        for row in timeline.rows(Path(summary["run_root"]), trace, report=report):
            print(json.dumps(row, separators=(",", ":")), file=dest)
            if row["state"] != "completed":
                continue
            report["completed"] += 1
            if row["actor"] == "/root" and row["request"] == summary.get("head"):
                final_observed = True
            if (row["coverage"] != "ok" or row["hook"] != "succeeded"
                    or row["review"]["coverage"] not in ("ok", "skipped", "legacy")):
                report["gaps"].append(row["request"])
    if summary["completed"] and (
        not final_observed or report["gaps"] or report.get("unmatched_lines")
        or report.get("malformed_lines")
    ):
        raise ValueError("incomplete turn evidence, see annotations and timeline.jsonl")


def run(args):
    output = args.output.resolve()
    workspace = args.workspace.resolve(strict=True)
    if output.is_relative_to(workspace):
        raise ValueError("use a private output directory outside the agent workspace")
    output.mkdir(mode=0o700, parents=True)
    task = output / "task.txt"
    content = args.task.read_bytes()
    if not content.decode("utf-8").strip():
        raise ValueError("empty task")
    task.write_bytes(content)
    session = "trial-" + uuid.uuid4().hex
    session_id = workspace / ".exomonad/sessions" / session / "run-id"
    operation = str(uuid.uuid4())
    summary = dict(session=session, operation=operation, completed=False, stopped=False,
                   max_rounds=args.max_rounds, timeout=args.timeout, errors=[])

    executable = args.exomonad

    def call(filename, *argv, timeout):
        if timeout <= 0:
            raise TimeoutError(f"deadline exceeded before {filename}")
        dest = output / filename
        with dest.open("xb") as stdout, dest.with_suffix(".stderr").open("xb") as stderr:
            subprocess.run([executable, *argv], stdin=subprocess.DEVNULL, stdout=stdout,
                           stderr=stderr, timeout=timeout, check=True)
        return dest

    def failure(stage, error):
        summary["errors"].append(dict(stage=stage, detail=str(error) or type(error).__name__))

    try:
        save(output / "summary.json", summary)
        call("init.stdout", "init", "--workspace", workspace, "--session", session,
             "--no-attach", "--report", output / "init.json", timeout=300)
        started = lifecycle(output / "init.json", "init", "started")
        run_id = started["run_id"]
        if (started["session"] != session or Path(started["workspace"]) != workspace or
                started["status"]["run_id"] != run_id):
            raise ValueError("wrong session or workspace")
        # A source wrapper may rebuild a different checkout on every invocation.
        # Once init succeeds the run retains its own matching CLI, even for stop.
        executable = Path(started["run_root"]) / "bin/exomonad"
        summary.update(run_id=run_id, run_root=started["run_root"])
        save(output / "summary.json", summary)
        if args.probe:
            probe = call("probe.json", "proxy", session, args.probe.resolve(strict=True),
                         "--json", timeout=180)
            if json.loads(probe.read_bytes())["outcome"] != "completed":
                raise RuntimeError("probe failed")
        phase = started["status"]["phase"]
        if phase["state"] != "embedded_ready":
            raise RuntimeError("embedded host is not ready")
        target = dict(run=run_id, actor="/root",
                      incarnation=str(phase["root_actor"]["incarnation"]))
        deadline = time.monotonic() + args.timeout
        submit(call, started, task, operation, target, output, deadline)
        monitor(started, target, operation, deadline, args.max_rounds, summary)
        summary["completed"] = True
    except (Exception, KeyboardInterrupt) as error:
        failure("trial", error)
    finally:
        # init publishes the session's run-id before starting any services.
        # This also covers interruption before the lifecycle report is written.
        try:
            run_id = summary.get("run_id") or str(uuid.UUID(session_id.read_text().strip()))
            summary["run_id"] = run_id
            call("stop.stdout", "stop", "--run-id", run_id, "--report", output / "stop.json",
                 timeout=180)
            stop = lifecycle(output / "stop.json", "stop", "stopped")
            if summary.get("run_root", stop["run_root"]) != stop["run_root"]:
                raise RuntimeError("stop report refers to a different run root")
            if stop["run_id"] != run_id or not all(stop["cleanup"][field] is True for field in (
                "host_service_stopped", "host_lease_released", "compiler_retired", "tmux_removed"
            )):
                raise RuntimeError("incomplete stop report")
            summary.update(stopped=True, run_root=stop["run_root"])
        except (Exception, KeyboardInterrupt) as error:
            failure("stop", error)

    # Capture the flushed, stable journals. Independent failures must not
    # suppress evidence from the other reader or mask the original failure.
    if "run_root" in summary:
        root = summary["run_root"]
        trace = workspace / ".exomonad/logs" / f"{summary['run_id']}-journal.jsonl.trace.jsonl"
        summary["trace"] = str(trace)
        try:
            path = call("run-map.json", "run-map", root, "--json", timeout=90)
            json.loads(path.read_bytes())
        except Exception as error:
            failure("run-map", error)
        try:
            capture(summary, output, trace)
        except Exception as error:
            failure("timeline", error)
    save(output / "summary.json", summary)
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("exomonad", "workspace", "task", "output"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--probe", type=Path, help="optional pre-task operator cell")
    parser.add_argument("--timeout", type=int, default=900, help="interactive seconds")
    parser.add_argument("--max-rounds", type=int, default=20, help="polled provider request limit")
    args = parser.parse_args()
    if args.timeout < 1 or args.max_rounds < 1:
        parser.error("limits must be positive")
    os.umask(0o077)

    def interrupt(_signum, _frame):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, interrupt)
    summary = run(args)
    print(json.dumps(summary))
    return int(bool(summary["errors"]))


if __name__ == "__main__":
    sys.exit(main())
