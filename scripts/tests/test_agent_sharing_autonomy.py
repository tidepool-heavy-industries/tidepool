"""Exercise the operator-command/input-observation join without a live provider."""
import json
from pathlib import Path
import sqlite3
import sys
import tempfile
import unittest
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing import autonomy
from agent_sharing.identity import u64


class AutonomyTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.run = str(uuid4())
        self.target = dict(run=self.run, actor="/root", incarnation="1")
        self.write("init.json", {"result": {"value": dict(kind="started", run_id=self.run, run_root=tmp.name)}})
        self.write("stop.json", {"result": {"value": dict(kind="stopped", run_id=self.run,
                                                          cleanup={"host_service_stopped": True})}})
        (self.root / "harness").mkdir()
        self.db = sqlite3.connect(self.root / "harness/store.sqlite")
        self.addCleanup(self.db.close)
        self.db.executescript("""
            CREATE TABLE embedded_commands(run_id, operation_id, target, command, state, envelope_id, action, created_at);
            CREATE TABLE actor_form_operations(identity, operation_id, payload);
            CREATE TABLE embedded_inputs(run_id, operation_id, agent_path, incarnation, envelope_id, item_hash);
        """)
        self.chat = []
        self.op = self.submit("start")
        self.observe()

    def write(self, name, value):
        (self.root / name).write_text(json.dumps(value))

    def submit(self, label=None):
        op = str(uuid4())
        command = dict(action="input", target=self.target, text="same text for distinct issued commands")
        number = len(self.chat) + 1
        item_hash = f"{number:064x}"
        self.db.execute("insert into embedded_commands values(?,?,?,?,?,?,?,?)",
                        (self.run, op, json.dumps(self.target), json.dumps(command), "input_admitted", number, "input", number))
        self.db.execute("insert into embedded_inputs values(?,?,?,?,?,?)",
                        (self.run, op, "/root", "1", number, item_hash))
        self.db.commit()
        self.chat.append(dict(item=dict(type="message", role="user"), hash=item_hash,
                              inputOperation=dict(operationId=op, target=self.target, envelopeId=str(number))))
        if label:
            body = dict(type="host", operation_id=op, command=command)
            autonomy.record_driver_input(self.root, label, body)
            self.write("intent-" + label + ".json", body)
            self.write("ack-" + label + ".json", dict(command_id=op))
        return op

    def observe(self):
        self.write("cleanup-chat_root.json", self.chat)

    def assess(self):
        autonomy.capture(self.root, self.run)
        return autonomy.assess(self.root, self.run)

    def test_external_input_with_identical_text_is_intervention_without_root_projection(self):
        other = self.submit()
        assessment = self.assess()
        self.assertEqual(assessment["status"], "intervened")
        self.assertEqual(assessment["additional_inputs"], [other])

    def test_internal_request_and_provider_compile_rejection_are_not_external_inputs(self):
        self.db.execute("insert into embedded_inputs values(?,?,?,?,?,?)",
                        (self.run, str(uuid4()), "/root/a2_i1", "1", 2, "b" * 64))
        self.db.commit()
        self.chat.extend([dict(item=dict(role="user", content="Request 1"), inputOperation=None),
                          dict(item=dict(type="function_call_output", output='{"failure":{"phase":"compile"}}'))])
        self.observe()
        self.assertEqual(self.assess()["status"], "unassisted")

    def test_ack_spoof_and_stale_projection_cannot_establish_autonomy(self):
        self.write("cleanup-chat_root.json", [])
        with self.assertRaisesRegex(ValueError, "projection"):
            self.assess()
        self.write("ack-start.json", dict(command_id=str(uuid4())))
        with self.assertRaisesRegex(ValueError, "acknowledgement"):
            autonomy.assess(self.root, self.run)

    def test_manual_intervention_survives_ordinary_driver_receipts(self):
        autonomy.record_intervention(self.root, self.run, "manually edited the producer gate")
        assessment = self.assess()
        self.assertEqual(assessment["status"], "intervened")
        self.assertEqual(len(assessment["interventions"]), 1)

    def test_orphan_projected_input_cannot_prove_unassisted(self):
        self.chat[0]["inputOperation"]["operationId"] = str(uuid4())
        self.observe()
        with self.assertRaisesRegex(ValueError, "without an external owner command"):
            self.assess()

    def test_conflicting_projected_item_hash_is_invalid_evidence(self):
        self.chat[0]["hash"] = "f" * 64
        self.observe()
        with self.assertRaisesRegex(ValueError, "owner disagree"):
            self.assess()

    def test_projected_and_retained_envelope_ids_must_be_positive_wire_i64_values(self):
        self.assertEqual(self.assess()["status"], "unassisted")
        inventory = json.loads((self.root / "operator-inputs.json").read_text())
        for value in (1, True, "0", "01", str(2**63)):
            with self.subTest(value=value):
                self.chat[0]["inputOperation"]["envelopeId"] = value
                self.observe()
                with self.assertRaises(ValueError):
                    autonomy.capture(self.root, self.run)
                inventory["inputs"][0]["envelope_id"] = inventory["projection"][0]["envelope_id"] = value
                self.write("operator-inputs.json", inventory)
                with self.assertRaises(ValueError):
                    autonomy.assess(self.root, self.run)

    def test_external_retire_is_intervention_without_chat_entry(self):
        op = str(uuid4())
        self.db.execute("insert into embedded_commands values(?,?,?,?,?,?,?,?)",
                        (self.run, op, json.dumps(self.target), "{}", "completed", None, "retire", 3))
        self.db.commit()
        evidence = self.assess()
        self.assertEqual(evidence["status"], "intervened")
        self.assertEqual(evidence["additional_controls"][0]["operation_id"], op)

    def test_scripted_form_submit_and_unrelated_dismiss_are_distinguished(self):
        origin = dict(run=self.run, nativeActor="3", incarnation="1")
        mount = "gate"
        body = dict(origin=origin, mountId=mount, operationId=str(uuid4()), draft={"f0": "release"})
        autonomy.record_driver_form(self.root, "actor-form/submit", body)
        identity = json.dumps([dict(run=self.run, nativeActor=3, incarnation=1), mount])
        self.db.execute("insert into actor_form_operations values(?,?,?)",
                        (identity, body["operationId"], json.dumps(body["draft"])))
        self.db.commit()
        self.assertEqual(self.assess()["status"], "unassisted")
        (self.root / "operator-inputs.json").unlink()
        other = str(uuid4())
        self.db.execute("insert into actor_form_operations values(?,?,?)", (identity, other, "null"))
        self.db.commit()
        evidence = self.assess()
        self.assertEqual(evidence["status"], "intervened")
        self.assertEqual(evidence["additional_forms"][0]["operation_id"], other)

    def test_form_origin_counters_match_their_wire_and_store_contracts(self):
        for counter in (0, 1, 2**53 + 1, 2**64 - 1):
            self.assertEqual(u64(str(counter), wire=True), counter)
            self.assertEqual(u64(counter, wire=False), counter)
        for wire, invalid in [(True, (1, True, 1.0, "01", "+1", "-1", " 1", "١", str(2**64))),
                              (False, ("1", True, 1.0, -1, 2**64))]:
            for value in invalid:
                with self.subTest(wire=wire, value=value), self.assertRaisesRegex(ValueError, "counter"):
                    u64(value, wire=wire)

    def test_changed_and_duplicate_form_evidence_cannot_establish_autonomy(self):
        origin = dict(run=self.run, nativeActor="3", incarnation="1")
        body = dict(origin=origin, mountId="gate", operationId=str(uuid4()), draft={"f0": "release"})
        autonomy.record_driver_form(self.root, "actor-form/submit", body)
        owner = dict(run=self.run, nativeActor=3, incarnation=1)
        self.db.execute("insert into actor_form_operations values(?,?,?)",
                        (json.dumps([owner, "gate"]), body["operationId"], json.dumps(body["draft"])))
        self.db.commit()
        self.assertEqual(self.assess()["status"], "unassisted")
        sealed = self.root / "operator-inputs.json"
        original = json.loads(sealed.read_text())
        row, = original["forms"]
        for changed in [dict(origin=owner | {"nativeActor": 4}), dict(origin=owner | {"incarnation": 2}),
                        dict(mount="another"), dict(operation_id=str(uuid4())), dict(action="dismiss"),
                        dict(draft_sha256="a" * 64), dict(origin=owner | {"run": str(uuid4())}),
                        dict(origin=owner | {"nativeActor": True})]:
            with self.subTest(changed=changed):
                self.write(sealed.name, original | {"forms": [row | changed]})
                with self.assertRaises(ValueError):
                    autonomy.assess(self.root, self.run)
        self.write(sealed.name, original | {"forms": [row, row]})
        with self.assertRaisesRegex(ValueError, "duplicate"):
            autonomy.assess(self.root, self.run)
        self.write(sealed.name, original)
        autonomy.record_driver_form(self.root, "actor-form/submit", body)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            autonomy.assess(self.root, self.run)

    def test_stopped_owner_required_even_when_all_intents_are_matched(self):
        self.write("stop.json", {"result": {"value": dict(kind="stopped", run_id=self.run,
                                                         cleanup={"host_service_stopped": False})}})
        with self.assertRaisesRegex(ValueError, "mutable"):
            self.assess()
