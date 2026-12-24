"""Index a stopped run's Harness turns and optional turn-events Journal trace."""

import argparse
import json
import sqlite3
import sys
from collections import Counter, defaultdict
from contextlib import closing
from pathlib import Path

# The v1 trace contract in TurnEvents.hs. A partial answer is not a zero score.
QUESTIONS = {
    "discovery", "revision", "verification", "check_failure", "retry", "confusion",
    "missing_capability", "composition", "delegation", "completion_claim",
}


def bindings(root):
    actors = {}
    with (root / "actor-lifecycle.v2.jsonl").open() as stream:
        for line in stream:
            entry = json.loads(line)
            if entry.get("event") != "application_bound":
                continue
            origin = entry["conversation"]
            if origin["kind"] == "embedded" and origin["run"] == root.name:
                key = origin["agent_path"], origin["incarnation"]
                actor = entry["actor"]
                if str(actor["incarnation"]) != key[1]:
                    raise ValueError(f"wrong incarnation for {key}")
                if actors.setdefault(key, actor["id"]) != actor["id"]:
                    raise ValueError(f"ambiguous actor binding for {key}")
    return actors


def recorded_exchange(archive):
    """Check for one matching question/answer set. Jev owns exact replay."""
    match archive:
        case {"version": 1, "records": [{
            "request": {"state": {"items": list()}, "questions": dict() as questions},
            "occurrences": [_, *_],
            "outcome": {"Right": {"answers": dict() as answers}},
        }]}:
            return len(questions) == len(QUESTIONS) and questions.keys() == answers.keys()
        case _:
            return False


def annotations(trace, report):
    events = defaultdict(list)
    try:
        stream = trace.open("rb")
    except FileNotFoundError:
        report["missing_trace"] = True
        return events
    with stream:
        for number, line in enumerate(stream, 1):
            try:
                entry = json.loads(line)
                if entry == {"version": 1}:
                    continue
                if entry["stage"] != "turn-events":
                    continue
                request = entry["key"]
                if not isinstance(request, str) or not request:
                    raise ValueError
            except (ValueError, KeyError, TypeError):
                report.setdefault("malformed_lines", []).append(number)
                continue
            payload = entry.get("payload")
            if isinstance(payload, dict):
                payload["recorded"] = recorded_exchange(payload.pop("archive", None))
            events[request].append((number, entry.get("ts"), payload))
    return events


def annotation(row, matches):
    row.update(trace_lines=[m[0] for m in matches], disposition=None, scores=None, failure=None)
    if len(matches) > 1:
        return "duplicate"
    if not matches:
        return "missing" if row["state"] == "completed" else "incomplete"
    _, ts, event = matches[0]
    if (
        not isinstance(event, dict)
        or type(ts) is not int
        or type(event.get("version")) is not int
        or event["version"] != 1
        or type(event.get("actor")) is not int
        or event["actor"] != row["actor_id"]
        or type(event.get("incarnation")) is not int
        or str(event["incarnation"]) != row["incarnation"]
        or event.get("disposition") not in ("continuing", "finishing")
        or "scores" not in event
        or "failure" not in event
        or row["state"] != "completed"
    ):
        return "invalid"
    row.update(trace_ms=ts, disposition=event["disposition"], recorded=event["recorded"])
    scores, failure = event["scores"], event["failure"]
    if scores is None and isinstance(failure, str):
        row["failure"] = failure
        return "failed"
    if (
        failure is not None
        or not event["recorded"]
        or not isinstance(scores, dict)
        or scores.keys() != QUESTIONS
        or any(type(x) not in (float, int) or not 0 <= x <= 1 for x in scores.values())
    ):
        return "invalid"
    row["scores"] = scores
    return "ok"


