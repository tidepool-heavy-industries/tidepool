"""Pass an actual effectful function between actors, forget its request, then call it."""
import json
import re
import subprocess
from pathlib import Path

from ..common import Client, Snapshot, wait_until
from . import prompts


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


def run(root: Path):
    root = Path(root)
    workspace = (root / "workspace").resolve()
    run_id = json.loads((root / "init.json").read_text())["result"]["value"]["run_id"]
    evidence = Snapshot(root, run_id)
    client = Client(root)

    def wait(label, predicate):
        try:
            return wait_until(label, predicate)
        except Exception:
            evidence.capture(client, f"failed-{label}-")
            raise

    def pages(actor):
        return [row["emission"]["page"]["text"] for row in client.outputs(actor)]

    def settled(value):
        actor = client.root()
        return not actor.get("activeRound") and pages(actor)[-1:] == [value]

    def send(label, instructions):
        client.command(label, client.root(), "input", text=instructions + "\n" + prompts.recovery)

    def capture(label):
        evidence.capture(client, label + "-")
        return evidence.read(label + "-actors.json")

    send("producer", prompts.producer_prompt)
    gate = workspace / ".exomonad/.callable-producer-cwd"
    wait("producer", lambda: gate.is_file() and not client.root().get("activeRound"))
    require(gate.read_text().strip() == str(workspace), "producer started in wrong directory")
    actors = capture("producer")
    owner, = [actor for actor in actors if actor["parent"] is None]
    producer, = [actor for actor in actors if actor["parent"] == owner["identity"]]
    evidence.store("producer-identity.json", producer["identity"])
    send("observer", prompts.observer_prompt)

    def observer_pending():
        return next((a for a in client.actors()
                     if a["parent"] == owner["identity"] and a["identity"] != producer["identity"]
                     and "CALLABLE_PENDING" in pages(a)), None)

    observer = wait("pending", observer_pending)
    evidence.store("observer-identity.json", observer["identity"])
    capture("pending")
    with (workspace / ".exomonad/.callable-release").open("x") as release:
        release.write("poll observed\n")
    wait("extracted", lambda: settled("EXTRACTED"))
    capture("extracted")
    send("forget", prompts.forget_prompt)
    wait("forgotten", lambda: settled("CALLABLE_FORGOTTEN"))
    capture("forgotten")
    out = subprocess.check_output(
        ["git", "worktree", "list", "--porcelain", "-z"], cwd=workspace
    )
    paths = [v.removeprefix(b"worktree ").decode() for v in out.split(b"\0") if v.startswith(b"worktree ")]
    destination, = [p for p in paths if p != str(workspace)]
    evidence.store("worktrees-before-invoke.json", paths)
    send("invoke", prompts.invoke_prompt)
    wait("invoked", lambda: settled(destination))
    capture("invoked")
    send("cleanup", prompts.cleanup_prompt)
    wait("cleanup", lambda: settled("[StoppedNow,StoppedNow]"))
    capture("cleanup")


def operation_id(edge):
    return edge["execution"], int(edge["inputUnitIndex"]), int(edge["effectOrdinal"])


