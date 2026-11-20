from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing.scenarios.shared_worker.driver import accepted_reply


class WorkerReplyTests(unittest.TestCase):
    def setUp(self):
        self.edge = dict(effect="reply", disposition="committed",
                         id=dict(execution="exec-" + "1" * 32, inputUnitIndex=0, effectOrdinal=0))
        self.unit = dict(index=0, kind="expression", status="committed", terminalTransfer="replyAccepted",
                         sourceItems=[dict(span=dict(startLine=1, endLine=1))], operations=[self.edge])
        self.body = dict(status="replied", items=[self.unit])

    def accepts(self, source, body=None, expression="Trial.solve (sessionInput :: Trial.Job)", result_type="Answer"):
        return accepted_reply((source, {}, self.body if body is None else body, (2, "Job")),
                              expression, result_type)

    def test_reply_annotation_preserves_exact_solver_and_argument(self):
        for expression, result_type in [("Trial.solve (sessionInput :: Trial.Job)", "Answer"),
                                        ("Trial.delivery received", "Delivery")]:
            for suffix in ["", f" :: Trial.{result_type}"]:
                self.assertTrue(self.accepts(f"respond ({expression}{suffix})",
                                             expression=expression, result_type=result_type))
        for source in ["respond (Trial.solve (Trial.Job 11) :: Trial.Answer)",
                       "respond (Trial.other (sessionInput :: Trial.Job) :: Trial.Answer)",
                       "respond (Trial.solve cachedJob :: Trial.Answer)", "respond (cached :: Trial.Answer)",
                       "respond (Trial.solve (sessionInput :: Trial.Job) :: Trial.Delivery)",
                       "respond cached -- respond (Trial.solve (sessionInput :: Trial.Job) :: Trial.Answer)"]:
            with self.subTest(source=source):
                self.assertFalse(self.accepts(source))

    def test_annotation_requires_terminal_transfer_on_the_exact_committed_reply_unit(self):
        source = "respond (Trial.solve (sessionInput :: Trial.Job) :: Trial.Answer)"
        uncertified = dict(self.unit)
        del uncertified["terminalTransfer"]
        misplaced = dict(self.unit, index=1, operations=[], sourceItems=[dict(span=dict(startLine=2, endLine=2))])
        self.assertFalse(self.accepts(source + "\npure ()", dict(self.body, items=[uncertified, misplaced])))
        self.assertFalse(self.accepts(source, dict(self.body, status="committed")))
        for unit in [dict(self.unit, status="rejected"),
                     dict(self.unit, operations=[dict(self.edge, effect="display")]),
                     dict(self.unit, operations=[dict(self.edge, disposition="read")]),
                     dict(self.unit, operations=[dict(self.edge, id=dict(inputUnitIndex=1))]),
                     dict(self.unit, operations=[self.edge, self.edge])]:
            with self.subTest(unit=unit):
                self.assertFalse(self.accepts(source, dict(self.body, items=[unit])))

        for field, values in (("execution", [None, "", True]), ("effectOrdinal", [None, False, -1, "0", 2**64]),
                              ("inputUnitIndex", [None, False, "0"])):
            for value in values:
                with self.subTest(field=field, value=value):
                    edge = dict(self.edge, id={**self.edge["id"], field: value})
                    unit = dict(self.unit, operations=[edge])
                    self.assertFalse(self.accepts(source, dict(self.body, items=[unit])))
