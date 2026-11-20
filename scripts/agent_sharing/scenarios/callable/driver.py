"""Pass an actual effectful function between actors, forget its request, then call it."""
import json
import subprocess
from pathlib import Path

from ..chat import check_preceding_head, haskell_source
from ..common import Client, Snapshot, typed_assignment, wait_until
from ..display import published_display
from ..stages import command_rows, committed_stage, matching_statement
from . import prompts


PENDING = 'case initial of { ResponsePending _ -> display ("CALLABLE_PENDING" :: Text) >> pure (); ResponseStarting _ -> display ("CALLABLE_STARTING" :: Text) >> pure (); _ -> error "expected pending" }'
READY = 'case observed of { ResponseReady _ -> display ("CALLABLE_READY" :: Text) >> pure (); _ -> error "not ready" }'
SAVE = 'let saved = case observed of { ResponseReady answer -> responseValue answer; _ -> error "expected ready callable" }'
FORGOTTEN = 'case forgotten of { ResponseForgotten -> display ("CALLABLE_FORGOTTEN" :: Text) >> pure (); _ -> error "expected ResponseForgotten" }'
DIRECTORY = 'let actualDirectory = case Cmd.stdout completed of { Right path -> CallableText.strip path; Left _ -> error "receiver command output unavailable" }'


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

    def send(label, instructions):
        ack = client.command(label, client.root(), "input", text=instructions + "\n" + prompts.recovery)
        return ack["command_id"]

    def stage(label, command_id, expression, effect):
        def observed():
            operation = committed_stage(client, command_id, expression, effect)
            if operation:
                return operation
            rows = command_rows(client, command_id)
            if rows:
                last = rows[-1].get("item") or {}
                if last.get("role") == "assistant" and last.get("status") == "completed":
                    # Refetch once because a round can settle between the two observations.
                    operation = committed_stage(client, command_id, expression, effect)
                    if not operation:
                        raise ValueError(f"{label} finished without its required notebook operation")
                    return operation
            return None
        return wait(label, observed)

    def capture(label):
        evidence.capture(client, label + "-")
        return evidence.read(label + "-actors.json")

    producer_command = send("producer", prompts.producer_prompt)
    stage("producer", producer_command, "display (show worker)", "display")
    gate = workspace / ".exomonad/.callable-producer-cwd"
    wait("producer-working-directory", gate.is_file)
    require(gate.read_text().strip() == str(workspace), "producer started in wrong directory")
    actors = capture("producer")
    owner, = [actor for actor in actors if actor["parent"] is None]
    producer, = [actor for actor in actors if actor["parent"] == owner["identity"]]
    evidence.store("producer-identity.json", producer["identity"])
    observer_command = send("observer", prompts.observer_prompt)

    def observer_pending():
        for actor in client.actors():
            if actor["parent"] != owner["identity"] or actor["identity"] == producer["identity"]:
                continue
            rows = client.chat(actor)
            output = client.outputs(actor)
            history = Transcript(actor, rows, output)
            if not history.effects("pollResponse"):
                continue
            if any(row["emission"]["page"]["text"] == "CALLABLE_PENDING" for row in history.pages.values()):
                # The fork owns these effects. Its native poll can settle while
                # the distinct producer is held at the gate.
                history.witness(PENDING, "display", displayed="CALLABLE_PENDING")
                history.witness("initial <- pollResponse worker", "pollResponse")
                return actor
            if history.effects("reply"):
                raise AssertionError("observer replied before reporting its pending request")
        return None

    observer = wait("pending", observer_pending)
    evidence.store("observer-identity.json", observer["identity"])
    capture("pending")
    with (workspace / ".exomonad/.callable-release").open("x") as release:
        release.write("poll observed\n")
    stage("extracted", observer_command, "display extractedAck", "display")
    capture("extracted")
    forget_command = send("forget", prompts.forget_prompt)
    stage("forgotten", forget_command, "forgotten <- forgetResponse worker", "forgetResponse")
    capture("forgotten")
    out = subprocess.check_output(
        ["git", "worktree", "list", "--porcelain", "-z"], cwd=workspace
    )
    paths = [v.removeprefix(b"worktree ").decode() for v in out.split(b"\0") if v.startswith(b"worktree ")]
    evidence.store("worktrees-before-invoke.json", paths)
    invoke_command = send("invoke", prompts.invoke_prompt)
    stage("invoked", invoke_command, "display receiverDirectory", "display")
    capture("invoked")
    cleanup_command = send("cleanup", prompts.cleanup_prompt)
    stage("cleanup", cleanup_command, "display (show stops)", "display")
    capture("cleanup")


