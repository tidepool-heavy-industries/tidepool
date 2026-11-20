"""Two independent request owners share one worker, then replay the forgotten input."""
import json
from pathlib import Path
import re
from urllib.parse import urlencode
from uuid import uuid4

from ...identity import u64
from ..common import Client, Snapshot, typed_assignment, wait_until
from ..diamond.driver import displays, effect_id, matched_calls, notebook_calls, witnesses
from ..stages import committed_stage, committed_statements, matching_statement


HANDLE = re.compile(r"Request \{ request = RequestId (\d+), actor = AgentRef \((\d+),(\d+)\) \}")
WORK = """On every typed Job assignment, run these Haskell cells. The form is an operator gate.
Keep the form open until submitted. After replying, wait for the next assignment.

import qualified Persona.Trial as Trial
import qualified Tidepool.Form as F
import Tidepool.Inspection (display)

F.Submitted "release" <- F.askUser (F.textInput (Trial.gateLabel (sessionInput :: Trial.Job)) Nothing)

display (show (Trial.solve (sessionInput :: Trial.Job)))
respond (Trial.solve (sessionInput :: Trial.Job))"""
RELAY = """On your typed Dispatch assignment run the three Haskell cells below in order.
The handles in sessionInput are real. Start your own job on the supplied worker. Do not
cancel, forget, or reissue your own request. Return its exact execution receipt.

import qualified Persona.Trial as Trial
import Tidepool.Actors.Exomonad
import Tidepool.Inspection (display)
let assignment = sessionInput :: Trial.Dispatch

Right ownWork <- request @Trial.Answer (Trial.target assignment) (Trial.relayJob assignment) defaultRequestOptions
display (show ownWork)
foreignForget <- forgetResponse (Trial.firstHandle assignment)
display (show ("foreign-forget" :: Text, foreignForget))

Right received <- await (response ownWork)
display (show (Trial.delivery received))
respond (Trial.delivery received)"""
START = f"""Use the synchronous Haskell notebook to run these cells in order, including each
display. Keep both children alive. Once the pending-forget result is displayed, finish
this turn; the operator will continue it. Use the actual typed handles throughout.

import qualified Persona.Spec as Spec
import qualified Persona.Trial as Trial
import Tidepool.Actors.Exomonad
import Tidepool.Effects.Core (AskUser)
import Tidepool.Inspection (display)
let workerGuidance = {json.dumps(WORK)}
let relayGuidance = {json.dumps(RELAY)}
let workerOptions = (defaultSpawnOptions currentModel (Spec.helperSpec @(AskUser ': Spec.HelperEffects))) {{spawnInstructions = Just workerGuidance}}
let relayOptions = (defaultSpawnOptions currentModel (Spec.helperSpec @Spec.HelperEffects)) {{spawnInstructions = Just relayGuidance}}

Right worker <- spawnSubagent (FreshCtx workerGuidance) SameDir workerOptions
Right relay <- spawnSubagent (FreshCtx relayGuidance) SameDir relayOptions

Right firstWork <- request @Trial.Answer worker (Trial.Job 11) defaultRequestOptions
display (show firstWork)

Right relayed <- request @Trial.Delivery relay (Trial.Dispatch worker firstWork (Trial.Job 7)) defaultRequestOptions
display (show relayed)
pendingForget <- forgetResponse firstWork
display (show pendingForget)"""
FORGET = """The first worker activation has replied. Run this exact notebook cell and finish the turn.

Right firstReceipt <- await (response firstWork)
display (show (Trial.delivery firstReceipt))
forgotten <- forgetResponse firstWork
display (show forgotten)
stale <- forgetResponse firstWork
display (show stale)"""
REISSUE = """The relay has now replied. Run these two notebook cells in order. Keep the original
worker actor. Reissue the identical Job 11 and await its independently issued receipt.

Right forwarded <- await (result relayed)
display (show forwarded)
Right newWork <- request @Trial.Answer worker (Trial.Job 11) defaultRequestOptions
display (show ("reissued-work" :: Text, newWork))

Right newReceipt <- await (response newWork)
display (show (Trial.delivery newReceipt))"""
RETIRE = """Run this single notebook cell and finish. Retire the two existing children.

workerStop <- stopAgent worker
relayStop <- stopAgent relay
display (show [workerStop, relayStop])"""

