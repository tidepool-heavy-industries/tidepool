"""Check the native display publication against the stored page it identifies."""
from ..identity import actor_output_origin, u64


def check(condition, detail):
    if not condition:
        raise ValueError(detail)


def published_display(edge, row, origin):
    """Join a committed native display publication to its available stored page."""
    try:
        native = edge["display"]
        published = edge["displayPublication"]
        publication = published["publication"]
        reference, emission = row["reference"], row["emission"]
        page, page_id = emission["page"], emission["id"]
        run, actor, incarnation = actor_output_origin(origin, origin["run"], wire=True)
        sequence = u64(reference["sequence"], wire=True)
        ordinal = u64(page_id["pageOrdinal"], wire=True)
        identity = [actor, incarnation, u64(page_id["displaySlot"], wire=True)]
        owned = {"run": run, "sequence": sequence}
        check(0 < sequence < (1 << 63) and ordinal > 0 and min(identity) > 0, "invalid display identifiers")
        check(reference["origin"] == emission["origin"] == origin, "display Store origin mismatch")
        check(published["status"] == "published" and native["output"] == published["output"] == owned
                and all(type(output["sequence"]) is int for output in (native["output"], published["output"])),
                "native display publication and Store reference differ")
        check(native["identity"] == publication["display"] == identity
                and all(type(number) is int for vector in (native["identity"], publication["display"])
                        for number in vector)
                and u64(publication["pageOrdinal"], wire=False) == ordinal, "native display and Store page identity differ")
        check(native["unavailable"] is False and page["unavailable"] is False
                and isinstance(page["text"], str) and page["text"] == native["text"],
                "native display and available Store text differ")
        return page["text"]
    except (KeyError, TypeError, OverflowError) as error:
        raise ValueError("malformed native display or Store page") from error
