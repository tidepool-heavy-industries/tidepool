"""Read pilot measurements from the run identified by a trial's init.json.

input_tokens/output_tokens sum observed provider counters once per issued request.
A sum can be partial; scope gives the number of requests reporting each counter.
provider_failures counts explicit failed/error provider terminals or HTTP rejections.
provider_outcomes distinguishes incomplete, cancellation, and other transport ends.
compile_rejections counts distinct original tool operations with typed authored
compile errors. It includes intentional refusals. The optional trial artifact
expected-compile-rejections.json has {"run_id": ..., "operations": [...]} using
the same origin/request/call objects returned in rejected_operations. Only exact
observed matches count as expected. These measurements never decide trial success.

Missing evidence yields null metrics and scope.incomplete reasons. The snapshot
covers the run-bound Harness Store; operator cells outside that store are excluded.
No model content, request headers, credential material or diagnostic prose is returned.
"""
from collections import Counter, defaultdict
from contextlib import closing
import json
from pathlib import Path
import runpy
import sqlite3


# The existing usage reporter owns the legacy reported-zero semantics and versions.
observed_usage = runpy.run_path(str(Path(__file__).resolve().parents[1] /
                                    "deepseek-usage-report.py"))["observed_usage"]

# Sources: matched Harness store/schema.sql, store/result_inspection.rs and
# transport/observation.rs. Join on the issuing request, not its fork's branch.
PROVIDERS = """
    SELECT p.request_id, p.state FROM provider_requests p
    JOIN requests r ON r.id = p.request_id WHERE r.embedded_run = ?
"""
EVENTS = """
    SELECT e.request_id, e.kind, e.payload FROM events e
    JOIN requests r ON r.id = e.request_id WHERE r.embedded_run = ?
    AND e.kind IN ('responses_transport', 'responses_usage') ORDER BY e.id
"""
CLAIMS = """
    SELECT c.origin, c.origin_request_id, c.call_id, c.state, c.output_hash, c.terminal_json, i.json
    FROM claims c JOIN requests r ON r.id = c.origin_request_id
    LEFT JOIN items i ON i.hash = c.output_hash WHERE r.embedded_run = ?
"""
TRANSPORT_ENDS = {"clean_eof", "read_failed", "protocol_error", "http_rejected",
                  "send_failed", "authentication_failed", "admission_failed", "abandoned"}
TERMINALS = {"completed", "interaction_cancelled", "incomplete", "response_failed",
             "interaction_failed", "error"}
PROVIDER_FAILURES = {"response_failed", "interaction_failed", "error", "http_rejected"}


def operation_key(operation, run):
    if not isinstance(operation, dict):
        raise ValueError("invalid operation")
    origin = operation.get("origin")
    if not isinstance(origin, dict) or origin.get("kind") != "embedded" or origin.get("run") != run:
        raise ValueError("operation origin differs from run")
    fields = (origin.get("actor"), origin.get("incarnation"), operation.get("request"),
              operation.get("call"))
    if not all(isinstance(value, str) and value for value in fields):
        raise ValueError("incomplete operation identity")
    return fields


def operation_wire(key, run):
    actor, incarnation, request, call = key
    return {"origin": {"kind": "embedded", "run": run, "actor": actor, "incarnation": incarnation},
            "request": request, "call": call}


def provider_outcome(record):
    end = record.get("end")
    if end in TRANSPORT_ENDS:
        return end
    terminal = record.get("terminal") or {}
    if end == "provider_terminal" and terminal.get("kind") in TERMINALS:
        return terminal["kind"]
    raise ValueError("unknown provider transport outcome")


