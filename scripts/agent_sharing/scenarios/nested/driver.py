"""A root requests a relay which creates and requests its own leaf."""

import json
import re
from pathlib import Path

from ..common import Client, Snapshot, wait_until


def require(condition, message):
    if not condition:
        raise ValueError(message)


def instructions():
    directory = Path(__file__).parent
    recovery = (
        "\nIf GHC rejects a cell, inspect its per-unit receipts and retry only "
        "the unpublished portion in this same turn. Split imports and let bindings into separate"
        " cells if necessary. Reuse issued handles and preserve the original inputs."
    )
    leaf = (directory / "leaf.txt").read_text() + recovery
    relay = (directory / "relay.txt").read_text().replace("@LEAF_INSTRUCTIONS@", json.dumps(leaf))
    return (directory / "root.txt").read_text().replace(
        "@RELAY_INSTRUCTIONS@", json.dumps(relay + recovery)
    ) + recovery


def run(root: Path):
    client = Client(root)
    snapshot = Snapshot(root, client.root()["identity"]["run"])

    def settled(last):
        actor = client.root()
        pages = client.outputs(actor)
        return (
            not actor.get("activeRound") and pages
            and pages[-1]["emission"]["page"]["text"] == last
        )

    retried = False

    def root_finished():
        nonlocal retried
        actor = client.root()
        if actor.get("activeRound"):
            return False
        pages = client.outputs(actor)
        if pages and re.fullmatch(r"-?\d+", pages[-1]["emission"]["page"]["text"]):
            return True
        # A first-cell parse error can end the model turn before it creates a child.
        # Reissue only when no authored unit or effect was published anywhere.
        if not retried and not pages and len(client.actors()) == 1:
            completed = [
                json.loads(item["output"])
                for row in client.chat(actor) if (item := row.get("item") or {})
                and item.get("type") == "function_call_output"
            ]
            if completed and all(
                (failure := result.get("failure", {})).get("class") == "user-haskell"
                and failure.get("phase") == "compile"
                and failure.get("publication", {}).get("status") == "notPublished"
                and not any(failure["operationOutcomes"].values()) for result in completed
            ):
                snapshot.capture(client, "before-retry-")
                retried = True
                client.command("nested-retry", actor, "input", text=(
                    "Your initial cell failed before publication. Use separate tool calls for "
                    "each import/declaration group and each subsequent block.\n" + instructions()
                ))
        return False

    client.command("nested", client.root(), "input", text=instructions())
    try:
        wait_until("root consumed relay", root_finished, seconds=1650)
        snapshot.capture(client, "result-")
        client.command(
            "cleanup", client.root(), "input",
            text="Retire the settled relay. Execute this Haskell and finish after the display.\n"
                 "stoppedMiddle <- stopAgent middleActor\ndisplay (show stoppedMiddle)",
        )
        wait_until("root retired relay", lambda: settled("StoppedNow"), seconds=300)
        snapshot.capture(client, "cleanup-")
    except Exception:
        snapshot.capture(client, "failure-")
        raise


def effect_id(value):
    return value["execution"], int(value["inputUnitIndex"]), int(value["effectOrdinal"])


