#!/usr/bin/env python3
"""Compare retained World stage directories in caller-supplied execution order.

Pass stage directories (each containing certified-products.cbor) from a single
resident capture. Include the initial transfers before host-held support or
package relations.
The report measures repeated compiler output. It cannot establish that source
admission or an exact runtime binding is reusable.
"""

import argparse
from collections import Counter
from hashlib import sha256
import json
from pathlib import Path
from typing import NamedTuple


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


def common_table(directory, reference, backing, role):
    if not isinstance(reference, tuple) or len(reference) != 2:
        raise ValueError(f"invalid {role} commitment")
    digest, size = reference
    if (not isinstance(digest, bytes) or len(digest) != 32
            or type(size) is not int or size < 0):
        raise ValueError(f"invalid {role} commitment")
    path = directory / f"{digest.hex()}.{role}.cbor"
    key = role, digest, size
    try:
        data = path.read_bytes()
    except FileNotFoundError:
        if key not in backing:
            raise ValueError(f"no preceding transfer for {path}") from None
        path = backing[key]
        data = path.read_bytes()
    if len(data) != size or sha256(data).digest() != digest:
        raise ValueError(f"{role} commitment mismatch in {directory}")
    table = decode(data)
    backing[key] = path
    return table


def support_table(directory, reference, backing):
    modules, witnesses, coordinates = common_table(directory, reference, backing, "support")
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
        # Historical captures predate the live World descriptor. TPCERT
        # commits to the physical evidence bytes in either generation.
        try:
            evidence = (directory / "dependencies.cbor").read_bytes()
        except FileNotFoundError:
            evidence = (directory / "dependencies.json").read_bytes()
        certificate = (directory / "certified-products.cbor").read_bytes()
        sidecars = (directory / "module-package-imports.cbor").read_bytes()
        magic, version, rows = decode(manifest)
        self.fragment_products = None
        sizes = {}
        if (magic, version) == ("TPFRAGMAN", 1):
            self.bodies, self.fragment_products, sizes = inspect_fragments(directory, rows, backing)
        elif (magic, version) == ("TPMODMAN", 1):
            # Historical captures used whole-singleton delivery.
            self.bodies = index((r[:2], r[2:]) for r in rows)
        else:
            raise ValueError("unsupported module manifest")
        magic, version, rows = decode(sidecars)
        if (magic, version) != ("TPPKGBUNDLES", 1):
            raise ValueError("unsupported package sidecars")
        self.sidecars = index((r[:2], r[2]) for r in rows)

        magic, version, fields = decode(certificate)
        if (magic != "TPCERT" or (version, len(fields)) not in ((14, 10), (15, 11), (16, 10), (17, 9))
                or fields[0] != "segment-originals-manifest"):
            raise ValueError("unsupported World certificate")
        if fields[1] != sha256(manifest).digest():
            raise ValueError("manifest commitment mismatch")
        digests = (fields[1].hex(), sha256(evidence).hexdigest())
        modules = list(expand(fields[2], fields[4], fields[7]))
        support = []
        # Retained v15 captures include a redundant package manifest before
        # the link index. In v16 the index owns the only copy.
        support_ref = fields[-1] if version in (15, 16) else None
        if support_ref is not None:
            for row in support_table(directory, support_ref, backing):
                support.append(row[1:3])
                modules.append(row[:6] + digests + row[8:])
        links = fields[8 if version in (16, 17) else 9]
        if links[:1] in ((6,), (7,)) and version not in (16, 17):
            raise ValueError("package relation outside World certificate")
        if version == 17 and links[:1] not in ((6,), (7,)):
            raise ValueError("missing World package relation")
        self.links = check_package_stage(links, directory, backing)
        relations = [ref for _, ref in links[2]] if links[0] == 7 else [links[2]] if links[0] == 6 else []
        files = set(relations)
        self.support = set(support)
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
            digest = sha256(b"Tidepool World support v1\0" + support_ref[0])
            for key in support:
                digest.update(self.bodies[key][1])
                digest.update(sha256(self.sidecars[key]).digest())
            context = digest.hexdigest()
        self.summary = {
            "directory": str(directory),
            "certificate_version": version,
            "certificate_sha256": sha256(certificate).hexdigest(),
            "certificate_bytes": len(certificate),
            "package_link_version": self.links[0],
            "package_relation_seal": relations[0][0].hex() if len(relations) == 1 else None,
            "package_relation_seals": [digest.hex() for digest, _ in relations],
            "package_relation_bytes": sum(size for _, size in files),
            "package_relation_file_bytes": sum(size for digest, size in files
                                               if backing[("packages", digest, size)].parent == directory),
            "support_file_bytes": sum(p.stat().st_size for p in directory.glob("*.support.cbor")),
            "support_modules": len(support),
            "support_context_sha256": context,
            "support_seal": support_ref[0].hex() if support_ref is not None else None,
            "support_groups": sum(len(self.modules[k][8]) for k in support),
            "inline_groups": sum(len(r[8]) for r in fields[2]),
            **sizes,
            "manifest_rows": len(self.bodies),
            "logical_singleton_bytes": sum(size for size, _ in self.bodies.values()),
            "pack_bytes": (directory / "module-product-pack.cbor").stat().st_size,
        }


