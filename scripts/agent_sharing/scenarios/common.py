"""Run-bound client and evidence capture for production Persona scenarios."""
import base64
from contextlib import closing
import hashlib
import json
from pathlib import Path
import re
import secrets
import socket
import sqlite3
import struct
import time
from urllib.parse import urlencode
from urllib.request import Request, build_opener, ProxyHandler
import uuid

from ..autonomy import record_driver_form, record_driver_input
from ..evidence import unique_object
from ..identity import actor_output_origin


def typed_assignment(row, identity):
    """Return a typed request only when the native session activation issued this input."""
    item = row.get("item") or {}
    origin = row.get("inputOperation") or {}
    if item.get("role") != "user" or origin.get("target") != identity:
        return None
    issued = re.fullmatch(r"session:([1-9]\d*):[1-9]\d*", str(origin.get("operationId")))
    if issued is None:
        return None
    content = item.get("content")
    header = r"Request (\d+)\n\nAssignment \(available as `sessionInput :: ([^`]+)`\)"
    match = re.match(header, content) if isinstance(content, str) else None
    if not match or issued[1] != match[1] or not re.fullmatch("[1-9][0-9]*", str(origin.get("envelopeId"))):
        raise ValueError("native session admission and typed assignment disagree")
    return int(issued[1]), match[2]


def wait_until(label, predicate, seconds=780):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(3)
    raise TimeoutError(f"Timed out waiting for {label}")


def _started(root):
    admission = json.loads((root / "init.json").read_text())["result"]["value"]
    if admission["kind"] != "started":
        raise ValueError("expected a successful host admission")
    return admission


def same_settled_output(observed, stored):
    if observed == stored:
        return True
    if stored.get("output_format") != "native_receipt_v1":
        return False
    # Browser exports may reformat the nested JSON document. Compare its typed
    # value; Python equality alone would equate booleans and numeric identifiers.
    def canonical(item):
        payload = json.loads(item["output"], object_pairs_hook=unique_object)
        return json.dumps({**item, "output": payload}, sort_keys=True)
    return canonical(observed) == canonical(stored)


class Snapshot:
    def __init__(self, root: Path, run_id: str):
        self.root = Path(root)
        admission = _started(self.root)
        if admission["run_id"] != run_id or str(uuid.UUID(run_id)) != run_id:
            raise ValueError("snapshot run differs from the selected host admission")
        self.run_id = run_id
        self.store_path = Path(admission["run_root"]) / "harness/store.sqlite"

    def check_chat_outputs(self, rows):
        outputs = [row for row in rows if (row.get("item") or {}).get("type")
                   in ("function_call_output", "custom_tool_call_output")]
        if not outputs:
            return
        # Each claim names the native output actually settled for the original call.
        # A reply from another execution can carry the very same unit index and ordinal.
        sql = """
            SELECT DISTINCT c.origin, c.output_hash, i.json
            FROM claims c JOIN requests r ON r.id = c.origin_request_id
            LEFT JOIN items i ON i.hash = c.output_hash
            WHERE r.embedded_run = ? AND c.origin_request_id = ? AND c.call_id = ?
              AND c.state = 'settled'
        """
        self.store_path.stat()
        try:
            with closing(sqlite3.connect(self.store_path.as_uri() + "?mode=ro", uri=True)) as connection:
                for row in outputs:
                    item, operation = row["item"], row["tool"]["operation"]
                    if operation["origin"]["run"] != self.run_id or operation["call"] != item["call_id"]:
                        raise ValueError("chat output differs from its original call")
                    claims = connection.execute(sql, (self.run_id, operation["request"], operation["call"]))
                    issued = [(digest, data) for owner, digest, data in claims if json.loads(owner) == operation["origin"]]
                    if (len(issued) != 1 or issued[0][0] != row["hash"] or issued[0][1] is None
                            or not same_settled_output(item, json.loads(issued[0][1]))):
                        raise ValueError("chat output differs from the run-owned settled tool receipt")
        except sqlite3.Error as error:
            raise OSError("could not read the run-owned Harness tool settlements") from error

    def read(self, filename):
        value = json.loads((self.root / filename).read_text())
        # Each projection selects its own model head. Bind pages to that captured
        # actor, including the native actor number used by the display store.
        match = re.fullmatch(r"(.*)(chat|output)(_root.*)\.json", str(filename))
        if match:
            prefix, kind, suffix = match.groups()
            actors = self.read(prefix + "actors.json")
            actor, = (a for a in actors if a["identity"]["actor"].replace("/", "_") == suffix)
            for row in value:
                if kind == "output":
                    if row["emission"]["origin"] != actor["outputOrigin"]:
                        raise ValueError(f"foreign display emission in {filename}")
                elif operation := (row.get("tool") or {}).get("operation"):
                    if operation["origin"]["run"] != self.run_id:
                        raise ValueError(f"foreign tool invocation in {filename}")
        elif str(filename).endswith("actors.json"):
            self.expect_actors(value)
        if (match and match[2] == "chat") or str(filename).endswith("-chat.json"):
            self.check_chat_outputs(value)
        return value

    def store(self, filename, value, exclusive=False):
        with (self.root / filename).open("x" if exclusive else "w") as output:
            json.dump(value, output, indent=2)
            output.write("\n")

    def expect_actors(self, actors):
        identities = set()
        native = set()
        for actor in actors:
            identity, origin = actor["identity"], actor["outputOrigin"]
            key = (identity["actor"], identity["incarnation"])
            number = actor_output_origin(origin, self.run_id, wire=True)
            if (identity["run"] != self.run_id
                    or origin["incarnation"] != identity["incarnation"]
                    or key in identities or number in native):
                raise ValueError("foreign or duplicate actor identity in snapshot")
            identities.add(key)
            native.add(number)
        if sum(a["parent"] is None for a in actors) != 1:
            raise ValueError("expected exactly one actor root")
        for actor in actors:
            parent = actor["parent"]
            if parent and (parent["run"] != self.run_id or
                           (parent["actor"], parent["incarnation"]) not in identities):
                raise ValueError("unknown actor parent in snapshot")
        return actors

    def capture(self, client, prefix):
        actors = self.expect_actors(client.actors())
        self.store(prefix + "actors.json", actors)
        for actor in actors:
            suffix = actor["identity"]["actor"].replace("/", "_") + ".json"
            self.store(prefix + "chat" + suffix, client.chat(actor))
            self.store(prefix + "output" + suffix, client.outputs(actor))
        return actors


