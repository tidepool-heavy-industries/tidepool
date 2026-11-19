"""A fresh fork receives and wraps parent notebook constructors."""
import json
from pathlib import Path
import re
import subprocess

from ..common import Client, Snapshot, wait_until

child_cell = """data FreshChildNominal = FreshChildNominal FreshParentInput
freshChildValue <- pure (FreshChildNominal sessionInput)
display (case freshChildValue of FreshChildNominal (FreshParentInput n) -> n + 1)"""
reply = 'respond (case sessionInput of FreshParentInput n -> FreshParentReply (n + 1))'
child_prompt = "Use EXACTLY these two successive Haskell cells after receiving the typed request. Use the real inherited constructors and only declare FreshChildNominal. First cell:\n" + child_cell + "\nSecond cell:\n" + reply + "\nUse compiler diagnostics to repair an unpublished statement and continue from committed bindings. Do not redefine parent types, hardcode an answer, or replay a completed effect."
declarations = """data FreshParentInput = FreshParentInput Int deriving Show
data FreshParentReply = FreshParentReply Int deriving Show"""
setup = """import qualified Tidepool.Agent.Contract as A
import Tidepool.Effects.Core (Console)
import Tidepool.Actors.Exomonad
let guidance = """ + json.dumps(child_prompt) + """
Right freshAgent <- spawnSubagent (FreshCtx guidance) (ForkWorktree currentCheckout) ((defaultSpawnOptions currentModel (A.defaultWorkbenchSpec @'[Replies, Console])) { spawnLabel = Just "fresh-selected-child", spawnInstructions = Just guidance, spawnLifetime = ActorOwned })
display ("CHILD_CREATED" :: Text)"""
request = """Right freshSelectedChild <- request @FreshParentReply freshAgent (FreshParentInput 41) (defaultRequestOptions { requestLabel = Just "fresh-selected-child" })
display (show freshSelectedChild)"""
observe = """Right completed <- await (result freshSelectedChild)
display (case completed of FreshParentReply n -> n)"""
retire = """outcome <- stopAgent freshAgent
display (show outcome)"""


def _calls(rows, identity):
    sources = {}
    for row in rows:
        item = row.get("item") or {}
        if item.get("type") == "function_call" and item["name"] in ("haskell", "haskell_sync"):
            sources[item["call_id"]] = (json.loads(item["arguments"])["source"], row["tool"]["operation"])
        if item.get("type") != "function_call_output" or item["call_id"] not in sources:
            continue
        source, op = sources[item["call_id"]]
        payload = json.loads(item["output"])
        native = payload.get("nativeResult") or payload["result"]["nativeResult"]
        issued = native["operation"]
        if (op["origin"] != issued["origin"] or op["request"] != issued["request_id"]
                or op["call"] != issued["call_id"] or op["call"] != item["call_id"]
                or any(op["origin"].get(k) != v for k, v in identity.items())):
            raise ValueError("declaration tool invocation and settlement differ")
        if native["body"].get("status") in ("committed", "replied"):
            yield source, op, native["body"]


def _compact(source):
    return " ".join(source.split())


def _effect_id(effect):
    return effect["execution"], int(effect["inputUnitIndex"]), int(effect["effectOrdinal"])


def _witness(calls, pages, source_fragment, effect, expected=None):
    for source, operation, body in calls:
        for item in body["items"]:
            span = item["span"]
            block = " ".join(source.splitlines()[span["startLine"] - 1:span["endLine"]])
            if _compact(source_fragment) not in _compact(block):
                continue
            for edge in item.get("operations", []):
                if edge["disposition"] != "committed" or edge["effect"] != effect:
                    continue
                if effect == "reply" and item.get("terminalTransfer") != "replyAccepted":
                    continue
                if expected is not None:
                    value, = (r["emission"]["page"]["text"] for r in pages
                              if _effect_id(r["emission"]["execution"]) == _effect_id(edge["id"]))
                    if value != expected:
                        raise AssertionError(f"declaration {effect}: observed {value!r}, expected {expected!r}")
                return {"operation": operation, "effect": edge}
    raise ValueError(f"missing committed {effect} for {source_fragment!r}")