def receipt_symbol(symbol):
    unit, module, namespace, name, parent = symbol
    if parent == (0,):
        return unit, module, namespace, name, None
    if len(parent) == 2 and parent[0] == 1:
        return unit, module, namespace, name, parent[1]
    raise ValueError("invalid symbol parent")


class Group(NamedTuple):
    binders: tuple
    globals: tuple
    witnesses: tuple
    size: int
    digest: str
    constructors: tuple
    type_nodes: int


def shape_counts(groups, keys):
    """Equal wire records can still belong to different issuing scopes."""
    constructors = Counter(row for key in keys for row in groups[key].constructors)
    return {
        "constructor_rows": sum(constructors.values()),
        "distinct_constructor_rows": len(constructors),
        "type_nodes": sum(groups[key].type_nodes for key in keys),
    }


class ModuleProduct(NamedTuple):
    owner: tuple
    tag: str
    groups: dict


def unpack_module(blob):
    magic, version, modules = decode(blob)
    if (magic not in ("TPMOD", "TPSLICE") or type(version) is not int or version != 1
            or not isinstance(modules, tuple) or len(modules) != 1):
        raise ValueError("unsupported singleton")
    unit, name, _, groups = modules[0]
    return unpack_groups((unit, name), magic, groups)


def unpack_groups(owner, magic, groups):
    if not isinstance(groups, tuple) or (magic == "TPSLICE" and not groups):
        raise ValueError("invalid singleton group inventory")
    rows = []
    for raw in groups:
        group = decode(raw)
        if len(group) != 19 or group[:2] != ("TPGRP", 2):
            raise ValueError("unsupported group")
        ordinal, binders = group[2:4]
        if type(ordinal) is not int or ordinal < 0 or not binders:
            raise ValueError("invalid group header")
        version, nodes, _ = group[15]
        if version != 2:
            raise ValueError("unsupported type graph")
        rows.append((ordinal, Group(tuple(map(receipt_symbol, binders)), group[10], (),
                                    len(raw), sha256(raw).hexdigest(), group[11], len(nodes))))
    return ModuleProduct(owner, magic, index(rows))


def normalized_frame(owner, tag, interface, groups):
    """Reproduce the current singleton commitment without assembling its bytes."""
    digest, size = sha256(), 0

    def emit(data):
        nonlocal size
        digest.update(data)
        size += len(data)

    emit(cbor_header(4, 3))
    emit(commitment_cbor(tag))
    emit(commitment_cbor(1))
    emit(cbor_header(4, 1))
    emit(cbor_header(4, 4))
    for name in owner:
        emit(commitment_cbor(name))
    emit(cbor_header(2, len(interface)))
    emit(interface)
    emit(cbor_header(4, len(groups)))
    for raw in groups:
        emit(cbor_header(2, len(raw)))
        emit(raw)
    return size, digest.digest()


