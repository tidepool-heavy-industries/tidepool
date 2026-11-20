"""Authenticate a captured interval of the Harness chat publication journal."""
from contextlib import closing
from itertools import zip_longest
import json
import sqlite3

from ..evidence import unique_object
from ..identity import actor_output_origin, envelope_id, operation_key, u64


def function_arguments(item):
    value = item.get("arguments")
    if isinstance(value, str):
        try:
            value = json.loads(value, object_pairs_hook=unique_object)
        except ValueError:
            return None
    return value if isinstance(value, dict) else None


def haskell_source(item):
    arguments = function_arguments(item)
    if arguments is None or not isinstance(arguments.get("source"), str):
        raise ValueError("Haskell call lacks issued source text")
    return arguments["source"]


class NotebookInvocations:
    """Match Haskell settlements to their issuer-scoped call and capture its context at issuance."""

    def __init__(self, run):
        self.run = run
        self.pending = {}

    def observe(self, row, context=None):
        item = row.get("item") or {}
        invoke = item.get("type") == "function_call" and item.get("name") in ("haskell", "haskell_sync")
        if not invoke and not (item.get("type") == "function_call_output" and row.get("tool") and self.pending):
            return None
        operation = row["tool"]["operation"]
        key = operation_key(operation, self.run)
        check(operation["call"] == item["call_id"], "chat item differs from its original tool call")
        if invoke:
            check(key not in self.pending, "duplicate Haskell invocation")
            self.pending[key] = (haskell_source(item), operation, context)
            return None
        return self.pending.pop(key, None)


def same_item(observed, stored):
    # Browser exports may reformat the nested JSON document. Compare its typed
    # value; Python equality alone would equate booleans and numeric identifiers.
    def canonical(item):
        if stored.get("output_format") == "native_receipt_v1":
            item = {**item, "output": json.loads(item["output"], object_pairs_hook=unique_object)}
        elif stored.get("type") == "function_call":
            value = function_arguments(item)
            # Harness decodes only object-valued function arguments. Preserve the
            # original shape of missing, malformed and non-object arguments.
            if isinstance(value, dict):
                item = {**item, "arguments": value}
        return json.dumps(item, sort_keys=True)
    return canonical(observed) == canonical(stored)


# The Store publishes messages along parent and captured context-source edges.
# Select the original occurrence and its event, without rendering the model-facing view.
LINEAGE = """
    WITH RECURSIVE lineage(id) AS (
        SELECT id FROM requests WHERE id=?
        UNION SELECT r.parent_id FROM requests r JOIN lineage l ON r.id=l.id WHERE r.parent_id IS NOT NULL
        UNION SELECT ri.source_request FROM request_items ri JOIN lineage l ON ri.request_id=l.id
              WHERE ri.source_request IS NOT NULL
    )
"""

def check_preceding_head(path, head, later_request):
    check(head is not None, "expected an earlier selected model head")
    try:
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
            found = db.execute(LINEAGE + "SELECT 1 FROM lineage WHERE id=?", (later_request, head)).fetchone()
    except sqlite3.Error as error:
        raise OSError("could not read the run-owned Harness chat lineage") from error
    check(found is not None, "selected head is later than or unrelated to the witnessed request")

def check(condition, message):
    if not condition:
        raise ValueError(message)


def check_tool(db, row, request, position, digest, output_operation):
    item = row["item"]
    typ = item.get("type")
    if typ not in ("function_call", "custom_tool_call", "function_call_output", "custom_tool_call_output"):
        check(row.get("tool") is None, "unexpected tool owner on chat message")
        return
    output = typ.endswith("_output")
    if output:
        operation = json.loads(output_operation) if output_operation else None
    else:
        claims = list(db.execute("""SELECT origin FROM claims WHERE origin_request_id=? AND request_id=?
                                    AND call_id=?""", (request, request, item["call_id"])))
        check(len(claims) <= 1, "ambiguous original tool call")
        operation = {"origin": json.loads(claims[0][0]), "request": request, "call": item["call_id"]} if claims else None
    if operation is None:
        check(row.get("tool") is None, "unissued tool operation in chat")
        return
    check(operation["call"] == item["call_id"], "chat item differs from its original tool call")
    occurrences = list(db.execute("""
        SELECT ri.position, ri.item_hash FROM request_items ri JOIN items i ON i.hash=ri.item_hash
        WHERE ri.request_id=? AND json_extract(i.json,'$.call_id')=?
          AND json_extract(i.json,'$.type') IN ('function_call','custom_tool_call')
    """, (operation["request"], operation["call"])))
    check(len(occurrences) == 1, "missing or ambiguous tool invocation in Store")
    call_position, call_hash = occurrences[0]
    invocation = {"request": operation["request"], "position": str(call_position), "hash": call_hash}
    check(row.get("tool") == {"operation": operation, "invocation": invocation},
          "chat tool's original invocation reference differs from Store")
    if not output:
        check((request, position, digest) == (operation["request"], call_position, call_hash),
              "call does not belong to its issued source occurrence")
    else:
        claims = db.execute("""SELECT origin,output_hash FROM claims WHERE origin_request_id=? AND call_id=?
                               AND state='settled'""", (operation["request"], operation["call"]))
        check({h for origin,h in claims if json.loads(origin) == operation["origin"]} == {digest},
              "chat output differs from the run-owned settled tool receipt")