class Transcript:
    def __init__(self, snapshot, phase, actor):
        key = actor["identity"]["actor"].replace("/", "_")
        self.rows = snapshot.read(f"{phase}-chat{key}.json")
        self.calls = []
        starts = {}
        for row in self.rows:
            item = row.get("item") or {}
            op = (row.get("tool") or {}).get("operation")
            if not op or any(op["origin"].get(k) != v for k, v in actor["identity"].items()):
                continue  # ForkCtx includes inherited parent calls.
            cid = item.get("call_id")
            if item.get("type") == "function_call" and item.get("name") in ("haskell", "haskell_sync"):
                starts[cid] = (json.loads(item["arguments"])["source"], op)
            if item.get("type") != "function_call_output" or cid not in starts:
                continue
            source, start = starts[cid]
            require(start == op and cid == op["call"], "call did not match its original operation")
            result = json.loads(item["output"])
            native = result.get("nativeResult")
            if native is None:
                failure = result["failure"]
                require(failure["originalOperation"] == op and failure["publication"]["status"] == "notPublished"
                        and not any(n for name, n in failure["operationOutcomes"].items() if name != "rejected"), "unaccounted failed operation")
                continue
            issue = native["operation"]
            require((issue["origin"], issue["request_id"], issue["call_id"]) ==
                    (op["origin"], op["request"], cid), "native receipt identity mismatch")
            body = native["body"]
            if body["status"] == "rejected":
                require(body["publication"]["status"] == "notPublished"
                        and not any(edge["disposition"] == "committed" for item in body["items"]
                                    for edge in item.get("operations", [])),
                        "rejected attempt contains committed effects")
                continue
            require(body["status"] in ("committed", "replied"), "unsettled notebook receipt")
            self.calls.append((source, op, body))

        self.pages = {}
        for row in snapshot.read(f"{phase}-output{key}.json"):
            emission = row["emission"]
            require(emission["origin"] == actor["outputOrigin"], "wrong actor output origin")
            if emission["execution"].get("kind") == "notebook":
                self.pages[operation_id(emission["execution"])] = emission["page"]["text"]

    def witness(self, fragment, effect, *, displayed=None, binding=None):
        observed = []
        for source, op, body in self.calls:
            for part in body["items"]:
                span = part["span"]
                snippet = "\n".join(source.splitlines()[span["startLine"] - 1:span["endLine"]])
                if fragment not in snippet:
                    continue
                if binding and binding not in body["publication"]["bindings"]:
                    continue
                for edge in part.get("operations", []):
                    if edge["disposition"] != "committed" or edge["effect"] != effect:
                        continue
                    if effect == "reply" and part.get("terminalTransfer") != "replyAccepted":
                        continue
                    value = self.pages.get(operation_id(edge["id"])) if displayed is not None else None
                    if value is not None:
                        observed.append(value)
                    if displayed is None or value == displayed:
                        return op
        if observed:
            raise AssertionError(f"{fragment!r} displayed {observed!r}, expected {displayed!r}")
        raise ValueError(f"Missing {effect} for {fragment!r}, display={displayed!r}")

    def effects(self, name):
        return [edge for _, _, body in self.calls for part in body["items"]
                for edge in part.get("operations", []) if edge["effect"] == name
                and edge["disposition"] == "committed"]

    def assignments(self):
        found = {}
        for row in self.rows:
            item = row.get("item") or {}
            if item.get("role") != "user" or not isinstance(item.get("content"), str):
                continue
            match = re.match(r"Request (\d+)\n\nAssignment \(available as `sessionInput :: (.*?)`\):\n\n([^\n]+)", item["content"])
            if match:
                number, typ, payload = match.groups()
                require(int(number) not in found, "duplicate assignment")
                found[int(number)] = (typ, payload)
        return found