FIRST = "Right firstWork <- request @Trial.Answer worker (Trial.Job 11) defaultRequestOptions"
RELAY_REQUEST = "Right relayed <- request @Trial.Delivery relay (Trial.Dispatch worker firstWork (Trial.Job 7)) defaultRequestOptions"
OWN = "Right ownWork <- request @Trial.Answer (Trial.target assignment) (Trial.relayJob assignment) defaultRequestOptions"
NEW = "Right newWork <- request @Trial.Answer worker (Trial.Job 11) defaultRequestOptions"
WORK_RESULT = "Trial.solve (sessionInput :: Trial.Job)"
RELAY_RESULT = "Trial.delivery received"
GATE_CELL = 'F.Submitted "release" <- F.askUser (F.textInput (Trial.gateLabel (sessionInput :: Trial.Job)) Nothing)'


def require(condition, message):
    if not condition:
        raise ValueError(message)


def outcome(actual, expected, label):
    if actual != expected:
        raise AssertionError(f"{label}: expected {expected!r}, observed {actual!r}")


def accepted_reply(call, expression, result_type):
    source, _, body, _ = call
    if body["status"] != "replied":
        return False
    replies = [(unit, edge) for unit in body["items"] for edge in unit.get("operations", [])
               if edge["effect"] == "reply" and edge["disposition"] == "committed"]
    if len(replies) != 1:
        return False
    unit, edge = replies[0]
    issued = edge["id"]
    try:
        same_unit = u64(issued.get("inputUnitIndex"), wire=False) == u64(unit["index"], wire=False)
        u64(issued.get("effectOrdinal"), wire=False)
    except ValueError:
        return False
    return (unit.get("terminalTransfer") == "replyAccepted" and unit["kind"] == "expression"
            and isinstance(issued.get("execution"), str) and bool(issued["execution"]) and same_unit
            and committed_statements(source, unit) in (
                (f"respond ({expression})",), (f"respond ({expression} :: Trial.{result_type})",)))


def complete_calls(rows, actor, cleanup_calls):
    matched, pending = notebook_calls(rows, actor)
    if not pending:
        return matched
    settled = cleanup_calls()
    positions = {(i.get("type"), i["call_id"]): int(row["sequence"]) for row in rows
                 if (i := row.get("item") or {}).get("call_id")}
    for call_id, (operation, source, assignment) in pending.items():
        require(assignment and assignment[1] == "Job" and
                any(c[3] == assignment and accepted_reply(c, WORK_RESULT, "Answer")
                    and positions["function_call_output", c[1]["call"]] < positions["function_call", call_id]
                    for c in matched), "outstanding worker call precedes its required accepted reply")
        later = [c for c in settled if (c[0], c[1], c[3]) == (source, operation, assignment)]
        require(len(later) == 1, "outstanding worker call lacks its exact later settlement")
        body = later[0][2]
        effects = {(edge["effect"], edge["disposition"]) for unit in body["items"] for edge in unit["operations"]}
        require(body["status"] == "committed" and body["publication"] == {"status": "published", "bindings": []}
                and all(unit["status"] == "committed" and unit["kind"] == "expression"
                        and not unit.get("terminalTransfer") for unit in body["items"])
                and ("display", "committed") in effects
                and effects <= {("display allowance", "read"), ("display", "committed")},
                "outstanding worker call did not settle as a display-only inspection")
    # A later settlement only identifies a harmless tail. All witnesses for
    # this stage must still come from calls settled inside the original window.
    return matched


def ref(actor):
    return int(actor["outputOrigin"]["nativeActor"]), int(actor["identity"]["incarnation"])


def open_form(client, actor):
    origin = actor["outputOrigin"]
    query = dict(run=client.run_id, actor=origin["nativeActor"], incarnation=origin["incarnation"])
    page = client.api("actor-form/pending?" + urlencode(query))
    require(page["origin"] == origin, "pending form index belongs to another actor")
    pending = [form for form in page["forms"] if form["state"] == "open"]
    if not pending:
        return None
    require(len(pending) == 1 and not page.get("nextAfter"), "expected exactly one pending form")
    form = client.api("actor-form?" + urlencode(query | {"mount": pending[0]["mountId"]}))
    require(form["opening"]["origin"] == origin and form["opening"]["mountId"] == pending[0]["mountId"]
            and form["opening"]["execution"] == pending[0]["execution"], "foreign or changed form mount")
    return form if form["state"] == "open" else None


