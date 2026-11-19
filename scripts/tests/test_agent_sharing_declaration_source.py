"""Keep the declaration verifier bound to the executable notebook statement."""

import json
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing.scenarios.declaration.driver import _witness, child_cell


class DeclarationWitnessTest(unittest.TestCase):
    def test_literal_or_comment_cannot_stand_in_for_the_child_transform(self):
        statement = child_cell.splitlines()[-1]
        effect = {"execution": "sample", "effectOrdinal": 0, "inputUnitIndex": 2}
        origin = {"run": "example", "nativeActor": "2", "incarnation": "1"}
        ref = {"run": "example", "sequence": 4}
        published = {"status": "published", "output": ref,
                     "publication": {"display": [2, 1, 1], "pageOrdinal": 1}}
        native = {"text": "42", "identity": [2, 1, 1], "output": ref, "unavailable": False}
        pages = [{"reference": {"origin": origin, "sequence": "4"},
                  "emission": {"origin": origin, "execution": effect, "id": {"displaySlot": "1", "pageOrdinal": "1"},
                               "page": {"text": "42", "unavailable": False}}}]
        receipt = {"items": [{
            "status": "committed",
            "sourceItems": [{"span": {"startLine": 3, "endLine": 3}}],
            "operations": [{"id": effect, "effect": "display", "disposition": "committed",
                            "display": native, "displayPublication": published}],
        }]}
        def verify(line):
            source = "\n".join([*child_cell.splitlines()[:2], line])
            return _witness([(source, {"call": "example"}, receipt)], pages, statement, "display", "42", origin=origin)

        self.assertEqual(verify(statement)["effect"]["id"], effect)
        for decoy in ("display (42 :: Int) -- " + statement,
                      "display (42 :: Int) {- " + statement + " -}",
                      'display (const (42 :: Int) ' + json.dumps(statement) + ')'):
            with self.subTest(source=decoy), self.assertRaises(ValueError):
                verify(decoy)


if __name__ == "__main__":
    unittest.main()
