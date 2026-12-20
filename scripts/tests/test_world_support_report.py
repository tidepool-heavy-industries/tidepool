import importlib.util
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
              (("pkg", "B", "path", "seal"),), witnesses, final, (), coordinates, (), (), *tail)
    (directory / "certified-products.cbor").write_bytes(cbor(("TPCERT", 15 if split else 14, fields)))
    return directory


class WorldSupportTests(unittest.TestCase):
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
