import copy
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing.scenarios.diamond.driver import displays


class DisplayPublicationTest(unittest.TestCase):
    def setUp(self):
        origin = dict(run="unit-run", nativeActor="2", incarnation="1")
        self.actor = {"outputOrigin": origin}
        self.statement = "display answer"
        span = dict(startLine=1, endLine=1)
        execution = dict(execution="cell", inputUnitIndex=0, effectOrdinal=1)
        ref = dict(run=origin["run"], sequence=8)
        self.edge = dict(effect="display", disposition="committed", id=execution,
                         display=dict(text="42", unavailable=False, identity=[2, 1, 3], output=ref.copy()),
                         displayPublication=dict(output=ref.copy(), status="published",
                                                 publication=dict(display=[2, 1, 3], pageOrdinal=1)))
        unit = dict(status="committed", sourceItems=[dict(span=span)], operations=[self.edge])
        self.calls = [(self.statement, {}, {"items": [unit]}, None)]
        self.row = dict(reference=dict(origin=origin, sequence="8"),
                        emission=dict(origin=origin, id=dict(displaySlot="3", pageOrdinal="1"),
                                      execution=dict(kind="notebook", **execution), page=dict(text="42", unavailable=False)))

    def observed(self, *rows):
        return displays(self.calls, self.statement, rows, self.actor)

    def test_published_reference_is_required_even_if_native_effect_and_store_value_match(self):
        self.assertEqual(self.observed(self.row)[0][0], "42")
        self.edge["displayPublication"]["output"]["sequence"] = 999999
        with self.assertRaisesRegex(ValueError, "display publication"):
            self.observed(self.row)

    def test_native_text_agrees_with_available_stored_page(self):
        self.edge["display"]["text"] = "43"
        with self.assertRaisesRegex(ValueError, "available Store text"):
            self.observed(self.row)

    def test_wire_and_native_display_ids_refuse_coercible_values(self):
        self.assertEqual(self.observed(self.row)[0][0], "42")
        origin = self.actor["outputOrigin"]
        for field, value in [("nativeActor", "02"), ("incarnation", True)]:
            with self.subTest(field=field):
                original = origin[field]
                origin[field] = value
                with self.assertRaisesRegex(ValueError, "counter"):
                    self.observed(self.row)
                origin[field] = original
        for bad_counter in (True, 1.0):
            self.edge["displayPublication"]["publication"]["display"][1] = bad_counter
            with self.subTest(bad_counter=bad_counter), self.assertRaisesRegex(ValueError, "page identity"):
                self.observed(self.row)

    def test_slot_page_and_reference_agree_and_matching_is_unique(self):
        for field in ("displaySlot", "pageOrdinal"):
            row = copy.deepcopy(self.row)
            row["emission"]["id"][field] = "9"
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "page identity"):
                self.observed(row)
        with self.assertRaisesRegex(ValueError, "duplicate stored"):
            self.observed(self.row, self.row)
