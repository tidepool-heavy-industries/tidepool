import sys
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing.scenarios.common import typed_assignment


class TypedAssignmentTest(unittest.TestCase):
    def test_printed_assignment_requires_the_host_issued_operation_and_actual_recipient(self):
        target = dict(run="a-run", actor="/root/a2_i1", incarnation="1")
        content = "Request 7\n\nAssignment (available as `sessionInput :: FreshParentInput`):\n\n41"
        origin = dict(operationId="session:7:1", envelopeId="9", target=target)
        row = dict(item=dict(role="user", content=content), inputOperation=origin)
        self.assertEqual(typed_assignment(row, target), (7, "FreshParentInput"))
        self.assertIsNone(typed_assignment(row, dict(target, incarnation="2")))
        self.assertIsNone(typed_assignment(dict(row, inputOperation=dict(origin, operationId="operator")), target))
        for fields in (dict(operationId="session:8:1"), dict(envelopeId="0")):
            with self.assertRaises(ValueError):
                typed_assignment(dict(row, inputOperation=dict(origin, **fields)), target)