def providers(connection, run, result, incomplete):
    states = dict(connection.execute(PROVIDERS, (run,)))
    counters = defaultdict(set)
    outcomes = defaultdict(set)
    http_statuses = defaultdict(set)
    incomplete_reasons = defaultdict(set)
    for request, kind, raw in connection.execute(EVENTS, (run,)):
        if request not in states:
            incomplete.add("observation_without_provider_issuance")
            continue
        try:
            payload = json.loads(raw)
            if kind == "responses_transport":
                if type(payload.get("version")) is not int or payload["version"] != 3:
                    raise ValueError("unknown transport version")
                outcome = provider_outcome(payload)
                outcomes[request].add(outcome)
                status = payload.get("http_status")
                if type(status) is int and 100 <= status <= 599:
                    http_statuses[request].add(status)
                if outcome == "incomplete":
                    reason = payload["terminal"].get("reason")
                    if reason in {"max_output_tokens", "budget_exceeded", "content_filter", "steered", "unknown"}:
                        incomplete_reasons[request].add(reason)
                payload = payload.get("usage")
            usage = observed_usage(payload)
            for field in ("input_tokens", "output_tokens"):
                if usage[field] is not None:
                    counters[request, field].add(usage[field])
        except (ValueError, TypeError, AttributeError):
            incomplete.add("unreadable_provider_observation")

    scope = result["scope"]
    scope["issued_provider_requests"] = len(states)
    scope["provider_request_states"] = dict(sorted(Counter(states.values()).items()))
    for field in ("input_tokens", "output_tokens"):
        values = [next(iter(counts)) for (request, name), counts in counters.items()
                  if name == field and len(counts) == 1]
        scope[field + "_requests"] = len(values)
        result[field] = sum(values) if values else None
        if len(values) < len(states):
            incomplete.add(field + "_missing_or_conflicting")
    witnessed = {request: next(iter(kinds)) for request, kinds in outcomes.items() if len(kinds) == 1}
    result["provider_outcomes"] = dict(sorted(Counter(witnessed.values()).items()))
    result["noncompleted_provider_requests"] = [
        {"request": request, "state": state, "transport": witnessed.get(request),
         "http_statuses": sorted(http_statuses[request]), "incomplete_reasons": sorted(incomplete_reasons[request])}
        for request, state in sorted(states.items())
        if state != "completed" or witnessed.get(request) != "completed"
    ]
    scope["transport_requests"] = len(witnessed)
    if len(witnessed) < len(states):
        incomplete.add("transport_outcome_missing_or_conflicting")
    if witnessed or not states:
        result["provider_failures"] = sum(kind in PROVIDER_FAILURES for kind in witnessed.values())


def is_authored_rejection(item, terminal, operation, run):
    if item.get("call_id") != operation["call"]:
        raise ValueError("wrong call output")
    if item.get("output_format") != terminal.get("output_format"):
        raise ValueError("output differs from its terminal format")
    if item.get("output_format") != "native_receipt_v1":
        return None
    if item.get("type") not in {"function_call_output", "custom_tool_call_output"}:
        raise ValueError("wrong tool output kind")
    # embedded_policy::project_retained_result selects the receipt using the
    # settlement type, including cancellation with a value or failure receipt.
    output = json.loads(item["output"])
    state = terminal["state"]
    if state in {"cancelled_with_receipt", "cancelled_with_value_receipt"}:
        output = output["receipt"]
        state = "failure" if state == "cancelled_with_receipt" and "Err" in terminal["detail"] else "success"
    if state == "success":
        native = output["nativeResult"]
    elif state in {"failure", "cancellation_unconfirmed"}:
        native = output["result"]["nativeResult"]
    else:
        raise ValueError("receipt on terminal without a native result")
    embedded = native["operation"]
    if (type(native["version"]) is not int or native["version"] != 1 or
            embedded["origin"] != operation["origin"] or
            embedded["request_id"] != operation["request"] or embedded["call_id"] != operation["call"]):
        raise ValueError("wrong native receipt identity or version")
    if native["kind"] == "failure":
        if state == "success":
            raise ValueError("failure receipt on value terminal")
        failure = output["failure"]
        if operation_key(failure["originalOperation"], run) != operation_key(operation, run):
            raise ValueError("wrong failure origin")
        return failure.get("class") == "user-haskell" and failure.get("phase") == "compile"
    if native["kind"] == "value":
        return False
    if native["kind"] != "workbench":
        raise ValueError("unknown native receipt kind")
    # Mirrors actor_host::test_campaign::require_ghc_compile_rejection.
    return any(unit.get("status") == "rejected" and unit.get("failureLayer") == "compile"
               and any(d.get("severity") == "error" and d.get("location", {}).get("kind") == "authored"
                       for d in unit.get("diagnostics", []))
               for unit in native["body"].get("items", []))


