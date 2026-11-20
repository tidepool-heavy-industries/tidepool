"""Pilot slots, denominators and recovery from interrupted workflow execution."""
import os
import subprocess
import sys
import tempfile
import unittest
from uuid import uuid4
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing import campaign, evidence
from scripts.tests.test_agent_sharing_host import shutdown, stop_receipt


class CampaignTests(unittest.TestCase):
    def frozen_checkout(self, root):
        checkout = root / "workload"
        package = checkout / "scripts/agent_sharing"
        package.mkdir(parents=True)
        (checkout / ".gitignore").write_text("buck-out/\n")
        (package / "marker.py").write_text("value = 'frozen-only'\n")
        (package / "late.py").write_text("value = 'original-late-import'\n")
        (package / "campaign.py").write_text(
            "from agent_sharing.marker import value\n"
            "import json\n"
            "DEADLINE = 1700\n"
            f"def schedule(seed): return {list(reversed(campaign.schedule(31)))!r}\n"
            "def read(path): return json.loads(path.read_bytes())\n"
            "def run_slot(root, slot, entry, config, selection):\n"
            "    trial = root / 'trials' / slot['slot']\n"
            "    trial.mkdir()\n"
            "    if (config.parent / 'change-during-slot').exists():\n"
            "        original = config.parent / 'workload/scripts/agent_sharing/late.py'\n"
            "        saved = original.read_bytes()\n"
            "        try:\n"
            "            original.write_text(\"value = 'changed-during-run'\\n\")\n"
            "            from agent_sharing.late import value as observed\n"
            "            assert observed == 'original-late-import'\n"
            "        finally: original.write_bytes(saved)\n"
            "    (trial / 'result.json').write_text(json.dumps(dict(slot, passed=False,\n"
            "        status='launch_failed', cleanup='not_started', workload=value)))\n"
            "def report(root):\n"
            "    slots = read(root / 'campaign.json')['slots']\n"
            "    return dict(workload=value, slots=[read(root/'trials'/s['slot']/'result.json')\n"
            "       for s in slots if (root/'trials'/s['slot']/'result.json').exists()])\n")
        subprocess.run(["git", "init", "-q", checkout], check=True)
        subprocess.run(["git", "-C", checkout, "add", "."], check=True)
        subprocess.run(["git", "-C", checkout, "-c", "user.name=test", "-c", "user.email=t@localhost",
                        "commit", "-qm", "frozen workload"], check=True)
        entry = checkout / "buck-out/package/bin/exomonad"
        entry.parent.mkdir(parents=True)
        entry.touch()
        descriptor = entry.parents[1] / "share/exomonad/runtime-inputs.json"
        descriptor.parent.mkdir(parents=True)
        descriptor.write_text("frozen package")
        receipt, config = root / "package.json", root / "config"
        config.write_text("same input")
        campaign.write(receipt, {"source": campaign.clean_source(checkout), "workspace": "2" * 40,
                                "entrypoint": str(entry), "descriptor": str(descriptor),
                                "sha256": campaign.digest(descriptor)})
        return checkout, receipt, config

    def test_separate_coordinator_runs_and_reports_frozen_slots_once(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            checkout, receipt, config = self.frozen_checkout(root)
            pilot = root / "pilot"
            with self.assertRaisesRegex(ValueError, "existing frozen campaign"):
                campaign.run_campaign(pilot, receipt, config, 31, workload_checkout=checkout)
            self.assertFalse(pilot.exists())
            (pilot / "trials").mkdir(parents=True)
            (pilot / "admissions").mkdir()
            selected = campaign.frozen_inputs(receipt, config, 31, checkout)
            self.assertEqual(selected["deadline_seconds"], 1700)
            self.assertEqual(selected["slots"], list(reversed(campaign.schedule(31))))
            campaign.write(pilot / "campaign.json", selected)
            descriptor = pilot / "package-descriptor.json"
            package = campaign.read(receipt)
            descriptor.write_bytes(Path(package["descriptor"]).read_bytes())
            campaign.write(pilot / "package.json", {**package, "descriptor": str(descriptor)})
            (root / "change-during-slot").touch()
            campaign.run_frozen_slot(checkout, pilot, selected["slots"][0], config, selected)
            (root / "change-during-slot").unlink()
            campaign.run_campaign(pilot, receipt, config, 31, workload_checkout=checkout)
            report = campaign.report(pilot, workload_checkout=checkout)
            self.assertEqual(report["workload"], "frozen-only")
            self.assertEqual(len(report["slots"]), 30)
            self.assertTrue(all(row["workload"] == "frozen-only" for row in report["slots"]))
            # The fixture's slot writer refuses a second launch in an existing directory.
            campaign.run_campaign(pilot, receipt, config, 31, workload_checkout=checkout)
            self.assertEqual(campaign.report(pilot, workload_checkout=checkout), report)
            original = (pilot / "campaign.json").read_bytes()
            clone = root / "copy"
            subprocess.run(["git", "clone", "-q", checkout, clone], check=True)
            for path, reason in ((clone, "does not own"), (checkout / "scripts", "worktree root")):
                with self.subTest(path=path), self.assertRaisesRegex(ValueError, reason):
                    campaign.run_campaign(pilot, receipt, config, 31, workload_checkout=path)
                with self.assertRaisesRegex(ValueError, reason):
                    campaign.report(pilot, workload_checkout=path)
            (checkout / "scripts/agent_sharing/marker.py").write_text("value='different'\n")
            with self.assertRaisesRegex(ValueError, "clean source"):
                campaign.run_campaign(pilot, receipt, config, 31, workload_checkout=checkout)
            with self.assertRaisesRegex(ValueError, "clean source"):
                campaign.report(pilot, workload_checkout=checkout)
            self.assertEqual((pilot / "campaign.json").read_bytes(), original)

    def test_frozen_failed_result_remains_original_while_latest_capacity_is_rechecked(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, XDG_STATE_HOME=tmp, XDG_RUNTIME_DIR=tmp):
            root = Path(tmp)
            checkout, receipt, config = self.frozen_checkout(root)
            selection = campaign.frozen_inputs(receipt, config, 31, checkout)
            slot = selection["slots"][0]
            original = self.pass_result(root, slot)
            work = root / "trials" / slot["slot"]
            original.update(status="driver_error", passed=False, cleanup="failed")
            original.pop("capacity_released")
            original.pop("verification")
            campaign.write(work / "result.json", original)
            initial = (work / "result.json").read_bytes()
            (work / "attempt-stop.json").write_bytes((work / "stop.json").read_bytes())
            old_stop = (work / "attempt-stop.json").read_bytes()
            campaign.write(root / "campaign.json", selection)
            package = campaign.read(receipt)
            descriptor = root / "package-descriptor.json"
            descriptor.write_bytes(Path(package["descriptor"]).read_bytes())
            campaign.write(root / "package.json", {**package, "descriptor": str(descriptor)})
            run = original["run_id"]
            admitted_path = root / "admissions" / (slot["slot"] + ".json")
            admission = campaign.read(admitted_path)
            admission.update(source=selection["source"], config_sha256=selection["config_sha256"],
                             sha256=selection["descriptor_sha256"])
            campaign.write(admitted_path, admission)
            owner = Path(admission["run_root"])
            workspace = work / "workspace"
            session = "sharing-" + "a" * 32
            marker = workspace / ".exomonad/sessions" / session / "run-id"
            marker.parent.mkdir(parents=True)
            marker.write_text(run)
            campaign.write(owner / "launch.json", {"version": 2, "run_id": run, "workspace": str(workspace), "session": session})
            campaign.write(work / "trial.json", {**campaign.read(work / "trial.json"), "session": session,
                           "exe": selection["entrypoint"], "key": str(root / (session + ".key"))})
            self.assertEqual(campaign.run_frozen_slot(checkout, root, slot, config, selection), original)
            row, = campaign.report(root, workload_checkout=checkout)["slots"]
            self.assertEqual((row["status"], row["passed"]), ("driver_error", False))
            self.assertEqual(row["latest_capacity"]["outcome"], "released")
            self.assertEqual((row["latest_capacity"]["run_id"], row["latest_capacity"]["host_generation"]), (run, 1))
            self.assertNotIn("capacity_released", row)
            campaign.write(owner / "host-incarnation.json", {"version": 1, "last_incarnation": 2})
            row, = campaign.report(root, workload_checkout=checkout)["slots"]
            self.assertEqual(row["latest_capacity"]["outcome"], "unverified")
            self.assertEqual((work / "result.json").read_bytes(), initial)
            self.assertEqual((work / "attempt-stop.json").read_bytes(), old_stop)

    def selection(self):
        return {"source": "1" * 40, "workspace": "2" * 40, "descriptor_sha256": "3" * 64,
                "config_sha256": "4" * 64, "seed": 31, "slots": campaign.schedule(31),
                "entrypoint": "/exomonad"}

    def admit(self, root, slot, run_id=None):
        run_id = run_id or str(uuid4())
        work = root / "trials" / slot["slot"]
        work.mkdir(parents=True, exist_ok=True)
        admissions = root / "admissions"
        admissions.mkdir(exist_ok=True)
        selected = self.selection()
        campaign.write(admissions / (slot["slot"] + ".json"), {
            "source": selected["source"], "workspace": selected["workspace"], "sha256": selected["descriptor_sha256"],
            "config_sha256": selected["config_sha256"],
            "scenario": slot["scenario"], "run_id": run_id, "run_root": str(root / "tidepool/exomonad/runs" / run_id),
            "workspace_path": str(work / "workspace"), "authored_workspace": "a" * 40})
        campaign.write(work / "trial.json", {"workspace": "a" * 40})
        return run_id

    def pass_result(self, root, slot):
        run_id = self.admit(root, slot)
        work = root / "trials" / slot["slot"]
        owner = root / "tidepool/exomonad/runs" / run_id
        owner.mkdir(parents=True)
        campaign.write(work / "init.json", {"schema": 1, "operation": "init", "kind": "exomonad-lifecycle",
            "result": {"outcome": "succeeded", "value": {"kind": "started", "run_id": run_id, "run_root": str(owner),
                "workspace": str(work / "workspace"),
                "status": {"run_id": run_id, "workspace": str(work / "workspace"), "host_generation": 1}}}})
        campaign.write(owner / "host-incarnation.json", {"version": 1, "last_incarnation": 1})
        shutdown(owner, 1, "intentional_drain")
        campaign.write(work / "stop.json", stop_receipt(owner, 1))
        evidence.preserve_attempt_stop(work)
        admission = campaign.read(root / "admissions" / (slot["slot"] + ".json"))
        result = {**slot, "run_id": run_id, "status": "passed", "passed": True,
                  "started": 1, "capacity_released": True, "cleanup": "confirmed",
                  "attempt_stop": evidence.attempt_stop(work, admission),
                  "verification": {"scenario": slot["scenario"], "run_id": run_id,
                      "host_generation": 1, "observed": {"answer": 42},
                      "passed": True, "status": "passed", "semantic": "passed",
                      "autonomous": True, "cleanup": "confirmed"}}
        campaign.write(root / "trials" / slot["slot"] / "result.json", result)
        return result

    def test_recorded_pass_requires_the_issued_epoch_and_scenario_observation(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            checkout, receipt, config = self.frozen_checkout(root)
            selection = campaign.frozen_inputs(receipt, config, 31, checkout)
            slot = selection["slots"][0]
            original = self.pass_result(root, slot)
            file = root / "trials" / slot["slot"] / "result.json"
            campaign.write(root / "campaign.json", selection)
            package = campaign.read(receipt)
            descriptor = root / "package-descriptor.json"
            descriptor.write_bytes(Path(package["descriptor"]).read_bytes())
            campaign.write(root / "package.json", {**package, "descriptor": str(descriptor)})
            path = root / "admissions" / (slot["slot"] + ".json")
            campaign.write(path, {**campaign.read(path), "source": selection["source"],
                "config_sha256": selection["config_sha256"], "sha256": selection["descriptor_sha256"]})
            # This older workload reporter simply returns each recorded row.
            self.assertTrue(campaign.report(root, workload_checkout=checkout)["slots"][0]["passed"])
            for field, key, value, message in (
                ("verification", "host_generation", None, "generations"),
                ("verification", "host_generation", True, "generations"),
                ("attempt_stop", "host_generation", 1.0, "generations"),
                ("verification", "host_generation", 2, "generations"),
                ("verification", "observed", None, "scenario observation"),
                ("verification", "observed", {}, "scenario observation"),
            ):
                with self.subTest(field=field, key=key, value=value):
                    changed = dict(original[field])
                    if value is None:
                        del changed[key]
                    else:
                        changed[key] = value
                    campaign.write(file, {**original, field: changed})
                    with self.assertRaisesRegex(ValueError, message):
                        campaign.slot_evidence(root, slot, selection)
                    with self.assertRaisesRegex(ValueError, message):
                        campaign.report(root, workload_checkout=checkout)
            campaign.write(file, {k: v for k, v in original.items() if k != "attempt_stop"})
            with self.assertRaisesRegex(ValueError, "generations"):
                campaign.report(root, workload_checkout=checkout)
            campaign.write(file, {**original,
                "verification": {**original["verification"], "host_generation": 2},
                "attempt_stop": {**original["attempt_stop"], "host_generation": 2}})
            with self.assertRaisesRegex(ValueError, "frozen pass lacks original evidence"):
                campaign.report(root, workload_checkout=checkout)
            campaign.write(file, original)
            Path(original["attempt_stop"]["host_shutdown_receipt"]).unlink()
            with self.assertRaisesRegex(ValueError, "frozen pass lacks original evidence"):
                campaign.report(root, workload_checkout=checkout)

    def test_report_rechecks_the_staged_revision_for_a_recorded_pass(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            slot = campaign.schedule(31)[0]
            result = self.pass_result(root, slot)
            work = root / "trials" / slot["slot"]
            admission = campaign.read(root / "admissions" / (slot["slot"] + ".json"))
            self.assertTrue(campaign.reported_attempt(work, admission, result)["passed"])
            campaign.write(work / "trial.json", {"workspace": "f" * 40})
            checked = campaign.reported_attempt(work, admission, result)
            self.assertEqual((checked["passed"], checked["status"]), (False, "unverified"))
            self.assertIn("staged workspace", checked["workspace_error"])

    def test_cross_slot_or_unverified_pass_is_refused_before_scheduling(self):
        for corruption, reason in (("copied", "scheduled slot"), ("stale", "external admission"),
                                   ("duplicate_unfinished", "share admitted run"),
                                   ("assisted", "verified autonomous")):
            with self.subTest(corruption=corruption), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                slots = campaign.schedule(31)
                first, second = slots[:2]
                manifest = self.selection()
                campaign.write(root / "campaign.json", manifest)
                result = self.pass_result(root, first)
                if corruption == "duplicate_unfinished":
                    self.admit(root, second, result["run_id"])
                elif corruption == "copied":
                    self.admit(root, second)
                    campaign.write(root / "trials" / second["slot"] / "result.json", result)
                else:
                    if corruption == "stale":
                        result["run_id"] = str(uuid4())
                    else:
                        result["verification"]["autonomous"] = False
                    campaign.write(root / "trials" / first["slot"] / "result.json", result)
                with self.assertRaisesRegex(ValueError, reason):
                    campaign.report(root)
                with (patch.object(campaign, "frozen_inputs", return_value=manifest),
                      patch.object(campaign, "run_slot") as execute):
                    with self.assertRaisesRegex(ValueError, reason):
                        campaign.run_campaign(root, root / "pkg", root / "config", 31)
                execute.assert_not_called()

    def test_report_and_resume_bind_each_admission_to_the_frozen_workload(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            selection = self.selection()
            slot = selection["slots"][0]
            self.pass_result(root, slot)
            manifest = root / "campaign.json"
            campaign.write(manifest, selection)
            self.assertTrue(campaign.report(root)["slots"][0]["passed"])
            for field in ("source", "workspace", "descriptor_sha256", "config_sha256", "slots"):
                with self.subTest(field=field):
                    other = selection["slots"][:-1] if field == "slots" else "f" * len(selection[field])
                    changed = {**selection, field: other}
                    campaign.write(manifest, changed)
                    reason = "seeded schedule" if field == "slots" else "frozen campaign selection"
                    with self.assertRaisesRegex(ValueError, reason):
                        campaign.report(root)
                    with (patch.object(campaign, "frozen_inputs", return_value=changed),
                          patch.object(campaign, "run_slot") as execute,
                          self.assertRaisesRegex(ValueError, reason)):
                        campaign.run_campaign(root, root / "pkg", root / "config", selection["seed"])
                    execute.assert_not_called()

    def test_resume_settles_the_last_epoch_without_revising_the_completed_attempt(self):
        with tempfile.TemporaryDirectory() as temporary, patch.dict(os.environ, XDG_STATE_HOME=temporary,
                                                                   XDG_RUNTIME_DIR=temporary):
            root = Path(temporary)
            slot = campaign.schedule(31)[0]
            manifest = self.selection()
            campaign.write(root / "campaign.json", manifest)
            original = self.pass_result(root, slot)
            work = root / "trials" / slot["slot"]
            run = original["run_id"]
            owner = root / "tidepool/exomonad/runs" / run
            entry = root / "stopper"
            workspace = work / "workspace"
            session = "sharing-" + "a" * 32
            marker = workspace / ".exomonad/sessions" / session / "run-id"
            marker.parent.mkdir(parents=True)
            marker.write_text(run)
            campaign.write(owner / "launch.json", {"version": 2, "run_id": run, "workspace": str(workspace), "session": session})
            campaign.write(work / "trial.json", {**campaign.read(work / "trial.json"), "session": session,
                "exe": str(entry), "key": str(root / (session + ".key"))})
            (work / "init.log").touch()
            # The subprocess records each real CLI invocation and emits the
            # selected owner response, including new stop attempts that refuse.
            entry.write_text(f"#!{sys.executable}\n" +
                "from pathlib import Path\nimport sys\n" +
                "root = Path.cwd().parent\n" +
                "with (root / 'stop-calls').open('a') as log: print(' '.join(sys.argv[1:]), file=log)\n" +
                "Path(sys.argv[-1]).write_bytes((root / 'next-stop.json').read_bytes())\n")
            entry.chmod(0o700)
            def call():
                return campaign.run_slot(root, slot, entry, root / "config", manifest)
            old_verdict = (work / "result.json").read_bytes()
            old_stop = (work / "stop.json").read_bytes()
            self.assertTrue(call()["passed"])
            self.assertFalse((work / "stop-calls").exists())
            self.assertEqual((work / "attempt-stop.json").read_bytes(), old_stop)

            admission_file = root / "admissions" / (slot["slot"] + ".json")
            admission = campaign.read(admission_file)
            campaign.write(admission_file, {**admission, "run_root": str(root / "foreign" / run)})
            with self.assertRaisesRegex(ValueError, "cleanup owner differs"):
                call()
            self.assertFalse((work / "stop-calls").exists())
            campaign.write(admission_file, admission)

            epoch = owner / "host-incarnation.json"
            # A restart may issue between observing the epoch and reading its
            # supposedly final receipt.
            read = evidence.read
            def restarted_while_reading(path):
                receipt = read(path)
                if path == owner / "host-shutdown/1.json":
                    campaign.write(epoch, {"version": 1, "last_incarnation": 2})
                return receipt
            with patch.object(evidence, "read", side_effect=restarted_while_reading):
                with self.assertRaisesRegex(ValueError, "generation during stop observation"):
                    evidence.stop_evidence(work, admission)
            epoch.unlink()
            campaign.write(work / "next-stop.json", stop_receipt(owner, 1))
            with self.assertRaisesRegex(RuntimeError, "did not confirm"):
                call()
            campaign.write(epoch, {"version": 1, "last_incarnation": 2})
            with self.assertRaisesRegex(ValueError, "last issued shutdown"):
                call()
            summary = campaign.report(root)
            row = summary["slots"][0]
            self.assertTrue(row["passed"])
            self.assertEqual(row["attempt_stop"]["host_generation"], 1)
            self.assertEqual(row["latest_cleanup"]["host_generation"], 2)
            self.assertEqual(row["latest_cleanup"]["outcome"], "unknown")

            shutdown(owner, 2, "root_preparation_failed")
            campaign.write(work / "next-stop.json", stop_receipt(owner, 2))
            self.assertTrue(call()["passed"])
            self.assertTrue(call()["passed"])
            self.assertEqual((work / "result.json").read_bytes(), old_verdict)
            self.assertEqual((work / "attempt-stop.json").read_bytes(), old_stop)
            self.assertEqual((work / "stop-calls").read_text().splitlines(),
                             [f"stop --run-id {run} --report {work / 'stop.json'}"] * 3)
            row = campaign.report(root)["slots"][0]
            self.assertEqual(row["latest_cleanup"], {"run_id": run, "host_generation": 2, "outcome": "confirmed",
                                                     "termination": "root_preparation_failed"})
            self.assertEqual(row["attempt_stop"]["host_generation"], 1)
            # A later confirmed shutdown cannot supply missing original evidence.
            (owner / "host-shutdown/1.json").unlink()
            row = campaign.report(root)["slots"][0]
            self.assertEqual((row["status"], row["passed"], row["recorded_status"]), ("unverified", False, "passed"))
            self.assertFalse(call()["passed"])
            self.assertEqual(row["latest_cleanup"]["outcome"], "confirmed")

    def test_resume_settles_all_possible_hosts_before_launching(self):
        slots = campaign.schedule(31)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "trials").mkdir()
            for slot in (slots[1], slots[4]):
                (root / "trials" / slot["slot"]).mkdir()
            manifest = self.selection()
            campaign.write(root / "campaign.json", manifest)
            calls = []

            def uncertain(campaign_root, slot, entry, config, selection):
                calls.append(slot["slot"])
                self.assertEqual(selection, manifest)
                return {"capacity_released": len(calls) == 1}

            with (patch.object(campaign, "frozen_inputs", return_value=manifest),
                  patch.object(campaign, "clean_source", return_value=manifest["source"]),
                  patch.object(campaign, "run_slot", side_effect=uncertain)):
                with self.assertRaisesRegex(RuntimeError, "unconfirmed host shutdown"):
                    campaign.run_campaign(root, root / "pkg", root / "config", 31)
            self.assertEqual(calls, [slots[1]["slot"], slots[4]["slot"]])

    def test_seeded_blocks_and_missing_slots(self):
        slots = campaign.schedule(31)
        self.assertEqual(slots, campaign.schedule(31))
        self.assertNotEqual(slots, campaign.schedule(42))
        self.assertEqual(len({s["slot"] for s in slots}), 30)
        for block in range(1, 7):
            self.assertCountEqual([s["scenario"] for s in slots if s["block"] == block],
                                  campaign.SCENARIOS)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            campaign.write(root / "campaign.json", self.selection())
            for slot, status in zip(slots, ("passed", "timeout", "launch_failed")):
                path = root / "trials" / slot["slot"]
                path.mkdir(parents=True)
                if status == "passed":
                    self.pass_result(root, slot)
                    continue
                campaign.write(path / "result.json", {**slot, "status": status, "started": 1,
                    "cleanup": "confirmed" if status == "passed" else "unknown",
                    "passed": status == "passed"})
            unfinished = root / "trials" / slots[3]["slot"]
            unfinished.mkdir()
            campaign.write(unfinished / "attempt.json", {"started": 1})
            value = campaign.report(root)
            self.assertEqual(len(value["slots"]), 30)
            self.assertEqual(sum(r.get("attempted", 0) for r in value["by_scenario"].values()), 4)
            self.assertEqual(sum(row["verified_autonomous_passes"] for row in value["by_scenario"].values()), 1)
            statuses = [slot["status"] for slot in value["slots"]]
            self.assertEqual(statuses.count("not_started"), 26)
            self.assertEqual(statuses.count("unfinished"), 1)
            self.assertEqual(statuses.count("timeout"), 1)
            self.assertEqual(statuses.count("launch_failed"), 1)
            self.assertIsNone(value["measurements"][slots[0]["scenario"]]["input_tokens"])
            first = root / "trials" / slots[0]["slot"] / "result.json"
            campaign.write(first, {**campaign.read(first), "elapsed_seconds": 3.5, "observations": {
                "input_tokens": 32, "output_tokens": 0, "compile_rejections": 2, "provider_failures": 0,
                "scope": {"input_tokens_requests": 1, "output_tokens_requests": 1, "issued_provider_requests": 2}
            }})
            value = campaign.report(root)
            measured = value["measurements"][slots[0]["scenario"]]
            self.assertEqual(measured["input_tokens_requests"], 1)
            self.assertEqual(measured["issued_provider_requests"], 2)
            self.assertEqual(measured["output_tokens"], 0)
            self.assertEqual(measured["median_elapsed_seconds"], 3.5)
            self.assertEqual(value["by_scenario"][slots[0]["scenario"]]["verified_autonomous_passes"], 1)
