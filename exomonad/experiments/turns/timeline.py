"""Index a stopped run's Harness turns and optional turn-events Journal trace."""

import argparse
import json
import re
import sqlite3
import sys
from collections import Counter, defaultdict
from contextlib import closing
from dataclasses import dataclass
from decimal import Decimal, InvalidOperation
from enum import Enum
from pathlib import Path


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
                if type(actor["id"]) is not int or type(actor["incarnation"]) is not int:
                    raise ValueError(f"invalid actor binding for {key}")
                if str(actor["incarnation"]) != key[1]:
                    raise ValueError(f"wrong incarnation for {key}")
                if actors.setdefault(key, actor["id"]) != actor["id"]:
                    raise ValueError(f"ambiguous actor binding for {key}")
    return actors


@dataclass(frozen=True)
class JevFailure:
    message: str
    recorded: bool


@dataclass(frozen=True)
class Observation:
    actor: int
    incarnation: int
    disposition: str
    labels: tuple[str, ...]
    result: dict[str, float] | JevFailure


class NoReview(Enum):
    LEGACY = "legacy"
    INVALID = "invalid"
    SKIPPED = "skipped"


@dataclass(frozen=True)
class TraceEntry:
    line: int
    ts: int | None
    stage: str
    event: Observation | None
    selection: tuple[str, ...] | NoReview


def wire_number(token):
    # Tidepool's Scientific encoder writes 100 as 1e+2. Comparing an index
    # after binary float rounding could also accept 100.00000000000000001.
    value = Decimal(token)
    # Only materialize integers that fit the host's identity range.
    if value.copy_abs() <= 2**64 - 1 and value == value.to_integral_value():
        return int(value)
    return value