def run(root: Path):
    client = Client(root)
    snap = Snapshot(root, client.run_id)
    start_id = client.command("start", client.root(), "input", text=START)["command_id"]

    def projected(actor, expression, prefix=None):
        output = client.outputs(actor)
        if prefix is not None:
            # A model may execute the display and its following await in one cell.
            # Unblock that await using the public actor's durable tagged output.
            # The closed verifier later matches its exact settled effect and sequence.
            return any(r["emission"]["origin"] == actor["outputOrigin"]
                       and r["emission"]["page"]["text"].startswith(prefix) for r in output)
        calls, _ = notebook_calls(client.chat(actor), actor)
        ids = {key for _, key in witnesses(calls, expression, "display")}
        return any(r["emission"]["origin"] == actor["outputOrigin"]
                   and r["emission"]["execution"].get("kind") == "notebook"
                   and effect_id(r["emission"]["execution"]) in ids for r in output)

    def gate_at(label, n, role, expression, marker=None, worker_ref=None):
        def ready():
            actors = client.actors()
            if len(actors) < 3:
                return None
            parent, = (actor for actor in actors if actor["parent"] is None)
            peers = [actor for actor in actors if actor["parent"] == parent["identity"]]
            require(len(actors) == 3 and len(peers) == 2, "shared worker requires exactly two siblings")
            for worker in peers:
                if worker_ref is not None and worker_ref != ref(worker):
                    continue
                form = open_form(client, worker)
                if not form:
                    continue
                node = form["opening"]["form"]["root"]
                require(node["kind"] == "text" and node["label"] == f"Release shared worker job {n}",
                        f"unexpected worker gate {node!r}")
                waits = (worker.get("formWaits") or {}).get("waits", [])
                opening = form["opening"]
                require(opening["execution"].get("kind") == "notebook", "form did not open in a notebook")
                start = effect_id(opening["execution"])
                if not any(w["mountId"] == opening["mountId"] and w["execution"].get("kind") == "notebook"
                           and effect_id(w["execution"])[:2] == start[:2]
                           and effect_id(w["execution"])[2] > start[2] for w in waits):
                    continue
                relay, = (a for a in peers if a != worker)
                probe = {"parent": parent, "relay": relay}[role]
                if not projected(probe, expression, marker):
                    continue
                if label == "overlap" and not committed_stage(client, start_id, "display (show pendingForget)", "display"):
                    continue
                return worker, form
            return None

        worker, form = wait_until(label, ready)
        snap.capture(client, label + "-")
        opening = form["opening"]
        snap.store(label + "-open.json", form, exclusive=True)
        draft = {opening["form"]["root"]["id"]: "release"}
        body = dict(origin=opening["origin"], mountId=opening["mountId"], operationId=str(uuid4()), draft=draft)
        snap.store(label + "-submit.json", body, exclusive=True)
        receipt = client.api("actor-form/submit", body)
        snap.store(label + "-submitted.json", receipt, exclusive=True)
        require(receipt["opening"] == opening and receipt["attemptId"] == body["operationId"]
                and receipt["state"] == "submitted", "form submission did not bind the open mount")
        return ref(worker)

    worker = gate_at("overlap", 11, "relay", 'display (show ("foreign-forget" :: Text, foreignForget))',
                     '("foreign-forget",')
    # The second mount proves the first activation yielded its target custody.
    def second_open():
        actor, = (a for a in client.actors() if ref(a) == worker)
        form = open_form(client, actor)
        return form and form["opening"]["form"]["root"]["label"] == "Release shared worker job 7"

    wait_until("second worker activation", second_open)
    client.command("forget", client.root(), "input", text=FORGET)
    gate_at("survivor", 7, "parent", "display (show stale)", worker_ref=worker)

    def reply_committed():
        for actor in client.actors():
            if actor["parent"] is not None and ref(actor) != worker:
                calls, _ = notebook_calls(client.chat(actor), actor)
                return any(accepted_reply(call, RELAY_RESULT, "Delivery") for call in calls
                           if call[3] is not None and call[3][1] == "Dispatch")
        return False

    wait_until("relay's terminal reply", reply_committed)
    reissue_id = client.command("reissue", client.root(), "input", text=REISSUE)["command_id"]
    gate_at("reissued", 11, "parent", 'display (show ("reissued-work" :: Text, newWork))',
            '("reissued-work",', worker)

    wait_until("new delivery", lambda: committed_stage(client, reissue_id, "display (show (Trial.delivery newReceipt))", "display"))
    snap.capture(client, "complete-")
    for label in ("overlap", "survivor", "reissued"):
        opening = snap.read(label + "-open.json")["opening"]
        origin = opening["origin"]
        query = dict(run=client.run_id, actor=origin["nativeActor"], incarnation=origin["incarnation"],
                     mount=opening["mountId"])
        snap.store(label + "-answered.json", client.api("actor-form?" + urlencode(query)), exclusive=True)
    retire_id = client.command("retire", client.root(), "input", text=RETIRE)["command_id"]
    wait_until("both retirement receipts", lambda: committed_stage(client, retire_id, "display (show [workerStop, relayStop])", "display"))
    wait_until("retired sibling projections", lambda: len([a for a in client.actors()
               if a["parent"] is not None and a["lifecycle"] == "retired"]) == 2)
    snap.capture(client, "cleanup-")