def evidence(snapshot, phase, actor):
    ident = actor["identity"]
    suffix = ident["actor"].replace("/", "_") + ".json"
    rows = snapshot.read(phase + "-chat" + suffix)
    output = snapshot.read(phase + "-output" + suffix)
    pages = {}
    for row in output:
        emission = row["emission"]
        require(emission["origin"] == row["reference"]["origin"] == actor["outputOrigin"],
                "display belongs to a different run or actor")
        key = effect_id(emission["execution"])
        pages.setdefault(key, []).append(emission["page"]["text"])

    calls = {}
    matched = []
    rejected = []
    assignments = []
    for row in rows:
        item = row.get("item") or {}
        content = item.get("content")
        if item.get("role") == "user" and isinstance(content, str):
            if re.match(r"Request \d+\n", content):
                assignments.append(content)
        if item.get("type") == "function_call" and item.get("name") in ("haskell", "haskell_sync"):
            call = item["call_id"]
            require(call not in calls, "duplicate Haskell call")
            calls[call] = (row["tool"]["operation"], json.loads(item["arguments"])["source"])
        if item.get("type") != "function_call_output" or item["call_id"] not in calls:
            continue
        op, source = calls.pop(item["call_id"])
        require(op["call"] == item["call_id"] and all(op["origin"][k] == v for k, v in ident.items()),
                "operation belongs to a different actor or call")
        payload = json.loads(item["output"])
        failure = payload.get("failure")
        if failure is not None:
            require(failure["originalOperation"] == op and failure["phase"] == "compile"
                    and failure["class"] == "user-haskell"
                    and failure["publication"]["status"] == "notPublished"
                    and not any(failure["operationOutcomes"].values()), "unexpected failed operation")
            rejected.append(op)
            continue
        receipt = payload["nativeResult"]
        issued = receipt["operation"]
        require((issued["origin"], issued["call_id"], issued["request_id"]) ==
                (op["origin"], op["call"], op["request"]), "receipt differs from issued invocation")
        body = receipt["body"]
        if body["status"] == "rejected":
            require(not any(edge["disposition"] == "committed" for unit in body["items"]
                            for edge in unit.get("operations", [])), "partial rejected operation")
            rejected.append(op)
            continue
        require(body["status"] in ("committed", "replied"), "unexpected workbench outcome")
        for unit in body["items"]:
            span = unit["span"]
            lines = source.splitlines()[span["startLine"] - 1:span["endLine"]]
            for edge in unit.get("operations", []):
                if edge["disposition"] != "committed":
                    continue
                if edge["effect"] == "reply":
                    require(body["status"] == "replied" and unit.get("terminalTransfer") == "replyAccepted",
                            "reply lacks terminal acceptance")
                key = effect_id(edge["id"])
                matched.append((edge["effect"], [line.strip() for line in lines],
                                {"operation": op, "effect": edge["id"]}, pages.get(key, [])))
        # The value-transform and grant declarations can occupy effect-free units.
        matched.append(("source", [line.strip() for line in source.splitlines()], None, []))
    return matched, assignments, rejected


def same_statement(actual, expected):
    def normalize(line):
        return " ".join(line.strip().split())
    return normalize(actual) == normalize(expected)


def observed(events, effect, expression, expected=None):
    matches = []
    for kind, lines, receipt, pages in events:
        if kind == effect and any(same_statement(line, expression) for line in lines):
            if expected is not None:
                require(len(pages) == 1, f"missing or ambiguous display for {expression}")
                if " ".join(pages[0].split()) != " ".join(expected.split()):
                    raise AssertionError(f"{expression} displayed {pages[0]!r}, expected {expected!r}")
            matches.append(receipt)
    require(bool(matches), f"missing committed {effect} for {expression}")
    return matches