def inspect_fragments(directory, rows, backing):
    magic, version, blobs = decode((directory / "module-product-pack.cbor").read_bytes())
    if (magic, version) != ("TPFRAGPACK", 1) or not isinstance(blobs, tuple):
        raise ValueError("unsupported fragment pack")
    supplied = index((sha256(blob).digest(), blob) for blob in blobs)
    order, uses = {}, Counter()

    def resolve(size, seal):
        if (type(size) is not int or size <= 0 or not isinstance(seal, bytes)
                or len(seal) != 32 or order.setdefault(seal, size) != size):
            raise ValueError("invalid fragment reference")
        uses[seal] += 1
        body = supplied.get(seal, backing.get(("fragment", seal, size)))
        if body is None:
            raise ValueError("no preceding fragment transfer")
        if len(body) != size:
            raise ValueError("fragment size mismatch")
        return body

    products, commitments = {}, {}
    for unit, name, coverage, iface, references in rows:
        owner = unit, name
        if owner in products:
            raise ValueError("duplicate fragment owner")
        if (coverage not in ("complete", "selected") or not isinstance(references, tuple)
                or (coverage == "selected" and not references)):
            raise ValueError("invalid fragment coverage")
        tag = "TPMOD" if coverage == "complete" else "TPSLICE"
        interface = resolve(*iface)
        groups = tuple(resolve(size, seal) for _, size, seal in references)
        product = unpack_groups(owner, tag, groups)
        if (any(type(row[0]) is not int for row in references)
                or tuple(product.groups) != tuple(row[0] for row in references)):
            raise ValueError("manifest group ordinal mismatch")
        if any(symbol[:2] != owner for group in product.groups.values() for symbol in group.binders):
            raise ValueError("fragment owner mismatch")
        commitments[owner] = normalized_frame(owner, tag, interface, groups)
        products[owner] = product

    if list(supplied) != [seal for seal in order if seal in supplied]:
        raise ValueError("unlisted or out-of-order fragment")
    for seal, blob in supplied.items():
        backing["fragment", seal, len(blob)] = blob
    return commitments, products, {
        "logical_fragments": sum(uses.values()),
        "logical_fragment_bytes": sum(order[k] * n for k, n in uses.items()),
        "distinct_fragments": len(order),
        "distinct_fragment_bytes": sum(order.values()),
        "received_fragments": len(supplied),
        "received_fragment_bytes": sum(map(len, supplied.values())),
    }


def unpack_legacy(stage, directory, transfers):
    magic, version, blobs = decode((directory / "module-product-pack.cbor").read_bytes())
    if (magic, version) != ("TPMODPACK", 1):
        raise ValueError("unsupported module pack")
    supplied = index((sha256(blob).digest(), blob) for blob in blobs)
    if supplied.keys() - {seal for _, seal in stage.bodies.values()}:
        raise ValueError("pack contains unlisted singleton")
    for seal, blob in supplied.items():
        transfers[seal] = len(blob), unpack_module(blob)

    products = {}
    for key, (size, seal) in stage.bodies.items():
        if seal not in transfers:
            raise ValueError(f"no preceding singleton transfer for {key}")
        actual_size, product = transfers[seal]
        if (size, key) != (actual_size, product.owner):
            raise ValueError("singleton size or owner mismatch")
        products[key] = product
    return products


def materialized(stage, directory, transfers):
    products = stage.fragment_products
    if products is None:
        products = unpack_legacy(stage, directory, transfers)
    groups = {}
    for key, product in products.items():
        witnesses = index((i, refs) for i, refs, _ in stage.modules[key][8])
        if product.groups.keys() != witnesses.keys():
            raise ValueError("group inventory mismatch")
        for ordinal, group in product.groups.items():
            groups[(*key, ordinal)] = group._replace(witnesses=witnesses[ordinal])
    return groups, products


def item_packages(packages, additions):
    # Removing unused support can move a package from the stage to an item.
    # Like stage imports, compare its issued seal without reading live paths.
    extra = index(((unit, module), seal) for unit, module, _, seal in additions)
    if extra.keys() & packages.keys():
        raise ValueError("item repeats a stage package")
    if any(not isinstance(seal, str) or len(seal) != 64
           or any(c not in "0123456789abcdef" for c in seal) for seal in extra.values()):
        raise ValueError("invalid item package seal")
    return packages | extra


class HomeDemand(NamedTuple):
    external: set
    local: set
    projection: set
    entry: tuple
    checked: set
    whole_scaffold: set


