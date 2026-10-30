"""Read-only Store observations for retained historical performance reports.

This module does not launch runs, observe live task progress or issue acceptance.
"""
import hashlib
from pathlib import Path
import sqlite3

class EvidenceError(ValueError):
    pass

def sha256(path):
    with Path(path).open('rb') as source:
        return hashlib.file_digest(source, 'sha256').hexdigest()

def provider_store_evidence(store_path: Path, expected_schema: int) -> dict:
    """Count provider attempts from the pinned harness Store, without reading payloads.

    The harness writes a durable `before-request` decision immediately before
    calling its provider transport. A model_turn event alone would miss a
    request that failed before returning, so both evidence streams are checked.
    """
    if not store_path.is_file():
        raise EvidenceError(f"embedded provider Store is unavailable: {store_path}")
    connection = None
    try:
        connection = sqlite3.connect(
            store_path.resolve().as_uri() + "?mode=ro", uri=True, timeout=2,
        )
        connection.execute("PRAGMA query_only=ON")
        check = connection.execute("PRAGMA integrity_check").fetchone()
        if check != ("ok",):
            raise EvidenceError(f"embedded provider Store integrity check failed: {check!r}")
        tables = {row[0] for row in connection.execute(
            "SELECT name FROM sqlite_master WHERE type='table'")}
        if not {"schema_version", "decisions", "events"}.issubset(tables):
            raise EvidenceError("embedded provider Store lacks the pinned request evidence tables")
        versions = [row[0] for row in connection.execute("SELECT version FROM schema_version")]
        if len(versions) != 1 or versions[0] != expected_schema:
            raise EvidenceError(
                "embedded provider Store schema version does not match the pinned harness "
                f"schema {expected_schema}: {versions!r}"
            )
        attempt_count = connection.execute(
            "SELECT COUNT(*) FROM decisions WHERE hook='before-request'").fetchone()[0]
        model_turn_count = connection.execute(
            "SELECT COUNT(*) FROM events WHERE kind='model_turn'").fetchone()[0]
        usage_count = connection.execute(
            "SELECT COUNT(*) FROM events WHERE kind='responses_usage'").fetchone()[0]
        if model_turn_count > attempt_count or usage_count > attempt_count:
            raise EvidenceError("provider Store turn evidence exceeds its before-request attempts")
    except sqlite3.Error as error:
        raise EvidenceError(f"could not inspect embedded provider Store read-only: {error}") from error
    finally:
        if connection is not None:
            connection.close()
    files = []
    for path in (store_path, Path(str(store_path) + "-wal"), Path(str(store_path) + "-shm")):
        if path.is_file():
            files.append({"path": str(path), "sha256": sha256(path), "bytes": path.stat().st_size})
    if not files or files[0]["path"] != str(store_path):
        raise EvidenceError("embedded provider Store evidence disappeared during observation")
    return {
        "verified": True,
        "method": "harness-store-decisions-before-request",
        "store_path": str(store_path),
        "store_schema_version": versions[0],
        "provider_request_attempts": attempt_count,
        "completed_model_turns": model_turn_count,
        "responses_usage_events": usage_count,
        "files": files,
    }

