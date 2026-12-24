import json
import sqlite3
import tempfile
import unittest
from pathlib import Path

import timeline
from test_exchange import event


class TimelineTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.run_root = Path(tmp.name) / "trial"
        self.trace = Path(tmp.name) / "journal.trace.jsonl"
        (self.run_root / "harness").mkdir(parents=True)
        db = sqlite3.connect(self.run_root / "harness" / "store.sqlite")
        self.addCleanup(db.close)
        self.db = db
        db.executescript("""
            CREATE TABLE requests(id,parent_id,branch,embedded_run,embedded_incarnation,created_at);
            CREATE TABLE provider_requests(request_id,state,completion_event,issued_json);
            CREATE TABLE events(id,request_id,created_at);
            CREATE TABLE decisions(request_id,hook,decision,evidence,created_at,latency_ms);
            CREATE TABLE provider_items(request_id,output_index,item_hash);
            CREATE TABLE items(hash,json);
            CREATE TABLE claims(origin,origin_request_id,call_id,request_id,state,terminal_json);
            INSERT INTO requests VALUES
              ('a',NULL,'/root','trial','2',10),
              ('b','a','/root','trial','2',20),
              ('c',NULL,'/other','another','2',11),
              ('d',NULL,'/child','trial','2',15),
              ('edit','b','/root','trial','2',25);
            INSERT INTO provider_requests VALUES
              ('a','completed',1,'{"purpose":"inference"}'),
              ('b','completed',3,'{"purpose":"inference"}'),
              ('c','completed',4,'{"purpose":"inference"}'),
              ('d','interrupted',NULL,'{"purpose":"inference"}');
            INSERT INTO events VALUES (1,'a',12),(3,'b',21);
            INSERT INTO decisions VALUES
              ('a','before-request','"Send"','null',10,0),
              ('a','after-turn','"succeeded"','{"actor":"/root","incarnation":"2"}',19,4),
              ('b','after-turn','"failed"','{"actor":"/root","incarnation":"2"}',27,2);
            INSERT INTO provider_items VALUES ('a',1,'y'),('a',0,'x'),('b',0,'z');
            INSERT INTO items VALUES
              ('x','{"type":"function_call","call_id":"same","name":"hs","arguments":"secret"}'),
              ('y','{"type":"custom_tool_call","call_id":"other","name":"raw","input":"secret"}'),
              ('z','{"type":"message","role":"assistant","content":[{"text":"done"}]}');
            INSERT INTO claims VALUES
              ('{"kind":"embedded","run":"trial","actor":"/root","incarnation":"2"}',
               'a','same','a','settled','{"state":"success"}'),
              ('{"kind":"embedded","run":"trial","actor":"/root","incarnation":"2"}',
               'a','same','d','interrupted','{"state":"interrupted"}'),
              ('{"kind":"embedded","run":"trial","actor":"/child","incarnation":"2"}',
               'a','other','a','settled','{"state":"failure"}');
        """)
        bound = [
            {
                "event": "application_bound",
                "actor": {"id": number, "incarnation": 2},
                "conversation": {
                    "kind": "embedded", "run": "trial", "agent_path": path, "incarnation": "2"
                },
            }
            for number, path in [(7, "/root"), (9, "/child")]
        ]
        (self.run_root / "actor-lifecycle.v2.jsonl").write_text(
            "".join(json.dumps(row) + "\n" for row in bound)
        )

    def event(self, key="a", **updates):
        entry = event(["discovery", "revision", "verification"], key=key, actor=7, timestamp=18)
        entry["payload"].update(updates)
        return entry

    def read(self, *events, preview=0, report=None):
        self.db.commit()
        if events:
            self.trace.write_text('{"version":1}\n' + "".join(json.dumps(e) + "\n" for e in events))
        return list(timeline.rows(self.run_root, self.trace, preview=preview, report=report))

    def test_exact_join_and_provider_order(self):
        a, d, b = self.read({"stage": "other"}, self.event())
        self.assertEqual([a["request"], d["request"], b["request"]], ["a", "d", "b"])
        self.assertEqual((a["turn"], d["turn"], b["turn"]), (1, 1, 2))
        self.assertEqual((a["actor_id"], a["trace_lines"], a["coverage"]), (7, [3], "ok"))
        self.assertEqual(
            a["scores"], {"discovery": 0, "revision": 0.5, "verification": 1}
        )
        self.assertEqual((a["hook_ms"], a["provider_completed_ms"]), (4, 12))
        self.assertEqual([call["id"] for call in a["calls"]], ["same", "other"])
        self.assertEqual(a["calls"][0]["terminal"], "success")
        self.assertIsNone(a["calls"][1]["terminal"])
        self.assertNotIn("secret", json.dumps(a))
        self.assertNotIn("RAW-ARCHIVE-MARKER", json.dumps(a))
        self.assertNotIn("archive", a)
        self.assertEqual(d["coverage"], "incomplete")
        self.assertEqual((b["calls"], b["hook"]), ([], "failed"))
        self.assertIsNone(b["disposition"])

    def test_annotation_gaps_are_not_negative_answers(self):
        self.assertEqual(self.read()[0]["coverage"], "missing")
        failure = self.read(self.event(failure="unavailable"))[0]
        self.assertEqual((failure["coverage"], failure["failure"]), ("failed", "unavailable"))
        self.assertIsNone(failure["scores"])
        duplicate = self.read(self.event(), self.event())[0]
        self.assertEqual((duplicate["coverage"], duplicate["trace_lines"]), ("duplicate", [2, 3]))
        self.assertIsNone(duplicate["scores"])
        for bad in [self.event(actor=9), self.event(incarnation=1), self.event(scores={}),
                    self.event(archive=None), self.event(archive={"version": 1, "records": []})]:
            with self.subTest(bad=bad):
                row = self.read(bad)[0]
                self.assertEqual(row["coverage"], "invalid")
                self.assertIsNone(row["scores"])

    def test_scores_without_one_recorded_exchange_are_invalid(self):
        archive = self.event()["payload"]["archive"]
        record = archive["records"][0]
        for records in ([None], [{}], [record, record],
                        [{**record, "outcome": {"Left": "failed"}}],
                        [{**record, "request": {}}],
                        [{**record, "outcome": {"Right": {"answers": {}}}}]):
            with self.subTest(records=records):
                row = self.read(self.event(archive=dict(archive, records=records)))[0]
                self.assertEqual(row["coverage"], "invalid")
                self.assertIsNone(row["scores"])

    def test_report_preserves_foreign_and_truncated_observations(self):
        report = {}
        self.trace.write_text(json.dumps(self.event("c")) + '\n{"stage":')
        a, _, _ = self.read(report=report)
        self.assertEqual(a["coverage"], "missing")
        self.assertEqual(report, {"malformed_lines": [2], "unmatched_lines": [1]})

    def test_actor_identity_is_not_a_boolean(self):
        lifecycle = self.run_root / "actor-lifecycle.v2.jsonl"
        lifecycle.write_text(lifecycle.read_text().replace('"id": 7', '"id": true'))
        with self.assertRaisesRegex(ValueError, "invalid actor binding"):
            self.read(self.event(actor=1))

    def test_wrong_hook_owner_is_refused(self):
        self.db.execute("""UPDATE decisions SET evidence='{"actor":"/child","incarnation":"2"}'
                           WHERE request_id='a' AND hook='after-turn'""")
        with self.assertRaisesRegex(ValueError, "wrong after-turn owner"):
            self.read()

    def test_previews_are_bounded_and_opt_in(self):
        a, _, b = self.read(preview=3)
        self.assertEqual(a["calls"][0]["preview"], "sec")
        self.assertEqual(b["preview"], "don")

    def test_v1_payloads_are_retired_and_payload_scores_rejected(self):
        v1 = self.event(version=1)
        v1["payload"]["scores"] = {"discovery": 0.9, "revision": 0.9, "verification": 0.9}
        poisoned = self.event(scores={"discovery": 0.9, "revision": 0.9, "verification": 0.9})
        for bad in [v1, self.event(version=1), poisoned, self.event(scores=None)]:
            with self.subTest(bad=bad):
                row = self.read(bad)[0]
                self.assertEqual(row["coverage"], "invalid")
                self.assertIsNone(row["scores"])
                self.assertIsNone(row.get("recorded"))

    def test_failed_malformed_and_missing_observations_stay_distinct(self):
        record = self.event()["payload"]["archive"]["records"][0]
        record["outcome"] = {"Left": "boom"}
        for archive in [
            {"version": 1, "records": []},
            {"version": 1, "records": [record]},
        ]:
            row = self.read(self.event(failure="unavailable", archive=archive))[0]
            self.assertEqual(row["recorded"], bool(archive["records"]))
            self.assertEqual(
                (row["coverage"], row["failure"], row["scores"], row["disposition"]),
                ("failed", "unavailable", None, "continuing"),
            )
        for bad in [
            self.event(failure=42),
            self.event(failure=True),
            self.event(failure="unavailable", archive=None),
            self.event(failure="unavailable", archive={"version": 2, "records": []}),
            self.event(failure="unavailable", archive={"version": 1, "records": [{}]}),
            self.event(failure="unavailable", archive={"version": 1, "records": [record, record]}),
            self.event(archive={"version": 1, "records": [record]}),
        ]:
            with self.subTest(bad=bad):
                row = self.read(bad)[0]
                self.assertEqual(row["coverage"], "invalid")
                self.assertIsNone(row["scores"])

        self.trace.write_text('{"version":1}\n')
        missing = self.read()[0]
        self.assertEqual(
            (missing["coverage"], missing["trace_lines"], missing["disposition"],
             missing["scores"], missing["failure"]),
            ("missing", [], None, None, None),
        )


if __name__ == "__main__":
    unittest.main()