def verify(root: Path, run_id: str) -> dict:
    try:
        return _verify(root, run_id)
    except (KeyError, IndexError, TypeError, AttributeError) as exc:
        raise ValueError(f"malformed shared-worker evidence: {exc}") from exc


def _verify(root: Path, run_id: str) -> dict:
    snap = Snapshot(root, run_id)
    actors = snap.read("complete-actors.json")
    parent, = (a for a in actors if a["parent"] is None)
    siblings = {ref(a): a for a in actors if a["parent"] == parent["identity"]}
    require(len(actors) == 3 and len(siblings) == 2, "expected two children of one root")

    checked_calls = {}
    checked_outputs = {}
    checks = []

    def history(stage, actor):
        suffix = actor["identity"]["actor"].replace("/", "_")
        # A display can release the very await that delays its terminal tool receipt.
        # Read the earlier Store page and join it to that settled receipt afterwards.
        call_stage = "cleanup" if stage == "cleanup" else "complete"
        call_key, output_key = (call_stage, suffix), (stage, suffix)
        if call_key not in checked_calls:
            rows = snap.read(f"{call_stage}-chat{suffix}.json")
            if call_stage == "complete":
                checked_calls[call_key] = complete_calls(rows, actor, lambda: history("cleanup", actor)[0])
            else:
                checked_calls[call_key] = matched_calls(rows, actor)
        if output_key not in checked_outputs:
            checked_outputs[output_key] = snap.read(f"{stage}-output{suffix}.json")
        return checked_calls[call_key], checked_outputs[output_key]

    def page(stage, actor, name, assignment=None):
        calls, output = history(stage, actor)
        if assignment is not None:
            calls = [c for c in calls if c[3] == assignment]
        expression = f"display (show {name})"
        observed, = displays(calls, expression, output, actor)
        text, key = observed
        row, = (r for r in output if r["emission"]["execution"].get("kind") == "notebook"
                and effect_id(r["emission"]["execution"]) == key)
        require(row["reference"]["origin"] == actor["outputOrigin"], "foreign output reference")
        return text, int(row["reference"]["sequence"])

    def edge(stage, actor, expression, effect, *, assignment=None):
        calls, _ = history(stage, actor)
        if assignment is not None:
            calls = [c for c in calls if c[3] == assignment]
        hits = witnesses(calls, expression, effect)
        # Request reservation and submission commit separate effects in one notebook unit.
        units = {(op["request"], op["call"], key[0], key[1]) for op, key in hits}
        require(len(units) == 1, f"expected one committed {effect} unit for {expression}")
        return hits

    def binding(actor, variable, expression, effect=None, assignment=None):
        calls, _ = history("complete", actor)
        definitions = []
        for call in calls:
            source, _, body, scope = call
            if assignment is not None and scope != assignment:
                continue
            for part in body["items"]:
                if variable in part.get("installedBindings", []):
                    definitions.append(matching_statement(source, part, expression))
        require(definitions == [True],
                f"missing or rebound issued value {variable}")
        if effect is not None:
            return edge("complete", actor, expression, effect, assignment=assignment)

    def issued(stage, actor, variable, expression, tag=None, assignment=None):
        bound = expression.split(" <- ", 1)[0].split()[-1]
        steps = binding(actor, bound, expression, "request", assignment)
        require(len(steps) == 2 and steps[0][1][2] < steps[1][1][2],
                f"{bound} lacks ordered request reservation and submission")
        value, sequence = page(stage, actor, variable, assignment)
        if tag:
            prefix = f'("{tag}",'
            require(value.startswith(prefix) and value.endswith(")"), f"missing {tag} receipt")
            value = value[len(prefix):-1]
        handle = HANDLE.fullmatch(value)
        require(handle, f"malformed {variable} handle in a committed display")
        number, native, incarnation = map(int, handle.groups())
        require(number > 0 and (native, incarnation) in siblings, "unknown request target")
        return number, siblings[(native, incarnation)], sequence

    first, worker, first_shown = issued("overlap", parent, "firstWork", FIRST)
    transfer, relay, _ = issued("overlap", parent, "relayed", RELAY_REQUEST)
    second, shared, second_shown = issued("overlap", relay, "ownWork", OWN, assignment=(transfer, "Dispatch"))
    fresh, last, fresh_shown = issued("reissued", parent, '("reissued-work" :: Text, newWork)', NEW, tag="reissued-work")
    require(worker != relay and shared["identity"] == last["identity"] == worker["identity"],
            "issuer displays do not identify one shared worker")
    checks.append((len({first, transfer, second, fresh}), 4, "independently issued request numbers"))
    for actor, expected in ((worker, [(first, "Job"), (second, "Job"), (fresh, "Job")]),
                            (relay, [(transfer, "Dispatch")])):
        suffix = actor["identity"]["actor"].replace("/", "_")
        rows = snap.read(f"complete-chat{suffix}.json")
        admitted = [assignment for row in rows if (assignment := typed_assignment(row, actor["identity"]))]
        require(admitted == expected, f"wrong or duplicate activation history for {suffix}")
    binding(relay, "assignment", "let assignment = sessionInput :: Trial.Dispatch", assignment=(transfer, "Dispatch"))
    binding(parent, "worker", "Right worker <- spawnSubagent (FreshCtx workerGuidance) SameDir workerOptions", "startActor")
    binding(parent, "relay", "Right relay <- spawnSubagent (FreshCtx relayGuidance) SameDir relayOptions", "startActor")
    native, incarnation = ref(worker)
    order = {}

    def probe(stage, actor, variable, source, expected, assignment=None):
        binding(actor, source.split(" <- ")[0], source, "forgetResponse", assignment)
        value, sequence = page(stage, actor, variable, assignment)
        checks.append((value, expected, variable))
        order[variable] = sequence

    probe("overlap", parent, "pendingForget", "pendingForget <- forgetResponse firstWork", "ResponseForgetPending")
    probe("overlap", relay, '("foreign-forget" :: Text, foreignForget)', "foreignForget <- forgetResponse (Trial.firstHandle assignment)",
          '("foreign-forget",ResponseForgetRejected ReplyUnauthorized)', (transfer, "Dispatch"))
    probe("survivor", parent, "forgotten", "forgotten <- forgetResponse firstWork", "ResponseForgotten")
    probe("survivor", parent, "stale", "stale <- forgetResponse firstWork", "ResponseForgetRejected ReplyStale")

    def checked_reply(actor, request_id, input_type, expression, result_type):
        calls, _ = history("complete", actor)
        replies = [c for c in calls if c[3] == (request_id, input_type) and c[2]["status"] == "replied"]
        require(len(replies) == 1 and accepted_reply(replies[0], expression, result_type),
                f"missing or ambiguous accepted {input_type} reply for request {request_id}")

    # Form changes and display references both use the Store events journal. Their
    # shared positions establish ordering even if snapshot filenames are swapped.
    forms = {}
    deliveries = {}
    for stage, job, request_id in [("overlap", 11, first), ("survivor", 7, second), ("reissued", 11, fresh)]:
        current, = (a for a in snap.read(stage + "-actors.json") if a["identity"] == worker["identity"])
        opened = snap.read(stage + "-open.json")
        command = snap.read(stage + "-submit.json")
        submitted = snap.read(stage + "-submitted.json")
        answered = snap.read(stage + "-answered.json")
        opening = opened["opening"]
        node = opening["form"]["root"]
        wait, = current["formWaits"]["waits"]
        require(opened["state"] == "open" and opened["opening"]["origin"] == worker["outputOrigin"]
                and int(current["formWaits"]["omitted"]) == 0 and wait["mountId"] == opening["mountId"]
                and wait["execution"].get("kind") == "notebook", f"{stage} form lacks its actual worker wait")
        require(node["kind"] == "text" and node["label"] == f"Release shared worker job {job}"
                and command["origin"] == opening["origin"] and command["mountId"] == opening["mountId"]
                and command["draft"] == {node["id"]: "release"} and submitted["opening"] == opening
                and submitted["attemptId"] == command["operationId"] and submitted["draft"] == command["draft"]
                and submitted["state"] == "submitted" and answered["opening"] == opening
                and answered["attemptId"] == command["operationId"] and answered["draft"] == command["draft"]
                and answered["state"] == "answered" and not answered["errors"]
                and answered["answer"] == {"kind": "caption", "text": node["label"],
                                           "body": {"kind": "text", "text": "release"}}
                and opened["sequence"] == submitted["sequence"] == answered["sequence"]
                and int(submitted["revisionSequence"]) < int(answered["revisionSequence"]),
                f"{stage} operator release differs from its answered mount")
        assignment = (request_id, "Job")
        calls, _ = history("complete", worker)
        interactions = witnesses([call for call in calls if call[3] == assignment], GATE_CELL, "human form")
        require(len(interactions) == 3 and opening["execution"].get("kind") == "notebook"
                and effect_id(opening["execution"]) == interactions[0][1]
                and effect_id(wait["execution"]) == interactions[1][1]
                and len({(k[0], k[1]) for _, k in interactions}) == 1
                and all(a[1][2] < b[1][2] for a, b in zip(interactions, interactions[1:])),
                "operator mount differs from the worker activation's committed form opening")
        worker_page, shown_at = page("complete", worker, "(Trial.solve (sessionInput :: Trial.Job))", assignment)
        answer = f"Answer {job} {job * job + 3}"
        checks.append((worker_page, answer, f"{stage} computed worker output"))
        checked_reply(worker, request_id, "Job", WORK_RESULT, "Answer")
        delivery = f"Delivery {request_id} {native} {incarnation} ({answer})"
        holder_stage, holder, variable = {
            "overlap": ("survivor", parent, "(Trial.delivery firstReceipt)"),
            "survivor": ("complete", relay, "(Trial.delivery received)"),
            "reissued": ("complete", parent, "(Trial.delivery newReceipt)"),
        }[stage]
        received, received_at = page(holder_stage, holder, variable)
        checks.append((received, delivery, f"{stage} typed delivery"))
        forms[stage] = (opening["mountId"], int(opened["sequence"]), int(submitted["revisionSequence"]))
        deliveries[stage] = (delivery, received_at)
        require(forms[stage][1] < forms[stage][2] < int(answered["revisionSequence"]) < shown_at < received_at,
                f"{stage} result is outside its operator-controlled execution")
    require(len({item[0] for item in forms.values()}) == 3, "duplicate operator gate")
    release1 = forms["overlap"][2]
    opened2, release2 = forms["survivor"][1:]
    opened3, release3 = forms["reissued"][1:]
    require(max(first_shown, second_shown, order['("foreign-forget" :: Text, foreignForget)'], order["pendingForget"]) < release1
            < opened2 < order["forgotten"] < order["stale"] < release2 < opened3 < release3
            and deliveries["overlap"][1] < order["forgotten"] and fresh_shown < release3,
            "overlap, owner release, survivor and reissue were not observed in order")
    binding(parent, "firstReceipt", "Right firstReceipt <- await (response firstWork)", "observeWatchResponse")
    binding(relay, "received", "Right received <- await (response ownWork)", "observeWatchResponse", (transfer, "Dispatch"))
    binding(parent, "forwarded", "Right forwarded <- await (result relayed)", "observeWatchResponse")
    binding(parent, "newReceipt", "Right newReceipt <- await (response newWork)", "observeWatchResponse")
    checked_reply(relay, transfer, "Dispatch", RELAY_RESULT, "Delivery")
    forwarded, forwarded_at = page("reissued", parent, "forwarded")
    checks.append((forwarded, deliveries["survivor"][0], "relay forwarded value and exact worker receipt"))
    require(deliveries["survivor"][1] < forwarded_at < fresh_shown, "fresh request precedes survivor handoff")

    edge("cleanup", parent, "workerStop <- stopAgent worker", "stopAgent")
    edge("cleanup", parent, "relayStop <- stopAgent relay", "stopAgent")
    stopped, _ = page("cleanup", parent, "[workerStop, relayStop]")
    checks.append((stopped, "[StoppedNow,StoppedNow]", "explicit retirement"))
    cleaned = snap.read("cleanup-actors.json")
    require({ref(a) for a in cleaned} == {ref(a) for a in actors}, "cleanup actor set changed")
    checks.append(([a["lifecycle"] for a in cleaned if a["parent"] is not None], ["retired", "retired"],
                   "sibling retirement"))
    root_chat = snap.read("cleanup-chat" + parent["identity"]["actor"].replace("/", "_") + ".json")
    phases = {}
    for label, prompt in (("start", START), ("forget", FORGET), ("reissue", REISSUE), ("retire", RETIRE)):
        intent, ack = snap.read(f"intent-{label}.json"), snap.read(f"ack-{label}.json")
        require(intent["command"] == {"action": "input", "target": parent["identity"], "text": prompt}
                and ack["command_id"] == intent["operation_id"], f"{label} input admission differs")
        phases[intent["operation_id"]] = label
    observed_phases = []
    positions = {}
    settled_positions = {}
    phase = None
    for index, row in enumerate(root_chat):
        item = row.get("item") or {}
        if item.get("role") == "user":
            issued_input = row.get("inputOperation") or {}
            phase = phases.get(issued_input.get("operationId"))
            if phase:
                require(issued_input["target"] == parent["identity"], "foreign root input")
                observed_phases.append(phase)
        if item.get("type") == "function_call":
            op = row["tool"]["operation"]
            positions[(op["request"], op["call"])] = (phase, index)
        elif item.get("type") == "function_call_output":
            settled_positions[item["call_id"]] = index
    require(observed_phases == ["start", "forget", "reissue", "retire"], "root input history differs")
    for expected_phase, statements in (
        ("start", [(FIRST, "request"), (RELAY_REQUEST, "request"), ("pendingForget <- forgetResponse firstWork", "forgetResponse")]),
        ("forget", [("Right firstReceipt <- await (response firstWork)", "observeWatchResponse"),
                    ("forgotten <- forgetResponse firstWork", "forgetResponse"), ("stale <- forgetResponse firstWork", "forgetResponse")]),
        ("reissue", [("Right forwarded <- await (result relayed)", "observeWatchResponse"), (NEW, "request"),
                     ("Right newReceipt <- await (response newWork)", "observeWatchResponse")]),
        ("retire", [("workerStop <- stopAgent worker", "stopAgent"), ("relayStop <- stopAgent relay", "stopAgent")]),
    ):
        order_in_input = []
        for expression, effect in statements:
            operation, (_, unit, _) = edge("cleanup", parent, expression, effect)[0]
            actual_phase, index = positions[operation["request"], operation["call"]]
            require(actual_phase == expected_phase, f"{expression} executed under another root input")
            order_in_input.append((index, unit, settled_positions[operation["call"]]))
        require(all((a[0] == b[0] and a[1] < b[1]) or a[2] < b[0]
                    for a, b in zip(order_in_input, order_in_input[1:])),
                f"root effects out of order during {expected_phase}")
    for actual, expected, label in checks:
        outcome(actual, expected, label)
    return {"worker": worker["identity"], "relay": relay["identity"], "first": first,
            "dispatch": transfer, "survivor": second, "fresh": fresh, "deliveries": deliveries,
            "gate_mounts": forms, "forget_probes": order}
