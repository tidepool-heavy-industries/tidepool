"""Four typed actors, followed by a reversed request to the original merger."""
import json
import re
from pathlib import Path

from ..common import Client, Snapshot, typed_assignment, wait_until
from ..stages import committed_stage, matching_statement

FIXTURES = Path(__file__).parent
HANDLE = re.compile(r"Request \{ request = RequestId (\d+), actor = AgentRef \((\d+),(\d+)\) \}")
STOPPED = "[StoppedNow,StoppedNow,StoppedNow]"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def pages(rows):
    return [row["emission"]["page"]["text"] for row in rows]


def run(root: Path):
    client = Client(root)
    admission = json.loads((root / "init.json").read_text())["result"]["value"]
    evidence = Snapshot(root, admission["run_id"])

    def ensure_handles(names, count):
        def ready():
            actor = client.root()
            values = {v for v in pages(client.outputs(actor)) if HANDLE.fullmatch(v)}
            return not actor.get("activeRound") and len(values) >= count

        if not ready():
            ack = client.command(
                f"show-{names[-1]}", client.root(), "input",
                text="Display the existing handles without issuing requests or spawning actors.\n"
                + "\n".join(f"display (show {name})" for name in names),
            )
            wait_until("existing handles displayed", lambda: committed_stage(
                client, ack["command_id"], f"display (show {names[-1]})", "display"), 270)

    def submit(label, last_display, timeout):
        ack = client.command(label, client.root(), "input", text=(FIXTURES / f"{label}.txt").read_text())
        wait_until(label, lambda: committed_stage(client, ack["command_id"], last_display, "display"), timeout)

    submit("diamond", "display (Trial.finalValue joined)", 1500)
    ensure_handles(("leftReq", "rightReq", "mergeReq"), 3)
    evidence.capture(client, "first-")
    submit("reuse", "display (Trial.finalValue joined)", 960)
    ensure_handles(("reverseReq",), 4)
    evidence.capture(client, "reuse-")
    submit("cleanup", "display (show cleanupReceipts)", 600)
    actors = client.actors()
    evidence.expect_actors(actors)
    parent, = [actor for actor in actors if actor["parent"] is None]
    evidence.store("cleanup-actors.json", actors)
    evidence.store("cleanup-root-chat.json", client.chat(parent))
    evidence.store("cleanup-root-outputs.json", client.outputs(parent))


def matched_calls(rows, actor):
    """Join every native settlement to its exact provider invocation and typed assignment."""
    ident = actor["identity"]
    pending = {}
    matched = []
    assignment = None
    for row in rows:
        item = row.get("item") or {}
        if item.get("role") == "user":
            assignment = typed_assignment(row, ident)
        if item.get("type") == "function_call" and item.get("name") in ("haskell", "haskell_sync"):
            call_id = item["call_id"]
            require(call_id not in pending, "duplicate Haskell invocation")
            pending[call_id] = (row["tool"]["operation"], json.loads(item["arguments"])["source"], assignment)
        if item.get("type") != "function_call_output" or item.get("call_id") not in pending:
            continue
        operation, source, request = pending.pop(item["call_id"])
        payload = json.loads(item["output"])
        native = payload.get("nativeResult")
        if native is None:
            failure = payload["failure"]
            native = payload["result"]["nativeResult"]
            require(failure["originalOperation"] == operation, "wrong rejected operation")
            require(native["kind"] == "failure" and failure["class"] == "user-haskell"
                    and failure["phase"] == "compile" and failure["cause"]["kind"] == "source_diagnostics",
                    "unexpected native failure")
            require(not failure["items"] and not native["body"]["items"]
                    and native["body"]["publication"] == failure["publication"]
                    == {"reason": "failed", "status": "notPublished"}
                    and not any(failure["operationOutcomes"].values()), "unsettled effects in rejection")
        issue = native["operation"]
        require(issue["call_id"] == item["call_id"] == operation["call"]
                and issue["request_id"] == operation["request"] and issue["origin"] == operation["origin"]
                and all(issue["origin"][key] == value for key, value in ident.items()),
                "invocation and settlement identities differ")
        body = native["body"]
        if native["kind"] != "failure" and body["status"] in ("committed", "replied"):
            matched.append((source, operation, body, request))
        else:
            require(native["kind"] == "failure" or body["status"] == "rejected", "unexpected settlement")
    require(not pending, "missing Haskell settlement in captured head")
    return matched


def effect_id(effect):
    return (effect["execution"], int(effect["inputUnitIndex"]), int(effect["effectOrdinal"]))


def _edges(calls, expression, effect):
    for source, operation, body, _ in calls:
        for part in body["items"]:
            if not matching_statement(source, part, expression):
                continue
            for edge in part.get("operations", []):
                if edge["effect"] == effect and edge["disposition"] == "committed":
                    yield operation, edge


def witnesses(calls, expression, effect):
    return [(operation, effect_id(edge["id"])) for operation, edge in _edges(calls, expression, effect)]


