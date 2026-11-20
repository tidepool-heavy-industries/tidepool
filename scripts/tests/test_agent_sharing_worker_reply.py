from pathlib import Path
import json
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing.scenarios.diamond.driver import matched_calls
from agent_sharing.scenarios.shared_worker.driver import accepted_reply, complete_calls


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

    def test_open_inspection_cannot_lend_a_later_reply_to_a_completed_window(self):
        identity = dict(actor="/root/worker", run="test-run", incarnation="1")
        actor = {"identity": identity}
        assignment = (2,"Job")
        admission = {"item": {"role": "user", "content": "Request 2\n\nAssignment (available as `sessionInput :: Job`)"},
                     "inputOperation":{"target":identity, "operationId":"session:2:1", "envelopeId":"4"}}

        def invocation(number, call, source):
            op = {"origin":{"kind":"embedded", **identity}, "request":"request-"+call, "call":call}
            return {"sequence":str(number),"tool":{"operation":op},
                    "item":{"type":"function_call","name":"haskell","call_id":call,"arguments":{"source":source}}}

        reply = invocation(10,"answer","respond (Trial.solve (sessionInput :: Trial.Job))")
        original = reply["tool"]["operation"]
        returned = {"sequence":"11","tool":{"operation":original},"item":{"type":"function_call_output","call_id":"answer","output":json.dumps({
            "nativeResult":{"kind":"workbench","body":self.body,"operation":{
                "origin":original["origin"],"request_id":original["request"],"call_id":"answer"}}})}}
        src = "display (show (sessionInput :: Trial.Job))"
        inspection = invocation(12,"inspect",src)
        op = inspection["tool"]["operation"]
        body = {"status":"committed","publication":{"status":"published","bindings":[]},
                "items":[{"kind":"expression","status":"committed","operations":[{"effect":"display","disposition":"committed"}]}]}
        rows = [admission,reply,returned,inspection]
        settled = (src,op,body,assignment)
        observed = complete_calls(rows,actor,lambda:[settled])
        self.assertEqual([c[1] for c in observed], [original])
        for later in [[], [(src,op,body,(7,"Job"))], [(src,op,{**body,"status":"replied"},assignment)],
                      [(src,op,{**body,"publication":{"status":"published","bindings":["cached"]}},assignment)]]:
            with self.subTest(later=later), self.assertRaises(ValueError):
                complete_calls(rows,actor,lambda:later)
        with self.assertRaisesRegex(ValueError,"precedes its required accepted reply"):
            complete_calls([admission,reply],actor,lambda:[(reply["item"]["arguments"]["source"],original,self.body,assignment)])

        # A provider may issue the same local call ID on another request.
        reused = {**op, "call":original["call"]}
        inspect_same_id = {**inspection, "tool":{"operation":reused},
                           "item":{**inspection["item"], "call_id":reused["call"]}}
        later = [(src, reused, body, assignment)]
        self.assertEqual(complete_calls([admission,reply,returned,inspect_same_id],actor,lambda:later),observed)
        status = {"sequence":"13","tool":{"operation":{**op,"request":"a-different-request"}},
                  "item":{"type":"function_call","name":"status","call_id":op["call"]}}
        with self.assertRaisesRegex(ValueError,"precedes its required accepted reply"):
            complete_calls([admission,{**inspection,"sequence":"9"},reply,returned,status],actor,lambda:[settled])

        inspect_output = {"sequence":"14", "tool":{"operation":reused},
                          "item":{"type":"function_call_output", "call_id":reused["call"], "output":json.dumps({
                              "nativeResult":{"kind":"workbench", "body":body, "operation":{
                                  "origin":reused["origin"], "request_id":reused["request"], "call_id":reused["call"]}}})}}
        for outputs in ([returned,inspect_output], [inspect_output,returned]):
            ordered = [{**row, "sequence":str(n)} for n,row in
                       enumerate([reply, inspect_same_id, *outputs], 10)]
            calls = matched_calls([admission, *ordered],actor)
            self.assertEqual([c[1] for c in calls], [r["tool"]["operation"] for r in outputs])
