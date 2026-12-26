"""Fail declared formatting or compiler diagnostics without invoking Cargo."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess


def check_diagnostics(label, path, *, deny_warnings=True):
    failures = []
    for number, line in enumerate(Path(path).read_text().splitlines(), 1):
        item = json.loads(line)
        if not isinstance(item, dict):
            raise ValueError(f"{label}: expected a diagnostic object at {path}:{number}")
        diagnostic = item["message"] if "level" not in item and isinstance(item.get("message"), dict) else item
        level = diagnostic.get("level")
        message = diagnostic.get("message")
        rendered = diagnostic.get("rendered")
        if (level not in ("warning", "error", "fatal", "note", "failure-note", "help")
                or not isinstance(message, str) or (rendered is not None and not isinstance(rendered, str))):
            raise ValueError(f"{label}: malformed compiler diagnostic at {path}:{number}")
        if level in ("error", "fatal") or (deny_warnings and level == "warning"):
            failures.append(label + ": " + (rendered or message))
    return failures


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--rustfmt")
    mode.add_argument("--metadata", type=Path)
    parser.add_argument("--output", required=True)
    parser.add_argument("--source-tree", action="append", default=[])
    parser.add_argument("--diagnostic", action="append", nargs=2, default=[])
    args = parser.parse_args(argv)
    if args.metadata is not None:
        if args.source_tree or len(args.diagnostic) != 1:
            parser.error("metadata checks require exactly one diagnostic file and no source trees")
        # Binary crates may legitimately emit an empty metadata file.
        if not args.metadata.is_file():
            parser.error(f"missing Rust metadata file {args.metadata}")
    sources = {}
    failures = []
    for root in args.source_tree:
        root = Path(root)
        for path in sorted(root.rglob("*.rs")):
            relative = path.relative_to(root).as_posix()
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            if relative in sources and sources[relative][0] != digest:
                raise RuntimeError(f"conflicting declared Rust source bytes for {relative}")
            sources[relative] = (digest, path)
    format_status = 0
    if args.rustfmt is not None:
        if not sources or not args.diagnostic:
            parser.error("native checks require nonempty source and target inventories")
        # Each source group preserves repository paths. Child modules are checked
        # as declared files, so rustfmt never follows ambient module paths.
        format_status = subprocess.run([args.rustfmt, "--check", "--edition", "2021", "--config",
                                        "style_edition=2021,skip_children=true",
                                        *(str(row[1]) for row in sources.values())]).returncode
    for label, path in args.diagnostic:
        failures.extend(check_diagnostics(label, path, deny_warnings=args.rustfmt is not None))
    if failures:
        print("\n".join(failures))
    if format_status or failures:
        raise SystemExit(1)
    Path(args.output).write_text(json.dumps({"schema": 1, "sources": {key: row[0] for key, row in sorted(sources.items())},
        "targets": {label: hashlib.sha256(Path(path).read_bytes()).hexdigest() for label, path in args.diagnostic}}, indent=2) + "\n")


if __name__ == "__main__":
    main()