def scaffold_counts(groups, demand):
    """Hypothetical group payload, excluding module envelopes and package bodies."""
    keys = demand.whole_scaffold
    scaffold = sum(key[:2] == demand.entry[:2] for key in keys)
    return {
        "scaffold_groups": scaffold,
        "support_groups": len(keys) - scaffold,
        "home_groups": len(keys),
        "witness_occurrences": sum(len(groups[key].witnesses) for key in keys),
        "group_bytes": sum(groups[key].size for key in keys),
    }


def home_demand(groups, uses, witnesses, packages, bindings, entry_id, additions=()):
    """Compare external uses with the closure including locally defined HOME roots."""
    owners = index((symbol, key) for key, row in groups.items() for symbol in row.binders)
    item_seals = item_packages(packages, additions)

    def imports(globals_, refs, *, item=False):
        for use, witness in zip(globals_, refs, strict=True):
            symbol = receipt_symbol(use[0])
            if symbol != witness[0] or use[4] != (0,):
                raise ValueError("global identity mismatch or retained generation")
            owner = witness[4]
            if item:
                if owner[-1] != symbol:
                    raise ValueError("item owner symbol mismatch")
                owner = owner[:-1]
            if owner[0] == "source":
                _, unit, module, version, ordinal = owner
                key = (unit, module, ordinal)
                if version is not None or owners.get(symbol) != key:
                    raise ValueError("missing, historical or misdirected HOME binding")
                yield key
            elif owner[0] == "package":
                _, unit, module, seal = owner
                if (symbol in owners or symbol[:2] != (unit, module)
                        or (item_seals if item else packages).get((unit, module)) != seal):
                    raise ValueError("package owner mismatch")
            else:
                raise ValueError("unsupported external owner")

    def follow(roots):
        pending = list(roots)
        selected = set()
        while pending:
            key = pending.pop()
            if key not in selected:
                selected.add(key)
                group = groups[key]
                pending.extend(imports(group.globals, group.witnesses))
        return selected

    units = {key[0] for key in groups}
    local = set()
    entries = []
    for kind, entry in bindings:
        if kind not in (0, 1):
            raise ValueError("unsupported top binding")
        for binder, (value, _) in (entry,) if kind == 0 else entry:
            symbol = receipt_symbol(binder)
            if symbol[0] in units:
                if symbol not in owners:
                    raise ValueError("missing local HOME definition")
                local.add(owners[symbol])
                if value == entry_id:
                    entries.append(owners[symbol])
    roots = set(imports(uses, witnesses, item=True))
    if len(entries) != 1:
        raise ValueError("expected one HOME entry")
    entry = entries[0]
    # The entry owner identifies the scaffold even when all support is inline.
    # Retaining extra helpers requires their transitive dependencies too.
    scaffold = {key for key in groups if key[:2] == entry[:2]}
    external = follow(roots)
    return HomeDemand(external, local, external | follow(local), entry, external | follow(entries),
                      follow(roots | local | scaffold))


def cbor_header(major, n):
    if 0 <= n < 24:
        return bytes([major * 32 + n])
    for i, width in enumerate((1, 2, 4, 8)):
        if 0 <= n < 1 << (8 * width):
            return bytes([major * 32 + 24 + i]) + n.to_bytes(width, "big")
    raise ValueError("invalid commitment integer")


def commitment_cbor(value):
    """Canonical commitment fields, including optional symbol parents."""
    if value is None:
        return b"\xf6"
    if type(value) is int:
        return cbor_header(0, value)
    if isinstance(value, bytes):
        return cbor_header(2, len(value)) + value
    if isinstance(value, str):
        data = value.encode()
        return cbor_header(3, len(data)) + data
    if isinstance(value, tuple):
        return cbor_header(4, len(value)) + b"".join(map(commitment_cbor, value))
    raise ValueError("unsupported package commitment field")


