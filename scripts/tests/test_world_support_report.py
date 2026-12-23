import importlib.util
import json
from hashlib import sha256
from pathlib import Path
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location(
    "support", Path(__file__).parents[1] / "world-support-report.py"
)
support = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(support)


def cbor(value):
    """Fixtures use only small ordinals, short arrays and strings under 256 bytes."""
    if value is None:
        return b"\xf6"
    if isinstance(value, int):
        return bytes([24, value])
    if isinstance(value, tuple):
        return bytes([128 + len(value)]) + b"".join(map(cbor, value))
    if isinstance(value, str):
        data = value.encode()
        return bytes([120, len(data)]) + data
    return bytes([88, len(value)]) + value


def module(name, seals, refs):
    return ("fresh", "u", name, None, "src", "iface", *seals, ((0, refs, b"sites"),), ())


def witness(owner):
    return ("name", "lifted", None, None, owner)


A = ("source", "u", "A", None)
B = ("package", "pkg", "B", "seal")
USE_A, USE_B = witness(("source", 0, 0)), witness(("package", 1))
EMPTY_LINKS = (5, sha256(bytes.fromhex("86028080808080")).digest(), (), (), (), (), ())


def stage(directory, split, transfer=False, source=A):
    directory.mkdir()
    manifest = cbor(("TPMODMAN", 1, (("u", "A", 100, b"a"), ("u", "C", 20, b"c"))))
    (directory / "module-product-manifest.cbor").write_bytes(manifest)
    (directory / "module-product-pack.cbor").write_bytes(b"")
    (directory / "module-package-imports.cbor").write_bytes(
        cbor(("TPPKGBUNDLES", 1, (("u", "A", b"x"), ("u", "C", b"y"))))
    )
    (directory / "dependencies.json").write_bytes(b"{}")
    commitments = sha256(manifest).hexdigest(), sha256(b"{}").hexdigest()
    final = ("tidepool-ghc-finalized-module-v2", (), (), ())
    tail = ()
    if split:
        payload = cbor(((module("A", (None, None), (0,)),), (USE_A,), (source,)))
        digest = sha256(payload).digest()
        if transfer:
            (directory / (digest.hex() + ".support.cbor")).write_bytes(payload)
        tail = ((digest, len(payload)),)
        tables = ((module("C", commitments, (0,)),), (witness(("package", 0)),), (B,))
    else:
        tables = ((module("A", commitments, (0,)), module("C", commitments, (1,))),
                  (USE_A, USE_B), (A, B))
    modules, witnesses, coordinates = tables
    fields = ("segment-originals-manifest", sha256(manifest).digest(), modules,
              (("pkg", "B", "path", "seal"),), witnesses, final, (), coordinates, (), EMPTY_LINKS, *tail)
    (directory / "certified-products.cbor").write_bytes(cbor(("TPCERT", 15 if split else 14, fields)))
    return directory


