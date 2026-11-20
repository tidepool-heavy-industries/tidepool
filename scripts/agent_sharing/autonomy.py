"""Reconcile driver submissions with the stopped host's retained command journal."""
import argparse
from contextlib import closing
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
import sqlite3
from uuid import UUID


def _json(path):
    return json.loads(path.read_bytes())


def _digest(command):
    canonical = json.dumps(command, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(canonical.encode()).hexdigest()


def _append(path, value):
    with path.open("a", encoding="utf-8") as journal:
        journal.write(json.dumps(value) + "\n")


def record_driver_input(root, label, body):
    """Called by the scripted submitter before sending the recorded command."""
    _append(root / "driver-inputs.jsonl", {
        "label": label, "operation_id": body["operation_id"], "command_sha256": _digest(body["command"]),
    })


def record_intervention(root, run_id, reason):
    """Record operator assistance outside the normal API, e.g. a manual file edit."""
    if not reason.strip():
        raise ValueError("an intervention needs a reason")
    _admission(root, run_id)
    _append(root / "interventions.jsonl", {
        "run_id": run_id, "reason": reason, "at": datetime.now(timezone.utc).isoformat(),
    })


def _admission(root, run_id):
    admission = _json(root / "init.json")["result"]["value"]
    if admission["kind"] != "started" or admission["run_id"] != run_id or str(UUID(run_id)) != run_id:
        raise ValueError("autonomy evidence belongs to another admission")
    return admission


def _form_counter(value, *, wire: bool) -> int:
    """Harness uses canonical WireU64 strings over HTTP and u64 integers in its store."""
    if wire:
        if type(value) is not str or not re.fullmatch(r"0|[1-9][0-9]{0,19}", value):
            raise ValueError("invalid HTTP form origin counter")
        value = int(value)
    if type(value) is not int or not 0 <= value < 1 << 64:
        raise ValueError("invalid form origin counter")
    return value


def _target(target, run_id):
    if (target.get("run") != run_id or not target["actor"].startswith("/root")
            or not str(target["incarnation"]).isdecimal()):
        raise ValueError("operator input has a foreign or invalid target")


def _database_inputs(database, run_id):
    # Embedded inputs also include internal actor assignments. Only the command
    # issuer identifies submissions admitted through the external operator API.
    sql = """
        SELECT c.operation_id, c.target, c.command, c.state, c.envelope_id,
               i.agent_path, i.incarnation, i.envelope_id, i.item_hash
          FROM embedded_commands c LEFT JOIN embedded_inputs i
            ON i.run_id = c.run_id AND i.operation_id = c.operation_id
         WHERE c.run_id = ? AND c.action = 'input' ORDER BY c.created_at, c.operation_id
    """
    with closing(sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True)) as connection:
        inputs = []
        for op, target, body, state, envelope, path, inc, input_envelope, item_hash in connection.execute(sql, (run_id,)):
            target, command = json.loads(target), json.loads(body)
            _target(target, run_id)
            if command["action"] != "input" or command["target"] != target:
                raise ValueError("operator command differs from its indexed target or action")
            if state == "input_admitted" and (
                    (path, str(inc), input_envelope) != (target["actor"], str(target["incarnation"]), envelope)
                    or item_hash is None or envelope is None):
                raise ValueError("admitted input lacks its matching inbox observation")
            inputs.append(dict(operation_id=op, target=target, state=state,
                               envelope_id=str(envelope) if envelope is not None else None,
                               item_hash=item_hash, command_sha256=_digest(command)))
    return inputs


def record_driver_form(root, path, body):
    operation = {"action": path.split("/")[-1], "origin": body["origin"],
                 "mount": body["mountId"], "operation_id": body["operationId"],
                 "draft_sha256": _digest(body.get("draft"))}
    _append(root / "driver-forms.jsonl", operation)


def _mutations(database, run_id):
    # Unlike regular chat, form writes have their own idempotency owner.
    # Observe submissions/dismissals only; host open/resolve events are internal.
    controls = []
    forms = []
    with closing(sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True)) as connection:
        for op, target, action, state in connection.execute(
                "SELECT operation_id, target, action, state FROM embedded_commands "
                "WHERE run_id=? AND action!='input' ORDER BY created_at, operation_id", (run_id,)):
            target = json.loads(target)
            _target(target, run_id)
            controls.append(dict(operation_id=op, target=target, action=action, state=state))
        for identity, op, payload in connection.execute(
                "SELECT identity, operation_id, payload FROM actor_form_operations ORDER BY identity,operation_id"):
            origin, mount = json.loads(identity)
            if origin["run"] == run_id:
                draft = json.loads(payload)
                forms.append(dict(action="dismiss" if draft is None else "submit", origin=origin,
                                  mount=mount, operation_id=op, draft_sha256=_digest(draft)))
    return controls, forms


def _projection(root, run_id):
    observed = {}
    for path in sorted({*root.glob("*chat_root.json"), *root.glob("*root-chat.json")}):
        for row in _json(path):
            origin = row.get("inputOperation")
            if not origin:
                continue
            target = origin["target"]
            _target(target, run_id)
            if target["actor"] != "/root" or (row.get("item") or {}).get("role") != "user":
                raise ValueError("root chat input observation differs from target or role")
            op = origin["operationId"]
            item = dict(operation_id=op, target=target, envelope_id=str(origin["envelopeId"]), item_hash=row["hash"])
            if observed.setdefault(op, item) != item:
                raise ValueError("conflicting root projections for one operator input")
    return list(observed.values())


