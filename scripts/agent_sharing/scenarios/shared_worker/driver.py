"""Two independent request owners share one worker, then replay the forgotten input."""
import json
from pathlib import Path
import re
from urllib.parse import urlencode
from uuid import uuid4

from ..common import Client, Snapshot, wait_until
from ..diamond.driver import displays, effect_id, matched_calls, witnesses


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
WORK_REPLY = "respond (Trial.solve (sessionInput :: Trial.Job))"
GATE_CELL = 'F.Submitted "release" <- F.askUser (F.textInput (Trial.gateLabel (sessionInput :: Trial.Job)) Nothing)'


def require(condition, message):
    if not condition:
        raise ValueError(message)


def outcome(actual, expected, label):
    if actual != expected:
        raise AssertionError(f"{label}: expected {expected!r}, observed {actual!r}")


def terminal_calls(rows, actor, in_flight):
    # The worker's open form and the relay's await intentionally have no settlement yet.
    if in_flight:
        closed = {i["call_id"] for row in rows if (i := row.get("item") or {}).get("type") == "function_call_output"}
        rows = [row for row in rows if (i := row.get("item") or {}).get("type") != "function_call"
                or i.get("call_id") in closed]
    return matched_calls(rows, actor)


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
    client.command("start", client.root(), "input", text=START)

    def projected(actor, expression, prefix=None):
        output = client.outputs(actor)
        if prefix is not None:
            # A model may execute the display and its following await in one cell.
            # Unblock that await using the public actor's durable tagged output.
            # The closed verifier later matches its exact settled effect and sequence.
            return any(r["emission"]["origin"] == actor["outputOrigin"]
                       and r["emission"]["page"]["text"].startswith(prefix) for r in output)
        calls = terminal_calls(client.chat(actor), actor, True)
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
                if not any(w["mountId"] == form["opening"]["mountId"]
                           and w["execution"] == form["opening"]["execution"] for w in waits):
                    continue
                relay, = (a for a in peers if a != worker)
                probe = {"parent": parent, "relay": relay}[role]
                if not projected(probe, expression, marker):
                    continue
                if label == "overlap" and not projected(parent, "display (show pendingForget)"):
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
                calls = terminal_calls(client.chat(actor), actor, True)
                return witnesses(calls, "respond (Trial.delivery received)", "reply")
        return False

    wait_until("relay's terminal reply", reply_committed)
    client.command("reissue", client.root(), "input", text=REISSUE)
    gate_at("reissued", 11, "parent", 'display (show ("reissued-work" :: Text, newWork))',
            '("reissued-work",', worker)

    def root_emitted(expression):
        actor = client.root()
        return bool(witnesses(terminal_calls(client.chat(actor), actor, True), expression, "display"))

    wait_until("new delivery", lambda: root_emitted("display (show (Trial.delivery newReceipt))"))
    snap.capture(client, "complete-")
    for label in ("overlap", "survivor", "reissued"):
        opening = snap.read(label + "-open.json")["opening"]
        origin = opening["origin"]
        query = dict(run=client.run_id, actor=origin["nativeActor"], incarnation=origin["incarnation"],
                     mount=opening["mountId"])
        snap.store(label + "-answered.json", client.api("actor-form?" + urlencode(query)), exclusive=True)
    client.command("retire", client.root(), "input", text=RETIRE)
    wait_until("both retirement receipts", lambda: root_emitted("display (show [workerStop, relayStop])"))
    wait_until("retired sibling projections", lambda: len([a for a in client.actors()
               if a["parent"] is not None and a["lifecycle"] == "retired"]) == 2)
    snap.capture(client, "cleanup-")