def check_package_stage(links, directory=None, backing=None):
    """Verify the issuing stage before expanding local package ordinals."""
    if links[:1] == (5,) and len(links) == 7:
        _, stage_id, occurrences, *tables = links
        payload = (2, tuple(row[1:] for row in occurrences), *tables)
    elif links[:1] in ((6,), (7,)) and len(links) == 6:
        if directory is None or backing is None:
            raise ValueError("package relation requires stage transfer history")
        _, stage_id, reference, *roots = links
        payload = (4 if links[0] == 7 else 3, reference, *roots)
    else:
        raise ValueError("unsupported package links")
    if sha256(commitment_cbor(payload)).digest() != stage_id:
        raise ValueError("package stage commitment mismatch")
    if links[0] == 7:
        # Target placement changes only the stage view of each immutable
        # table. Check local edges before rebasing any of them.
        rows, bounds, outputs = [], {}, {}
        for target, ref in reference:
            if target in bounds:
                raise ValueError("duplicate package target")
            local, products = package_table(directory, ref, backing)
            first = len(rows)
            bounds[target] = range(first, first + len(local))
            for i, row in enumerate(local):
                children = []
                for kind, child in row[6]:
                    if kind != "local" or type(child) is not int or child not in range(len(local)):
                        raise ValueError("invalid local package link")
                    children.append((kind, first + child))
                rows.append((first + i, *row[1:6], tuple(children)))
            for name, digest in products:
                if outputs.setdefault(name, digest) != digest:
                    raise ValueError("conflicting package products")
        if index(roots[0]).keys() != bounds.keys():
            raise ValueError("package target partition")
        def check(target, slots):
            if target not in bounds or any(kind != "local" or type(child) is not int
                                           or child not in bounds[target] for kind, child in slots):
                raise ValueError("package root outside target")
        for target, slots in roots[0]:
            check(target, slots)
        for key, slots in roots[1]:
            check(key[0], slots)
        for key, slots in roots[2]:
            check(key[0], [link for _, link in slots])
        return (7, stage_id, tuple(rows), *roots, tuple(sorted(outputs.items())))
    if links[0] == 6:
        # Historical captures use one stage-global relation.
        occurrences, products = package_table(directory, reference, backing)
        return (6, stage_id, occurrences, *roots, products)
    check_indices(occurrences)
    return links


def package_table(directory, reference, backing):
    magic, version, occurrences, products = common_table(directory, reference, backing, "packages")
    if ((magic, version) != ("TPCWPKG", 1) or type(version) is not int
            or not isinstance(occurrences, tuple) or not isinstance(products, tuple)):
        raise ValueError("unsupported package relation")
    check_indices(occurrences)
    return occurrences, products


def check_indices(occurrences):
    for i, row in enumerate(occurrences):
        if not isinstance(row, tuple) or len(row) != 7 or type(row[0]) is not int or row[0] != i:
            raise ValueError("invalid package index")


def compare_grants(demand, issued):
    home = sorted([row["unit"], row["module"], row["ordinal"], row["entry"],
                   list(bytes.fromhex(row["product_sha256"]))]
                  for row in demand["projection_groups"] if row["checked"])
    packages = [[list(bytes.fromhex(demand["package_stage"])), i]
                for i in demand["predicted_package_occurrences"]]
    if sorted(issued["home"]) != home or sorted(issued["packages"]) != packages:
        raise ValueError(f"acquired grants disagree with prediction for {demand['program_sha256']}")
    return {"linked_home": len(home), "linked_package": len(packages)}


def package_closure(stage_links, selection, selected):
    version, stage_id, rows, targets, home, originals, _ = stage_links
    item_version, parent, _, target, roots, item_home, item_originals = selection
    if version not in (5, 6, 7) or item_version != 3 or stage_id != parent:
        raise ValueError("package stage mismatch")
    if originals or item_originals or index(targets) != {target: roots} or home != item_home:
        raise ValueError("expected a single current package selection")

    def links(refs):
        for kind, ordinal in refs:
            if kind != "local" or lookup(rows, ordinal)[0] != ordinal:
                raise ValueError("invalid package occurrence")
            yield ordinal

    pending = list(links(roots))
    for (entry, unit, module, ordinal), refs in index(home).items():
        if entry != target:
            raise ValueError("wrong HOME package target")
        if (unit, module, ordinal) in selected:
            pending.extend(links(refs))
    edges = {i: tuple(links(row[6])) for i, row in enumerate(rows)}
    return sorted(closure(pending, edges))