def provider_output(db, row, preview):
    request = row["request"]
    origin = dict(
        kind="embedded", run=row["run"], actor=row["actor"], incarnation=row["incarnation"]
    )
    # Checkpoint children can inherit the operation and settle it differently.
    # Match Harness replay_tool_output_operation's original claimant.
    claims = {}
    for owner, call, state, terminal in db.execute("""
        SELECT origin,call_id,state,json_extract(terminal_json,'$.state')
        FROM claims WHERE request_id=? AND origin_request_id=request_id
    """, (request,)):
        if json.loads(owner) == origin:
            claims[call] = state, terminal
    texts, calls = [], []
    for output in db.execute("""
        SELECT items.json FROM provider_items LEFT JOIN items ON items.hash=provider_items.item_hash
        WHERE request_id=? ORDER BY output_index
    """, (request,)):
        if output["json"] is None:
            raise ValueError(f"missing output item for {request}")
        item = json.loads(output["json"])
        if item.get("type") in ("function_call", "custom_tool_call"):
            identity = item["call_id"]
            state, terminal = claims.get(identity, (None, None))
            call = dict(id=identity, tool=item["name"], state=state, terminal=terminal)
            if preview:
                args = item.get("arguments", item.get("input"))
                call["preview"] = (args if isinstance(args, str) else json.dumps(args))[:preview]
            calls.append(call)
        elif preview and item.get("type") == "message" and item.get("role") == "assistant":
            content = item["content"]
            if isinstance(content, str):
                texts.append(content)
            elif isinstance(content, list):
                texts.extend(
                    block["text"] for block in content
                    if isinstance(block, dict) and isinstance(block.get("text"), str)
                )
    row["calls"] = calls
    if preview:
        row["preview"] = "\n".join(texts)[:preview]


def rows(root, trace, preview=0, report=None):
    """Yield original inference attempts in request order. Coverage counts
    Jev observations independently of hook settlement and provider outcomes.
    """
    if preview < 0:
        raise ValueError("--preview cannot be negative")
    if report is None:
        report = {}
    root = root.resolve()
    actors = bindings(root)
    events = annotations(trace, report)
    numbers = Counter()
    uri = (root / "harness/store.sqlite").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        db.row_factory = sqlite3.Row
        decisions = {}
        for request, decision, evidence, latency, at in db.execute("""
            SELECT request_id,decision,evidence,latency_ms,decisions.created_at
            FROM decisions JOIN requests ON requests.id=decisions.request_id
            WHERE hook='after-turn' AND requests.embedded_run=?
        """, (root.name,)):
            if request in decisions:
                raise ValueError(f"duplicate after-turn decisions for {request}")
            decisions[request] = json.loads(decision), json.loads(evidence), latency, at
        # Only original inference responses. History edits and inherited calls
        # appear elsewhere in the same store, sometimes with identical call IDs.
        for turn in db.execute("""
            SELECT r.embedded_run AS run, r.id AS request, r.branch AS actor,
                   r.embedded_incarnation AS incarnation, r.created_at AS created_ms,
                   p.state, e.created_at AS provider_completed_ms
            FROM requests r JOIN provider_requests p ON p.request_id=r.id
            LEFT JOIN events e ON e.id=p.completion_event AND e.request_id=r.id
            WHERE r.embedded_run=? AND json_extract(p.issued_json,'$.purpose')='inference'
            ORDER BY r.created_at,r.rowid
        """, (root.name,)):
            row = dict(turn)
            key = row["actor"], row["incarnation"]
            numbers[key] += 1
            row.update(actor_id=actors.get(key), turn=numbers[key])
            provider_output(db, row, preview)
            row.update(hook=None, hook_ms=None, decision_ms=None)
            if row["request"] in decisions:
                decision, evidence, latency, at = decisions[row["request"]]
                if evidence != dict(actor=key[0], incarnation=key[1]):
                    raise ValueError(f"wrong after-turn owner for {row['request']}")
                row.update(hook=decision, hook_ms=latency, decision_ms=at)
            row["coverage"] = annotation(row, events.pop(row["request"], []))
            yield row
    report["unmatched_lines"] = sorted(n for group in events.values() for n, _, _ in group)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run_root", type=Path)
    parser.add_argument("trace", type=Path)
    parser.add_argument(
        "--preview", type=int, default=0, help="characters per assistant message group and call"
    )
    args = parser.parse_args()
    report = {}
    coverage, hooks = Counter(), Counter()
    try:
        for row in rows(args.run_root, args.trace, args.preview, report):
            coverage[row["coverage"]] += 1
            hooks[row["hook"] or "absent"] += 1
            print(json.dumps(row, separators=(",", ":")))
    except (OSError, ValueError, sqlite3.Error) as error:
        parser.error(str(error))
    report.update(turns=sum(coverage.values()), coverage=coverage, hooks=hooks)
    print(json.dumps(report), file=sys.stderr)


if __name__ == "__main__":
    main()