class ExecutionDemandTests(unittest.TestCase):
    def test_fragment_report_checks_references_before_reusing_bytes(self):
        symbol = ("u", "A", "value", "x", (0,))
        group = cbor(("TPGRP", 2, 7, (symbol,), *((),) * 11, (2, (), ()), (), (), ()))
        iface = b"iface"
        ref = len(iface), sha256(iface).digest()
        coordinate = 7, len(group), sha256(group).digest()
        row = "u", "A", "selected", ref, (coordinate,)
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp)
            pack = directory / "module-product-pack.cbor"

            def inspect(blobs, entry=row, backing=None):
                pack.write_bytes(support.commitment_cbor(("TPFRAGPACK", 1, blobs)))
                return support.inspect_fragments(directory, [entry], {} if backing is None else backing)

            held = {}
            commitments, products, _ = inspect((iface, group), backing=held)
            self.assertEqual(products[("u", "A")].tag, "TPSLICE")
            self.assertEqual(inspect((), backing=held)[0], commitments)
            self.assertEqual(inspect((group,), backing=held)[2]["received_fragments"], 1)
            full = ("u", "A", "complete", ref, (coordinate,))
            self.assertNotEqual(inspect((), full, held)[0], commitments)
            for invalid in [(), (iface,), (iface, group, group), (group, iface), (iface, b"other")]:
                with self.assertRaises(ValueError):
                    inspect(invalid)
            for invalid in [
                    (*row[:4], ()), (*row[:4], ((8, *coordinate[1:]),)),
                    (*row[:4], (coordinate, coordinate)), (*row[:3], (3, ref[1]), row[4]),
                    ("u", "B", *row[2:])]:
                with self.assertRaises(ValueError):
                    inspect((iface, group), invalid)

    def test_package_relation_cold_and_held_grants_are_stage_specific(self):
        rows = ((0, b"x", "p", "X", b"h", b"v", (("local", 1), ("local", 1))),
                (1, b"y", "p", "Y", b"h", b"v", ()))
        products = (("x", b"x"), ("y", b"y"))
        relation = cbor(("TPCWPKG", 1, rows, products))
        seal = sha256(relation).digest()
        ref = seal, len(relation)
        roots = (("local", 0),)
        support_body = cbor(((module("A", (None, None), ()),), (), ()))
        support_ref = sha256(support_body).digest(), len(support_body)

        def fragment(owner):
            name = ("u", owner, "value", "x", (0,))
            return cbor(("TPGRP", 2, 0, (name,), *((),) * 11, (2, (), ()), (), (), ()))

        bodies = {name: fragment(name) for name in ("A", "B")}
        shared = len(b"iface"), sha256(b"iface").digest()
        manifest = support.commitment_cbor(("TPFRAGMAN", 1, tuple(
            ("u", name, "complete", shared, ((0, len(body), sha256(body).digest()),))
            for name, body in bodies.items())))
        # Independent canonical single-row commitment for the linked grant.
        row_b = (bytes.fromhex("836554504d4f44018184617561424569666163658158")
                 + bytes([len(bodies["B"])]) + bodies["B"])
        seals = sha256(manifest).hexdigest(), sha256(b"{}").hexdigest()
        symbol = ("u", "B", "value", "x", (0,))
        bindings = ((0, (symbol, (0, ()))),)
        program = cbor(("TPSTG", 19, *((),) * 9, bindings, 0, (), (), (), ()))
        with tempfile.TemporaryDirectory() as temp:
            paths, grants = [], []
            for cold, target in [(True, "alpha"), (False, "omega")]:
                path = Path(temp) / target / "stage-0"
                item = path.parent / "item-0"
                path.mkdir(parents=True)
                item.mkdir()
                paths.append(path)
                if cold:
                    (path / (support_ref[0].hex() + ".support.cbor")).write_bytes(support_body)
                    (path / (seal.hex() + ".packages.cbor")).write_bytes(relation)
                # Independent canonical [3, [digest, size], [[target, [["local", 0]]]], [], []].
                payload = (bytes.fromhex("8503825820") + seal + bytes([24, len(relation)])
                           + bytes.fromhex("818265") + target.encode() + bytes.fromhex("8182656c6f63616c008080"))
                stage_id = sha256(payload).digest()
                links = (6, stage_id, ref, ((target, roots),), (), ())
                fields = ("segment-originals-manifest", sha256(manifest).digest(),
                          (module("B", seals, ()),), (), (),
                          ("tidepool-ghc-finalized-module-v2", (), (), ()), (), (), links, support_ref)
                (path / "module-product-manifest.cbor").write_bytes(manifest)
                (path / "module-product-pack.cbor").write_bytes(support.commitment_cbor(
                    ("TPFRAGPACK", 1, (b"iface", *bodies.values()) if cold else ())))
                (path / "module-package-imports.cbor").write_bytes(cbor(
                    ("TPPKGBUNDLES", 1, (("u", "A", b"a"), ("u", "B", b"b")))))
                (path / "dependencies.cbor").write_bytes(b"{}")
                (path / "certified-products.cbor").write_bytes(cbor(("TPCERT", 16, fields)))
                (item / "__prepared.prepared.cbor").write_bytes(program)
                selection = (3, stage_id, sha256(program).digest(), target, roots, (), ())
                (item / "certified-products.cbor").write_bytes(cbor(
                    ("TPCERT", 14, ("segment-item", (), (), selection))))
                grants.append("resident-integer-grants " + json.dumps({
                    "home": [["u", "B", 0, True, list(sha256(row_b).digest())]],
                    "packages": [[list(stage_id), i] for i in range(2)],
                }) + "\n")
            trace = Path(temp) / "stderr"
            trace.write_text("".join(grants))
            cold, warm = support.report(paths, linked_trace=trace)["stages"]
            self.assertEqual([s["package_relation_file_bytes"] for s in (cold, warm)], [len(relation), 0])
            self.assertEqual(cold["logical_fragments"], 4)
            self.assertEqual(cold["distinct_fragments"], 3)
            self.assertEqual(cold["logical_fragment_bytes"] - cold["received_fragment_bytes"], 5)
            self.assertEqual(warm["received_fragments"], 0)
            self.assertEqual(warm["execution_demand"]["linked_package"], 2)
            self.assertEqual(warm["execution_demand"]["predicted_package_occurrences"], [0, 1])
            # Rebind the prior relation to a receipt with both HOME rows inline.
            inline = fields[:2] + ((module("A", seals, ()), module("B", seals, ())),) + fields[3:9]
            receipt = path / "certified-products.cbor"
            receipt.write_bytes(cbor(("TPCERT", 17, inline)))
            _, repeated = support.report(paths, linked_trace=trace)["stages"]
            self.assertEqual(repeated["support_modules"], 0)
            self.assertEqual(repeated["package_relation_file_bytes"], 0)
            self.assertEqual(repeated["execution_demand"]["predicted_package_occurrences"], [0, 1])
            receipt.write_bytes(cbor(("TPCERT", 17, inline[:-1] + (EMPTY_LINKS,))))
            with self.assertRaisesRegex(ValueError, "missing World package relation"):
                support.report(paths)
            receipt.write_bytes(cbor(("TPCERT", 16, fields)))
            trace.write_text(grants[0] * 2)
            with self.assertRaisesRegex(ValueError, "disagree"):
                support.report(paths, linked_trace=trace)
            with self.assertRaisesRegex(ValueError, "stage commitment"):
                support.check_package_stage((*links[:3], (), (), ()), path, {})
            with self.assertRaisesRegex(ValueError, "preceding transfer"):
                support.check_package_stage(links, path, {("support", *ref): paths[0]})
            (path / (seal.hex() + ".packages.cbor")).write_bytes(bytes(len(relation)))
            with self.assertRaisesRegex(ValueError, "packages commitment"):
                support.report(paths, demand=True)

    def test_target_tables_preserve_duplicate_import_slots_across_item_shift(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            def write_table(children):
                row = (0, b"x", "p", "X", b"h", b"v", children)
                body = cbor(("TPCWPKG", 1, (row,), (("x", b"x"),)))
                seal = sha256(body).digest()
                (path / (seal.hex() + ".packages.cbor")).write_bytes(body)
                return seal, len(body)
            def stage(tables, targets):
                payload = (4, tables, targets, (), ())
                seal = sha256(support.commitment_cbor(payload)).digest()
                return support.check_package_stage((7, seal, *payload[1:]), path, {})
            ref = write_table((("local", 0), ("local", 0)))
            first = ("a", (("local", 0),))
            single = stage((("a", ref),), (first,))
            both = (("a", ref), ("b", ref))
            joined = stage(both, (first, ("b", (("local", 1),))))
            self.assertEqual(joined[2][0], single[2][0])
            self.assertEqual(joined[2][1][6], (("local", 1), ("local", 1)))
            self.assertEqual(joined[6], single[6])
            self.assertNotEqual(joined[1], single[1])
            with self.assertRaisesRegex(ValueError, "outside target"):
                stage(both, (first, ("b", first[1])))
            invalid = write_table((("local", 1),))
            with self.assertRaisesRegex(ValueError, "invalid local"):
                stage((("a", invalid), ("b", ref)), (first, ("b", ())))

    def test_relation_rejects_wrong_lengths_versions_and_occurrence_positions(self):
        row = (0, b"x", "p", "X", b"h", b"v", ())
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            for version, rows, extra, reason in [
                (1, (row,), 1, "packages commitment"),
                (2, (row,), 0, "unsupported package relation"),
                (1, (row, row), 0, "invalid package index"),
            ]:
                body = cbor(("TPCWPKG", version, rows, ()))
                seal = sha256(body).digest()
                (path / (seal.hex() + ".packages.cbor")).write_bytes(body)
                ref = (seal, len(body) + extra)
                stage_id = sha256(support.commitment_cbor((3, ref, (), (), ()))).digest()
                with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                    support.check_package_stage((6, stage_id, ref, (), (), ()), path, {})

    def test_recursive_local_roots_and_external_edges_have_distinct_closures(self):
        def symbol(name):
            return ("home", "M", "value", name, (1, "Record"))

        def edge(name, ordinal, *, item=False):
            identity = support.receipt_symbol(symbol(name))
            owner = ("source", "home", "M", None, ordinal)
            use = (symbol(name), (), (), False, (0,))
            return use, (identity, (), (), False, owner + ((identity,) if item else ()))

        def group(names, *edges):
            binders = tuple(support.receipt_symbol(symbol(name)) for name in names)
            return support.Group(binders, tuple(e[0] for e in edges), tuple(e[1] for e in edges),
                                 1, "digest", (("ctor", 1),), 3)

        entry, child, sibling = (("home", "M", i) for i in (3, 9, 12))
        groups = {
            entry: group(["x", "y"], edge("z", 9)),
            child: group(["z"], edge("z", 9)),
            sibling: group(["unused"]),
        }
        self.assertEqual(support.shape_counts(groups, {child, entry}),
                         {"constructor_rows": 2, "distinct_constructor_rows": 1, "type_nodes": 6})
        uses, refs = zip(edge("z", 9, item=True), edge("z", 9, item=True))
        bindings = ((1, ((symbol("x"), (0, ())), (symbol("y"), (1, ())))),
                    (0, (symbol("unused"), (2, ()))))
        self.assertEqual(support.home_demand(groups, uses, refs, {}, bindings, 0),
                         ({child}, {entry, sibling}, set(groups), entry, {entry, child}, set(groups)))
        groups[child] = group(["z"], edge("x", 3))
        self.assertEqual(support.home_demand(groups, uses, refs, {}, bindings, 0)[0], {child, entry})
        groups[child] = group(["z"], edge("x", 12))
        with self.assertRaisesRegex(ValueError, "misdirected"):
            support.home_demand(groups, uses, refs, {}, bindings, 0)
        with self.assertRaisesRegex(ValueError, "retained"):
            support.home_demand(groups, (uses[0][:4] + ((1, 7),),), refs[:1], {}, bindings, 0)

    def test_whole_scaffold_closes_extra_edges_without_widening_grants(self):
        entry, helper = ("u", "Main", 2), ("u", "Main", 7)
        child, leaf, unused = (("u", "Support", i) for i in (1, 4, 5))
        direct = ("u", "Other", 3)

        def symbol(key):
            return (*key[:2], "value", f"f{key[2]}", (0,))

        def ref(key, *, item=False):
            identity = support.receipt_symbol(symbol(key))
            owner = ("source", *key[:2], None, key[2])
            return (identity, (), (), False, owner + ((identity,) if item else ()))

        def use(key):
            return (symbol(key), (), (), False, (0,))

        def group(key, size, *children):
            return support.Group((support.receipt_symbol(symbol(key)),),
                                 tuple(map(use, children)), tuple(map(ref, children)),
                                 size, "digest", (), 0)

        groups = {
            entry: group(entry, 2),
            helper: group(helper, 7, child, entry, child),
            child: group(child, 1, leaf),
            leaf: group(leaf, 4, child),
            unused: group(unused, 100),
            direct: group(direct, 3),
        }
        args = ((use(direct),), (ref(direct, item=True),), {},
                ((0, (symbol(entry), (0, ()))),), 0)
        demand = support.home_demand(groups, *args)
        self.assertEqual(demand.projection, {entry, direct})
        self.assertEqual(demand.checked, {entry, direct})
        self.assertEqual(demand.whole_scaffold, {entry, helper, child, leaf, direct})
        self.assertEqual(support.scaffold_counts(groups, demand), {
            "scaffold_groups": 2, "support_groups": 3, "home_groups": 5,
            "witness_occurrences": 5, "group_bytes": 17,
        })
        # Same edges and multiplicities, but the witnesses no longer match
        # the ordered global uses of the extra helper.
        groups[helper] = groups[helper]._replace(witnesses=(ref(entry), ref(child), ref(child)))
        with self.assertRaisesRegex(ValueError, "global identity mismatch"):
            support.home_demand(groups, *args)

    def test_package_occurrences_follow_reachable_groups_and_stage_local_indices(self):
        def links(*children):
            return tuple(("local", i) for i in children)

        rows = tuple((i, b"", "p", "M", b"", b"", links(*children))
                     for i, children in enumerate([(1, 1), (0,), (), ()]))
        home = ((("entry", "u", "A", 3), links(2)), (("entry", "u", "A", 5), links(3)))
        stage_links = (5, b"s", rows, (("entry", links(0)),), home, (), ())
        item = (3, b"s", b"p", "entry", links(0), home, ())
        self.assertEqual(support.package_closure(stage_links, item, {("u", "A", 3)}), [0, 1, 2])
        with self.assertRaisesRegex(ValueError, "stage mismatch"):
            support.package_closure(stage_links, (3, b"t", *item[2:]), set())
        payload = (2, tuple(row[1:] for row in rows), *stage_links[3:])
        digest = sha256(support.commitment_cbor(payload)).digest()
        support.check_package_stage((5, digest, rows, *stage_links[3:]))
        replaced = (rows[0][:-1] + ((),), *rows[1:])
        with self.assertRaisesRegex(ValueError, "commitment"):
            support.check_package_stage((5, digest, replaced, *stage_links[3:]))
        bad = rows[0][:-1] + (links(-1),)
        with self.assertRaisesRegex(ValueError, "ordinal"):
            support.package_closure((5, b"s", (bad,), *stage_links[3:]), item, set())

    def test_selected_singletons_require_supported_tag_version_and_nonempty_groups(self):
        symbol = ("u", "A", "value", "x", (0,))
        group = cbor(("TPGRP", 2, 9, (symbol,), *((),) * 11, (2, (), ()), (), (), ()))
        row = ("u", "A", b"iface", (group,))
        product = support.unpack_module(cbor(("TPSLICE", 1, (row,))))
        self.assertEqual(product.tag, "TPSLICE")
        self.assertEqual(list(product.groups), [9])
        for magic, version, rows in [
            ("TPSLICE", 1, ()), ("TPSLICE", 1, (row, row)),
            ("TPSLICE", 2, (row,)), ("TPOTHER", 1, (row,)),
            ("TPSLICE", 1, ((*row[:3], ()),)),
            ("TPSLICE", 1, ((*row[:3], (group, group)),)),
        ]:
            with self.subTest(magic=magic, version=version, rows=rows):
                with self.assertRaises(ValueError):
                    support.unpack_module(cbor((magic, version, rows)))

    def test_full_and_delta_packs_require_exact_transfers_and_item_commitments(self):
        for tag in ("TPMOD", "TPSLICE"):
            with self.subTest(tag=tag):
                self.check_singleton_transfers(tag)

    def check_singleton_transfers(self, tag):
        symbol = ("u", "A", "value", "x", (0,))
        identity = ("u", "A", "value", "x", None)
        group = cbor(("TPGRP", 2, 0, (symbol,), *((),) * 11, (2, (), ()), (), (), ()))
        module_rows = (("u", "A", b"iface", (group,)),)
        body = cbor((tag, 1, module_rows))
        manifest = cbor(("TPMODMAN", 1, (("u", "A", len(body), sha256(body).digest()),)))
        global_ = (symbol, (), (), 0, (0,))
        bindings = ((0, (symbol, (0, ()))),)
        program = cbor(("TPSTG", 19, *((),) * 5, (global_,), (), (), (), bindings, 0, (), (), (), ()))
        item_ref = (identity, (), (), 0, ("source", "u", "A", None, 0, identity))
        # Independent canonical encoding of (2, (), (("entry", ()),), (), (), ()).
        digest = sha256(bytes.fromhex("860280818265656e74727980808080")).digest()
        selection = (3, digest, sha256(program).digest(), "entry", (), (), ())
        with tempfile.TemporaryDirectory() as temp:
            paths = []
            for name, blobs in [("cold", (body,)), ("warm", ())]:
                path = Path(temp) / name / "stage-0"
                item = path.parent / "item-0"
                path.mkdir(parents=True)
                item.mkdir()
                paths.append(path)
                (path / "module-product-manifest.cbor").write_bytes(manifest)
                (path / "module-product-pack.cbor").write_bytes(cbor(("TPMODPACK", 1, blobs)))
                (path / "dependencies.json").write_bytes(b"{}")
                (path / "module-package-imports.cbor").write_bytes(
                    cbor(("TPPKGBUNDLES", 1, (("u", "A", b""),))))
                seals = sha256(manifest).hexdigest(), sha256(b"{}").hexdigest()
                fields = ("segment-originals-manifest", sha256(manifest).digest(),
                          (module("A", seals, ()),), (), (),
                          ("tidepool-ghc-finalized-module-v2", (), (), ()), (), (), (),
                          (5, digest, (), (("entry", ()),), (), (), ()))
                (path / "certified-products.cbor").write_bytes(cbor(("TPCERT", 14, fields)))
                (item / "__prepared.prepared.cbor").write_bytes(program)
                (item / "certified-products.cbor").write_bytes(cbor(
                    ("TPCERT", 14, ("segment-item", (item_ref,), (), selection))))
            cold, warm = support.report(paths, demand=True)["stages"]
            self.assertEqual(cold["execution_demand"], warm["execution_demand"])
            self.assertEqual(cold["execution_demand"]["projection_group_bytes"], len(group))
            self.assertEqual(cold["execution_demand"]["module_coverage"], [{
                "unit": "u", "module": "A", "tag": tag, "groups": 1,
                "coverage": "complete" if tag == "TPMOD" else "selected",
            }])
            self.assertEqual(cold["execution_demand"]["whole_scaffold"], {
                "scaffold_groups": 1, "support_groups": 0, "home_groups": 1,
                "witness_occurrences": 0, "group_bytes": len(group),
            } if tag == "TPMOD" else None)
            other = "TPSLICE" if tag == "TPMOD" else "TPMOD"
            pack = paths[1] / "module-product-pack.cbor"
            pack.write_bytes(cbor(("TPMODPACK", 1, (cbor((other, 1, module_rows)),))))
            with self.assertRaisesRegex(ValueError, "unlisted singleton"):
                support.report(paths, demand=True)
            pack.write_bytes(cbor(("TPMODPACK", 1, ())))
            grants = Path(temp) / "stderr"

            def grant(entry=True, product=sha256(body).digest()):
                data = {"home": [["u", "A", 0, entry, list(product)]], "packages": []}
                return "resident-integer-grants " + json.dumps(data) + "\n"

            row = grant()
            grants.write_text(row * 2)
            checked = support.report(paths, linked_trace=grants)["stages"]
            self.assertEqual(checked[1]["execution_demand"]["linked_home"], 1)
            for invalid in (grant(entry=False), grant(product=bytes(32))):
                grants.write_text(row + invalid)
                with self.assertRaisesRegex(ValueError, "disagree"):
                    support.report(paths, linked_trace=grants)
            grants.write_text(row)
            with self.assertRaisesRegex(ValueError, "one integer grant"):
                support.report(paths, linked_trace=grants)
            with self.assertRaisesRegex(ValueError, "preceding singleton"):
                support.report(paths[1:], demand=True)
            (item / "__prepared.prepared.cbor").write_bytes(
                cbor(("TPSTG", 19, *((),) * 15)))
            with self.assertRaisesRegex(ValueError, "commitment"):
                support.report(paths, demand=True)


class WorldSupportTests(unittest.TestCase):
    def test_item_package_cannot_supply_a_stage_group(self):
        seal = "a" * 64
        addition = ("pkg", "B", "B.hi", seal)
        symbol = ("pkg", "B", "value", "f", (0,))
        identity = support.receipt_symbol(symbol)
        use = (symbol, (), (), 0, (0,))
        owner = ("package", "pkg", "B", seal)
        ref = (identity, (), (), 0, owner)
        root = ("u", "A", "value", "x", (0,))
        bindings = ((0, (root, (0, ()))),)
        key = ("u", "A", 0)
        group = support.Group((support.receipt_symbol(root),), (), (), 0, "", (), 0)
        args = ((use,), (ref[:-1] + (owner + (identity,),),), {}, bindings, 0, (addition,))
        support.home_demand({key: group}, *args)
        with self.assertRaisesRegex(ValueError, "package owner mismatch"):
            support.home_demand({key: group._replace(globals=(use,), witnesses=(ref,))}, *args)
        with self.assertRaisesRegex(ValueError, "repeats"):
            support.item_packages({("pkg", "B"): seal}, (addition,))
        with self.assertRaisesRegex(ValueError, "duplicate"):
            support.item_packages({}, (addition, addition))
        with self.assertRaisesRegex(ValueError, "invalid"):
            support.item_packages({}, (addition[:-1] + ("bad",),))

    def test_table_positions_are_local_but_owners_and_multiplicity_matter(self):
        def resolve(refs, witnesses, coordinates):
            return list(support.expand((module("C", (None, None), refs),), witnesses, coordinates))

        first = resolve((0, 1, 0), (USE_A, USE_B), (A, B))
        reordered = (witness(("package", 0)), witness(("source", 1, 0)))
        self.assertEqual(first, resolve((1, 0, 1), reordered, (B, A)))
        self.assertNotEqual(first, resolve((1, 0), reordered, (B, A)))
        self.assertNotEqual(first, resolve((0, 1, 0), (USE_A, USE_B), (A[:3] + ("v2",), B)))
        with self.assertRaisesRegex(ValueError, "ordinal"):
            resolve((-1,), (USE_A,), (A,))

    def test_original_binding_scopes_and_retained_generations_are_distinct(self):
        def resolve(scope, generation):
            coordinate = ("original-binding", "u", "A", (b"a", b"i"), (b"b", scope))
            witnesses = (witness((3, 0)), witness(("retained", generation)))
            return list(support.expand((module("C", (None, None), (0, 1)),),
                                       witnesses, (coordinate,)))

        self.assertNotEqual(resolve(b"x", 1), resolve(b"y", 1))
        self.assertNotEqual(resolve(b"x", 1), resolve(b"x", 2))

    def test_world_certificate_commits_to_the_live_descriptor_when_present(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = stage(Path(temp) / "live", False)
            old = directory / "dependencies.json"
            descriptor = directory / "dependencies.cbor"
            old.rename(descriptor)
            support.Stage(directory, {})
            old.write_bytes(descriptor.read_bytes())
            descriptor.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "fresh module commitment mismatch"):
                support.Stage(directory, {})

    def test_shared_package_table_preserves_support_across_receipt_versions(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            cold = stage(root / "cold", True, True)
            warm = stage(root / "warm", True)
            certificate = warm / "certified-products.cbor"
            magic, _, fields = support.decode(certificate.read_bytes())
            links = EMPTY_LINKS
            certificate.write_bytes(cbor((magic, 16, fields[:8] + (links, fields[10]))))
            backing = {}
            previous = support.Stage(cold, backing)
            current = support.Stage(warm, backing)
            self.assertEqual(current.links, links)
            self.assertEqual(previous.modules, current.modules)
            self.assertEqual(previous.summary["support_context_sha256"],
                             current.summary["support_context_sha256"])
            certificate.write_bytes(cbor((magic, 16, fields)))
            with self.assertRaisesRegex(ValueError, "unsupported World certificate"):
                support.Stage(warm, backing)

    def test_split_payload_agrees_with_inline_and_requires_matching_backing(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            old = stage(root / "old", False)
            cold = stage(root / "cold", True, True)
            warm = stage(root / "warm", True)
            report = support.report([old, cold, warm])
            self.assertEqual([r["identical_expanded_rows"] for r in report["transitions"]], [2, 2])
            self.assertEqual([s["inline_groups"] for s in report["stages"]], [2, 1, 1])
            self.assertEqual(report["stages"][2]["support_file_bytes"], 0)
            self.assertEqual(report["stages"][1]["support_context_sha256"],
                             report["stages"][2]["support_context_sha256"])
            # Only package sidecars of the support modules enter the context.
            sidecars = warm / "module-package-imports.cbor"
            cold_context = report["stages"][1]["support_context_sha256"]
            for key in ("C", "A"):
                rows = tuple(("u", name, b"updated" if name == key else data)
                             for name, data in (("A", b"x"), ("C", b"y")))
                sidecars.write_bytes(cbor(("TPPKGBUNDLES", 1, rows)))
                context = support.report([cold, warm])["stages"][1]["support_context_sha256"]
                self.assertEqual(cold_context == context, key == "C")
            with self.assertRaisesRegex(ValueError, "preceding transfer"):
                support.report([old, warm])
            next(cold.glob("*.support.cbor")).write_bytes(b"wrong")
            with self.assertRaisesRegex(ValueError, "commitment mismatch"):
                support.report([cold, warm])

    def test_support_cannot_depend_on_delta(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = stage(Path(temp) / "bad", True, True, ("source", "u", "C", None))
            with self.assertRaisesRegex(ValueError, "outside closure"):
                support.Stage(directory, {})

    def test_transitive_interface_closure_terminates_on_cycle(self):
        self.assertEqual(support.closure({"A"}, {"A": {"B"}, "B": {"C"}, "C": {"B"}}),
                         {"A", "B", "C"})
