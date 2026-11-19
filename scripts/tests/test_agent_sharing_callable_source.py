import unittest

from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing.scenarios.callable.driver import Transcript


class CallableInvocationTest(unittest.TestCase):
    def test_direct_pwd_cannot_impersonate_the_received_function(self):
        expected = "createdJob <- saved ()"
        attack = 'createdJob <- Cmd.start (Cmd.argv ["pwd"]) -- createdJob <- saved ()'
        invocation = Transcript.__new__(Transcript)
        for source in (expected, attack):
            span = dict(startLine=1, endLine=1, startColumn=1, endColumn=len(source) + 1)
            unit = dict(kind="statement", span=span, status="committed",
                        sourceItems=[dict(kind="statement", ordinal=0, span=span)],
                        operations=[dict(effect="command start", disposition="committed", id={})])
            op = dict(call="invocation-in-receiver")
            body = dict(items=[unit], publication=dict(bindings=["createdJob"]))
            invocation.calls = [(source, op, body)]
            if source == expected:
                self.assertEqual(invocation.witness(expected, "command start", binding="createdJob"), op)
            else:
                with self.assertRaises(ValueError):
                    invocation.witness(expected, "command start", binding="createdJob")