def unique_object(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON member")
    return obj


def valid_labels(labels, *, allow_empty=False):
    return (
        isinstance(labels, list)
        and (allow_empty or bool(labels))
        and all(isinstance(s, str) and re.fullmatch("[a-z0-9_]+", s) for s in labels)
        and len(set(labels)) == len(labels)
    )


def selection(payload):
    """Only a validated primary can identify the expected follow-up."""
    if "review_labels" not in payload:
        return NoReview.LEGACY
    labels = payload["review_labels"]
    if not valid_labels(labels, allow_empty=True):
        return NoReview.INVALID
    if not labels:
        return NoReview.SKIPPED
    if payload["failure"] is not None:
        return NoReview.INVALID
    return tuple(labels)


def observation(request, payload):
    """Project one Journal entry before retaining it. Jev owns exact replay."""
    match payload:
        case {"version": version, "actor": actor, "incarnation": incarnation,
              "disposition": disposition, "labels": list() as labels, "failure": failure,
              "archive": {"version": schema, "records": list() as records} as archive}:
            pass
        case _:
            return None
    if (
        type(version) is not int or version != 2 or "scores" in payload
        or type(actor) is not int or type(incarnation) is not int
        or disposition not in ("continuing", "finishing")
        or type(schema) is not int or schema != 1 or len(archive) != 2
        or not valid_labels(labels)
        or failure is not None and not isinstance(failure, str)
    ):
        return None

    # Preparation can fail before Jev records a request.
    if not records and failure is not None:
        return Observation(actor, incarnation, disposition, tuple(labels),
                           JevFailure(failure, recorded=False))
    match records:
        case [{"request": {"state": dict() as state, "questions": dict() as questions},
               "occurrences": list() as occurrences, "outcome": dict() as outcome} as record]:
            pass
        case _:
            return None
    if (
        len(record) != 3 or len(outcome) != 1
        or state.get("request") != request or state.get("disposition") != disposition
        or type(state.get("actor")) is not int or state["actor"] != actor
        or type(state.get("incarnation")) is not int or state["incarnation"] != incarnation
        or len(occurrences) != len(labels) or len(questions) != len(labels)
    ):
        return None

    # Occurrence indices identify questions even if the list is reordered.
    keys = [f"{i}.{label}.event" for i, label in enumerate(labels)]
    pending = dict(enumerate(keys))
    for item in occurrences:
        if not isinstance(item, dict) or type(index := item.get("index")) is not int:
            return None
        key = pending.pop(index, None)
        if key is None or item != dict(index=index, scopes=[labels[index]], questions=[key]):
            return None
        match questions.get(key):
            case {"type": "noul", "instructions": str()} as question if len(question) == 2:
                pass
            case _:
                return None

    # A failed call or a response that Jev could not decode has no scores.
    if failure is not None:
        if "Left" in outcome or "Right" in outcome:
            return Observation(actor, incarnation, disposition, tuple(labels),
                               JevFailure(failure, recorded=True))
        return None
    match outcome:
        case {"Right": {"answers": dict() as answers}} if answers.keys() == questions.keys():
            pass
        case _:
            return None
    scores = {}
    for label, key in zip(labels, keys):
        match answers[key]:
            case {"type": "noul", "noul": value} as answer if len(answer) == 2:
                if type(value) not in (int, Decimal) or not 0 <= value <= 1:
                    return None
                scores[label] = float(value)
            case _:
                return None
    return Observation(actor, incarnation, disposition, tuple(labels), scores)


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
                entry = json.loads(line, parse_float=wire_number, object_pairs_hook=unique_object)
                if entry == {"version": 1} and type(entry["version"]) is int:
                    continue
                stage = entry["stage"]
                if stage not in ("turn-events", "turn-review"):
                    continue
                request = entry["key"]
                if not isinstance(request, str) or not request:
                    raise ValueError
            except (ValueError, KeyError, TypeError, InvalidOperation):
                report.setdefault("malformed_lines", []).append(number)
                continue
            payload = entry.get("payload")
            timestamp = entry.get("ts")
            if type(timestamp) is not int:
                timestamp = None
            event = observation(request, payload) if timestamp is not None else None
            expected = selection(payload) if event and stage == "turn-events" else NoReview.INVALID
            events[request].append(TraceEntry(number, timestamp, stage, event, expected))
    return events


def review_annotation(source, matches, review):
    if len(matches) > 1:
        return "duplicate"
    expected = source.selection
    if isinstance(expected, NoReview):
        return "invalid" if matches else expected.value
    if not matches:
        return "missing"
    event = matches[0].event
    primary = source.event
    if (event is None or event.actor != primary.actor or event.incarnation != primary.incarnation
            or event.disposition != primary.disposition or event.labels != expected):
        return "invalid"
    if isinstance(event.result, JevFailure):
        review.update(failure=event.result.message)
        return "failed"
    review.update(scores=event.result)
    return "ok"


def annotation(row, matches):
    primary = [item for item in matches if item.stage == "turn-events"]
    reviews = [item for item in matches if item.stage == "turn-review"]
    review = dict(coverage="invalid", trace_lines=[item.line for item in reviews],
                  scores=None, failure=None)
    row.update(trace_lines=[item.line for item in primary],
               disposition=None, scores=None, failure=None, review=review)
    if len(primary) > 1:
        return "duplicate"
    if not primary:
        if not reviews:
            review["coverage"] = "missing"
        return "missing" if row["state"] == "completed" else "incomplete"
    source = primary[0]
    event = source.event
    if (event is None or row["state"] != "completed" or event.actor != row["actor_id"]
            or str(event.incarnation) != row["incarnation"]):
        return "invalid"
    review["coverage"] = review_annotation(source, reviews, review)
    row.update(trace_ms=source.ts, disposition=event.disposition)
    if isinstance(event.result, JevFailure):
        row.update(failure=event.result.message, recorded=event.result.recorded)
        return "failed"
    row.update(scores=event.result, recorded=True)
    return "ok"


TRANSPORT_TEXT_FIELDS = ("requested_model", "returned_model", "effective_reasoning", "end")
TRANSPORT_TIME_FIELDS = ("completed_at_unix_ms", "queue_ms", "total_ms", "body_elapsed_ms")
USAGE_COUNT_FIELDS = ("input_tokens", "cached_tokens", "output_tokens", "reasoning_tokens")


def counters(payload, fields):
    if not isinstance(payload, dict) or type(payload.get("version")) is not int or payload["version"] != 3:
        return None
    result = {key: payload.get(key) for key in fields}
    if any(type(value) is not int or value < 0 for value in result.values() if value is not None):
        return None
    return result


def transport_attempt(payload):
    """Project one v3 transport observation, or None if it is malformed."""
    attempt = counters(payload, TRANSPORT_TIME_FIELDS)
    if attempt is None:
        return None
    for key in TRANSPORT_TEXT_FIELDS:
        value = payload.get(key)
        if value is not None and not isinstance(value, str):
            return None
        attempt[key] = value
    dispatched = payload.get("dispatch_attempted")
    if dispatched is not None and type(dispatched) is not bool:
        return None
    attempt["dispatch_attempted"] = dispatched
    body = attempt["body_elapsed_ms"]
    end = attempt["completed_at_unix_ms"]
    if not attempt["end"] or body is None:
        return None
    if dispatched is None:
        stream, stream_status = None, "unknown_dispatch"
    elif not dispatched:
        stream, stream_status = None, "not_dispatched"
    elif body == 0:
        stream, stream_status = None, "no_positive_body_elapsed"
    elif end is None or end < body:
        stream, stream_status = None, "no_usable_completion"
    else:
        stream, stream_status = [end - body, end], "measured"
    attempt["stream"] = stream
    attempt["stream_status"] = stream_status
    return attempt


def usage_observation(payload):
    """Project one v3 usage observation, or None if it is malformed."""
    observation = counters(payload, USAGE_COUNT_FIELDS)
    if observation is None:
        return None
    reported = observation["input_tokens"] is not None and observation["output_tokens"] is not None
    if payload.get("reported") is not reported:
        return None
    return dict(observation, reported=reported)


def single_observation(items, fields, plural):
    """A malformed event cannot make its sibling look like the only attempt."""
    if len(items) == 1 and items[0] is not None:
        return dict(status="observed", **items[0])
    result = dict.fromkeys(fields)
    if not items:
        return dict(result, status="missing")
    valid = [item for item in items if item is not None]
    result[plural] = valid
    if len(valid) != len(items):
        return dict(result, status="invalid", invalid_count=len(items) - len(valid))
    return dict(result, status="ambiguous")


def responses(db, run, turns):
    transports, usages = defaultdict(list), defaultdict(list)
    for request, kind, raw in db.execute("""
        SELECT e.request_id,e.kind,e.payload FROM events e
        JOIN requests r ON r.id=e.request_id
        WHERE r.embedded_run=? AND e.kind IN ('responses_transport','responses_usage')
        ORDER BY e.id
    """, (run,)):
        try:
            payload = json.loads(raw)
        except (TypeError, ValueError):
            payload = None
        if kind == "responses_transport":
            transports[request].append(transport_attempt(payload))
        else:
            usages[request].append(usage_observation(payload))

    views = {}
    intervals = []
    for turn in turns:
        request = turn["request"]
        if request in views:
            raise ValueError(f"duplicate inference request {request}")
        transport = single_observation(
            transports[request], TRANSPORT_TEXT_FIELDS + TRANSPORT_TIME_FIELDS
            + ("dispatch_attempted", "stream"), "attempts",
        )
        if transport["status"] != "observed":
            transport["stream_status"] = transport["status"] + "_transport"
        elif transport["stream"] is not None:
            intervals.append((*transport["stream"], request))
        usage = single_observation(usages[request], ("reported", *USAGE_COUNT_FIELDS), "observations")
        if usage["status"] == "observed":
            usage["status"] = "reported" if usage["reported"] else "unreported"
        views[request] = dict(transport=transport, usage=usage, overlaps=[])

    # Each surviving interval overlaps the next start. Store just the request
    # edges, once in each direction. Actor identity and bounds live on the row.
    active = {}
    for start, end, request in sorted(intervals):
        active = {other: stop for other, stop in active.items() if start < stop}
        for other in active:
            views[other]["overlaps"].append(request)
            views[request]["overlaps"].append(other)
        active[request] = end
    return views


def stream_summary(intervals, turns):
    """Summarize measured half-open [start, end) provider stream intervals."""
    measured = len(intervals)
    if not measured:
        return dict(measured=0, unmeasured=turns, peak=0,
                    union_ms=0, overlap_ms=0, total_ms=0)
    events = []
    total_ms = 0
    for start, end in intervals:
        events.append((start, 1))
        events.append((end, -1))
        total_ms += end - start
    # At a shared boundary, close (-1) before opening (+1).
    events.sort()
    active = peak = union_ms = overlap_ms = 0
    previous = events[0][0]
    for time, delta in events:
        if time > previous:
            span = time - previous
            if active >= 1:
                union_ms += span
            if active >= 2:
                overlap_ms += span
        active += delta
        if active > peak:
            peak = active
        previous = time
    return dict(measured=measured, unmeasured=turns - measured, peak=peak,
                union_ms=union_ms, overlap_ms=overlap_ms, total_ms=total_ms)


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
        turns = db.execute("""
            SELECT r.embedded_run AS run, r.id AS request, r.branch AS actor,
                   r.embedded_incarnation AS incarnation, r.created_at AS created_ms,
                   p.state, e.created_at AS provider_completed_ms
            FROM requests r JOIN provider_requests p ON p.request_id=r.id
            LEFT JOIN events e ON e.id=p.completion_event AND e.request_id=r.id
            WHERE r.embedded_run=? AND json_extract(p.issued_json,'$.purpose')='inference'
            ORDER BY r.created_at,r.rowid
        """, (root.name,)).fetchall()
        by_request = responses(db, root.name, turns)
        for turn in turns:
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
            row["response"] = by_request[row["request"]]
            yield row
    report["unmatched_lines"] = sorted(item.line for group in events.values() for item in group)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("run_root", type=Path)
    parser.add_argument("trace", type=Path)
    parser.add_argument(
        "--preview", type=int, default=0, help="characters per assistant message group and call"
    )
    args = parser.parse_args()
    report = {}
    coverage, hooks, reviews = Counter(), Counter(), Counter()
    streams = []
    try:
        for row in rows(args.run_root, args.trace, args.preview, report):
            coverage[row["coverage"]] += 1
            reviews[row["review"]["coverage"]] += 1
            hooks[row["hook"] or "absent"] += 1
            transport = row["response"]["transport"]
            if transport["stream_status"] == "measured":
                streams.append(transport["stream"])
            print(json.dumps(row, separators=(",", ":")))
    except (OSError, ValueError, sqlite3.Error) as error:
        parser.error(str(error))
    turns = sum(coverage.values())
    report.update(turns=turns, coverage=coverage, hooks=hooks, reviews=reviews,
                  streams=stream_summary(streams, turns))
    print(json.dumps(report), file=sys.stderr)


if __name__ == "__main__":
    main()