def operation_id(edge):
    return edge["execution"], int(edge["inputUnitIndex"]), int(edge["effectOrdinal"])


class Transcript:
    @classmethod
    def from_snapshot(cls, snapshot, phase, actor):
        key = actor["identity"]["actor"].replace("/", "_")
        return cls(actor, snapshot.read(f"{phase}-chat{key}.json"), snapshot.read(f"{phase}-output{key}.json"))

    def __init__(self, actor, rows, outputs):
        self.rows = rows
        self.calls = []
        self.assignment_data = {}
        self.call_assignments = {}
        current = None
        starts = {}
        for row in self.rows:
            item = row.get("item") or {}
            if item.get("role") == "user":
                current = None
                typed = typed_assignment(row, actor["identity"])
                if typed is not None:
                    number, typ = typed
                    require(number not in self.assignment_data, "duplicate native assignment")
                    # Header and type are validated by the native-input matcher.
                    body = item["content"].split("\n\n", 2)[2]
                    payload = body.split("\n", 1)[0]
                    self.assignment_data[number] = (typ, payload)
                    current = number
            op = (row.get("tool") or {}).get("operation")
            if not op or any(op["origin"].get(k) != v for k, v in actor["identity"].items()):
                continue  # ForkCtx includes inherited parent calls.
            cid = item.get("call_id")
            if item.get("type") == "function_call" and item.get("name") in ("haskell", "haskell_sync"):
                starts[cid] = (haskell_source(item), op, current)
            if item.get("type") != "function_call_output" or cid not in starts:
                continue
            source, start, started_in = starts.pop(cid)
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
            if started_in is not None and started_in == current:
                self.call_assignments[(op["request"], cid)] = current
            if body["status"] == "replied":
                current = None

        self.origin = actor["outputOrigin"]
        self.pages = {}
        for row in outputs:
            emission = row["emission"]
            require(emission["origin"] == actor["outputOrigin"], "wrong actor output origin")
            if emission["execution"].get("kind") == "notebook":
                key = operation_id(emission["execution"])
                require(key not in self.pages, "duplicate stored callable display effect")
                self.pages[key] = row

    def witness(self, fragment, effect, *, displayed=None, binding=None, assignment=None, display_sequence=False):
        observed = []
        for source, op, body in self.calls:
            if assignment is not None and self.call_assignments.get((op["request"], op["call"])) != assignment:
                continue
            for part in body["items"]:
                if not matching_statement(source, part, fragment):
                    continue
                if binding and binding not in body["publication"]["bindings"]:
                    continue
                for edge in part.get("operations", []):
                    if edge["disposition"] != "committed" or edge["effect"] != effect:
                        continue
                    if effect == "reply" and part.get("terminalTransfer") != "replyAccepted":
                        continue
                    value = None
                    if displayed is not None:
                        row = self.pages.get(operation_id(edge["id"]))
                        if row is None:
                            continue
                        value = published_display(edge, row, self.origin)
                    if value is not None:
                        observed.append(value)
                    if displayed is None or value == displayed:
                        if display_sequence:
                            require(displayed is not None, "sequence requires a witnessed display")
                            return int(row["reference"]["sequence"])
                        return op
        if observed:
            raise AssertionError(f"{fragment!r} displayed {observed!r}, expected {displayed!r}")
        raise ValueError(f"Missing {effect} for {fragment!r}, display={displayed!r}")

    def bound(self, name, expression):
        publications = [(source, unit) for source, _, body in self.calls for unit in body["items"]
                        if name in unit.get("installedBindings", ())]
        require(len(publications) == 1 and matching_statement(*publications[0], expression),
                f"{name} must have one matching published definition")

    def effects(self, name):
        return [edge for _, _, body in self.calls for part in body["items"]
                for edge in part.get("operations", []) if edge["effect"] == name
                and edge["disposition"] == "committed"]

    def assignments(self):
        return self.assignment_data

    def invocation_sequence(self, operation):
        row, = (row for row in self.rows if (row.get("item") or {}).get("type") == "function_call"
                and (row.get("tool") or {}).get("operation") == operation)
        return int(row["sequence"])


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

    issued = Transcript.from_snapshot(snapshot, "producer", root_actor)
    pending = Transcript.from_snapshot(snapshot, "pending", observer)
    require(not Transcript.from_snapshot(snapshot, "pending", producer).effects("reply"), "producer replied before gate release")
    produced = Transcript.from_snapshot(snapshot, "invoked", producer)
    assignments = produced.assignments()
    request, = assignments.keys()
    require(assignments[request] == ("()", "()"), "wrong producer assignment")
    handle = f"Request {{ request = RequestId {request}, actor = AgentRef ({producer['outputOrigin']['nativeActor']},{producer_id['incarnation']}) }}"
    issued.witness('Right worker <- request @Trial.CommandAction workerAgent () (defaultRequestOptions { requestLabel = Just "producer" })', "request", binding="worker")
    issued.witness("display (show worker)", "display", displayed=handle)
    # Display is visible while its cell can still be running. The later settled
    # receipt must identify the exact effects already seen before gate release.
    settled_pending = Transcript.from_snapshot(snapshot, "extracted", observer)
    settled_pending.pages = pending.pages
    settled_pending.witness("display (show worker)", "display", displayed=handle)
    settled_pending.witness("initial <- pollResponse worker", "pollResponse", binding="initial")
    pending_at = settled_pending.witness(PENDING, "display", displayed="CALLABLE_PENDING", display_sequence=True)
    producer_reply = produced.witness(r'respond ((\() -> Cmd.start (Cmd.argv ["pwd"])) :: Trial.CommandAction)', "reply", assignment=request)
    pending_producer, = (a for a in phases["pending"] if a["identity"] == producer_id)
    check_preceding_head(snapshot.store_path, pending_producer["modelHeadRequest"], producer_reply["request"])
    require(pending_at < produced.invocation_sequence(producer_reply), "producer issued its reply before the pending display")

    extracted = Transcript.from_snapshot(snapshot, "extracted", observer)
    extract_request, = (number for number, value in extracted.assignments().items() if value == ("Text", "EXTRACT"))
    ready_poll = extracted.witness("observed <- pollResponse worker", "pollResponse", binding="observed", assignment=extract_request)
    extracted.bound("saved", SAVE)
    extracted.witness(READY, "display", displayed="CALLABLE_READY")
    extracted.witness('respond ("EXTRACTED" :: Text)', "reply", assignment=extract_request)
    Transcript.from_snapshot(snapshot, "extracted", root_actor).witness("display extractedAck", "display", displayed="EXTRACTED")
    before_invoke = Transcript.from_snapshot(snapshot, "forgotten", observer)
    require(not before_invoke.effects("command start"), "execution before forget")
    forgotten = Transcript.from_snapshot(snapshot, "forgotten", root_actor)
    forgotten_op = forgotten.witness("forgotten <- forgetResponse worker", "forgetResponse")
    forgotten_at = forgotten.witness(FORGOTTEN, "display", displayed="CALLABLE_FORGOTTEN", display_sequence=True)

    receiver = Transcript.from_snapshot(snapshot, "invoked", observer)
    roles = {payload: number for number, (typ, payload) in receiver.assignments().items() if typ == "Text"}
    require(set(roles) == {"EXTRACT", "INVOKE"} and len(receiver.assignments()) == 2
            and len({request, *roles.values()}) == 3, "observer assignments mismatch")
    require(set(extracted.assignments()) == {roles["EXTRACT"]} and
            roles["INVOKE"] not in before_invoke.assignments(),
            "observer invocation overlaps owner release")
    executed = receiver.witness("createdJob <- saved ()", "command start", binding="createdJob", assignment=roles["INVOKE"])
    invoke_input, = (row for row in receiver.rows if typed_assignment(row, observer_id) == (roles["INVOKE"], "Text"))
    forgotten_observer, = (a for a in phases["forgotten"] if a["identity"] == observer_id)
    check_preceding_head(snapshot.store_path, forgotten_observer["modelHeadRequest"], invoke_input["requestId"])
    require(forgotten_at < int(invoke_input["sequence"]) < receiver.invocation_sequence(executed),
            "observer invocation was not issued after the owner's forget")
    require(len(receiver.effects("command start")) == 1, "receiver started more than one command")
    receiver.witness("completed <- Cmd.quiet (Cmd.await createdJob)", "command job", binding="completed")
    receiver.bound("actualDirectory", DIRECTORY)
    receiver.bound("saved", SAVE)
    receiver.bound("createdJob", "createdJob <- saved ()")
    receiver.witness("respond actualDirectory", "reply", assignment=roles["INVOKE"])
    worktrees = snapshot.read("worktrees-before-invoke.json")
    destination, = [path for path in worktrees if path != workspace_path]
    require(worktrees.count(workspace_path) == 1 and
            (Path(root) / "workspace/.exomonad/.callable-producer-cwd").read_text().strip() == workspace_path,
            "producer working directory differs from admitted workspace")
    receiver.witness("display actualDirectory", "display", displayed=destination)
    owner = Transcript.from_snapshot(snapshot, "invoked", root_actor)
    owner.witness('Right seed <- checkpoint currentModel "captured outstanding worker handle"',
                  "capture context checkpoint", binding="seed")
    owner.witness("Right observerAgent <- spawnSubagent (ForkCtx seed) (ForkWorktree currentCheckout) observerOptions",
                  "startActor", binding="observerAgent")
    for label, binding in (("EXTRACT", "firstObservation"), ("INVOKE", "secondObservation")):
        owner.witness(f'Right {binding} <- request @Text observerAgent ("{label}" :: Text) defaultRequestOptions',
                      "request", binding=binding)
    owner.bound("extractedAck", "Right extractedAck <- await (result firstObservation)")
    owner.bound("receiverDirectory", "Right receiverDirectory <- await (result secondObservation)")
    owner.witness("display receiverDirectory", "display", displayed=destination)
    stopped = Transcript.from_snapshot(snapshot, "cleanup", root_actor)
    stopped.witness("Right () <- releaseCheckpoint seed", "release context checkpoint")
    stopped.witness("stops <- mapM stopAgent [workerAgent,observerAgent]", "stopAgent")
    stopped.witness("display (show stops)", "display", displayed="[StoppedNow,StoppedNow]")
    require(len(stopped.effects("stopAgent")) == 2 and all(
        a["lifecycle"] == "retired" for a in phases["cleanup"] if a["parent"] is not None
    ), "missing helper retirement")
    return dict(run=run_id, root=root_actor["identity"], producer=producer_id, observer=observer_id,
                producerRequest=request, observerAssignments=roles, handle=handle, producerDirectory=workspace_path,
                receiverDirectory=destination, producerReply=producer_reply, extracted=ready_poll,
                forgotten=forgotten_op, invoked=executed)