class Client:
    """The embedded Harness HTTP API, scoped to a single initialized workspace."""
    def __init__(self, root):
        root = Path(root)
        admission = _started(root)
        if Path(admission["workspace"]).resolve() != (root / "workspace").resolve():
            raise ValueError("live admission points at another workspace")
        self.run_id = admission["run_id"]
        self.snapshot = Snapshot(root, self.run_id)
        trial = json.loads((root / "trial.json").read_text())
        self.port = int(trial["port"])
        self.host = f"127.0.0.1:{self.port}"
        self.origin = "http://" + self.host
        self.http = build_opener(ProxyHandler({}))
        secret = Path(trial["key"]).read_text().strip()
        login = Request(self.origin + "/api/session", data=json.dumps({"secret": secret}).encode(),
                        headers={"Origin": self.origin, "Content-Type": "application/json"})
        with self.http.open(login, timeout=15) as response:
            self.cookie = response.headers["Set-Cookie"].split(";", 1)[0]

    def api(self, path, body=None):
        if body is not None and path in ("actor-form/submit", "actor-form/dismiss"):
            record_driver_form(self.snapshot.root, path, body)
        request = Request(self.origin + "/api/" + path,
                          data=None if body is None else json.dumps(body).encode(),
                          headers={"Cookie": self.cookie, "Origin": self.origin,
                                   "Content-Type": "application/json"})
        with self.http.open(request, timeout=15) as response:
            return json.load(response)

    def actors(self):
        # The first WebSocket message carries the coherent actor projection.
        key = base64.b64encode(secrets.token_bytes(16)).decode()
        expected = base64.b64encode(hashlib.sha1(
            (key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()).decode()
        with socket.create_connection(("127.0.0.1", self.port), timeout=15) as sock:
            upgrade = (f"GET /api/ws HTTP/1.1\r\nHost: {self.host}\r\nUpgrade: websocket\r\n"
                       f"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n"
                       f"Origin: {self.origin}\r\nCookie: {self.cookie}\r\n\r\n")
            sock.sendall(upgrade.encode())
            with sock.makefile("rb") as stream:
                if stream.readline().split()[1:2] != [b"101"]:
                    raise RuntimeError("actor snapshot WebSocket upgrade refused")
                headers = {}
                for line in stream:
                    if line == b"\r\n":
                        break
                    name, value = line.decode().split(":", 1)
                    headers[name.lower()] = value.strip()
                if headers.get("sec-websocket-accept") != expected:
                    raise ValueError("invalid WebSocket upgrade response")
                payload = bytearray()
                while True:
                    flags, length = struct.unpack("BB", stream.read(2))
                    if length & 128 or flags & 15 != (0 if payload else 1):
                        raise ValueError("unexpected initial actor snapshot frame")
                    if length == 126:
                        length, = struct.unpack("!H", stream.read(2))
                    elif length == 127:
                        length, = struct.unpack("!Q", stream.read(8))
                    if len(payload) + length > 8 * 1024 * 1024:
                        raise ValueError("operator actor projection exceeds 8 MiB capture budget")
                    payload.extend(stream.read(length))
                    if flags & 128:
                        break
        return self.snapshot.expect_actors(json.loads(payload)["snapshot"]["actors"])

    def root(self):
        root, = (actor for actor in self.actors() if actor["parent"] is None)
        return root

    def command(self, label, actor, action, **fields):
        if actor["identity"]["run"] != self.run_id:
            raise ValueError("command target belongs to another run")
        body = {"type": "host", "operation_id": str(uuid.uuid4()),
                "command": {"action": action, "target": actor["identity"], **fields}}
        self.snapshot.store(f"intent-{label}.json", body, exclusive=True)
        if action == "input":
            record_driver_input(self.snapshot.root, label, body)
        ack = self.api("commands", body)
        self.snapshot.store(f"ack-{label}.json", ack, exclusive=True)
        return ack

    def _pages(self, actor, endpoint, field, limit):
        origin = actor["outputOrigin"]
        if actor["identity"]["run"] != self.run_id or origin["run"] != self.run_id:
            raise ValueError("foreign operator projection")
        query = dict(run=self.run_id, actor=origin["nativeActor"], incarnation=origin["incarnation"],
                     limit=limit)
        if endpoint == "chat" and actor.get("modelHeadRequest"):
            query["request"] = actor["modelHeadRequest"]
        seen = set()
        rows = []
        while True:
            page = self.api(endpoint + "?" + urlencode(query))
            rows.extend(page[field])
            cursor = page.get("nextAfter")
            if cursor is None:
                return rows
            if cursor in seen:
                raise ValueError("operator pagination repeated a cursor")
            seen.add(cursor)
            query["after"] = cursor

    def chat(self, actor):
        return self._pages(actor, "chat", "entries", 64)

    def outputs(self, actor):
        return self._pages(actor, "actor-output", "outputs", 50)