def capture(root: Path, run_id: str):
    """Seal portable input evidence once command admission has stopped."""
    root = Path(root)
    admission = _admission(root, run_id)
    stop = _json(root / "stop.json")["result"]["value"]
    if (stop["kind"] != "stopped" or stop["run_id"] != run_id
            or not stop["cleanup"]["host_service_stopped"]):
        raise ValueError("operator command inventory is still mutable")
    database = Path(admission["run_root"]) / "harness/store.sqlite"
    if not database.is_file():
        raise FileNotFoundError(database)
    controls, forms = _mutations(database, run_id)
    result = dict(schema=2, run_id=run_id, controls=controls, forms=forms, inputs=_database_inputs(database, run_id),
                  projection=_projection(root, run_id))
    target = root / "operator-inputs.json"
    if target.exists():
        if _json(target) != result:
            raise ValueError("previously sealed operator inputs differ")
    else:
        with target.open("x") as output:
            json.dump(result, output, indent=2)
            output.write("\n")
    return result


def _unique(rows, run_id):
    result = {}
    for row in rows:
        operation = row["operation_id"]
        _target(row["target"], run_id)
        if operation in result or str(UUID(operation)) != operation:
            raise ValueError("duplicate or invalid operator input UUID")
        result[operation] = row
    return result


def assess(root: Path, run_id: str) -> dict:
    root = Path(root)
    _admission(root, run_id)
    owner = _json(root / "operator-inputs.json")
    if owner["schema"] != 2 or owner["run_id"] != run_id:
        raise ValueError("foreign or unsupported operator input inventory")
    issued = _unique(owner["inputs"], run_id)
    observed = _unique(owner["projection"], run_id)
    for op, row in observed.items():
        if op not in issued:
            raise ValueError("root projection includes an input without an external owner command")
        if any(row[k] != issued[op][k] for k in ("target", "envelope_id", "item_hash")):
            raise ValueError("root chat and owner disagree on the admitted input")
    driver = {}
    for line in (root / "driver-inputs.jsonl").read_text().splitlines():
        submitted = json.loads(line)
        op, label = submitted["operation_id"], submitted["label"]
        if op in driver or not re.fullmatch(r"[\w-]+", label):
            raise ValueError("invalid driver input record")
        intent = _json(root / f"intent-{label}.json")
        ack = _json(root / f"ack-{label}.json")
        if (intent["operation_id"] != op or intent["type"] != "host" or ack["command_id"] != op
                or intent["command"]["action"] != "input" or _digest(intent["command"]) != submitted["command_sha256"]):
            raise ValueError("driver input differs from its recorded intent or acknowledgement")
        if (op not in issued or issued[op]["command_sha256"] != submitted["command_sha256"]
                or issued[op]["target"] != intent["command"]["target"]):
            raise ValueError("driver input lacks its owner-issued command")
        driver[op] = label
    interventions = []
    journal = root / "interventions.jsonl"
    if journal.exists():
        for line in journal.read_text().splitlines():
            event = json.loads(line)
            if event["run_id"] != run_id or not event["reason"].strip():
                raise ValueError("invalid operator intervention journal")
            interventions.append(event)
    additional = sorted(issued.keys() - driver.keys())
    controls = _unique(owner["controls"], run_id)
    if controls.keys() & issued.keys():
        raise ValueError("duplicate operator control/input ID")

    def form_index(rows, *, wire):
        operations = {}
        for row in rows:
            origin = row["origin"]
            if (not isinstance(origin, dict) or set(origin) != {"run", "nativeActor", "incarnation"}
                    or origin["run"] != run_id):
                raise ValueError("foreign or malformed form origin")
            actor = _form_counter(origin["nativeActor"], wire=wire)
            incarnation = _form_counter(origin["incarnation"], wire=wire)
            key = (run_id, actor, incarnation, row["mount"], row["operation_id"])
            if (key in operations or row["action"] not in {"submit", "dismiss"}
                    or not re.fullmatch("[0-9a-f]{64}", row["draft_sha256"])):
                raise ValueError("invalid or duplicate form operation")
            operations[key] = dict(row, origin=dict(run=run_id, nativeActor=actor, incarnation=incarnation))
        return operations

    expected_forms = {}
    form_journal = root / "driver-forms.jsonl"
    if form_journal.exists():
        expected_forms = form_index((json.loads(line) for line in form_journal.read_text().splitlines()), wire=True)
    actual_forms = form_index(owner["forms"], wire=False)
    if any(actual_forms.get(key) != value for key, value in expected_forms.items()):
        raise ValueError("driver form mutation lacks its owner operation")
    other_forms = [value for key, value in actual_forms.items() if key not in expected_forms]
    if additional or interventions or controls or other_forms:
        return dict(status="intervened", driver_inputs=driver, additional_inputs=additional,
                    interventions=interventions, additional_controls=list(controls.values()),
                    additional_forms=other_forms, driver_forms=len(expected_forms), run_id=run_id)
    if not driver:
        raise ValueError("no scripted input was reconciled")
    for op, row in issued.items():
        if row["state"] != "input_admitted" or not re.fullmatch("[0-9a-f]{64}", row["item_hash"] or ""):
            raise ValueError("missing admitted driver input")
        if row["target"]["actor"] == "/root" and op not in observed:
            raise ValueError("root projection does not yet cover every admitted driver input")
    return dict(status="unassisted", driver_inputs=driver, additional_inputs=[],
                interventions=[], additional_controls=[], additional_forms=[], driver_forms=len(expected_forms), run_id=run_id)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Record an operator intervention outside the scripted workflow")
    parser.add_argument("root", type=Path)
    parser.add_argument("run_id")
    parser.add_argument("reason")
    args = parser.parse_args()
    record_intervention(args.root, args.run_id, args.reason)