def verify(root: Path, run_id: str) -> dict:
    snapshot = Snapshot(root, run_id)
    admission = snapshot.read("init.json")["result"]["value"]
    require(admission["run_id"] == run_id and admission["kind"] == "started", "wrong run")
    workspace_path = admission["workspace"]
    phases = {}
    for phase in ("producer", "pending", "extracted", "forgotten", "invoked", "cleanup"):
        actors = snapshot.read(phase + "-actors.json")
        snapshot.expect_actors(actors)
        phases[phase] = actors

    actors = phases["invoked"]
    root_actor, = [a for a in actors if a["parent"] is None]
    producer_id = snapshot.read("producer-identity.json")
    observer_id = snapshot.read("observer-identity.json")
    producer, = [a for a in actors if a["identity"] == producer_id]
    observer, = [a for a in actors if a["identity"] == observer_id]
    require(len(actors) == 3 and producer != observer and
            producer["parent"] == observer["parent"] == root_actor["identity"], "invalid fork topology")
    for phase, roster in phases.items():
        expected = [root_actor, producer] if phase == "producer" else actors
        require([a["identity"] for a in sorted(roster, key=lambda a: a["identity"]["actor"])] ==
                [a["identity"] for a in sorted(expected, key=lambda a: a["identity"]["actor"])],
                f"{phase} changed actor identity")

    issued = Transcript(snapshot, "producer", root_actor)
    pending = Transcript(snapshot, "pending", observer)
    require(not Transcript(snapshot, "pending", producer).effects("reply"), "producer replied before gate release")
    produced = Transcript(snapshot, "invoked", producer)
    assignments = produced.assignments()
    request, = assignments.keys()
    require(assignments[request] == ("()", "()"), "wrong producer assignment")
    handle = f"Request {{ request = RequestId {request}, actor = AgentRef ({producer['outputOrigin']['nativeActor']},{producer_id['incarnation']}) }}"
    issued.witness("request @Trial.CommandAction workerAgent ()", "request", binding="worker")
    issued.witness("display (show worker)", "display", displayed=handle)
    # Display is visible while its cell can still be running. The later settled
    # receipt must identify the exact effects already seen before gate release.
    settled_pending = Transcript(snapshot, "extracted", observer)
    settled_pending.pages = pending.pages
    settled_pending.witness("display (show worker)", "display", displayed=handle)
    settled_pending.witness("pollResponse worker", "pollResponse", binding="initial")
    settled_pending.witness("ResponsePending", "display", displayed="CALLABLE_PENDING")
    producer_reply = produced.witness('Cmd.start (Cmd.argv ["pwd"])', "reply")

    extracted = Transcript(snapshot, "extracted", observer)
    ready_poll = extracted.witness("pollResponse worker", "pollResponse", binding="observed")
    require(any("saved" in body["publication"]["bindings"] and
                re.search(r"ResponseReady\s+\w+\s*->\s*responseValue\s+\w+", source)
                for source, _, body in extracted.calls), "missing saved Ready callable")
    extracted.witness("ResponseReady", "display", displayed="CALLABLE_READY")
    extracted.witness('respond ("EXTRACTED"', "reply")
    Transcript(snapshot, "extracted", root_actor).witness("display extractedAck", "display", displayed="EXTRACTED")
    require(not Transcript(snapshot, "forgotten", observer).effects("command start"), "execution before forget")
    forgotten = Transcript(snapshot, "forgotten", root_actor)
    forgotten_op = forgotten.witness("forgetResponse worker", "forgetResponse")
    forgotten.witness("ResponseForgotten", "display", displayed="CALLABLE_FORGOTTEN")

    receiver = Transcript(snapshot, "invoked", observer)
    roles = {payload: number for number, (typ, payload) in receiver.assignments().items() if typ == "Text"}
    require(set(roles) == {"EXTRACT", "INVOKE"} and len(receiver.assignments()) == 2
            and len({request, *roles.values()}) == 3, "observer assignments mismatch")
    require(set(extracted.assignments()) == {roles["EXTRACT"]} and
            roles["INVOKE"] not in Transcript(snapshot, "forgotten", observer).assignments(),
            "observer invocation overlaps owner release")
    executed = receiver.witness("createdJob <- saved ()", "command start", binding="createdJob")
    require(len(receiver.effects("command start")) == 1, "receiver started more than one command")
    receiver.witness("Cmd.await createdJob", "command job", binding="completed")
    require(any("Cmd.stdout completed" in source and "actualDirectory" in body["publication"]["bindings"]
                for source, _, body in receiver.calls), "receiver did not extract stdout")
    receiver.witness("respond actualDirectory", "reply")
    worktrees = snapshot.read("worktrees-before-invoke.json")
    destination, = [path for path in worktrees if path != workspace_path]
    require(worktrees.count(workspace_path) == 1 and
            (Path(root) / "workspace/.exomonad/.callable-producer-cwd").read_text().strip() == workspace_path,
            "producer working directory differs from admitted workspace")
    receiver.witness("display actualDirectory", "display", displayed=destination)
    owner = Transcript(snapshot, "invoked", root_actor)
    owner.witness("display receiverDirectory", "display", displayed=destination)
    stopped = Transcript(snapshot, "cleanup", root_actor)
    stopped.witness("releaseCheckpoint seed", "release context checkpoint")
    stopped.witness("mapM stopAgent [workerAgent,observerAgent]", "stopAgent")
    stopped.witness("display (show stops)", "display", displayed="[StoppedNow,StoppedNow]")
    require(len(stopped.effects("stopAgent")) == 2 and all(
        a["lifecycle"] == "retired" for a in phases["cleanup"] if a["parent"] is not None
    ), "missing helper retirement")
    return dict(run=run_id, root=root_actor["identity"], producer=producer_id, observer=observer_id,
                producerRequest=request, observerAssignments=roles, handle=handle, producerDirectory=workspace_path,
                receiverDirectory=destination, producerReply=producer_reply, extracted=ready_poll,
                forgotten=forgotten_op, invoked=executed)