def check_message(db, row, request, event):
    position, digest = event["position"], event["hash"]
    check(row["requestId"] == request and u64(row["position"], wire=True) == position and row["hash"] == digest,
          "chat event differs from the issued request occurrence")
    occurrence = db.execute("""SELECT i.json,ri.output_operation FROM request_items ri JOIN items i ON i.hash=ri.item_hash
                               WHERE ri.request_id=? AND ri.position=? AND ri.item_hash=?""",
                            (request, position, digest)).fetchone()
    check(occurrence is not None, "chat event lacks its original Store occurrence")
    stored = json.loads(occurrence[0])
    if row["kind"] == "oversized":
        # Harness chat_page_at's single-item projection budget (MAX_HISTORY_BYTES minus its envelope).
        length = len(occurrence[0].encode())
        check(length > 256 * 1024 - 8192 and u64(row["byteLen"], wire=True) == length
              and "item" not in row and "inputOperation" not in row and "tool" not in row,
              "invalid oversized chat placeholder")
        check(stored.get("role") != "user", "oversized user input leaves the assignment interval unknown")
        return
    check(row["kind"] == "message", "chat message is in another publication kind")
    check(same_item(row["item"], stored), "chat item differs from the run-owned Store occurrence")
    check_tool(db, row, request, position, digest, occurrence[1])
    envelope = event.get("envelopeId")
    if envelope is not None:
        envelope = envelope_id(envelope, wire=False)
    inputs = list(db.execute("""SELECT run_id,agent_path,incarnation,operation_id FROM embedded_inputs
                                WHERE envelope_id=? AND item_hash=?""", (envelope, digest)))
    check(len(inputs) <= 1, "ambiguous input envelope")
    expected = None
    if inputs:
        run, path, incarnation, operation = inputs[0]
        expected = {"target": {"run":run, "actor":path, "incarnation":incarnation},
                    "envelopeId":str(envelope), "operationId":operation}
    check(row.get("inputOperation") == expected, "chat input differs from its issued envelope")


def check_history(path, actor, rows, *, complete_messages=False):
    path.stat()
    origin = actor["outputOrigin"]
    run, native, incarnation = actor_output_origin(origin, actor["identity"]["run"], wire=True)
    head = actor["modelHeadRequest"]
    check(head is not None or not complete_messages, "absence of messages requires a selected model head")
    try:
        with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
            db.execute("BEGIN")
            if head is not None:
                owner = db.execute("SELECT branch,embedded_run,embedded_incarnation FROM requests WHERE id=?",
                                   (head,)).fetchone()
                check(owner is not None and owner[0] == actor["identity"]["actor"] == actor["modelConversation"]
                      and owner[1:] in ((None,None), (run,str(incarnation))), "chat head belongs to another conversation")
            positions = [u64(row["sequence"], wire=True) for row in rows]
            check(all(0 < v < 2**63 for v in positions), "invalid chat publication sequence")
            bounds = (positions[0], positions[-1]) if positions else (1,0)
            sql = LINEAGE + """
                SELECT e.id,e.kind,e.request_id,e.payload FROM events e WHERE
                  (e.kind='chat_message' AND e.request_id IN lineage AND (? OR e.id BETWEEN ? AND ?))
                  OR (e.kind IN ('actor_output','actor_form_open') AND e.id BETWEEN ? AND ?
                    AND json_extract(e.payload,'$.origin.run')=? AND json_extract(e.payload,'$.origin.nativeActor')=?
                    AND json_extract(e.payload,'$.origin.incarnation')=?) ORDER BY e.id
            """
            events = db.execute(sql, (head, complete_messages or not rows, *bounds, *bounds, run, native, incarnation))
            # Compare the observed interval, including all intervening messages. A
            # pre-request absence claim covers every message on its selected head.
            for row, event in zip_longest(rows, events):
                check(row is not None and event is not None, "chat rows do not cover the selected history interval")
                sequence, kind, request, raw = event
                check(str(sequence) == row["sequence"], "chat publication sequence differs from the captured head")
                if kind == "chat_message":
                    check_message(db, row, request, json.loads(raw))
                else:
                    check(row["kind"] == {"actor_output":"output","actor_form_open":"form"}[kind]
                          and "item" not in row and "inputOperation" not in row and "tool" not in row,
                          "non-message chat publication cannot supply a message")
    except sqlite3.Error as error:
        raise OSError("could not read the run-owned Harness chat history") from error
