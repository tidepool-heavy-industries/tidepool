import argparse
import json
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import uuid

import run


class Trial(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.args = argparse.Namespace(
            exomonad=root / "exomonad", workspace=root / "work", output=root / "out",
            task=root / "task", probe=root / "probe.hs", timeout=60, max_rounds=2,
        )
        self.args.workspace.mkdir()
        self.args.task.write_bytes(b"test task\r\n")
        self.args.probe.write_text("display True")
        self.id = str(uuid.uuid4())
        self.target = dict(run=self.id, actor="/root", incarnation="7")
        self.root = root / self.id
        (self.root / "harness").mkdir(parents=True)
        self.db = sqlite3.connect(self.root / "harness/store.sqlite")
        self.addCleanup(self.db.close)
        self.db.executescript("""
            CREATE TABLE agents(path,head_request);
            CREATE TABLE embedded_bindings(run_id,agent_path,incarnation);
            CREATE TABLE embedded_inference(run_id,agent_path,state);
            CREATE TABLE embedded_inputs(run_id,agent_path,incarnation,envelope_id);
            CREATE TABLE embedded_commands(run_id,operation_id,state,envelope_id);
            CREATE TABLE envelopes(id,recipient,delivered_request);
            CREATE TABLE requests(id,parent_id,branch,embedded_run,embedded_incarnation,round_phase);
            CREATE TABLE provider_requests(request_id);
            INSERT INTO agents VALUES ('/root','answer');
            INSERT INTO envelopes VALUES (1,'/root','first');
            INSERT INTO provider_requests VALUES ('first'),('answer');
        """)
        with self.db:
            self.db.execute("INSERT INTO embedded_bindings VALUES (?,'/root','7')", (self.id,))
            self.db.execute("INSERT INTO embedded_inference VALUES (?,'/root',?)",
                            (self.id, '{"state":"idle"}'))
            self.db.executemany("INSERT INTO requests VALUES (?,?,'/root',?,'7',?)", [
                ("first", None, self.id, "pending"),
                ("answer", "first", self.id, "completed"),
            ])
        self.commands = []
        self.actors = [dict(actor=dict(id=4, incarnation=7), lifecycle="Live",
                            active_requests=[], queued_requests=[])]
        self.events = [
            dict(self.target, request=req, state="completed", hook="succeeded", coverage="ok",
                 review={"coverage": "skipped"})
            for req in ["first", "answer"]
        ]

        def read_timeline(root, trace, report):
            self.commands.append("timeline")
            self.assertEqual(root, self.root)
            self.assertEqual(trace.name, f"{self.id}-journal.jsonl.trace.jsonl")
            return self.events

        mock = patch("timeline.rows", read_timeline)
        mock.start()
        self.addCleanup(mock.stop)

    def test_root_idle_does_not_prove_child_finished(self):
        with self.db:
            self.db.execute("INSERT INTO embedded_commands VALUES (?,'op','input_admitted',1)",
                            (self.id,))
            self.db.execute("INSERT INTO agents VALUES ('/worker',NULL)")
            self.db.execute("INSERT INTO embedded_bindings VALUES (?,'/worker','1')", (self.id,))
            self.db.execute("INSERT INTO embedded_inference VALUES (?,'/worker',?)",
                            (self.id, '{"state":"running"}'))

        def quiet():
            self.db.commit()
            return run.observe(self.db, self.target, "op")[1]

        self.assertFalse(quiet())
        self.db.execute("""UPDATE embedded_inference SET state='{"state":"idle"}'""")
        self.assertTrue(quiet())  # newly spawned, no work
        self.db.execute("INSERT INTO embedded_inputs VALUES (?,'/worker','1',2)", (self.id,))
        self.db.execute("INSERT INTO envelopes VALUES (2,'/worker',NULL)")
        self.assertFalse(quiet())
        self.db.execute("UPDATE envelopes SET delivered_request='job' WHERE id=2")
        self.db.execute("INSERT INTO requests VALUES ('job',NULL,'/worker',?,'1','pending')",
                        (self.id,))
        self.assertFalse(quiet())
        self.db.execute("UPDATE requests SET round_phase='completed' WHERE id='job'")
        self.db.execute("UPDATE agents SET head_request='job' WHERE path='/worker'")
        self.assertTrue(quiet())
        self.db.execute("UPDATE requests SET embedded_incarnation='2' WHERE id='job'")
        self.assertFalse(quiet())
        self.db.execute("UPDATE requests SET embedded_incarnation='1' WHERE id='job'")
        self.db.execute("INSERT INTO requests VALUES ('next','job','/worker',?,'1','pending')",
                        (self.id,))
        self.assertFalse(quiet())
        self.db.execute("UPDATE requests SET round_phase='cancelled' WHERE id='next'")
        self.db.execute("UPDATE agents SET head_request='next' WHERE path='/worker'")
        with self.assertRaisesRegex(RuntimeError, 'cancelled for /worker@1'):
            quiet()

    def test_only_idle_settled_descendant_proves_completion(self):
        def done():
            self.db.commit()
            return run.observe(self.db, self.target, "op")[1]

        self.assertFalse(done())
        self.db.execute("INSERT INTO embedded_commands VALUES (?,'op','input_admitted',1)",
                        (self.id,))
        self.assertTrue(done())
        for query in (
            "UPDATE embedded_commands SET state='queued'",
            "UPDATE envelopes SET delivered_request=NULL",
            "UPDATE requests SET parent_id=NULL WHERE id='answer'",
            "UPDATE requests SET embedded_incarnation='6' WHERE id='first'",
            "UPDATE requests SET round_phase='pending'",
            """UPDATE embedded_inference SET state='{"state":"running"}'""",
            "INSERT INTO requests VALUES ('next','answer','/root',NULL,NULL,'pending')",
        ):
            with self.subTest(query=query):
                db = sqlite3.connect(":memory:")
                try:
                    self.db.backup(db)
                    with db:
                        db.execute(query)
                    self.assertFalse(run.observe(db, self.target, "op")[1])
                finally:
                    db.close()

    def fake(self, command, *, stdout, **kwargs):
        _, action, *args = map(str, command)
        if action == "operator":
            action = args[2]
        if action == "proxy" and "--actors" in args:
            self.commands.append("actors")
            self.assertEqual(args, [self.session, "--actors", "--json"])
            reply = dict(protocol_version=1, session="operator", actors=self.actors)
            return subprocess.CompletedProcess(command, 0, json.dumps(reply).encode())

        def option(name):
            return args[args.index(name) + 1]

        def report(value):
            run.save(Path(option("--report")), dict(
                schema=1, kind="exomonad-lifecycle", operation=action,
                result=dict(outcome="succeeded", value=dict(
                    run_id=self.id, run_root=str(self.root), **value)),
            ))

        self.commands.append(action)
        if action == "init":
            self.session = session = option("--session")
            self.assertIn("--no-attach", args)
            run_id = self.args.workspace / ".exomonad/sessions" / session / "run-id"
            run_id.parent.mkdir(parents=True)
            run_id.write_text(self.id)
            status = dict(run_id=self.id, phase=dict(
                state="embedded_ready", root_actor=dict(id=4, incarnation=7)))
            status_file = self.root / "status.json"
            run.save(status_file, status)
            report(dict(kind="started", workspace=str(self.args.workspace), session=session,
                        operator_socket="socket", status_path=str(status_file), status=status))
        elif action == "proxy":
            self.assertEqual(args[1:], [str(self.args.probe), "--json"])
            stdout.write(b'{"outcome":"completed"}')
        elif action == "input":
            op = json.loads((self.args.output / "operation.json").read_text())
            self.assertEqual(op["target"], self.target)
            self.assertEqual(option("--operation"), op["operation"])
            self.assertEqual(option("--incarnation"), "7")
            self.assertEqual(Path(args[-1]).read_bytes(), self.args.task.read_bytes())
            with self.db:
                self.db.execute("INSERT INTO embedded_commands VALUES (?,?,'input_admitted',1)",
                                (self.id, op["operation"]))
            raise subprocess.TimeoutExpired(command, 1)
        elif action == "input-status":
            op = json.loads((self.args.output / "operation.json").read_text())
            self.assertEqual(option("--operation"), op["operation"])
            stdout.write(json.dumps(dict(
                operationId=op["operation"], command=dict(
                    action="input", target=self.target, text="test task\r\n"),
            )).encode())
        elif action == "stop":
            self.assertEqual(option("--run-id"), self.id)
            report(dict(kind="stopped", cleanup=dict(
                host_service_stopped=True, host_lease_released=True,
                compiler_retired=True, tmux_removed=True)))
        elif action == "run-map":
            self.assertEqual(args, [str(self.root), "--json"])
            stdout.write(b"{}")
        else:
            self.fail(action)

    def test_after_init_the_run_owns_all_commands_including_cleanup(self):
        executables = []

        def record(command, **kwargs):
            executables.append(command[0])
            return self.fake(command, **kwargs)

        with patch("run.subprocess.run", record):
            result = run.run(self.args)
        self.assertEqual(result["errors"], [])
        self.assertEqual(executables, [self.args.exomonad] + [self.root / "bin/exomonad"] * 6)

    def test_uncertain_input_queries_once_then_settles_and_stops(self):
        with patch("run.subprocess.run", self.fake):
            result = run.run(self.args)
        self.assertEqual(result["errors"], [])
        self.assertTrue(result["completed"] and result["stopped"])
        self.assertEqual(result["rounds"], 2)
        self.assertEqual(self.commands, [
            "init", "proxy", "input", "input-status", "actors", "stop", "run-map", "timeline",
        ])
        self.assertEqual(self.args.output.stat().st_mode & 0o777, 0o700)

    def test_reused_worker_and_changing_harness_require_a_stable_observation(self):
        worker = dict(actor=dict(id=5, incarnation=1), lifecycle="Live",
                      active_requests=[6], queued_requests=[7])
        self.actors.append(worker)
        clock = [0]

        def advance(seconds):
            clock[0] += seconds

        def observe(command, **kwargs):
            result = self.fake(command, **kwargs)
            if "--actors" in command:
                if worker["active_requests"]:
                    worker["active_requests"].clear()
                elif worker["queued_requests"]:
                    worker["queued_requests"].clear()
                elif self.commands.count("actors") == 3:
                    # An input arrived and settled between the two store reads.
                    with self.db:
                        self.db.execute("INSERT INTO embedded_inputs VALUES (?,'/root','7',2)",
                                        (self.id,))
                        self.db.execute("INSERT INTO envelopes VALUES (2,'/root','answer')")
            return result

        with patch("run.subprocess.run", observe), patch("run.time.sleep", advance), patch(
            "run.time.monotonic", lambda: clock[0]
        ):
            result = run.run(self.args)
        self.assertEqual(result["errors"], [])
        self.assertEqual(self.commands.count("actors"), 4)
        self.assertEqual(result["outstanding"], [])
        self.assertGreaterEqual(clock[0], 3)

    def test_terminal_root_is_not_a_completion_observation(self):
        self.actors[0]["lifecycle"] = {"Exited": {"kind": "completed"}}
        with patch("run.subprocess.run", self.fake):
            result = run.run(self.args)
        self.assertTrue(result["stopped"])
        self.assertFalse(result["completed"])
        self.assertIn("actor graph", result["errors"][0]["detail"])

    def test_child_annotation_gap_and_root_head_are_independent(self):
        self.events.append(dict(self.events[0], actor="/worker", request="job", coverage="missing"))
        with patch("run.subprocess.run", self.fake):
            result = run.run(self.args)
        self.assertTrue(result["completed"])
        self.assertEqual(result["annotations"], {"completed": 3, "gaps": ["job"]})
        self.assertEqual([e["stage"] for e in result["errors"]], ["timeline"])

        self.events = [dict(self.events[1], actor="/worker")]
        with self.assertRaisesRegex(ValueError, "incomplete turn evidence"):
            run.capture(result, self.args.workspace, Path(result["trace"]))

    def test_successful_task_without_hook_is_an_incomplete_experiment(self):
        self.events[0].update(hook=None, coverage="missing")
        with patch("run.subprocess.run", self.fake):
            result = run.run(self.args)
        self.assertTrue(result["completed"] and result["stopped"])
        self.assertEqual(result["annotations"]["gaps"], ["first"])
        self.assertEqual([e["stage"] for e in result["errors"]], ["timeline"])

    def test_missing_selected_review_marks_a_gap_without_losing_the_task(self):
        self.events[0]["review"]["coverage"] = "missing"
        self.events[1]["review"]["coverage"] = "ok"
        with patch("run.subprocess.run", self.fake):
            result = run.run(self.args)
        self.assertTrue(result["completed"] and result["stopped"])
        self.assertEqual(result["annotations"]["gaps"], ["first"])
        self.assertEqual([e["stage"] for e in result["errors"]], ["timeline"])

    def test_probe_refusal_stops_before_input(self):
        def refuse(command, **kwargs):
            if command[1] == "proxy":
                raise subprocess.CalledProcessError(1, command)
            self.fake(command, **kwargs)

        with patch("run.subprocess.run", refuse):
            result = run.run(self.args)
        self.assertTrue(result["stopped"])
        self.assertFalse(result["completed"])
        self.assertEqual(self.commands, ["init", "stop", "run-map", "timeline"])

    def test_timeout_after_queued_input_stops(self):
        self.args.probe = None
        with patch("run.subprocess.run", self.fake), patch(
            "run.time.monotonic", side_effect=[0, 1, 2, self.args.timeout]
        ):
            result = run.run(self.args)
        self.assertTrue(result["stopped"])
        self.assertFalse(result["completed"])
        self.assertIn("deadline", result["errors"][0]["detail"])
        self.assertEqual(self.commands, [
            "init", "input", "input-status", "stop", "run-map", "timeline",
        ])

    def test_round_limit_and_stop_failure_both_retained(self):
        self.args.max_rounds = 1

        def bad_stop(command, **kwargs):
            if command[1] == "stop":
                raise subprocess.CalledProcessError(1, command)
            self.fake(command, **kwargs)

        with patch("run.subprocess.run", bad_stop):
            result = run.run(self.args)
        self.assertEqual([e["stage"] for e in result["errors"]], ["trial", "stop"])
        self.assertIn("observed 2 rounds", result["errors"][0]["detail"])
        self.assertFalse(result["completed"] or result["stopped"])
        self.assertEqual(self.commands[-2:], ["run-map", "timeline"])

    def test_interrupted_start_uses_session_run_id_to_stop(self):
        def interrupted(command, **kwargs):
            self.fake(command, **kwargs)
            if command[1] == "init":
                (self.args.output / "init.json").unlink()
                raise KeyboardInterrupt

        with patch("run.subprocess.run", interrupted):
            result = run.run(self.args)
        self.assertTrue(result["stopped"])
        self.assertFalse(result["completed"])
        self.assertEqual(self.commands, ["init", "stop", "run-map", "timeline"])

    def test_blocked_inference_ends_trial_without_resubmission(self):
        with self.db:
            self.db.execute("""UPDATE embedded_inference SET state='{"state":"blocked"}'""")
        with patch("run.subprocess.run", self.fake):
            result = run.run(self.args)
        self.assertTrue(result["stopped"])
        self.assertFalse(result["completed"])
        self.assertIn("blocked", result["errors"][0]["detail"])
        self.assertEqual(self.commands.count("input"), 1)


if __name__ == "__main__":
    unittest.main()
