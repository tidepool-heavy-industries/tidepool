"""Pilot slots, denominators and recovery from interrupted workflow execution."""
import sys
import tempfile
import unittest
from uuid import uuid4
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing import campaign


class CampaignTests(unittest.TestCase):
    def admit(self, root, slot, run_id=None):
        run_id = run_id or str(uuid4())
        work = root / "trials" / slot["slot"]
        work.mkdir(parents=True, exist_ok=True)
        admissions = root / "admissions"
        admissions.mkdir(exist_ok=True)
        campaign.write(admissions / (slot["slot"] + ".json"), {
            "scenario": slot["scenario"], "run_id": run_id, "run_root": str(root / run_id),
            "workspace_path": str(work / "workspace")})
        return run_id

    def pass_result(self, root, slot):
        run_id = self.admit(root, slot)
        result = {**slot, "run_id": run_id, "status": "passed", "passed": True,
                  "started": 1, "capacity_released": True, "cleanup": "confirmed",
                  "verification": {"scenario": slot["scenario"], "run_id": run_id,
                      "passed": True, "status": "passed", "semantic": "passed",
                      "autonomous": True, "cleanup": "confirmed"}}
        campaign.write(root / "trials" / slot["slot"] / "result.json", result)
        return result

    def test_cross_slot_or_unverified_pass_is_refused_before_scheduling(self):
        for corruption, reason in (("copied", "scheduled slot"), ("stale", "external admission"),
                                   ("duplicate_unfinished", "share admitted run"),
                                   ("assisted", "verified autonomous")):
            with self.subTest(corruption=corruption), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                slots = campaign.schedule(31)
                first, second = slots[:2]
                manifest = {"source": "rev", "slots": slots, "entrypoint": "/exomonad"}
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

    def test_cached_pass_reconciles_original_owner_before_reuse(self):
        slot = campaign.schedule(31)[0]
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            result = self.pass_result(root, slot)
            work = root / "trials" / slot["slot"]
            (work / "init.log").touch()
            (work / "trial.json").touch()
            entry = root / "entry"
            with patch("agent_sharing.host.stop", side_effect=TimeoutError):
                with self.assertRaises(TimeoutError):
                    campaign.run_slot(root, slot, entry, root / "config", "digest")
            campaign.write(work / "stop.json", {"schema": 1, "operation": "stop",
                "kind": "exomonad-lifecycle", "result": {"outcome": "succeeded", "value": {
                    "kind": "stopped", "run_id": result["run_id"], "run_root": str(root / result["run_id"])}}})
            with patch("agent_sharing.host.stop") as stop:
                self.assertEqual(campaign.run_slot(root, slot, entry, root / "config", "digest"), result)
                stop.assert_called_once_with(work, entry)

    def test_resume_settles_all_possible_hosts_before_launching(self):
        slots = campaign.schedule(31)
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "trials").mkdir()
            for slot in (slots[1], slots[4]):
                (root / "trials" / slot["slot"]).mkdir()
            manifest = {"source": "rev", "slots": slots, "entrypoint": "/exomonad", "config_sha256": "hash"}
            campaign.write(root / "campaign.json", manifest)
            calls = []

            def uncertain(campaign_root, slot, entry, config, config_sha256):
                calls.append(slot["slot"])
                self.assertEqual(config_sha256, "hash")
                return {"capacity_released": len(calls) == 1}

            with (patch.object(campaign, "frozen_inputs", return_value=manifest),
                  patch.object(campaign, "clean_source", return_value="rev"),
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
            campaign.write(root / "campaign.json", {"slots": slots, "source": "rev"})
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