def verify(root: Path, run_id: str) -> dict:
    snapshot = Snapshot(root, run_id)
    actors = snapshot.read("result-actors.json")
    snapshot.expect_actors(actors)
    parent, = [a for a in actors if a["parent"] is None]
    relay, = [a for a in actors if a["parent"] == parent["identity"]]
    leaf, = [a for a in actors if a["parent"] == relay["identity"]]
    require(len(actors) == 3, "unexpected actors in nested graph")
    parent_events, _, parent_rejections = evidence(snapshot, "result", parent)
    relay_events, relay_assignments, relay_rejections = evidence(snapshot, "result", relay)
    leaf_events, leaf_assignments, leaf_rejections = evidence(snapshot, "result", leaf)
    require([sum(e[0] == "startActor" for e in events) for events in
             (parent_events, relay_events, leaf_events)] == [1, 1, 0], "incorrect spawn ownership")
    for events, argument, options in (
        (parent_events, "childGuidance", "childOptions"), (relay_events, "leafGuidance", "leafOptions")
    ):
        require(any(kind == "startActor" and any(
            f"spawnSubagent (FreshCtx {argument}) SameDir {options}" in line for line in lines)
            for kind, lines, _, _ in events), "missing native fresh child spawn")
    require(any(kind == "source" and any(
        line.startswith("let childOptions") and "SpawnAgent DeepSeek" in line and
        "allowSpawnAgent currentModel" in line for line in lines)
        for kind, lines, _, _ in parent_events), "missing relay spawn grant")

    def link(events, assignments, target, typ, handle, request_source, await_source):
        assignment, = assignments
        request = int(assignment.splitlines()[0].split()[1])
        require(request > 0 and f"sessionInput :: {typ}" in assignment, "wrong typed assignment")
        number = target["outputOrigin"]["nativeActor"]
        inc = target["identity"]["incarnation"]
        text = f"Request {{ request = RequestId {request}, actor = AgentRef ({number},{inc}) }}"
        return {"request": request, "target": target["identity"],
                "display": observed(events, "display", f"display (show {handle})", text),
                "issued": observed(events, "request", request_source),
                "await": observed(events, "awaitWatch", await_source)}

    parent_link = link(parent_events, relay_assignments, relay, "Seed", "middleReq",
                       "Right middleReq <- request @Trial.Relay middleActor (Trial.Seed 3 5 7) defaultRequestOptions",
                       "Right outcome <- await (result middleReq)")
    child_link = link(relay_events, leaf_assignments, leaf, "LeafJob", "leafReq",
                      "Right leafReq <- request @Trial.LeafResult leafActor (Trial.job (sessionInput :: Trial.Seed)) defaultRequestOptions",
                      "Right leafAnswer <- await (result leafReq)")
    require(parent_link["request"] != child_link["request"], "assigned requests alias")

    def response(events, binding, typ):
        matches = [receipt for effect, lines, receipt, _ in events if effect == "reply" and
                   any(line in (f"respond {binding}", f"respond ({binding} :: Trial.{typ})") for line in lines)]
        require(len(matches) == 1, "missing typed terminal reply")
        return matches[0]

    a, b, c = 3, 5, 7
    x, y = a + b, b * c
    product, difference = x * y, y - x
    first, second = product + a, difference * c
    leaf_value = f"LeafResult {product} {difference}"
    relay_value = f"Relay {first} {second}"
    observed(leaf_events, "source", "let outcome = Trial.evaluateJob (sessionInput :: Trial.LeafJob)")
    observed(relay_events, "source", "let relayed = Trial.relay (sessionInput :: Trial.Seed) leafAnswer")
    results = [
        observed(leaf_events, "display", "display (show outcome)", leaf_value),
        observed(relay_events, "display", "display (show leafAnswer)", leaf_value),
        observed(relay_events, "display", "display (show relayed)", relay_value),
        observed(parent_events, "display", "display (show outcome)", relay_value),
        observed(parent_events, "display", "display (Trial.consume outcome)", str(first * 3 + second)),
    ]
    final = snapshot.read("cleanup-actors.json")
    snapshot.expect_actors(final)
    require(len(final) == len(actors) and all(any(
        end["identity"] == start["identity"] and end["parent"] == start["parent"] and
        (end["lifecycle"] == "retired") == (start["parent"] is not None) for end in final)
        for start in actors), "cleanup changed actor identities or left a descendant active")
    final_events, _, _ = evidence(snapshot, "cleanup", parent)
    cleanup = [
        observed(relay_events, "stopAgent", "retirement <- stopAgent leafActor"),
        observed(relay_events, "display", "display (show retirement)", "StoppedNow"),
        observed(final_events, "stopAgent", "stoppedMiddle <- stopAgent middleActor"),
        observed(final_events, "display", "display (show stoppedMiddle)", "StoppedNow"),
    ]
    return {"run": run_id, "root": parent["identity"], "requests": [parent_link, child_link],
            "replies": [response(leaf_events, "outcome", "LeafResult"),
                        response(relay_events, "relayed", "Relay")],
            "outputs": [leaf_value, relay_value, first * 3 + second], "displays": results,
            "cleanup": cleanup, "rejectedAttempts": parent_rejections + relay_rejections + leaf_rejections}