def execution_demand(stage, directory, transfers):
    transaction = directory.parent
    item = transaction / "item-0"
    if (set(transaction.glob("stage-*")) != {directory}
            or set(transaction.glob("item-*")) != {item}
            or stage.modules.keys() != stage.bodies.keys()):
        raise ValueError("expected one stage, one item and no cached modules")
    program = (item / "__prepared.prepared.cbor").read_bytes()
    target = decode(program)
    magic, version, (kind, witnesses, additions, selection) = decode(
        (item / "certified-products.cbor").read_bytes()
    )
    if (len(target) != 17 or target[:2] != ("TPSTG", 19)
            or (magic, version, kind) != ("TPCERT", 14, "segment-item")
            or selection[2] != sha256(program).digest()):
        raise ValueError("unsupported item or program commitment mismatch")
    groups, products = materialized(stage, directory, transfers)
    demand = home_demand(
        groups, target[7], witnesses, stage.packages, target[11], target[12], additions
    )
    occurrences = package_closure(stage.links, selection, demand.checked)
    # The issuing coverage survives physical omissions and byte reuse.
    complete_scaffold = products[demand.entry[:2]].tag == "TPMOD"
    return {
        "target": selection[3],
        "program_sha256": selection[2].hex(),
        "target_local_binding_groups": len(target[11]),
        "target_globals": len(target[7]),
        "materialized_home_groups": len(groups),
        "materialized_group_bytes": sum(row.size for row in groups.values()),
        "module_coverage": [
            {"unit": unit, "module": module, "tag": product.tag, "groups": len(product.groups),
             "coverage": "complete" if product.tag == "TPMOD" else "selected"}
            for (unit, module), product in sorted(products.items())
        ],
        "whole_scaffold": scaffold_counts(groups, demand) if complete_scaffold else None,
        "external_home_groups": len(demand.external),
        "external_group_bytes": sum(groups[key].size for key in demand.external),
        "local_home_roots": len(demand.local),
        "projection_home_groups": len(demand.projection),
        "projection_support_groups": sum(key[:2] in stage.support for key in demand.projection),
        "projection_group_bytes": sum(groups[key].size for key in demand.projection),
        "predicted_checked_home_groups": len(demand.checked),
        "predicted_checked_group_bytes": sum(groups[key].size for key in demand.checked),
        "materialized_shape": shape_counts(groups, groups),
        "projection_shape": shape_counts(groups, demand.projection),
        "predicted_checked_shape": shape_counts(groups, demand.checked),
        "projection_groups": [
            {"unit": key[0], "module": key[1], "ordinal": key[2],
             "product_sha256": stage.bodies[key[:2]][1].hex(),
             "checked": key in demand.checked, "entry": key == demand.entry,
             "external": key in demand.external, "local_root": key in demand.local,
             "binders": groups[key].binders, "sha256": groups[key].digest}
            for key in sorted(demand.projection)
        ],
        "package_stage": selection[1].hex(),
        "predicted_package_occurrences": occurrences,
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


def report(paths, *, demand=False, linked_trace=None):
    transfers = {}
    if linked_trace is not None:
        demand = True
        prefix = "resident-integer-grants "
        with linked_trace.open() as stream:
            issued = [json.loads(line[len(prefix):]) for line in stream if line.startswith(prefix)]
        if len(issued) != len(paths):
            raise ValueError("expected one integer grant observation per stage")
    result = {"stages": [], "transitions": []}
    backing = {}
    previous = None
    for position, directory in enumerate(paths):
        current = Stage(directory, backing)
        if demand:
            observation = execution_demand(current, directory, transfers)
            if linked_trace is not None:
                observation.update(compare_grants(observation, issued[position]))
            current.summary["execution_demand"] = observation
        result["stages"].append(current.summary)
        if previous is not None:
            result["transitions"].append(compare(previous, current))
        previous = current
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path, nargs="+")
    parser.add_argument("--execution-demand", action="store_true",
                        help="trace HOME and package demand for single-stage, single-item captures")
    parser.add_argument("--linked-trace", type=Path,
                        help="check predictions against the two-cell baseline stderr including warmup")
    args = parser.parse_args()
    if len(args.stage) < 2 and not (args.execution_demand or args.linked_trace):
        parser.error("supply two or more stage directories")
    try:
        output = report(args.stage, demand=args.execution_demand, linked_trace=args.linked_trace)
        print(json.dumps(output, indent=2))
    except (OSError, ValueError, TypeError, IndexError, KeyError) as error:
        parser.error(str(error))
