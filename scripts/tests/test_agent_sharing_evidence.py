"""Offline CLI checks with generated host, operator and workbench observations."""
import hashlib
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from uuid import uuid4


SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
from agent_sharing.scenarios.declaration import driver
from agent_sharing.scenarios.common import Snapshot
from agent_sharing.scenarios.chat import haskell_source, same_item
from agent_sharing.campaign import original_settlement


def sha(data):
    return hashlib.sha256(data).hexdigest()


def put(path, value):
    path.write_text(json.dumps(value))
    return value


def get(path):
    return json.loads(path.read_text())


class OfflineTrial(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.evidence = self.home / "trial"
        self.evidence.mkdir()
        self.run = str(uuid4())
        self.runtime = self.home / self.run
        self.runtime.mkdir()
        (self.runtime / "harness").mkdir()
        self.store = sqlite3.connect(self.runtime / "harness/store.sqlite")
        self.addCleanup(self.store.close)
        self.store.executescript("""
            CREATE TABLE items(hash TEXT PRIMARY KEY, json TEXT);
            CREATE TABLE requests(id TEXT PRIMARY KEY,parent_id TEXT,branch TEXT,embedded_run TEXT,embedded_incarnation TEXT);
            CREATE TABLE request_items(request_id TEXT,position INTEGER,item_hash TEXT,source_request TEXT,output_operation TEXT);
            CREATE TABLE events(id INTEGER PRIMARY KEY,request_id TEXT,kind TEXT,payload TEXT);
            CREATE TABLE claims(origin TEXT, origin_request_id TEXT, request_id TEXT, call_id TEXT, state TEXT, output_hash TEXT);
            CREATE TABLE embedded_inputs(run_id TEXT,agent_path TEXT,incarnation TEXT,operation_id TEXT,envelope_id INTEGER,item_hash TEXT);
        """)
        (self.runtime / "bin").mkdir()
        (self.runtime / "runtime").mkdir()
        (self.runtime / "host-shutdown").mkdir()
        self.workspace = str(self.evidence / "workspace")
        self.admission = self.home / "admission.json"
        self.output_sequence = 0
        self.display_slots = {}
        self.envelope_id = 0
        self.package_receipts()
        self.host_receipts()
        self.declaration_receipts()

    def package_receipts(self):
        filenames = dict(host="exomonad", frontend="tidepool-extract",
                         worker="tidepool-extract-worker", view_helper="exomonad-view-helper")
        programs = {}
        for role, filename in filenames.items():
            path = self.runtime / "bin" / filename
            path.write_bytes(b"test program " + role.encode())
            programs[role] = {"path": str(path), "sha256": sha(path.read_bytes())}
        bundle = self.runtime / "runtime/workspace.bundle"
        bundle.write_bytes(b"test workspace git bundle")
        bundle_row = {"sha256": sha(bundle.read_bytes())}
        package = self.home / "descriptor.json"
        put(package, {"schema": 1, "kind": "exomonad-local-runtime", "profile": "production",
                      "inventory": {"share/exomonad/workspace.bundle": bundle_row},
                      "programs": {k: {**v, "path": "bin/" + filenames[k]} for k, v in programs.items()}})
        put(self.runtime / "runtime-inputs.json", {
            "schema": 1, "kind": "exomonad-run-runtime", "profile": "production", "run_root": str(self.runtime),
            "programs": programs, "inventory": {"runtime/workspace.bundle": bundle_row}})
        manifest = put(self.admission, {
            "schema": 1, "scenario": "declaration", "run_id": self.run, "source": "a"*40,
            "workspace": "b"*40, "authored_workspace": "c"*40, "workspace_path": self.workspace, "descriptor": str(package),
            "sha256": sha(package.read_bytes()), "run_root": str(self.runtime),
            "workspace_bundle_sha256": bundle_row["sha256"], "programs": {k: v["sha256"] for k, v in programs.items()}})
        put(self.evidence / "trial.json", {
            "scenario": "declaration", "base": manifest["source"], "pin": manifest["workspace"],
            "workspace": manifest["authored_workspace"],
            "runtime_descriptor_sha256": manifest["sha256"], "workspace_bundle_sha256": bundle_row["sha256"]})
        put(self.evidence / "execution.json", {"schema": 1, "scenario": "declaration", "run_id": self.run,
                                               "autonomous": True, "interventions": []})

    def host_receipts(self):
        def lifecycle(operation, kind, **fields):
            put(self.evidence / (operation + ".json"), {
                "schema": 1, "kind": "exomonad-lifecycle", "operation": operation,
                "result": {"outcome": "succeeded", "value": {
                    "kind": kind, "run_id": self.run, "run_root": str(self.runtime), **fields}}})

        lifecycle("init", "started", workspace=self.workspace, runtime_inputs=str(self.runtime / "runtime-inputs.json"),
                  status={"run_id": self.run, "workspace": self.workspace, "host_generation": 1})
        self.epoch = self.runtime / "host-incarnation.json"
        put(self.epoch, {"version": 1, "last_incarnation": 1})
        self.shutdown = self.runtime / "host-shutdown/1.json"
        done = {"outcome": "confirmed"}
        put(self.shutdown, {"schema": 1, "run": self.run, "host_generation": 1, "termination": "intentional_drain",
                            "cleanup": {"forest": [{"outcome": "run_resources", "cleanup": done}],
                                        "applications": done, "settlement": done}})
        lifecycle("stop", "stopped", cleanup={
            "host_service_stopped": True, "host_lease_released": True, "compiler_retired": True,
            "tmux_removed": True, "compiler_owner": str(self.runtime / "compiler-owners/test"),
            "host_shutdown_receipt": str(self.shutdown)})

    def actor(self, name, number, parent):
        return {"identity": {"actor": name, "run": self.run, "incarnation": "1"}, "parent": parent,
                "modelConversation": name, "modelHeadRequest": None,
                "outputOrigin": {"nativeActor": number, "run": self.run, "incarnation": "1"}, "lifecycle": "waiting"}

    def capture_calls(self, phase, actor, calls, assignment=None, later_input=None):
        chat = []
        pages = []
        head = None

        def publish(request, position, item, *, owner=None, operation=None):
            blob = json.dumps(item)
            digest = sha(blob.encode())
            envelope = None
            if owner:
                self.envelope_id += 1
                envelope = self.envelope_id
                owner = {**owner, "envelopeId": str(envelope)}
                target = owner["target"]
                self.store.execute("INSERT INTO embedded_inputs VALUES (?,?,?,?,?,?)",
                                   (self.run,target["actor"],target["incarnation"],owner["operationId"],envelope,digest))
            event = json.dumps({"position": position, "hash": digest, "envelopeId": envelope})
            self.store.execute("INSERT OR IGNORE INTO items VALUES (?,?)", (digest, blob))
            self.store.execute("INSERT INTO request_items VALUES (?,?,?,NULL,?)",
                               (request,position,digest,json.dumps(operation) if operation else None))
            seq = self.store.execute("INSERT INTO events(request_id,kind,payload) VALUES (?,'chat_message',?)",
                                     (request,event)).lastrowid
            row = {"kind": "message", "sequence": str(seq), "requestId": request, "position": str(position),
                   "item": item, "hash": digest, "inputOperation": owner}
            chat.append(row)
            return row

        for index, (source, effects) in enumerate(calls):
            call, request, execution = (str(uuid4()) for _ in range(3))
            origin = {"kind":"embedded", **actor["identity"]}
            self.store.execute("INSERT INTO requests VALUES (?,?,?,?,?)",
                               (request,head,origin["actor"],self.run,origin["incarnation"]))
            head = request
            input_row = assignment if index == 0 else later_input if index == len(calls)-1 else None
            if input_row:
                publish(request,0,input_row["item"],owner=input_row["inputOperation"])
            position = int(input_row is not None)
            invoke = publish(request,position, {"type":"function_call", "name":"haskell", "call_id":call,
                                                "arguments":json.dumps({"source":source})})
            operation = {"origin":origin,"request":request,"call":call}
            tool = {"operation":operation,"invocation":{"request":request,"position":str(position),"hash":invoke["hash"]}}
            invoke["tool"] = tool
            items = []
            for line, text in enumerate(source.splitlines(), 1):
                span = {"startLine": line, "endLine": line}
                kind = "declaration" if text.startswith("data ") else "statement"
                unit = {"status": "committed", "kind": kind, "span": span, "sourceItems": [{"span": span}],
                        "operations": []}
                if text.startswith("freshChildValue <- "):
                    unit["installedBindings"] = ["freshChildValue"]
                items.append(unit)
            for line, effect, display in effects:
                item = items[line - 1]
                ref = {"execution": execution, "inputUnitIndex": line - 1, "effectOrdinal": 0}
                edge = {"id": ref, "effect": effect, "disposition": "committed"}
                item["operations"].append(edge)
                if effect == "reply":
                    item["terminalTransfer"] = "replyAccepted"
                if display is not None:
                    output_origin = actor["outputOrigin"]
                    actor_id = (int(output_origin["nativeActor"]), int(output_origin["incarnation"]))
                    slot = self.display_slots.get(actor_id, 0) + 1
                    self.display_slots[actor_id] = slot
                    self.output_sequence += 1
                    output = {"run": self.run, "sequence": self.output_sequence}
                    identity = [*actor_id, slot]
                    edge["display"] = {"identity": identity, "output": output, "text": display, "unavailable": False}
                    edge["displayPublication"] = {"status": "published", "output": output,
                                                  "publication": {"display": identity, "pageOrdinal": 1}}
                    pages.append({"reference": {"origin": output_origin, "sequence": str(self.output_sequence)},
                                  "emission": {"origin": output_origin, "execution": ref,
                                               "id": {"displaySlot": str(slot), "pageOrdinal": "1"},
                                               "page": {"text": display, "unavailable": False}}})
            status = "replied" if any(e[1] == "reply" for e in effects) else "committed"
            payload = {"nativeResult": {"operation": {"origin": origin, "request_id": request, "call_id": call},
                                        "body": {"status": status, "items": items}}}
            item = {"type": "function_call_output", "call_id": call, "output": json.dumps(payload),
                    "output_format": "native_receipt_v1"}
            output = publish(request,position+1,item,operation=operation)
            output["tool"] = tool
            self.store.execute("INSERT INTO claims VALUES (?,?,?,?,'settled',?)",
                               (json.dumps(origin),request,request,call,output["hash"]))
        if head is None:
            # Fresh context has a bootstrap head before its first message.
            head = str(uuid4())
            self.store.execute("INSERT INTO requests VALUES (?,NULL,?,NULL,NULL)",
                               (head,actor["identity"]["actor"]))
        self.store.commit()
        roster = self.evidence/(phase+"-actors.json")
        if roster.is_file():
            actors = get(roster)
            next(a for a in actors if a["identity"] == actor["identity"])["modelHeadRequest"] = head
            put(roster,actors)
        name = actor["identity"]["actor"].replace("/", "_") + ".json"
        put(self.evidence / (phase + "-chat" + name), chat)
        put(self.evidence / (phase + "-output" + name), pages)

    def declaration_receipts(self, child_display="42"):
        parent = self.actor("/root", "1", None)
        child = self.actor("/root/worker", "2", parent["identity"])
        for prefix in ("before-request", "observed"):
            put(self.evidence / (prefix + "-actors.json"), [parent, child])
        put(self.evidence / "cleanup-actors.json", [parent, {**child, "lifecycle": "retired"}])
        put(self.evidence / "worktrees.json", [self.workspace, str(self.home / "fork")])
        self.capture_calls("before-request", child, [])
        self.capture_calls("observed", parent, [
            (driver.declarations, []), (driver.setup, [(5, "startActor", None), (6, "display", "CHILD_CREATED")]),
            (driver.request, [(1, "request", None), (2, "display", "Request { request = RequestId 7, actor = AgentRef (2,1) }")]),
            (driver.observe, [(1, "awaitWatch", None), (2, "display", "42")])])
        self.capture_calls("observed", child, [
            (driver.child_cell, [(3, "display", child_display)]), (driver.reply, [(1, "reply", None)])],
            assignment={"inputOperation": {"target": child["identity"], "operationId": "session:7:1", "envelopeId": "9"},
                        "item": {"role": "user", "content":
                                 "Request 7\n\nAssignment (available as `sessionInput :: FreshParentInput`):\n\nFreshParentInput 41"}})
        self.capture_calls("cleanup", parent, [(driver.retire, [(1, "stopAgent", None), (2, "display", "StoppedNow")])])
        self.input_provenance(parent)

    def input_provenance(self, parent):
        inputs, projections, submissions = [], [], []
        for index, (label, source) in enumerate((("declarations", driver.declarations), ("spawn", driver.setup),
                                                 ("request", driver.request), ("retire", driver.retire)), 1):
            ident = str(uuid4())
            command = {"action": "input", "target": parent["identity"], "text": source}
            fingerprint = sha(json.dumps(command, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode())
            put(self.evidence / f"intent-{label}.json", {"type": "host", "operation_id": ident, "command": command})
            put(self.evidence / f"ack-{label}.json", {"command_id": ident})
            submissions.append({"operation_id": ident, "label": label, "command_sha256": fingerprint})
            link = {"operation_id": ident, "envelope_id": str(index), "target": parent["identity"],
                    "item_hash": sha(source.encode())}
            projections.append(link)
            inputs.append({**link, "state": "input_admitted", "command_sha256": fingerprint})
        put(self.evidence / "operator-inputs.json", {"schema": 2, "run_id": self.run, "inputs": inputs,
                                                    "projection": projections, "controls": [], "forms": []})
        (self.evidence / "driver-inputs.jsonl").write_text("".join(json.dumps(x) + "\n" for x in submissions))

    def verify(self, status, semantic, cleanup="confirmed", admission=None):
        invocation = subprocess.run([
            sys.executable, "-B", str(SCRIPTS / "qualify-agent-sharing.py"), "verify",
            "--evidence", str(self.evidence), "--admission", str(admission or self.admission)
        ], cwd=self.home, env={"HOME": str(self.home)}, capture_output=True, text=True, timeout=10)
        self.assertEqual(invocation.returncode, 0 if status == "passed" else 1, invocation.stderr + invocation.stdout)
        value = json.loads(invocation.stdout)
        self.assertEqual((value["status"], value["semantic"], value["cleanup"]), (status, semantic, cleanup), value)
        self.assertEqual(value["passed"], status == "passed")
        return value

    def test_valid_then_wrong_witnessed_answer_then_missing_semantics(self):
        observed = self.verify("passed", "passed")["observed"]
        self.assertEqual(observed["childReply"]["effect"]["effect"], "reply")
        self.assertEqual(observed["request"], 7)
        page = self.evidence / "observed-output_root_worker.json"
        self.declaration_receipts(child_display="17")
        self.verify("wrong_result", "failed")
        page.unlink()
        self.verify("unavailable", "unknown")

    def test_same_text_in_another_published_page_cannot_supply_the_child_witness(self):
        page = self.evidence / "observed-output_root_worker.json"
        data = get(page)
        parent_row, = [row for row in get(self.evidence / "observed-output_root.json")
                       if row["emission"]["page"]["text"] == data[0]["emission"]["page"]["text"]]
        self.assertNotEqual(parent_row["reference"]["sequence"], data[0]["reference"]["sequence"])
        data[0]["reference"]["sequence"] = parent_row["reference"]["sequence"]
        put(page, data)
        self.assertIn("Store reference", self.verify("invalid", "unknown")["reason"])

    def test_foreign_output_and_duplicate_actor(self):
        page = self.evidence / "observed-output_root_worker.json"
        data = get(page)
        data[0]["emission"]["origin"]["run"] = str(uuid4())
        put(page, data)
        self.assertIn("foreign", self.verify("invalid", "unknown")["reason"])
        path = self.evidence / "observed-actors.json"
        actors = get(path)
        put(path, actors + actors[1:])
        self.assertIn("duplicate", self.verify("invalid", "unknown")["reason"])

    def test_actor_roster_refuses_a_second_spelling_of_the_same_native_principal(self):
        snapshot = self.evidence / "observed-actors.json"
        actors = get(snapshot)
        actors[1]["outputOrigin"]["nativeActor"] = "0" + actors[0]["outputOrigin"]["nativeActor"]
        put(snapshot, actors)
        self.assertIn("canonical browser counter", self.verify("invalid", "unknown")["reason"])

    def test_reply_after_a_later_input_cannot_settle_the_typed_assignment(self):
        _, child = get(self.evidence/"observed-actors.json")
        assignment = get(self.evidence/"observed-chat_root_worker.json")[0]
        later = {"item": {"role": "user", "content": "Return the same value."},
                 "inputOperation": {"operationId":str(uuid4()),"target":child["identity"]}}
        self.capture_calls("observed", child, [(driver.child_cell, [(3,"display","42")]),
                                               (driver.reply, [(1,"reply",None)])],
                           assignment=assignment, later_input=later)
        self.assertIn("missing committed reply", self.verify("invalid", "unknown")["reason"])

    def test_reply_effect_must_belong_to_the_claim_settled_for_its_call(self):
        self.verify("passed", "passed")
        chat = self.evidence / "observed-chat_root_worker.json"
        rows = get(chat)
        output = rows[-1]["item"]
        receipt = json.loads(output["output"])
        output["output"] = json.dumps(receipt, indent=2, sort_keys=True)
        put(chat, rows)
        self.verify("passed", "passed")
        reply = receipt["nativeResult"]["body"]["items"][0]["operations"][0]
        _, child = get(self.evidence / "observed-actors.json")
        self.capture_calls("other", child, [(driver.reply, [(1, "reply", None)])])
        other_output = get(self.evidence / "other-chat_root_worker.json")[-1]["item"]["output"]
        other = json.loads(other_output)["nativeResult"]["body"]["items"][0]["operations"][0]
        self.assertNotEqual(reply["id"]["execution"], other["id"]["execution"])
        self.assertEqual(reply["id"]["inputUnitIndex"], other["id"]["inputUnitIndex"])
        self.assertEqual(reply["id"]["effectOrdinal"], other["id"]["effectOrdinal"])
        reply["id"] = other["id"]
        output["output"] = json.dumps(receipt)
        put(chat, rows)
        self.assertIn("Store occurrence", self.verify("invalid", "unknown")["reason"])

    def test_chat_history_accepts_a_partial_window_and_rejects_reordered_or_reused_occurrences(self):
        name = "observed-chat_root_worker.json"
        path = self.evidence / name
        captured = get(path)
        snap = Snapshot(self.evidence, self.run)
        partial = captured[1:3]
        put(path, partial)
        self.assertEqual(snap.read(name), partial)
        for replacement in ([*captured[:1], *captured[3:], *captured[1:3]],
                            [*captured[:3], *captured[1:3]], [captured[0], *captured[3:]]):
            with self.subTest(sequences=[r["sequence"] for r in replacement]):
                put(path, replacement)
                with self.assertRaisesRegex(ValueError, "chat (publication sequence|rows)"):
                    snap.read(name)

    def test_source_and_invocation_reference_must_match_the_original_store_occurrence(self):
        name = "observed-chat_root_worker.json"
        path = self.evidence / name
        snap = Snapshot(self.evidence, self.run)
        captured = snap.read(name)
        args = json.loads(captured[-2]["item"]["arguments"])
        captured[-2]["item"]["arguments"] = json.dumps(args, sort_keys=True, indent=2)
        put(path, captured)
        self.assertEqual(snap.read(name), captured)
        captured[-2]["item"]["arguments"] = args
        put(path, captured)
        self.verify("passed", "passed")
        captured[-2]["item"]["arguments"] = json.dumps({"source":"  " + args["source"]})
        put(path, captured)
        with self.assertRaisesRegex(ValueError, "Store occurrence"):
            snap.read(name)
        captured[-2]["item"]["arguments"] = json.dumps(args)
        del captured[-1]["tool"]["invocation"]
        put(path, captured)
        with self.assertRaisesRegex(ValueError, "original invocation reference"):
            snap.read(name)

    def test_invalid_function_arguments_preserve_the_issued_value_and_supply_no_source(self):
        invalid = [{"arguments": "{"}, {}, {"arguments": None}, {"arguments": ["text"]}, {"arguments": "[]"}]
        for args in invalid:
            item = {"type": "function_call", **args}
            with self.subTest(args=args):
                self.assertTrue(same_item(item, item))
                with self.assertRaisesRegex(ValueError, "lacks issued source"):
                    haskell_source(item)
                for other in invalid:
                    self.assertEqual(same_item(item, {"type": "function_call", **other}), args == other)

    def test_empty_before_request_requires_an_empty_selected_message_history(self):
        self.verify("passed", "passed")
        path = self.evidence / "before-request-actors.json"
        prior = get(path)
        _, later = get(self.evidence / "observed-actors.json")
        prior[1]["modelHeadRequest"] = later["modelHeadRequest"]
        put(path, prior)
        self.assertIn("selected history interval", self.verify("invalid","unknown")["reason"])
        prior[1]["modelHeadRequest"] = None
        put(path, prior)
        self.assertEqual(Snapshot(self.evidence, self.run).read("before-request-chat_root_worker.json"), [])
        self.assertIn("selected model head", self.verify("invalid","unknown")["reason"])

    def test_external_manifest_and_retained_bytes(self):
        inside = self.evidence / "admission.json"
        inside.write_bytes(self.admission.read_bytes())
        self.verify("invalid", "unknown", "unknown", admission=inside)
        path = self.runtime / "bin/tidepool-extract-worker"
        path.write_bytes(b"substitute")
        self.assertIn("worker bytes", self.verify("stale", "unknown")["reason"])
        path.unlink()
        replacement = self.home / "other-run-worker"
        replacement.write_bytes(b"test program worker")
        path.symlink_to(replacement)
        self.assertIn("escapes", self.verify("invalid", "unknown")["reason"])

    def test_staged_workspace_must_match_the_independent_admission(self):
        self.verify("passed", "passed")
        trial = self.evidence / "trial.json"
        put(trial, {**get(trial), "workspace": "d" * 40})
        self.assertIn("staged workspace", self.verify("stale", "unknown")["reason"])
        older = get(self.admission)
        del older["authored_workspace"]
        put(self.admission, older)
        self.assertIn("did not retain", self.verify("unavailable", "unknown")["reason"])

    def test_unconfirmed_failed_and_missing_stop_keep_observed_result(self):
        data = get(self.shutdown)
        data["cleanup"]["applications"] = {"outcome": "unconfirmed", "detail": "process still active"}
        put(self.shutdown, data)
        self.verify("cleanup_unknown", "passed", "unknown")
        path = self.evidence / "stop.json"
        stop = get(path)
        stop["result"]["value"]["cleanup"]["compiler_retired"] = False
        put(path, stop)
        self.verify("cleanup_failed", "passed", "failed")
        path.unlink()
        self.verify("cleanup_unknown", "passed", "unknown")

    def test_shutdown_requires_the_last_issued_host_epoch(self):
        path = self.evidence / "stop.json"
        stop = get(path)
        cleanup = stop["result"]["value"]["cleanup"]
        cleanup["host_shutdown_receipt"] = None
        put(path, stop)
        self.verify("cleanup_unknown", "passed", "unknown")
        self.epoch.unlink()
        self.verify("cleanup_unknown", "passed", "unknown")
        put(self.epoch, {"version": 1, "last_incarnation": 2})
        cleanup["host_shutdown_receipt"] = str(self.shutdown)
        put(path, stop)
        self.assertIn("last issued", self.verify("stale", "passed", "unknown")["reason"])
        latest = self.shutdown.with_name("2.json")
        cleanup["host_shutdown_receipt"] = str(latest)
        put(path, stop)
        self.verify("cleanup_unknown", "passed", "unknown")
        put(latest, get(self.shutdown))
        self.assertIn("host shutdown generation", self.verify("stale", "passed", "unknown")["reason"])
        put(latest, {**get(self.shutdown), "host_generation": 2})
        self.verify("stale", "passed")
        archived = get(path)
        archived["result"]["value"]["cleanup"]["host_shutdown_receipt"] = str(self.shutdown)
        put(self.evidence / "attempt-stop.json", archived)
        self.verify("passed", "passed")
        put(latest, {**get(latest), "termination": "host_run_failed"})
        observed = self.verify("passed", "passed")
        self.assertEqual(observed["latest_cleanup"]["termination"], "host_run_failed")
        put(latest, {**get(latest), "termination": "natural_completion"})
        put(self.shutdown, {**get(self.shutdown), "termination": "intentional_drain_failed"})
        observed = self.verify("host_failed", "passed")
        self.assertEqual(observed["latest_cleanup"]["termination"], "natural_completion")

    def test_failed_successor_preparation_confirms_only_its_cleanup(self):
        put(self.epoch, {"version": 1, "last_incarnation": 2})
        latest = self.shutdown.with_name("2.json")
        stop_path = self.evidence / "stop.json"
        stop = get(stop_path)
        stop["result"]["value"]["cleanup"]["host_shutdown_receipt"] = str(latest)
        put(stop_path, stop)
        failed = {**get(self.shutdown), "host_generation": 2, "termination": "root_preparation_failed"}
        put(latest, failed)
        self.verify("invalid", "passed", "unknown")
        failed["cleanup"]["forest"] = []
        put(latest, failed)
        result = self.verify("unavailable", "passed", "confirmed")
        self.assertIn("before root admission", result["reason"])

    def test_failed_admitted_host_can_release_resources_after_publishing_a_valid_answer(self):
        self.verify("passed", "passed")
        admitted = get(self.admission)
        self.assertEqual(original_settlement(self.evidence, admitted)["outcome"], "confirmed")
        for termination in ("host_run_failed", "intentional_drain_failed"):
            with self.subTest(termination=termination):
                put(self.shutdown, {**get(self.shutdown), "termination": termination})
                result = self.verify("host_failed", "passed", "confirmed")
                self.assertIn("after root admission", result["reason"])
                self.assertEqual(original_settlement(self.evidence, admitted)["outcome"], "unverified")

        failed = get(self.shutdown)
        failed["cleanup"]["settlement"] = {"outcome": "unconfirmed", "detail": "host lease unavailable"}
        put(self.shutdown, failed)
        self.verify("cleanup_unknown", "passed", "unknown")

    def test_admitted_forest_requires_its_issued_resource_observation(self):
        self.verify("passed", "passed")
        receipt = get(self.shutdown)
        resource, = receipt["cleanup"]["forest"]
        actor = {"outcome": "settled", "actor": {"id": 1, "incarnation": 1},
                 **dict.fromkeys(("hook", "realm", "children"), {"outcome": "confirmed"})}
        receipt["cleanup"]["forest"] = [actor, resource]
        put(self.shutdown, receipt)
        self.verify("passed", "passed")
        anonymous = {k: v for k, v in actor.items() if k != "actor"}
        invalid_actor = {**actor, "actor": {"id": True, "incarnation": 1}}
        for corrupt in ([], [resource, resource], [resource, actor], [actor, actor, resource],
                        [anonymous, resource], [invalid_actor, resource]):
            receipt["cleanup"]["forest"] = corrupt
            put(self.shutdown, receipt)
            self.verify("invalid", "passed", "unknown")
        receipt["cleanup"]["forest"] = [resource, {"outcome": "run_resources", "cleanup": {
            "outcome": "unconfirmed", "detail": "run control retirement failed"}}]
        put(self.shutdown, receipt)
        self.verify("cleanup_unknown", "passed", "unknown")

    def test_pre_host_stop_may_confirm_cleanup_without_a_live_semantic_result(self):
        self.epoch.unlink()
        self.shutdown.unlink()
        trial, init, stop = (get(self.evidence / name) for name in ("trial.json", "init.json", "stop.json"))
        self.evidence = self.home / "before-host"
        self.evidence.mkdir()
        put(self.evidence / "trial.json", trial)
        init["result"] = {"outcome": "failed", "primary": {"kind": "boot_refusal", "stage": "start",
                          "message": "host never launched"}, "cleanup": {"outcome": "not_requested"},
                          "completed_action": None, "status_publication_error": None, "observation_error": None}
        put(self.evidence / "init.json", init)
        stop["result"]["value"]["cleanup"]["host_shutdown_receipt"] = None
        put(self.evidence / "stop.json", stop)
        self.verify("unavailable", "unknown", "confirmed")

    def test_stale_stop_and_duplicate_fields(self):
        path = self.evidence / "stop.json"
        stop = get(path)
        stop["result"]["value"]["run_id"] = str(uuid4())
        put(path, stop)
        self.verify("stale", "passed", "unknown")
        path.write_text('{"schema":1,"schema":1}')
        self.assertIn("duplicate", self.verify("invalid", "passed", "unknown")["reason"])

    def test_intervention_after_valid_completion(self):
        path = self.evidence / "execution.json"
        put(path, {**get(path), "autonomous": False, "interventions": ["operator requested retry"]})
        self.assertIs(self.verify("intervened", "passed")["autonomous"], False)
        (self.evidence / "operator-inputs.json").unlink()
        result = self.verify("unavailable", "passed")
        self.assertIs(result["autonomous"], False)
        self.assertEqual(result["interventions"], ["operator requested retry"])

    def test_unrecorded_command_on_same_host_and_orphan_projection(self):
        path = self.evidence / "operator-inputs.json"
        data = get(path)
        other = str(uuid4())
        issued = {**data["inputs"][0], "operation_id": other, "envelope_id": "9"}
        projected = {**data["projection"][0], "operation_id": other, "envelope_id": "9"}
        data["inputs"].append(issued)
        data["projection"].append(projected)
        put(path, data)
        result = self.verify("intervened", "passed")
        self.assertEqual(result["operator_inputs"]["additional_inputs"], [other])
        data["inputs"].pop()
        put(path, data)
        self.assertIsNone(self.verify("invalid", "passed")["autonomous"])

    def test_external_control_even_without_extra_chat(self):
        path = self.evidence / "operator-inputs.json"
        data = get(path)
        control = {"operation_id": str(uuid4()), "target": data["inputs"][0]["target"],
                   "action": "interrupt", "state": "control_requested"}
        data["controls"].append(control)
        put(path, data)
        self.assertEqual(self.verify("intervened", "passed")["operator_inputs"]["additional_controls"], [control])

    def test_admitted_projection_requires_source_pin_and_exact_role_set(self):
        trial = self.evidence / "trial.json"
        record = get(trial)
        put(trial, {**record, "pin": "c" * 40})
        self.assertIn("trial pin", self.verify("stale", "unknown")["reason"])
        put(trial, record)
        path = self.runtime / "runtime-inputs.json"
        record = get(path)
        record["programs"]["unexpected"] = record["programs"].pop("host")
        put(path, record)
        self.assertIn("programs", self.verify("stale", "unknown")["reason"])


if __name__ == "__main__":
    unittest.main()
