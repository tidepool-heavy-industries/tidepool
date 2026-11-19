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
        pages = [{"emission": {"execution": effect, "page": {"text": "42"}}}]
        receipt = {"items": [{
            "status": "committed",
            "sourceItems": [{"span": {"startLine": 3, "endLine": 3}}],
            "operations": [{"id": effect, "effect": "display", "disposition": "committed"}],
        }]}
        def verify(line):
            source = "\n".join([*child_cell.splitlines()[:2], line])
            return _witness([(source, {"call": "example"}, receipt)], pages, statement, "display", "42")

        self.assertEqual(verify(statement)["effect"]["id"], effect)
        for decoy in ("display (42 :: Int) -- " + statement,
                      "display (42 :: Int) {- " + statement + " -}",
                      'display (const (42 :: Int) ' + json.dumps(statement) + ')'):
            with self.subTest(source=decoy), self.assertRaises(ValueError):
                verify(decoy)


if __name__ == "__main__":
    unittest.main()
