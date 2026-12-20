#!/usr/bin/env python3
"""Compare retained World stage directories in caller-supplied execution order.

Pass stage directories (each containing certified-products.cbor) from a single
resident capture. Include the initial transfer before any host-held support.
The report measures repeated compiler output. It cannot establish that source
admission or an exact runtime binding is reusable.
"""

import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path


def decode(data):
    """Only the definite CBOR subset used by the captured tables."""
    offset = 0

    def take(n):
        nonlocal offset
        offset += n
        if offset > len(data):
            raise ValueError("truncated CBOR")
        return data[offset - n:offset]

    def read():
        major, n = divmod(take(1)[0], 32)
        if major == 7 and n in (20, 21, 22):
            return (False, True, None)[n - 20]
        if 24 <= n <= 27:
            n = int.from_bytes(take(1 << (n - 24)), "big")
        elif n > 27:
            raise ValueError("invalid or indefinite CBOR length")
        if major == 0:
            return n
        if major == 1:
            return -1 - n
        if major == 2:
            return take(n)
        if major == 3:
            return take(n).decode()
        if major == 4:
            return tuple(read() for _ in range(n))
        raise ValueError("unexpected CBOR type")

    result = read()
    if offset != len(data):
        raise ValueError("trailing CBOR")
    return result


def index(rows):
    result = {}
    for key, value in rows:
        if key in result:
            raise ValueError(f"duplicate owner {key}")
        result[key] = value
    return result


def lookup(table, ordinal):
    if type(ordinal) is not int or not 0 <= ordinal < len(table):
        raise ValueError(f"invalid table ordinal {ordinal}")
    return table[ordinal]


def expand(modules, witnesses, coordinates):
    """Local indices have meaning only inside their issuing table."""
    resolved = []
    expected = {"source": ("source", 4), "package": ("package", 4),
                3: ("original-binding", 5)}
    for identity, rep, signature, evaluated, owner in witnesses:
        tag, number, *rest = owner
        if tag == "retained":
            if rest:
                raise ValueError("unexpected retained generation fields")
        else:
            coordinate = lookup(coordinates, number)
            if (expected.get(tag) != (coordinate[0], len(coordinate))
                    or len(rest) != int(tag == "source")):
                raise ValueError("wrong witness coordinate")
            owner = coordinate + tuple(rest)
        resolved.append((identity, rep, signature, evaluated, owner))
    for row in modules:
        if len(row) != 10:
            raise ValueError("unexpected module fields")
        groups = tuple((ordinal, tuple(lookup(resolved, i) for i in refs), sites)
                       for ordinal, refs, sites in row[8])
        yield row[:8] + (groups, row[9])


def support_table(directory, reference, backing):
    digest, size = reference
    if not isinstance(digest, bytes) or len(digest) != 32 or type(size) is not int:
        raise ValueError("invalid support commitment")
    path = directory / (digest.hex() + ".support.cbor")
    try:
        data = path.read_bytes()
    except FileNotFoundError:
        if digest not in backing:
            raise ValueError(f"no preceding transfer for {path}") from None
        data = backing[digest].read_bytes()
    else:
        backing[digest] = path
    if len(data) != size or sha256(data).digest() != digest:
        raise ValueError(f"support commitment mismatch in {directory}")
    modules, witnesses, coordinates = decode(data)
    owners = {r[1:3] for r in modules}
    if not owners:
        raise ValueError("empty support")
    for row in expand(modules, witnesses, coordinates):
        if row[0] != "fresh" or row[3] is not None or row[6:8] != (None, None):
            raise ValueError("unexpected support module")
        for _, refs, _ in row[8]:
            for witness in refs:
                owner = witness[-1]
                if owner[0] == "package":
                    continue
                if owner[0] != "source" or owner[3] is not None or owner[1:3] not in owners:
                    raise ValueError("support reference outside closure")
        yield row


