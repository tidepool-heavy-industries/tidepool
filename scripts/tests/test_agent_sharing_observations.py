import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

from scripts.agent_sharing.observations import observe


class ObservationsTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.run = "run-a"
        self.run_root = self.root / self.run
        (self.run_root / "harness").mkdir(parents=True)
        (self.root / "init.json").write_text(json.dumps({
            "kind": "exomonad-lifecycle", "operation": "init",
            "result": {"outcome": "succeeded", "value": {
                "kind": "started", "run_id": self.run, "run_root": str(self.run_root)}}}))
        (self.run_root / "launch.json").write_text(json.dumps({"run_id": self.run}))
        self.db = sqlite3.connect(self.run_root / "harness/store.sqlite", isolation_level=None)
        self.addCleanup(self.db.close)
        # Columns consumed from the pinned Harness store/schema.sql.
        self.db.executescript("""
            CREATE TABLE requests(id TEXT PRIMARY KEY, embedded_run TEXT);
            CREATE TABLE provider_requests(request_id TEXT PRIMARY KEY,state TEXT);
            CREATE TABLE events(id INTEGER PRIMARY KEY,request_id TEXT,kind TEXT,payload TEXT);
            CREATE TABLE items(hash TEXT PRIMARY KEY,json TEXT);
            CREATE TABLE claims(origin TEXT,origin_request_id TEXT,call_id TEXT,state TEXT,
                                output_hash TEXT,terminal_json TEXT);
        """)

    def request(self, request, state="completed", run=None):
        self.db.execute("INSERT INTO requests VALUES (?,?)", (request, run or self.run))
        self.db.execute("INSERT INTO provider_requests VALUES (?,?)", (request, state))

    def event(self, request, kind, payload):
        self.db.execute("INSERT INTO events(request_id,kind,payload) VALUES (?,?,?)",
                        (request, kind, json.dumps(payload)))

    def transport(self, request, end, terminal=None, usage=None):
        self.event(request, "responses_transport", {
            "version": 3, "end": end, "terminal": {"kind": terminal} if terminal else None,
            "usage": usage})

    def claim(self, call, *, request="r", kind="workbench", authored=True, phase="compile",
              layer="compile", digest=None, actor="/root", native_call=None):
        origin = {"kind": "embedded", "actor": actor, "incarnation": "1", "run": self.run}
        operation = {"origin": origin, "request": request, "call": call}
        native = {"version": 1, "kind": kind,
                  "operation": {"origin": origin, "request_id": request, "call_id": native_call or call},
                  "body": {"items": [{"status": "rejected", "failureLayer": layer, "diagnostics": [
                      {"severity": "error", "location": {"kind": "authored" if authored else "generated"}}]}]}}
        if kind == "failure":
            output = {"error": "do not classify from this text", "result": {"nativeResult": native},
                      "failure": {"class": "user-haskell", "phase": phase, "originalOperation": operation}}
        else:
            output = {"nativeResult": native}
        item = {"call_id": call, "output": json.dumps(output), "output_format": "native_receipt_v1",
                "type": "function_call_output"}
        digest = digest or (request + call)
        self.db.execute("INSERT OR IGNORE INTO items VALUES (?,?)", (digest, json.dumps(item)))
        self.db.execute("INSERT INTO claims VALUES (?,?,?,?,?,?)",
                        (json.dumps(origin), request, call, "settled", digest,
                         json.dumps({"state": "failure" if kind == "failure" else "success",
                                     "output_format": "native_receipt_v1"})))
        return operation

    def test_real_issuance_dual_usage_and_typed_failure_categories(self):
        for request, state, end, terminal in [
                ("ok", "completed", "provider_terminal", "completed"),
                ("failed", "failed", "provider_terminal", "response_failed"),
                ("incomplete", "failed", "provider_terminal", "incomplete"),
                ("http", "rejected", "http_rejected", None),
                ("cancelled", "interrupted", "abandoned", None),
                ("local", "failed", "admission_failed", None)]:
            self.request(request, state)
            self.transport(request, end, terminal, {"version": 3, "input_tokens": 11, "output_tokens": 0})
        self.event("http", "responses_transport", {"version": 3, "end": "http_rejected", "http_status": 503})
        self.event("incomplete", "responses_transport", {"version": 3, "end": "provider_terminal",
                   "terminal": {"kind": "incomplete", "reason": "max_output_tokens"}})
        self.request("elsewhere", "failed", "foreign")
        self.transport("elsewhere", "provider_terminal", "error", {"version": 3, "input_tokens": 999})
        for _ in range(2):
            self.event("ok", "responses_usage", {"version": 3, "input_tokens": 11, "output_tokens": 0})
        report = observe(self.root, self.run)
        self.assertEqual((report["input_tokens"], report["output_tokens"]), (66, 0))
        self.assertEqual(report["provider_failures"], 2)
        self.assertEqual(report["provider_outcomes"]["incomplete"], 1)
        details = {row["request"]: row for row in report["noncompleted_provider_requests"]}
        self.assertEqual(details["http"]["http_statuses"], [503])
        self.assertEqual(details["incomplete"]["incomplete_reasons"], ["max_output_tokens"])
        self.assertEqual(report["scope"]["issued_provider_requests"], 6)
        self.assertEqual(report["scope"]["incomplete"], [])
        self.assertEqual({row["request"] for row in report["noncompleted_provider_requests"]},
                         {"failed", "incomplete", "http", "cancelled", "local"})

    def test_partial_usage_conflicting_counts_and_unattributed_failure(self):
        self.request("r", "failed")
        self.event("r", "responses_usage", {"version": 2, "input_tokens": 0, "output_tokens": 6})
        self.event("r", "responses_usage", {"version": 3, "output_tokens": 9})
        result = observe(self.root, self.run)
        self.assertIsNone(result["input_tokens"])
        self.assertIsNone(result["output_tokens"])
        self.assertIsNone(result["provider_failures"])
        self.assertEqual(result["noncompleted_provider_requests"],
                         [{"request": "r", "state": "failed", "transport": None,
                           "http_statuses": [], "incomplete_reasons": []}])
        self.assertIn("output_tokens_missing_or_conflicting", result["scope"]["incomplete"])
        self.assertIn("transport_outcome_missing_or_conflicting", result["scope"]["incomplete"])

    def test_counts_settled_originals_and_identifies_only_explicit_expected_refusals(self):
        self.request("r")
        self.request("r2")
        first = self.claim("same")
        self.claim("same")
        second = self.claim("same", request="r2", kind="failure")
        self.claim("effect", layer="effect")
        self.claim("infra", authored=False)
        self.claim("run", kind="failure", phase="run")
        missing = {**first, "call": "not-issued"}
        (self.root / "expected-compile-rejections.json").write_text(json.dumps({
            "run_id": self.run, "operations": [first, first, missing]}))
        result = observe(self.root, self.run)
        self.assertEqual(result["compile_rejections"], 2)
        self.assertEqual(result["rejected_operations"], [first, second])
        self.assertEqual(result["expected_compile_rejections"], 1)
        self.assertEqual(result["matched_expected_operations"], [first])
        self.assertEqual(result["unmet_expected_operations"], [missing])
        self.assertEqual(result["scope"]["original_tool_operations"], 5)

    def test_mismatched_untyped_or_conflicting_receipts_cannot_claim_an_authored_failure(self):
        self.request("r")
        self.claim("crossed", native_call="another")
        self.claim("ambiguous", digest="first")
        self.claim("ambiguous", digest="second", layer="effect")
        self.claim("legacy")
        self.db.execute("UPDATE items SET json=json_set(json,'$.output_format','legacy_opaque') WHERE hash='rlegacy'")
        report = observe(self.root, self.run)
        self.assertIsNone(report["compile_rejections"])
        self.assertEqual(report["rejected_operations"], [])
        self.assertIn("unreadable_tool_settlement", report["scope"]["incomplete"])
        self.assertIn("tool_settlement_missing_or_conflicting", report["scope"]["incomplete"])

    def test_cancellation_uses_settlement_format_and_original_operation(self):
        self.request("r")
        first = self.claim("cancel", kind="failure")
        item = json.loads(self.db.execute("SELECT json FROM items WHERE hash='rcancel'").fetchone()[0])
        item["output"] = json.dumps({"receipt": json.loads(item["output"])})
        self.db.execute("UPDATE items SET json=? WHERE hash='rcancel'", (json.dumps(item),))
        self.db.execute("UPDATE claims SET terminal_json=? WHERE call_id='cancel'", (json.dumps({
            "state": "cancelled_with_receipt", "detail": {"Err": {}}, "output_format": "native_receipt_v1"}),))
        self.claim("opaque")
        self.db.execute("UPDATE items SET json=json_set(json,'$.output_format','legacy_opaque') WHERE hash='ropaque'")
        self.db.execute("UPDATE claims SET terminal_json=json_set(terminal_json,'$.output_format','legacy_opaque') WHERE call_id='opaque'")
        result = observe(self.root, self.run)
        self.assertEqual(result["rejected_operations"], [first])
        self.assertIn("untyped_tool_settlement", result["scope"]["incomplete"])

    def test_missing_store_foreign_or_unbound_run(self):
        self.request("elsewhere", run="other")
        result = observe(self.root, self.run)
        self.assertIn("no_run_bound_requests", result["scope"]["incomplete"])
        self.assertIsNone(result["provider_failures"])
        self.assertIsNone(result["compile_rejections"])
        self.assertIn("missing_or_invalid_run_identity", observe(self.root, "other")["scope"]["incomplete"])
        db = self.run_root / "harness/store.sqlite"
        db.rename(db.with_suffix(".archive"))
        result = observe(self.root, self.run)
        self.assertIn("run_store_unavailable", result["scope"]["incomplete"])
        self.assertFalse(db.exists())