def verify(root: Path, run_id: str) -> dict:
    snap = Snapshot(root, run_id)
    actors = snap.read("complete-actors.json")
    parent, = (a for a in actors if a["parent"] is None)
    siblings = {ref(a): a for a in actors if a["parent"] == parent["identity"]}
    require(len(actors) == 3 and len(siblings) == 2, "expected two children of one root")

    def history(stage, actor):
        suffix = actor["identity"]["actor"].replace("/", "_")
        # The native tool receipt for a display can arrive after the gate it
        # released. Bind early Store output to its eventual settled invocation.
        call_stage = "cleanup" if stage == "cleanup" else "complete"
        rows = snap.read(f"{call_stage}-chat{suffix}.json")
        output = snap.read(f"{stage}-output{suffix}.json")
        return matched_calls(rows, actor), output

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
                    span = part["span"]
                    lines = source.splitlines()[span["startLine"]-1:span["endLine"]]
                    definitions.append([line.strip() for line in lines])
        require(len(definitions) == 1 and expression in definitions[0],
                f"missing or rebound issued value {variable}")
        if effect is not None:
            return edge("complete", actor, expression, effect, assignment=assignment)

    def issued(stage, actor, variable, expression, tag=None):
        bound = expression.split(" <- ", 1)[0].split()[-1]
        binding(actor, bound, expression, "request")
        value, sequence = page(stage, actor, variable)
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
    second, shared, second_shown = issued("overlap", relay, "ownWork", OWN)
    fresh, last, fresh_shown = issued("reissued", parent, '("reissued-work" :: Text, newWork)', NEW, tag="reissued-work")
    require(worker != relay and shared["identity"] == last["identity"] == worker["identity"],
            "issuer displays do not identify one shared worker")
    outcome(len({first, transfer, second, fresh}), 4, "independently issued request numbers")
    binding(relay, "assignment", "let assignment = sessionInput :: Trial.Dispatch", assignment=(transfer, "Dispatch"))
    binding(parent, "worker", "Right worker <- spawnSubagent (FreshCtx workerGuidance) SameDir workerOptions", "startActor")
    binding(parent, "relay", "Right relay <- spawnSubagent (FreshCtx relayGuidance) SameDir relayOptions", "startActor")
    native, incarnation = ref(worker)
    order = {}

    def probe(stage, actor, variable, source, expected):
        binding(actor, source.split(" <- ")[0], source, "forgetResponse")
        value, sequence = page(stage, actor, variable)
        outcome(value, expected, variable)
        order[variable] = sequence

    probe("overlap", parent, "pendingForget", "pendingForget <- forgetResponse firstWork", "ResponseForgetPending")
    probe("overlap", relay, '("foreign-forget" :: Text, foreignForget)', "foreignForget <- forgetResponse (Trial.firstHandle assignment)",
          '("foreign-forget",ResponseForgetRejected ReplyUnauthorized)')
    probe("survivor", parent, "forgotten", "forgotten <- forgetResponse firstWork", "ResponseForgotten")
    probe("survivor", parent, "stale", "stale <- forgetResponse firstWork", "ResponseForgetRejected ReplyStale")

    def checked_reply(actor, request_id, input_type, source):
        calls, _ = history("complete", actor)
        replies = [c for c in calls if c[3] == (request_id, input_type) and c[2]["status"] == "replied"]
        reply, = replies
        require(any(p.get("terminalTransfer") == "replyAccepted" for p in reply[2]["items"]),
                "worker reply lacks terminal transfer")
        hit, = witnesses([reply], source, "reply")
        return hit[0]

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
                and wait["execution"] == opening["execution"], f"{stage} form lacks its actual worker wait")
        require(node["kind"] == "text" and node["label"] == f"Release shared worker job {job}"
                and command["origin"] == opening["origin"] and command["mountId"] == opening["mountId"]
                and command["draft"] == {node["id"]: "release"} and submitted["opening"] == opening
                and submitted["attemptId"] == command["operationId"] and submitted["draft"] == command["draft"]
                and submitted["state"] == "submitted" and answered["opening"] == opening
                and answered["attemptId"] == command["operationId"] and answered["draft"] == command["draft"]
                and answered["state"] == "answered" and not answered["errors"]
                and opened["sequence"] == submitted["sequence"] == answered["sequence"]
                and int(submitted["revisionSequence"]) < int(answered["revisionSequence"]),
                f"{stage} operator release differs from its answered mount")
        assignment = (request_id, "Job")
        calls, _ = history("complete", worker)
        gates = [call for call in calls if call[3] == assignment and
                 GATE_CELL in [line.strip() for line in call[0].splitlines()]]
        gate, = gates
        interactions = witnesses([gate], GATE_CELL, "human form")
        require(interactions and opening["execution"].get("kind") == "notebook"
                and effect_id(opening["execution"]) == interactions[0][1],
                "operator mount differs from the worker activation's committed form opening")
        worker_page, shown_at = page("complete", worker, "(Trial.solve (sessionInput :: Trial.Job))", assignment)
        answer = f"Answer {job} {job * job + 3}"
        outcome(worker_page, answer, f"{stage} computed worker output")
        checked_reply(worker, request_id, "Job", WORK_REPLY)
        delivery = f"Delivery {request_id} {native} {incarnation} ({answer})"
        holder_stage, holder, variable = {
            "overlap": ("survivor", parent, "(Trial.delivery firstReceipt)"),
            "survivor": ("complete", relay, "(Trial.delivery received)"),
            "reissued": ("complete", parent, "(Trial.delivery newReceipt)"),
        }[stage]
        received, received_at = page(holder_stage, holder, variable)
        outcome(received, delivery, f"{stage} typed delivery")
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
    checked_reply(relay, transfer, "Dispatch", "respond (Trial.delivery received)")
    forwarded, forwarded_at = page("reissued", parent, "forwarded")
    outcome(forwarded, deliveries["survivor"][0], "relay forwarded value and exact worker receipt")
    require(deliveries["survivor"][1] < forwarded_at < fresh_shown, "fresh request precedes survivor handoff")

    edge("cleanup", parent, "workerStop <- stopAgent worker", "stopAgent")
    edge("cleanup", parent, "relayStop <- stopAgent relay", "stopAgent")
    stopped, _ = page("cleanup", parent, "[workerStop, relayStop]")
    outcome(stopped, "[StoppedNow,StoppedNow]", "explicit retirement")
    cleaned = snap.read("cleanup-actors.json")
    require({ref(a) for a in cleaned} == {ref(a) for a in actors}, "cleanup actor set changed")
    outcome([a["lifecycle"] for a in cleaned if a["parent"] is not None], ["retired", "retired"],
            "sibling retirement")
    return {"worker": worker["identity"], "relay": relay["identity"], "first": first,
            "dispatch": transfer, "survivor": second, "fresh": fresh, "deliveries": deliveries,
            "gate_mounts": forms, "forget_probes": order}