class Stage:
    def __init__(self, directory, backing):
        manifest = (directory / "module-product-manifest.cbor").read_bytes()
        evidence = (directory / "dependencies.json").read_bytes()
        certificate = (directory / "certified-products.cbor").read_bytes()
        sidecars = (directory / "module-package-imports.cbor").read_bytes()
        magic, version, rows = decode(manifest)
        if (magic, version) != ("TPMODMAN", 1):
            raise ValueError("unsupported module manifest")
        self.bodies = index((r[:2], r[2:]) for r in rows)
        magic, version, rows = decode(sidecars)
        if (magic, version) != ("TPPKGBUNDLES", 1):
            raise ValueError("unsupported package sidecars")
        self.sidecars = index((r[:2], r[2]) for r in rows)

        magic, version, fields = decode(certificate)
        if (magic != "TPCERT" or (version, len(fields)) not in ((14, 10), (15, 11))
                or fields[0] != "segment-originals-manifest"):
            raise ValueError("unsupported World certificate")
        if fields[1] != sha256(manifest).digest():
            raise ValueError("manifest commitment mismatch")
        digests = (fields[1].hex(), sha256(evidence).hexdigest())
        modules = list(expand(fields[2], fields[4], fields[7]))
        support = []
        if version == 15:
            for row in support_table(directory, fields[10], backing):
                support.append(row[1:3])
                modules.append(row[:6] + digests + row[8:])
        self.modules = index((r[1:3], r) for r in modules)
        if {k for k, r in self.modules.items() if r[0] != "cached"} != self.bodies.keys():
            raise ValueError("module inventory mismatch")
        for key in self.bodies:
            row = self.modules[key]
            if row[0] == "fresh" and row[6:8] != digests:
                raise ValueError("fresh module commitment mismatch")
            if key not in self.sidecars:
                raise ValueError("missing module package sidecar")
        self.packages = index((r[:2], r[3]) for r in fields[3])
        if fields[5][0] != "tidepool-ghc-finalized-module-v2":
            raise ValueError("unsupported finalization")
        self.finalized = index((r[:2], r) for r in fields[5][2])
        # The stable support context includes each singleton and its own package
        # sidecar in certificate order. Identical witness tables alone can alias.
        context = None
        if support:
            digest = sha256(b"Tidepool World support v1\0" + fields[10][0])
            for key in support:
                digest.update(self.bodies[key][1])
                digest.update(sha256(self.sidecars[key]).digest())
            context = digest.hexdigest()
        self.summary = {
            "directory": str(directory),
            "certificate_version": version,
            "certificate_sha256": sha256(certificate).hexdigest(),
            "certificate_bytes": len(certificate),
            "support_file_bytes": sum(p.stat().st_size for p in directory.glob("*.support.cbor")),
            "support_modules": len(support),
            "support_context_sha256": context,
            "support_seal": fields[10][0].hex() if version == 15 else None,
            "support_groups": sum(len(self.modules[k][8]) for k in support),
            "inline_groups": sum(len(r[8]) for r in fields[2]),
            "manifest_rows": len(self.bodies),
            "logical_singleton_bytes": sum(size for size, _ in self.bodies.values()),
            "pack_bytes": (directory / "module-product-pack.cbor").stat().st_size,
        }


def unchanged(before, after):
    return {key for key in before.keys() & after.keys() if before[key] == after[key]}


def closure(roots, edges):
    seen = set()
    pending = list(roots)
    while pending:
        key = pending.pop()
        if key not in seen:
            seen.add(key)
            pending.extend(edges.get(key, ()))
    return seen


def compare(old, new):
    same = unchanged(old.bodies, new.bodies)
    names = "origin unit module version source interface product evidence groups interfaces".split()
    changes = Counter()
    references = []
    prior = set()
    for key in sorted(same):
        a, b = old.modules[key], new.modules[key]
        changes.update(name for name, x, y in zip(names, a, b, strict=True) if x != y)
        prior.update(w for _, witnesses, _ in a[8] for w in witnesses)
        references.extend(w for _, witnesses, _ in b[8] for w in witnesses)
    distinct = set(references)
    owners = Counter(w[-1][0] for w in references)
    home = {w[-1][1:3] for w in references if w[-1][0] == "source" and w[-1][3] is None}
    packages = {w[-1][1:4] for w in references if w[-1][0] == "package"}
    edges = {k: {dependency[:2] for dependency in row[10]} for k, row in new.finalized.items()}
    interfaces = closure(same | {r[:2] for k in same for r in new.modules[k][9]}, edges)
    return {
        "identical_manifest_rows": len(same),
        "identical_singleton_bytes": sum(new.bodies[k][0] for k in same),
        "changed_fields_on_identical_bodies": dict(changes),
        "identical_expanded_rows": len(same & unchanged(old.modules, new.modules)),
        "identical_package_sidecars": len(same & unchanged(old.sidecars, new.sidecars)),
        "identical_finalizations": len(unchanged(old.finalized, new.finalized)),
        "identical_package_seals": len(unchanged(old.packages, new.packages)),
        "groups_on_identical_bodies": sum(len(new.modules[k][8]) for k in same),
        "distinct_witnesses": len(distinct),
        "identical_distinct_witnesses": len(distinct & prior),
        "witness_occurrences": dict(owners),
        "external_unversioned_home_modules": sorted(home - same),
        "additional_interface_dependencies": sorted(interfaces - same),
        "changed_or_missing_finalizations": sorted(interfaces - unchanged(old.finalized, new.finalized)),
        "changed_or_missing_package_seals": sorted(
            (u, m) for u, m, seal in packages
            if old.packages.get((u, m)) != seal or new.packages.get((u, m)) != seal
        ),
    }


def report(paths):
    result = {"stages": [], "transitions": []}
    backing = {}
    previous = None
    for directory in paths:
        current = Stage(directory, backing)
        result["stages"].append(current.summary)
        if previous is not None:
            result["transitions"].append(compare(previous, current))
        previous = current
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path, nargs="+")
    args = parser.parse_args()
    if len(args.stage) < 2:
        parser.error("supply two or more stage directories")
    try:
        print(json.dumps(report(args.stage), indent=2))
    except (OSError, ValueError, TypeError, IndexError, KeyError) as error:
        parser.error(str(error))
