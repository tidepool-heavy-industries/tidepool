"""Check the native display publication against the stored page it identifies."""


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
        sequence = int(reference["sequence"])
        ordinal = int(page_id["pageOrdinal"])
        identity = [int(origin["nativeActor"]), int(origin["incarnation"]), int(page_id["displaySlot"])]
        owned = {"run": origin["run"], "sequence": sequence}
        check(sequence > 0 and ordinal > 0 and min(identity) > 0, "invalid display identifiers")
        check(reference["origin"] == emission["origin"] == origin, "display Store origin mismatch")
        check(published["status"] == "published" and native["output"] == published["output"] == owned,
                "native display publication and Store reference differ")
        check(native["identity"] == publication["display"] == identity
                and publication["pageOrdinal"] == ordinal, "native display and Store page identity differ")
        check(native["unavailable"] is False and page["unavailable"] is False
                and isinstance(page["text"], str) and page["text"] == native["text"],
                "native display and available Store text differ")
        return page["text"]
    except (KeyError, TypeError, OverflowError) as error:
        raise ValueError("malformed native display or Store page") from error