def verify(root: Path, run_id: str) -> dict:
    snapshot = Snapshot(root, run_id)
    actors = snapshot.read("observed-actors.json")
    parent, = (a for a in actors if a["parent"] is None)
    child, = (a for a in actors if a["parent"] == parent["identity"])
    admitted = snapshot.read("before-request-actors.json")
    if len(actors) != 2 or {a["identity"]["actor"] for a in admitted} != {
            parent["identity"]["actor"], child["identity"]["actor"]}:
        raise ValueError("unexpected fresh child graph")
    parent_key = parent["identity"]["actor"].replace("/", "_")
    child_key = child["identity"]["actor"].replace("/", "_")

    def assignments(rows):
        return [item["content"] for row in rows if (item := row.get("item") or {}).get("role") == "user"
                and isinstance(item.get("content"), str) and re.match(r"Request \d+\n", item["content"])]

    if assignments(snapshot.read(f"before-request-chat{child_key}.json")):
        raise ValueError("child already received an assignment before the issued request")
    directories = snapshot.read("worktrees.json")
    workspace = snapshot.read("init.json")["result"]["value"]["workspace"]
    if len(set(directories)) != 2 or workspace not in directories:
        raise ValueError("missing distinct checkout for the fresh child")

    parent_chat = snapshot.read(f"observed-chat{parent_key}.json")
    child_chat = snapshot.read(f"observed-chat{child_key}.json")
    parent_calls = list(_calls(parent_chat, parent["identity"]))
    child_calls = list(_calls(child_chat, child["identity"]))
    for calls, fragments in ((parent_calls, [*declarations.splitlines(), "FreshCtx guidance",
                                              "ForkWorktree currentCheckout", observe.splitlines()[0]]),
                             (child_calls, child_cell.splitlines()[:2])):
        sources = [_compact(source) for source, _, _ in calls]
        if any(not any(_compact(fragment) in source for source in sources) for fragment in fragments):
            raise ValueError("missing committed type declaration, binding, fork, or await")
    assignment, = assignments(child_chat)
    if "sessionInput :: FreshParentInput" not in assignment:
        raise ValueError("destination assignment has another type")
    request_id = int(assignment.splitlines()[0].split()[1])
    handle = (f"Request {{ request = RequestId {request_id}, actor = AgentRef "
              f"({child['outputOrigin']['nativeActor']},{child['identity']['incarnation']}) }}")
    parent_pages = snapshot.read(f"observed-output{parent_key}.json")
    child_pages = snapshot.read(f"observed-output{child_key}.json")
    cleanup = snapshot.read("cleanup-actors.json")
    if not any(a["identity"] == child["identity"] and a["lifecycle"] == "retired" for a in cleanup):
        raise ValueError("fresh child did not retire")
    cleanup_calls = list(_calls(snapshot.read(f"cleanup-chat{parent_key}.json"), parent["identity"]))
    cleanup_pages = snapshot.read(f"cleanup-output{parent_key}.json")
    return {
        "run": run_id, "root": parent["identity"], "child": child["identity"], "request": request_id,
        "issued": _witness(parent_calls, parent_pages, "request @FreshParentReply freshAgent (FreshParentInput 41)", "request"),
        "handle": _witness(parent_calls, parent_pages, "display (show freshSelectedChild)", "display", handle),
        "childProcessing": _witness(child_calls, child_pages, child_cell.splitlines()[-1], "display", "42"),
        "childReply": _witness(child_calls, child_pages, reply, "reply"),
        "parentConsumed": _witness(parent_calls, parent_pages, observe.splitlines()[-1], "display", "42"),
        "retired": _witness(cleanup_calls, cleanup_pages, retire.splitlines()[-1], "display", "StoppedNow"),
    }


def run(root: Path):
    client = Client(root)
    snapshot = Snapshot(root, client.run_id)
    workspace = Path(root) / "workspace"
    if any("FreshParent" in file.read_text() for file in (workspace / ".exomonad").rglob("*.hs")):
        raise ValueError("parent types must originate in the running notebook")

    def send(label, cell):
        client.command(label, client.root(), "input", text=(
            "Execute the following Haskell notebook cell. Use compiler diagnostics to repair "
            "unpublished statements and proceed from issued bindings. Preserve the typed data "
            "flow and never replay a completed effect. Finish after this cell settles.\n" + cell))

    def settled(marker):
        actor = client.root()
        pages = [v["emission"]["page"]["text"] for v in client.outputs(actor)]
        return not actor.get("activeRound") and pages[-1:] == [marker]

    def declarations_accepted():
        actor = client.root()
        if actor.get("activeRound"):
            return False
        sources = [_compact(source) for source, _, _ in _calls(client.chat(actor), actor["identity"])]
        return all(any(line in source for source in sources) for line in declarations.splitlines())

    try:
        send("declarations", declarations)
        wait_until("parent notebook declares both types", declarations_accepted)
        send("spawn", setup)
        wait_until("fresh fork creation", lambda: settled("CHILD_CREATED"))
        snapshot.capture(client, "before-request-")
        trees = subprocess.check_output(["git", "worktree", "list", "--porcelain"], cwd=workspace, text=True)
        snapshot.store("worktrees.json", [line[9:] for line in trees.splitlines() if line.startswith("worktree ")])
        send("request", request + "\n" + observe)
        wait_until("typed answer in parent", lambda: settled("42"))
        snapshot.capture(client, "observed-")
    finally:
        actors = snapshot.capture(client, "pre-cleanup-")
        if len(actors) == 2 and not client.root().get("activeRound"):
            send("retire", retire)
            wait_until("fresh child retirement", lambda: settled("StoppedNow"), seconds=240)
            snapshot.capture(client, "cleanup-")
    return verify(root, client.run_id)