def operations(connection, run, result, incomplete):
    originals = defaultdict(dict)
    for origin, request, call, state, digest, terminal, raw in connection.execute(CLAIMS, (run,)):
        try:
            op = {"origin": json.loads(origin), "request": request, "call": call}
            key = operation_key(op, run)
            settlements = originals[key]
            if state == "settled" and digest not in settlements:
                settlements[digest] = is_authored_rejection(json.loads(raw), json.loads(terminal), op, run)
        except (ValueError, TypeError, KeyError, AttributeError):
            incomplete.add("unreadable_tool_settlement")
    known = {}
    for key, settlements in originals.items():
        if len(settlements) != 1:
            incomplete.add("tool_settlement_missing_or_conflicting")
            continue
        rejected = next(iter(settlements.values()))
        if rejected is None:
            incomplete.add("untyped_tool_settlement")
        else:
            known[key] = rejected
    scope = result["scope"]
    scope["original_tool_operations"] = len(originals)
    scope["classified_tool_operations"] = len(known)
    result["rejected_operations"] = [operation_wire(key, run) for key in sorted(known) if known[key]]
    if known or (not originals and "unreadable_tool_settlement" not in incomplete):
        result["compile_rejections"] = len(result["rejected_operations"])


def observe(root: Path, run_id: str) -> dict:
    """Measure the named run using a trial's retained lifecycle receipt and read-only store."""
    result = dict(input_tokens=None, output_tokens=None, provider_failures=None,
                  compile_rejections=None, rejected_operations=[], provider_outcomes={}, noncompleted_provider_requests=[],
                  expected_compile_rejections=None, matched_expected_operations=[], unmet_expected_operations=[],
                  scope={"run_id": run_id, "source": "run-bound Harness provider requests and tool claims",
                         "incomplete": []})
    incomplete = set()
    try:
        init = json.loads((root / "init.json").read_text())
        issued = init["result"]["value"]
        run_root = Path(issued["run_root"])
        if (init.get("kind") != "exomonad-lifecycle" or init.get("operation") != "init" or
                init["result"].get("outcome") != "succeeded" or issued.get("kind") != "started" or
                issued.get("run_id") != run_id or not run_root.is_absolute() or run_root.name != run_id):
            raise ValueError("inconsistent run admission")
        launch = json.loads((run_root / "launch.json").read_text())
        if launch.get("run_id") != run_id:
            raise ValueError("inconsistent launch")
    except (OSError, ValueError, TypeError, KeyError, AttributeError):
        result["scope"]["incomplete"] = ["missing_or_invalid_run_identity"]
        return result

    try:
        uri = (run_root / "harness/store.sqlite").as_uri() + "?mode=ro"
        with closing(sqlite3.connect(uri, uri=True)) as connection:
            connection.execute("BEGIN")  # provider and tool evidence in one snapshot
            bound = connection.execute("SELECT 1 FROM requests WHERE embedded_run=? LIMIT 1", (run_id,)).fetchone()
            if bound:
                for collect in (providers, operations):
                    try:
                        collect(connection, run_id, result, incomplete)
                    except sqlite3.Error:
                        incomplete.add(collect.__name__ + "_schema_unavailable")
            else:
                incomplete.add("no_run_bound_requests")
    except sqlite3.Error:
        incomplete.add("run_store_unavailable")

    try:
        expected = json.loads((root / "expected-compile-rejections.json").read_text())
        if expected["run_id"] != run_id or not isinstance(expected["operations"], list):
            raise ValueError("invalid expectation")
        wanted = {operation_key(op, run_id) for op in expected["operations"]}
        actual = {operation_key(op, run_id) for op in result["rejected_operations"]}
        if result["compile_rejections"] is not None:
            result["matched_expected_operations"] = [operation_wire(key, run_id) for key in sorted(actual & wanted)]
            result["expected_compile_rejections"] = len(result["matched_expected_operations"])
            result["unmet_expected_operations"] = [operation_wire(key, run_id) for key in sorted(wanted - actual)]
    except FileNotFoundError:
        pass
    except (OSError, ValueError, TypeError, KeyError):
        incomplete.add("invalid_expected_operations")
    result["scope"]["incomplete"] = sorted(incomplete)
    return result
