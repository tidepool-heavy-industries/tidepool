"""Observe root notebook work after one exact operator input."""

import json

from .chat import haskell_source
from .common import typed_assignment


class StageIncomplete(RuntimeError):
    """A settled provider turn ended before its requested native operation."""


def assignment_intervals(rows, identity):
    """Separate native request turns at every subsequent user input."""
    intervals = []
    active = None
    for row in rows:
        if (row.get("item") or {}).get("role") == "user":
            active = None
            assignment = typed_assignment(row, identity)
            if assignment is not None:
                active = []
                intervals.append((assignment, active))
        elif active is not None:
            active.append(row)
    return intervals


def committed_statements(source, unit):
    """Return whole authored items belonging to a committed receipt unit."""
    if unit.get("status") != "committed":
        return ()
    lines = source.splitlines()
    statements = []
    for item in unit["sourceItems"]:
        span = item["span"]
        start, end = span["startLine"], span["endLine"]
        if not (1 <= start <= end <= len(lines)):
            raise ValueError("native source span lies outside the submitted cell")
        # Require the complete lines. An adjacent literal, comment or expression
        # must not be dropped by trimming to an expected fragment's columns.
        statements.append(" ".join(" ".join(lines[start - 1:end]).split()))
    return tuple(statements)


def matching_statement(source, unit, expression):
    return " ".join(expression.split()) in committed_statements(source, unit)


def command_rows(client, command_id):
    actor = client.root()
    if actor.get("activeRound"):
        return []
    selected = []
    found = False
    for row in client.chat(actor):
        origin = row.get("inputOperation")
        if origin:
            if found:
                return []  # A later command already superseded this turn.
            if origin["operationId"] == command_id:
                if origin["target"] != actor["identity"]:
                    raise ValueError("command origin does not identify the resident root")
                found = True
        elif found:
            selected.append(row)
    return selected


def committed_stage(client, command_id, expression, effect=None):
    """Return the native operation for an authored unit independently of its answer."""
    actor = client.root()
    sources = {}
    rows = command_rows(client, command_id)
    for row in rows:
        item = row.get("item") or {}
        if item.get("type") == "function_call" and item.get("name") in ("haskell", "haskell_sync"):
            sources[item["call_id"]] = (row["tool"]["operation"], haskell_source(item))
        if item.get("type") != "function_call_output" or item["call_id"] not in sources:
            continue
        operation, source = sources.pop(item["call_id"])
        native = json.loads(item["output"]).get("nativeResult")
        if not native or native["body"].get("status") not in ("committed", "replied"):
            continue
        issued = native["operation"]
        if (operation["call"] != item["call_id"] or issued["call_id"] != operation["call"]
                or issued["request_id"] != operation["request"] or issued["origin"] != operation["origin"]
                or any(issued["origin"].get(k) != v for k, v in actor["identity"].items())):
            raise ValueError("native stage does not belong to the submitted actor call")
        for unit in native["body"]["items"]:
            if not matching_statement(source, unit, expression):
                continue
            if effect is None:
                return operation
            for edge in unit.get("operations", []):
                if edge["disposition"] != "committed" or edge["effect"] != effect:
                    continue
                if effect == "display":
                    def key(v):
                        return v["execution"], int(v["inputUnitIndex"]), int(v["effectOrdinal"])
                    if not any(r["emission"]["origin"] == actor["outputOrigin"]
                               and key(r["emission"]["execution"]) == key(edge["id"])
                               for r in client.outputs(actor)):
                        continue
                return operation
    if rows and (rows[-1].get("item") or {}).get("role") == "assistant":
        client.snapshot.capture(client, f"incomplete-{command_id}-")
        raise StageIncomplete(f"submitted turn {command_id} ended without committed {expression!r}")
    return None