def awaited_binding(calls, statement, names):
    owners = [(source, op, part) for source, op, body, _ in calls for part in body["items"]
              if set(names).intersection(part.get("installedBindings", []))]
    require(len(owners) == 1, f"ambiguous or missing publication of {names}")
    source, operation, part = owners[0]
    require(set(part["installedBindings"]) == set(names) and matching_statement(source, part, statement),
            f"{names} did not originate in the issued request await")
    effects = [effect_id(edge["id"]) for edge in part.get("operations", [])
               if edge["effect"] == "awaitWatch" and edge["disposition"] == "committed"]
    require(len(effects) == 1, f"missing or ambiguous committed awaitWatch for {names}")
    return operation, effects[0]


def published_display(edge, row, origin):
    """Join a committed native display publication to its available stored page."""
    try:
        native = edge["display"]
        published = edge["displayPublication"]
        publication = published["publication"]
        reference, emission = row["reference"], row["emission"]
        page, page_id = emission["page"], emission["id"]
        sequence = int(reference["sequence"])
        ordinal = int(page_id["pageOrdinal"])
        identity = [int(origin["nativeActor"]), int(origin["incarnation"]), int(page_id["displaySlot"])]
        owned = {"run": origin["run"], "sequence": sequence}
        require(sequence > 0 and ordinal > 0 and min(identity) > 0, "invalid display identifiers")
        require(reference["origin"] == emission["origin"] == origin, "display Store origin mismatch")
        require(published["status"] == "published" and native["output"] == published["output"] == owned,
                "native display publication and Store reference differ")
        require(native["identity"] == publication["display"] == identity
                and publication["pageOrdinal"] == ordinal, "native display and Store page identity differ")
        require(native["unavailable"] is False and page["unavailable"] is False
                and isinstance(page["text"], str) and page["text"] == native["text"],
                "native display and available Store text differ")
        return page["text"]
    except (KeyError, TypeError, OverflowError) as error:
        raise ValueError("malformed native display or Store page") from error


def displays(calls, expression, output, actor):
    edges = {}
    for _, edge in _edges(calls, expression, "display"):
        key = effect_id(edge["id"])
        require(key not in edges, "duplicate native display effect")
        edges[key] = edge
    selected = []
    seen = set()
    for row in output:
        emission = row["emission"]
        require(emission["origin"] == actor["outputOrigin"], "display from different actor")
        if emission["execution"].get("kind") != "notebook":
            continue
        key = effect_id(emission["execution"])
        if key not in edges:
            continue
        require(key not in seen, "duplicate stored display for one native effect")
        seen.add(key)
        text = published_display(edges[key], row, actor["outputOrigin"])
        selected.append((text, key))
    require(selected and seen == set(edges), f"missing stored display for {expression}")
    return selected


