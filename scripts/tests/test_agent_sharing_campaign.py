"""Pilot slots, denominators and recovery from interrupted workflow execution."""
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing import campaign


class CampaignTests(unittest.TestCase):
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
