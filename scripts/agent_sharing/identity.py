"""Native and wire identities shared by Harness evidence consumers."""
import re


def u64(value, *, wire: bool) -> int:
    if wire:
        if type(value) is not str or not re.fullmatch(r"0|[1-9][0-9]{0,19}", value):
            raise ValueError("invalid canonical browser counter")
        value = int(value)
    if type(value) is not int or not 0 <= value < (1 << 64):
        raise ValueError("invalid native counter")
    return value


def envelope_id(value, *, wire: bool) -> int:
    value = u64(value, wire=wire)
    if not 0 < value < (1 << 63):
        raise ValueError("expected a positive signed 64-bit envelope ID")
    return value


def actor_output_origin(origin, run: str, *, wire: bool) -> tuple[str, int, int]:
    if (not isinstance(origin, dict) or set(origin) != {"run", "nativeActor", "incarnation"}
            or not isinstance(run, str) or not run or origin["run"] != run):
        raise ValueError("foreign or malformed actor output origin")
    return run, u64(origin["nativeActor"], wire=wire), u64(origin["incarnation"], wire=wire)


def operation_key(operation, run):
    if not isinstance(operation, dict):
        raise ValueError("invalid operation")
    origin = operation.get("origin")
    if not isinstance(origin, dict) or origin.get("kind") != "embedded" or origin.get("run") != run:
        raise ValueError("operation origin differs from run")
    fields = (origin.get("actor"), origin.get("incarnation"), operation.get("request"),
              operation.get("call"))
    if not all(isinstance(value, str) and value for value in fields):
        raise ValueError("incomplete operation identity")
    return fields


def operation_wire(key, run):
    actor, incarnation, request, call = key
    return {"origin": {"kind": "embedded", "run": run, "actor": actor, "incarnation": incarnation},
            "request": request, "call": call}