def verify(root: Path, run_id: str) -> dict:
    evidence = Snapshot(root, run_id)
    actors = evidence.read("first-actors.json")
    evidence.expect_actors(actors)
    parent, = [actor for actor in actors if actor["parent"] is None]
    require(len(actors) == 4 and all(actor == parent or actor["parent"] == parent["identity"]
                                    for actor in actors), "expected parent with three siblings")

    def snapshot(phase, kind, actor):
        suffix = actor["identity"]["actor"].replace("/", "_")
        return evidence.read(f"{phase}-{kind}{suffix}.json")

    root_calls = matched_calls(snapshot("first", "chat", parent), parent)
    root_output = snapshot("first", "output", parent)
    siblings = [actor for actor in actors if actor != parent]
    by_native = {(str(actor["outputOrigin"]["nativeActor"]), actor["identity"]["incarnation"]): actor
                 for actor in siblings}
    require(len(by_native) == 3, "sibling identities collide")
    proof = {}

    def link(phase, calls, output, name, argument, input_type, result_type, agent_name):
        statement = f"Right {name} <- request @Trial.{result_type} {agent_name} ({argument}) defaultRequestOptions"
        issuance = witnesses(calls, statement, "request")
        require(issuance, f"missing committed request {name}")
        shown = displays(calls, f"display (show {name})", output, parent)
        text, = {value for value, _ in shown}
        handle = HANDLE.fullmatch(text)
        require(handle, f"invalid typed handle {name}")
        number, native, incarnation = handle.groups()
        child = by_native[(native, incarnation)]
        received = matched_calls(snapshot(phase, "chat", child), child)
        reply, = [entry for entry in received if entry[3] == (int(number), input_type)
                  and entry[2]["status"] == "replied"]
        function = "analyse" if input_type == "BranchInput" else "merge"
        expression = f"Trial.{function} (sessionInput :: Trial.{input_type})"
        effect = witnesses([reply], f"respond ({expression})", "reply")
        if not effect:
            # Follow the last committed definition of a returned local binding in this assignment.
            aliases = {}
            for source, _, body, assignment in received:
                if assignment != reply[3]:
                    continue
                for part in body["items"]:
                    for binding in part.get("installedBindings", []):
                        aliases[binding] = any(matching_statement(source, part, statement) for statement in (
                            f"{binding} <- pure ({expression})", f"let {binding} = {expression}",
                        ))
            for binding, computed in aliases.items():
                if computed:
                    effect.extend(witnesses([reply], f"respond {binding}", "reply"))
        require(len(effect) == 1 and any(part.get("terminalTransfer") == "replyAccepted"
                for part in reply[2]["items"]), "child did not reply with computed typed result")
        proof[name] = dict(request=int(number), recipient=child["identity"], issued=issuance,
                           handleDisplays=shown, reply=effect[0])

    link("first", root_calls, root_output, "leftReq", "Trial.LeftShard 7 3 5", "BranchInput", "BranchResult", "leftActor")
    link("first", root_calls, root_output, "rightReq", "Trial.RightShard 2 11 4", "BranchInput", "BranchResult", "rightActor")
    link("first", root_calls, root_output, "mergeReq", "Trial.MergeInput leftValue rightValue", "MergeInput", "MergeResult", "mergeActor")
    require(len({value["recipient"]["actor"] for value in proof.values()}) == 3, "missing distinct sibling")
    branch_statement = "Right (leftValue,rightValue) <- await ((,) <$> result leftReq <*> result rightReq)"
    join_statement = "Right joined <- await (result mergeReq)"
    awaits = {
        "branches": awaited_binding(root_calls, branch_statement, ("leftValue", "rightValue")),
        "join": awaited_binding(root_calls, join_statement, ("joined",)),
    }

    def weighted(values):
        return sum(values), sum(i * n for i, n in enumerate(values, 1))

    a, x = weighted((7, 3, 5))
    b, y = weighted((2, 11, 4))
    total = 100 * x + y + a * b
    forward = str(7 * total + x - y)
    observed = []
    def expect(calls, output, expression, expected):
        values = displays(calls, expression, output, parent)
        require(len(values) == 1, f"ambiguous display for {expression}")
        if values[0][0] != expected:
            raise AssertionError(f"{expression} produced {values[0][0]!r}, expected {expected!r}")
        observed.extend(values)

    expect(root_calls, root_output, "display (show leftValue)", f"LeftEvidence {a} {x}")
    expect(root_calls, root_output, "display (show rightValue)", f"RightEvidence {b} {y}")
    expect(root_calls, root_output, "display (show joined)", f"Merged {x} {y} {total}")
    expect(root_calls, root_output, "display (Trial.finalValue joined)", forward)

    def same_actors(phase):
        next_actors = evidence.read(f"{phase}-actors.json")
        evidence.expect_actors(next_actors)
        roster = lambda rows: sorted((a["identity"]["actor"], a["identity"]["incarnation"],
                                      a["outputOrigin"]["nativeActor"], a["parent"]) for a in rows)
        require(roster(next_actors) == roster(actors), f"changed actors at {phase}")
        return next_actors

    same_actors("reuse")
    before = [entry[1] for entry in root_calls]
    root_reuse = matched_calls(snapshot("reuse", "chat", parent), parent)
    fresh_calls = [entry for entry in root_reuse if entry[1] not in before]
    reuse_output = snapshot("reuse", "output", parent)
    link("reuse", fresh_calls, reuse_output, "reverseReq", "Trial.MergeInput rightValue leftValue", "MergeInput", "MergeResult", "mergeActor")
    require(proof["reverseReq"]["recipient"] == proof["mergeReq"]["recipient"]
            and proof["reverseReq"]["reply"] != proof["mergeReq"]["reply"]
            and len({v["request"] for v in proof.values()}) == 4, "invalid merger reuse")
    awaits["reverse"] = awaited_binding(fresh_calls, "Right reversedPair <- await (result reverseReq)", ("reversedPair",))
    require(awaited_binding(root_reuse, join_statement, ("joined",)) == awaits["join"]
            and awaited_binding(root_reuse, branch_statement, ("leftValue", "rightValue")) == awaits["branches"],
            "reused join or branch bindings were replaced")
    expect(fresh_calls, reuse_output, "display (show reversedPair)", "RejectedPair")
    expect(fresh_calls, reuse_output, "display (Trial.finalValue reversedPair)", "-1")
    expect(fresh_calls, reuse_output, "display (Trial.finalValue joined)", forward)

    final_actors = same_actors("cleanup")
    cleanup = matched_calls(evidence.read("cleanup-root-chat.json"), parent)
    stops = witnesses(cleanup, "cleanupReceipts <- mapM stopAgent [leftActor,rightActor,mergeActor]", "stopAgent")
    require(len(stops) == 3, "missing committed child stop")
    expect(cleanup, evidence.read("cleanup-root-outputs.json"), "display (show cleanupReceipts)", STOPPED)
    if not all(a["lifecycle"] == "retired" for a in final_actors if a["parent"]):
        raise AssertionError("child still live after completed stop operations")
    return {"run": run_id, "root": parent["identity"], "requests": proof, "awaits": awaits, "outputs": observed, "stops": stops}
