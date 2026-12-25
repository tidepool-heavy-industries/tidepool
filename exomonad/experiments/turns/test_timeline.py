import json
import sqlite3
import subprocess
import sys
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
            CREATE TABLE events(id INTEGER PRIMARY KEY,request_id,created_at,kind,payload);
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
            INSERT INTO events(id,request_id,created_at) VALUES (1,'a',12),(3,'b',21);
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

    REVIEW = ["coverage_table", "repeat_guess"]

    def event(self, key="a", **updates):
        entry = event(["discovery", "revision", "verification"], key=key, actor=7, timestamp=18)
        entry["payload"].update(updates)
        return entry

    def review(self, labels=None, key="a", actor=7, timestamp=22, **updates):
        entry = event(self.REVIEW if labels is None else labels,
                      key=key, actor=actor, timestamp=timestamp, stage="turn-review")
        entry["payload"].update(updates)
        return entry

    def read(self, *events, preview=0, report=None):
        self.db.commit()
        if events:
            self.trace.write_text('{"version":1}\n' + "".join(json.dumps(e) + "\n" for e in events))
        return list(timeline.rows(self.run_root, self.trace, preview=preview, report=report))

    def transport(self, **updates):
        payload = dict(
            version=3, requested_model="requested", returned_model="returned",
            effective_reasoning="high", end="clean_eof", dispatch_attempted=True,
            completed_at_unix_ms=1000, queue_ms=250, total_ms=900, body_elapsed_ms=400,
        )
        payload.update(updates)
        return payload

    def usage(self, **updates):
        payload = dict(
            version=3, reported=True, input_tokens=10, cached_tokens=0,
            output_tokens=20, reasoning_tokens=None,
        )
        payload.update(updates)
        return payload

    def add_event(self, request, kind, payload, created=0):
        raw = payload if isinstance(payload, str) else json.dumps(payload)
        self.db.execute(
            "INSERT INTO events(request_id,created_at,kind,payload) VALUES(?,?,?,?)",
            (request, created, kind, raw),
        )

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

    def test_review_skip_legacy_missing_and_join(self):
        skipped = self.read(self.event(review_labels=[]))[0]
        self.assertEqual(
            (skipped["coverage"], skipped["review"]),
            ("ok", dict(coverage="skipped", trace_lines=[], scores=None, failure=None)),
        )

        legacy = self.read(self.event())[0]
        self.assertEqual(
            legacy["review"],
            dict(coverage="legacy", trace_lines=[], scores=None, failure=None),
        )

        missing = self.read(self.event(review_labels=self.REVIEW))[0]
        self.assertEqual(
            missing["review"],
            dict(coverage="missing", trace_lines=[], scores=None, failure=None),
        )

        ok = self.read(self.event(review_labels=self.REVIEW), self.review())[0]
        self.assertEqual(
            ok["review"],
            dict(coverage="ok", trace_lines=[3],
                 scores={"coverage_table": 0, "repeat_guess": 0.5}, failure=None),
        )
        self.assertEqual(ok["trace_lines"], [2])
        self.assertEqual(ok["coverage"], "ok")
        self.assertEqual(ok["scores"], {"discovery": 0, "revision": 0.5, "verification": 1})

    def test_review_failure_invalid_and_duplicate(self):
        failed = self.read(
            self.event(review_labels=self.REVIEW), self.review(failure="unavailable")
        )[0]
        self.assertEqual(
            failed["review"],
            dict(coverage="failed", trace_lines=[3], scores=None, failure="unavailable"),
        )
        self.assertEqual((failed["coverage"], failed["failure"]), ("ok", None))

        wrong_disposition = self.review()
        wrong_disposition["payload"]["disposition"] = "finishing"
        state = wrong_disposition["payload"]["archive"]["records"][0]["request"]["state"]
        state["disposition"] = "finishing"
        wrong_incarnation = self.review(incarnation=3)
        state = wrong_incarnation["payload"]["archive"]["records"][0]["request"]["state"]
        state["incarnation"] = 3
        cases = [
            ("order", self.event(review_labels=self.REVIEW),
             [self.review(labels=["repeat_guess", "coverage_table"])], [3]),
            ("owner", self.event(review_labels=self.REVIEW), [self.review(actor=9)], [3]),
            ("disposition", self.event(review_labels=self.REVIEW), [wrong_disposition], [3]),
            ("incarnation", self.event(review_labels=self.REVIEW), [wrong_incarnation], [3]),
            ("timestamp", self.event(review_labels=self.REVIEW), [self.review(timestamp=True)], [3]),
            ("legacy", self.event(), [self.review()], [3]),
            ("skipped", self.event(review_labels=[]), [self.review()], [3]),
            ("bad_labels", self.event(review_labels="bad"), [], []),
            ("null", self.event(review_labels=None), [], []),
            ("repeated", self.event(review_labels=self.REVIEW * 2), [], []),
            ("bad_keys", self.event(review_labels=["bad-label"]), [], []),
            ("no_origin", None, [self.review()], [2]),
        ]
        for name, primary, reviews, lines in cases:
            with self.subTest(case=name):
                entries = [entry for entry in [primary, *reviews] if entry is not None]
                row = self.read(*entries)[0]
                self.assertEqual(
                    row["review"],
                    dict(coverage="invalid", trace_lines=lines, scores=None, failure=None),
                )
                self.assertEqual(row["coverage"],
                                 "missing" if primary is None else "ok")

        duplicate = self.read(
            self.event(review_labels=self.REVIEW), self.review(), self.review(timestamp=23)
        )[0]
        self.assertEqual(
            duplicate["review"],
            dict(coverage="duplicate", trace_lines=[3, 4], scores=None, failure=None),
        )
        self.assertEqual(duplicate["trace_lines"], [2])
        self.assertEqual(duplicate["coverage"], "ok")

    def test_review_requires_verified_primary_selection(self):
        swapped = self.event("b", review_labels=self.REVIEW)
        swapped["key"] = "a"
        for primary in (swapped, self.event(archive=None, review_labels=self.REVIEW)):
            with self.subTest(primary=primary):
                row = self.read(primary, self.review())[0]
                self.assertEqual((row["coverage"], row["scores"]), ("invalid", None))
                self.assertEqual(row["review"], dict(coverage="invalid", trace_lines=[3],
                                                     scores=None, failure=None))

    def test_failed_query_cannot_select_a_follow_up(self):
        primary = self.event(failure="unavailable", review_labels=self.REVIEW)
        row = self.read(primary, self.review())[0]
        self.assertEqual(row["coverage"], "failed")
        self.assertEqual(row["review"]["coverage"], "invalid")
        self.assertIsNone(row["review"]["scores"])

    def test_unmatched_review_retains_its_own_line(self):
        report = {}
        self.trace.write_text(
            json.dumps(self.event("c")) + "\n" + json.dumps(self.review(key="c")) + "\n"
        )
        self.read(report=report)
        self.assertEqual(report, {"unmatched_lines": [1, 2]})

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

    def test_response_transport_and_usage_projection(self):
        payload = self.transport(
            usage={"input_tokens": 999}, raw="LEAK-RAW", headers="LEAK-HEADERS",
            provider_text="LEAK-TEXT", response_id="LEAK-RESPONSE-ID", metadata="LEAK-META",
        )
        usage = self.usage(
            input_tokens=120, cached_tokens=0, output_tokens=28, reasoning_tokens=7,
            raw="LEAK-USAGE-RAW",
        )
        self.add_event("a", "responses_transport", payload)
        self.add_event("a", "responses_usage", usage)
        a, d, b = self.read()
        self.assertEqual([a["request"], d["request"], b["request"]], ["a", "d", "b"])
        transport = a["response"]["transport"]
        self.assertEqual(transport["status"], "observed")
        self.assertEqual(
            (transport["requested_model"], transport["returned_model"],
             transport["effective_reasoning"], transport["end"]),
            ("requested", "returned", "high", "clean_eof"),
        )
        self.assertEqual(
            (transport["dispatch_attempted"], transport["queue_ms"], transport["total_ms"],
             transport["body_elapsed_ms"], transport["completed_at_unix_ms"]),
            (True, 250, 900, 400, 1000),
        )
        self.assertEqual(transport["stream"], [600, 1000])
        self.assertEqual(transport["stream_status"], "measured")
        self.assertNotIn("attempts", transport)
        observed = a["response"]["usage"]
        self.assertEqual(observed["status"], "reported")
        self.assertEqual(
            (observed["reported"], observed["input_tokens"], observed["cached_tokens"],
             observed["output_tokens"], observed["reasoning_tokens"]),
            (True, 120, 0, 28, 7),
        )
        self.assertNotIn("observations", observed)
        self.assertEqual(a["response"]["overlaps"], [])
        serialized = json.dumps(a)
        for marker in ("LEAK-", "999"):
            self.assertNotIn(marker, serialized)

    def test_stream_interval_requires_dispatch_positive_body_and_completion(self):
        cases = [
            ("not_dispatched", dict(dispatch_attempted=False), None, "not_dispatched"),
            ("unknown_dispatch", dict(dispatch_attempted=None), None, "unknown_dispatch"),
            ("zero_body", dict(body_elapsed_ms=0), None, "no_positive_body_elapsed"),
            ("null_completion", dict(completed_at_unix_ms=None), None, "no_usable_completion"),
            ("completion_before_body", dict(completed_at_unix_ms=300, body_elapsed_ms=400),
             None, "no_usable_completion"),
            ("measured", {}, [600, 1000], "measured"),
        ]
        for name, updates, stream, status in cases:
            with self.subTest(case=name):
                self.db.execute(
                    "DELETE FROM events WHERE kind IN ('responses_transport','responses_usage')"
                )
                self.add_event("a", "responses_transport", self.transport(**updates))
                row = self.read()[0]
                transport = row["response"]["transport"]
                self.assertEqual((transport["stream"], transport["stream_status"]),
                                 (stream, status))
                self.assertEqual(transport["queue_ms"], 250)

    def test_missing_unreported_and_measured_zero_usage_differ(self):
        a, d, b = self.read()
        for row in (a, d, b):
            self.assertEqual(row["response"]["transport"]["status"], "missing")
            self.assertEqual(row["response"]["transport"]["stream"], None)
            self.assertEqual(row["response"]["transport"]["stream_status"], "missing_transport")
            self.assertIsNone(row["response"]["transport"]["dispatch_attempted"])
            self.assertEqual(row["response"]["usage"], dict(
                status="missing", reported=None, input_tokens=None, cached_tokens=None,
                output_tokens=None, reasoning_tokens=None,
            ))

        self.add_event("a", "responses_usage", self.usage(
            reported=False, input_tokens=0, cached_tokens=0, output_tokens=None, reasoning_tokens=0,
        ))
        unreported = self.read()[0]["response"]["usage"]
        self.assertEqual(
            (unreported["status"], unreported["reported"], unreported["input_tokens"]),
            ("unreported", False, 0),
        )

        self.db.execute("DELETE FROM events WHERE kind='responses_usage'")
        self.add_event("a", "responses_usage", self.usage(
            reported=True, input_tokens=0, cached_tokens=0, output_tokens=0, reasoning_tokens=0,
        ))
        measured = self.read()[0]["response"]["usage"]
        self.assertEqual(
            (measured["status"], measured["reported"], measured["input_tokens"],
             measured["cached_tokens"], measured["output_tokens"], measured["reasoning_tokens"]),
            ("reported", True, 0, 0, 0, 0),
        )
        self.assertNotEqual(
            (unreported["status"], unreported["reported"]),
            (measured["status"], measured["reported"]),
        )

    def test_multiple_observations_are_ambiguous_and_never_multiply_rows(self):
        self.add_event("a", "responses_transport", self.transport(
            returned_model="one", completed_at_unix_ms=200, body_elapsed_ms=100, queue_ms=10,
        ))
        self.add_event("a", "responses_transport", self.transport(
            returned_model="two", completed_at_unix_ms=400, body_elapsed_ms=100, queue_ms=20,
        ))
        self.add_event("a", "responses_usage", self.usage(input_tokens=1))
        self.add_event("a", "responses_usage", self.usage(input_tokens=2, reported=False, output_tokens=None))
        self.add_event("c", "responses_transport", self.transport(returned_model="foreign"))
        self.add_event("c", "responses_usage", self.usage(input_tokens=999))
        rows = self.read()
        self.assertEqual([row["request"] for row in rows], ["a", "d", "b"])
        a = rows[0]
        transport = a["response"]["transport"]
        self.assertEqual(transport["status"], "ambiguous")
        self.assertEqual(transport["stream_status"], "ambiguous_transport")
        self.assertIsNone(transport["returned_model"])
        self.assertIsNone(transport["queue_ms"])
        self.assertIsNone(transport["stream"])
        self.assertEqual([item["returned_model"] for item in transport["attempts"]],
                         ["one", "two"])
        self.assertEqual([item["stream"] for item in transport["attempts"]],
                         [[100, 200], [300, 400]])
        usage = a["response"]["usage"]
        self.assertEqual(usage["status"], "ambiguous")
        self.assertIsNone(usage["reported"])
        self.assertIsNone(usage["input_tokens"])
        self.assertEqual([item["input_tokens"] for item in usage["observations"]], [1, 2])
        self.assertEqual(rows[2]["response"]["transport"]["status"], "missing")

    def test_invalid_observations_are_explicit_and_do_not_leak_payload(self):
        cases = [
            ("malformed_json", "LEAK-MALFORMED{"),
            ("wrong_version", self.transport(version=2)),
            ("bool_version", self.transport(version=True)),
            ("negative_queue", self.transport(queue_ms=-1)),
            ("bool_queue", self.transport(queue_ms=True)),
            ("wrong_model_type", self.transport(returned_model=7)),
            ("wrong_dispatch_type", self.transport(dispatch_attempted=1)),
            ("null_body", self.transport(body_elapsed_ms=None)),
            ("missing_end", {k: v for k, v in self.transport().items() if k != "end"}),
        ]
        for name, payload in cases:
            with self.subTest(case=name):
                self.db.execute("DELETE FROM events WHERE kind='responses_transport'")
                self.add_event("a", "responses_transport", payload)
                row = self.read()[0]
                transport = row["response"]["transport"]
                self.assertEqual(
                    (transport["status"], transport["stream"], transport["stream_status"],
                     transport["returned_model"]),
                    ("invalid", None, "invalid_transport", None),
                )
                self.assertNotIn("LEAK-MALFORMED", json.dumps(row))

        usage_cases = [
            ("malformed", "LEAK-MALFORMED{"),
            ("version", self.usage(version=2)),
            ("missing_reported", {k: v for k, v in self.usage().items() if k != "reported"}),
            ("reported_int", self.usage(reported=1)),
            ("negative_count", self.usage(input_tokens=-1)),
            ("bool_count", self.usage(cached_tokens=False)),
            ("string_count", self.usage(output_tokens="1")),
            ("missing_reported_total", self.usage(output_tokens=None)),
            ("unreported_totals", self.usage(reported=False)),
        ]
        for name, payload in usage_cases:
            with self.subTest(case=name):
                self.db.execute("DELETE FROM events WHERE kind='responses_usage'")
                self.add_event("a", "responses_usage", payload)
                row = self.read()[0]
                usage = row["response"]["usage"]
                self.assertEqual(
                    (usage["status"], usage["reported"], usage["input_tokens"],
                     usage["cached_tokens"], usage["output_tokens"], usage["reasoning_tokens"]),
                    ("invalid", None, None, None, None, None),
                )
                self.assertNotIn("LEAK-MALFORMED", json.dumps(row))

    def test_malformed_retry_does_not_promote_the_remaining_attempt(self):
        self.add_event("a", "responses_transport", self.transport())
        self.add_event("a", "responses_transport", "malformed")
        self.add_event("a", "responses_transport", {"version": 3})
        self.add_event("a", "responses_usage", self.usage())
        response = self.read()[0]["response"]
        transport = response["transport"]
        self.assertEqual(transport["status"], "invalid")
        self.assertEqual(transport["invalid_count"], 2)
        self.assertIsNone(transport["stream"])
        self.assertEqual([a["stream"] for a in transport["attempts"]], [[600, 1000]])
        self.assertEqual(response["usage"]["status"], "reported")

    def test_measured_stream_intervals_annotate_half_open_overlaps(self):
        self.add_event("a", "responses_transport", self.transport(
            returned_model="a", completed_at_unix_ms=1000, body_elapsed_ms=400,
        ))
        self.add_event("d", "responses_transport", self.transport(
            returned_model="d", completed_at_unix_ms=1000, body_elapsed_ms=400,
        ))
        self.add_event("b", "responses_transport", self.transport(
            returned_model="b", completed_at_unix_ms=1300, body_elapsed_ms=300,
        ))
        a, d, b = self.read()
        self.assertEqual(a["response"]["transport"]["stream"], [600, 1000])
        self.assertEqual(d["response"]["transport"]["stream"], [600, 1000])
        self.assertEqual(b["response"]["transport"]["stream"], [1000, 1300])
        self.assertEqual(a["response"]["overlaps"], ["d"])
        self.assertEqual(d["response"]["overlaps"], ["a"])
        self.assertEqual(b["response"]["overlaps"], [])

    def stream_report(self):
        rows = self.read()
        command = [sys.executable, "-B", timeline.__file__, self.run_root, self.trace]
        result = subprocess.run(command, check=True, capture_output=True, text=True)
        self.assertEqual([json.loads(line) for line in result.stdout.splitlines()], rows)
        report = json.loads(result.stderr)
        self.assertEqual(report["turns"], len(rows))
        self.assertIn("streams", report)
        summary = report["streams"]
        self.assertTrue(all(type(value) is int for value in summary.values()))
        return summary

    def test_stream_report_counts_wall_time_once_across_workers(self):
        cases = {
            "no measurements": [],
            "touching": [(0, 100), (100, 200), (200, 300)],
            "spanning": [(1000, 2000), (1100, 1200), (1300, 1400)],
            "coincident and triple": [(0, 100), (0, 100), (50, 150)],
            "idle gaps, out of order": [(225, 300), (0, 100), (150, 180)],
        }
        for label, intervals in cases.items():
            with self.subTest(case=label):
                self.db.execute("DELETE FROM events WHERE kind='responses_transport'")
                for request, (start, end) in zip(("a", "d", "b"), intervals):
                    self.add_event(request, "responses_transport", self.transport(
                        completed_at_unix_ms=end, body_elapsed_ms=end - start,
                    ))
                # Count occupied milliseconds directly, including each repeated interval.
                stop = max((end for _, end in intervals), default=0)
                counts = [sum(start <= ms < end for start, end in intervals) for ms in range(stop)]
                self.assertEqual(self.stream_report(), {
                    "measured": len(intervals),
                    "unmeasured": 3 - len(intervals),
                    "peak": max(counts, default=0),
                    "union_ms": sum(n > 0 for n in counts),
                    "overlap_ms": sum(n > 1 for n in counts),
                    "total_ms": sum(counts),
                })

    def test_stream_report_excludes_ambiguous_attempts_and_missing_transport(self):
        self.add_event("a", "responses_transport", self.transport())
        self.add_event("d", "responses_transport", self.transport(
            returned_model="one", completed_at_unix_ms=900, body_elapsed_ms=100,
        ))
        self.add_event("d", "responses_transport", self.transport(
            returned_model="two", completed_at_unix_ms=1200, body_elapsed_ms=200,
        ))
        self.assertEqual(self.stream_report(), {
            "measured": 1,
            "unmeasured": 2,
            "peak": 1,
            "union_ms": 400,
            "overlap_ms": 0,
            "total_ms": 400,
        })


if __name__ == "__main__":
    unittest.main()
