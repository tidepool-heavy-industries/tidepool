"""Exercise the Journal reader with independent, ordered Jev wire examples."""

import json
from pathlib import Path
import tempfile
import unittest

import timeline


def event(labels, key="turn", actor=1, timestamp=10, stage="turn-events"):
    owner = dict(actor=actor, incarnation=2, disposition="continuing")
    state = dict(owner, request=key, current={"assistant": "RAW-ARCHIVE-MARKER", "calls": []},
                 previous=[], instructions=[], changes=None)
    questions, answers, occurrences = {}, {}, []
    for index, label in enumerate(labels):
        wire = f"{index}.{label}.event"
        questions[wire] = dict(type="noul", instructions=f"Did {label} occur?")
        answers[wire] = dict(type="noul", noul=(index % 3) / 2)
        occurrences.append(dict(index=index, scopes=[label], questions=[wire]))
    record = dict(request=dict(model="jev-latest", state=state, questions=questions),
                  occurrences=occurrences, outcome={"Right": dict(answers=answers, model="jev-1.14.0")})
    payload = dict(owner, version=2, labels=labels, failure=None,
                   archive=dict(version=1, records=[record]))
    return dict(seq=1, ts=timestamp, stage=stage, key=key, payload=payload)


class ExchangeTest(unittest.TestCase):
    def read(self, entry):
        row = dict(request="turn", actor_id=1, incarnation="2", state="completed")
        with tempfile.TemporaryDirectory() as directory:
            trace = Path(directory) / "journal.trace.jsonl"
            trace.write_text(json.dumps(entry) + "\n")
            events = timeline.annotations(trace, {})
        return timeline.annotation(row, events["turn"]), row["scores"]

    def test_labels_come_from_the_cartridge_and_scores_from_the_exchange(self):
        for labels, expected in [
            (["project_check"], {"project_check": 0}),
            (["z_last", "a_first", "retry"], {"z_last": 0, "a_first": 0.5, "retry": 1}),
        ]:
            with self.subTest(labels=labels):
                self.assertEqual(self.read(event(labels)), ("ok", expected))

    def test_occurrences_are_identified_by_index_and_scores_follow_labels(self):
        entry = event(["z", "a"])
        record = entry["payload"]["archive"]["records"][0]
        record["occurrences"].reverse()
        record["outcome"]["Right"]["answers"]["0.z.event"]["noul"] = 0.25
        status, scores = self.read(entry)
        self.assertEqual(status, "ok")
        self.assertEqual(list(scores.items()), [("z", 0.25), ("a", 0.5)])
        record["occurrences"][0] = record["occurrences"][1]
        self.assertEqual(self.read(entry), ("invalid", None))

    def test_archive_must_belong_to_this_turn(self):
        for field, value in [("request", "other"), ("actor", 3), ("actor", True),
                             ("incarnation", 3), ("disposition", "finishing")]:
            with self.subTest(field=field, value=value):
                entry = event(["project_check"])
                record = entry["payload"]["archive"]["records"][0]
                record["request"]["state"][field] = value
                self.assertEqual(self.read(entry), ("invalid", None))

    def test_shape_alone_does_not_establish_an_answer(self):
        for path, value in [
            (("occurrences", 0, "index"), False),
            (("occurrences", 0, "index"), 0.5),
            (("occurrences", 0, "index"), 1),
            (("occurrences", 0, "scopes"), ["a", "extra"]),
            (("occurrences", 0, "extra"), True),
            (("occurrences",), []),
            (("request", "questions", "0.a.event"), {"type": "noul"}),
            (("request", "questions", "0.a.event", "instructions"), 7),
            (("request", "questions", "9.x.event"), {"type": "noul", "instructions": "extra"}),
            (("outcome", "Right", "answers", "9.x.event"), {"type": "noul", "noul": 1}),
            (("outcome", "Right", "answers", "1.b.event", "extra"), 1),
            (("occurrences", 0, "scopes"), ["b"]),
            (("occurrences", 1, "questions"), ["0.a.event"]),
            (("request", "questions", "0.a.event", "type"), "choice"),
            (("outcome", "Right", "answers", "1.b.event", "type"), "score"),
            *((("outcome", "Right", "answers", "1.b.event", "noul"), bad)
              for bad in [True, False, None, "0.5", 1.1, -0.01, float("nan"), float("inf")]),
            (("outcome", "Right", "answers"), {}),
        ]:
            with self.subTest(path=path, value=value):
                entry = event(["a", "b"])
                target = entry["payload"]["archive"]["records"][0]
                for part in path[:-1]:
                    target = target[part]
                target[path[-1]] = value
                self.assertEqual(self.read(entry), ("invalid", None))

    def test_consistently_renamed_wire_key_must_match_the_cartridge(self):
        entry = event(["a", "b"])
        record = entry["payload"]["archive"]["records"][0]
        record["occurrences"][0]["questions"] = ["0.c.event"]
        for mapping in [record["request"]["questions"], record["outcome"]["Right"]["answers"]]:
            mapping["0.c.event"] = mapping.pop("0.a.event")
        self.assertEqual(self.read(entry), ("invalid", None))

    def test_ambiguous_or_competing_labels_are_invalid(self):
        for labels in [[], ["a", "a"], [""], ["bad.key"], ["a", 1]]:
            with self.subTest(labels=labels):
                self.assertEqual(self.read(event(labels)), ("invalid", None))
        entry = event(["a", "b"])
        entry["payload"]["scores"] = {"a": 1, "b": 0.5}
        self.assertEqual(self.read(entry), ("invalid", None))

    def test_duplicate_answer_member_is_not_silently_overwritten(self):
        wire = json.dumps(event(["a"])).replace('"noul": 0.0', '"noul": 1, "noul": 0.0')
        with tempfile.TemporaryDirectory() as directory:
            trace = Path(directory) / "trace.jsonl"
            trace.write_text(wire + "\n")
            report = {}
            self.assertFalse(timeline.annotations(trace, report))
            self.assertEqual(report, {"malformed_lines": [1]})

    def test_scientific_notation_preserves_exact_identity_before_conversion(self):
        entry = event([f"probe_{i}" for i in range(101)])
        wire = json.dumps(entry).replace('"index": 100', '"index": 1e+2')
        wire = wire.replace('"actor": 1', '"actor": 1e+2').replace('"incarnation": 2', '"incarnation": 2e+2')
        self.assertIn('"index": 1e+2', wire)
        with tempfile.TemporaryDirectory() as directory:
            trace = Path(directory) / "trace.jsonl"
            for text, expected in [
                (wire, "ok"),
                (wire.replace('1e+2', '100.00000000000000001', 1), "invalid"),
                (wire.replace('"index": 1e+2', '"index": 100.00000000000000001'), "invalid"),
                (wire.replace('"noul": 1.0', '"noul": 1.00000000000000001'), "invalid"),
            ]:
                with self.subTest(expected=expected):
                    trace.write_text(text + "\n")
                    row = dict(request="turn", actor_id=100, incarnation="200", state="completed")
                    events = timeline.annotations(trace, {})
                    self.assertEqual(timeline.annotation(row, events["turn"]), expected)
                    json.dumps(row)
