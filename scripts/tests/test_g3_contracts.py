"""Discriminating mutants for the bounded migration checker and its caller."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


SCRIPTS = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("g3_contracts", SCRIPTS / "check-g3-contracts.py")
checker = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = checker
spec.loader.exec_module(checker)


class G3ContractsTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        for relative in checker.REQUIRED:
            self.write(relative, "\n")

    def write(self, relative, source):
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(source, encoding="utf-8")
        return path

    def violations(self, relative, source):
        self.write(relative, source)
        return checker.check(self.root)[0]

    def test_reintroduced_original_inventory_api_fails_at_exact_line(self):
        hits = self.violations(checker.REQUIRED[0], "module StageNativeInventory where\n\ncurrentOriginalBindingsExcept x = x\n")
        self.assertEqual([(hit["rule"], hit["line"]) for hit in hits], [("G3-C01", 3)])

    def test_all_reviewed_original_identifiers_are_rejected(self):
        names = ("CurrentOriginalInventory", "currentOriginalBindingsExcept", "keepPreparedTop",
                 "skippedFromRecovery", "pprOriginalReferences", "ownedPprOriginalReferences",
                 "pprOriginalBindings", "ownedPprOriginalBindings", "actualOriginalNamesRef",
                 "actualOriginalReferencesRef", "completionExternalOriginals",
                 "completionExternalOriginalBindings", "targetOriginalReferences")
        for name in names:
            with self.subTest(name=name):
                self.assertEqual(self.violations(checker.REQUIRED[0], name)[0]["rule"], "G3-C01")

    def test_replaced_coordinate_definitions_allow_whitespace(self):
        for declaration in ("type NativeGroupKey = (Text, Text)", "type PriorHomeGroup = (Text, Text)",
                            "type GlobalWitnessFor reference = (Text, reference)",
                            "type PackageWitness\n =\n (Text, Text)",
                            "data Evidence = CertifiedPackageEvidence !Text\n !Text !Text",
                            "data Owner = PackageOwner T.Text T.Text T.Text"):
            with self.subTest(declaration=declaration):
                self.assertEqual(self.violations(checker.REQUIRED[0], declaration)[0]["rule"], "G3-C01")

    def test_task_12_manifest_record_fields_and_branch_local_wrappers_fail(self):
        names = ("currentOriginalAvailability", "currentOriginalProducts", "currentOriginalPackages",
                 "currentOriginalFinalized", "currentReconciledOriginalProducts", "currentOriginalMetadata",
                 "currentOriginalNames", "currentOriginalExternalNames", "OriginalBindingSelection",
                 "obsBindings", "obsHomeOwners", "pmciExternalOriginals", "pmciExternalBindings", "cpiProducts")
        for name in names:
            with self.subTest(name=name):
                hits = self.violations("bridge/haskell/src/Tidepool/CompilerProducts.hs", f"{name} = undefined")
                self.assertEqual([hit["rule"] for hit in hits], ["G3-C01"])
        # The fixed manifest is not a ban on unrelated prefixes or payload data.
        self.assertEqual(self.violations("bridge/haskell/src/Tidepool/CompilerProducts.hs",
                                        "cpiDiagnostic = 1\nobsBindingsCount = 2\ncurrentOriginalProductBytes = mempty"), [])

    def test_lower_to_upper_imports_fail_in_owning_files(self):
        for module in ("OriginalProductRoots", "ExecutionProjection", "PreparedRecovery", "GhcPipeline", "CertifiedProducts", "CompilerProducts"):
            with self.subTest(module=module):
                hits = self.violations(checker.REQUIRED[0], f"import\n qualified\n Tidepool.{module} as Upper\n")
                self.assertEqual([hit["rule"] for hit in hits], ["G3-C02"])
        self.write(checker.REQUIRED[0], "")
        self.assertEqual(self.violations(checker.REQUIRED[1], "import Tidepool.ExactScope (ExactScope)")[0]["rule"], "G3-C02")

    def test_internal_leaf_cannot_import_upper_owners(self):
        for module in ("OriginalProductRoots", "ExecutionProjection", "PreparedRecovery", "GhcPipeline", "CertifiedProducts", "CompilerProducts"):
            with self.subTest(module=module):
                hits = self.violations(checker.INTERNAL_MODULE, f"import {{-# SOURCE #-}} qualified\n Tidepool.{module}\n")
                self.assertEqual([hit["rule"] for hit in hits], ["G3-C02"])

    def test_only_the_four_accepted_issuers_can_import_internal(self):
        imported = "import qualified Tidepool.StageNativeInventory.Internal as Inventory\n"
        for relative in checker.INTERNAL_ISSUERS:
            with self.subTest(issuer=relative):
                self.assertEqual(self.violations(relative, imported), [])
        for relative in ("bridge/haskell/src/Tidepool/OriginalProductRoots.hs",
                         "bridge/haskell/src/Tidepool/TypedSegment/Source.hs",
                         "bridge/haskell/test-source-boot/fixtures/OptionalSupport.hs",
                         "bridge/haskell/lib/Tidepool/Double.hs",
                         "bridge/haskell/examples/model-turns/Coordination.hs"):
            with self.subTest(importer=relative):
                hits = self.violations(relative, imported)
                self.assertEqual([(hit["file"], hit["rule"]) for hit in hits], [(relative, "G3-C02")])
                self.write(relative, "")

    def test_nested_legacy_implementations_and_runtime_test_helpers_are_checked(self):
        for relative, source, rule in (
                ("bridge/haskell/src/Tidepool/HomeProducts/Internal.hs", "keepPreparedTop value = value", "G3-C01"),
                ("bridge/haskell/execution-schema/Tidepool/Nested/Schema.hs", "type PriorHomeGroup = (Int, Int)", "G3-C01"),
                ("tidepool/runtime/src/session/prepared/closed.rs", "fn resume_superseded_value() {}", "G3-C04"),
                ("tidepool/runtime/src/session/recovery_store/tests/owner.rs", "publication_empty: bool", "G3-C04")):
            with self.subTest(relative=relative):
                hits = self.violations(relative, source)
                self.assertEqual([(hit["file"], hit["rule"]) for hit in hits], [(relative, rule)])
                self.write(relative, "")

    def snapshot_root(self):
        # Native execution must inspect its declared resource, never the checkout
        # outside that tree. Direct Python execution uses the same source layout.
        return Path(os.environ.get("TIDEPOOL_SCRIPT_TEST_ROOT", SCRIPTS.parent))

    def test_script_test_root_declares_and_checks_nested_test_and_example_sources(self):
        snapshot = self.snapshot_root()
        representatives = (
            "bridge/haskell/src/Tidepool/TypedSegment/Source.hs",
            "bridge/haskell/test-source-boot/SourceBootCases.hs",
            "bridge/haskell/test-source-boot/fixtures/OptionalSupport.hs",
            "bridge/haskell/examples/model-turns/ContextWorkflow.hs",
            "bridge/haskell/examples/model-turns/Coordination.hs",
            "tidepool/runtime/src/session/prepared/closed.rs",
            "tidepool/runtime/src/session/recovery_store/owner.rs",
            "exomonad/actor/src/resident_actor/owned_workbench/model_tests.rs",
        )
        for relative in representatives:
            with self.subTest(relative=relative):
                self.assertTrue((snapshot / relative).is_file(), f"missing declared snapshot input: {relative}")
        try:
            _, checked = checker.check(snapshot)
        except checker.MissingInputs as error:
            # This checkpoint's production migrations are incomplete. The input
            # gate still refuses them; its report must include all present paths.
            checked = error.report["checked_inputs"]
        expected = {p.relative_to(snapshot).as_posix()
                    for directory, suffix in (("bridge/haskell", "*.hs"),
                                              ("tidepool/runtime/src/session", "*.rs"),
                                              ("exomonad/actor/src", "*.rs"))
                    for p in (snapshot / directory).rglob(suffix) if p.is_file()}
        expected.update(("tidepool/toolchain/src/certified_products.rs",
                         "tidepool/toolchain/src/declaration_context.rs"))
        self.assertEqual(set(checked), expected)
        self.assertTrue(set(representatives) <= set(checked))

    def test_declared_snapshot_importer_mutants_fail_at_the_inserted_import(self):
        snapshot = self.snapshot_root()
        for relative in ("bridge/haskell/src/Tidepool/CompilerRequest.hs",
                         "bridge/haskell/src/Tidepool/TypedSegment/Source.hs",
                         "bridge/haskell/test-source-boot/fixtures/OptionalSupport.hs"):
            with self.subTest(relative=relative):
                source = (snapshot / relative).read_text()
                first_import = re.search(r"^import\b", source, re.MULTILINE)
                self.assertIsNotNone(first_import)
                offset = first_import.start()
                mutation = source[:offset] + "import Tidepool.StageNativeInventory.Internal\n" + source[offset:]
                hits = self.violations(relative, mutation)
                fence = [hit for hit in hits if hit["purpose"] == "limit inventory constructors to the four reviewed issuers"]
                self.assertEqual([(hit["file"], hit["line"], hit["rule"]) for hit in fence],
                                 [(relative, source.count("\n", 0, offset) + 1, "G3-C02")])
                self.write(relative, "")

    def test_import_rule_is_scoped_to_owner(self):
        self.assertEqual(self.violations("bridge/haskell/src/Tidepool/Other.hs", "import Tidepool.ExactScope\nimport Tidepool.GhcPipeline"), [])

    def test_prior_product_mutants_and_qualified_optional_reference_fail(self):
        for source in ("fn prior_nominal_member() {}", "fn prior_nominal_product() {}",
                       "self.prior_program_product\n (ordinal)", "receipt_source_member(query)",
                       "fn lookup() -> Option<PriorNativeProductReference> {}",
                       "fn lookup() -> Option<crate::certified_products::PriorNativeProductReference> {}",
                       "fn lookup() -> Option<&PriorNativeProductReference<'_>> {}",
                       "fn lookup<'a>() -> Option<&'a crate::PriorNativeProductReference<'a>> {}",
                       "fn lookup() -> Option<&'static mut crate::PriorNativeProductReference<'static>> {}"):
            with self.subTest(source=source):
                self.assertEqual(self.violations(checker.REQUIRED[2], source)[0]["rule"], "G3-C03")

    def test_whole_source_forwarding_and_existing_dispatch_are_legal(self):
        self.assertEqual(self.violations(checker.REQUIRED[2], """
            source @ ReceiptImportOwner::Source { .. } => {
                resolve_cold_recovery_source(source, witness, product)?
            }
            ReceiptImportOwner::Source { .. } => {
                if let Some(child) = import.current_source_child(entries) { use_child(child); }
            }
        """), [])

    def test_removed_owned_selector_fails_but_borrowed_transport_accessor_passes(self):
        owned = """pub(crate) fn target_original(
            &self, owner: &CachedHomeOwner,
        ) -> CertResult<Option<Arc<crate::artifact_inventory::ArtifactEntry>>> { todo!() }
        """
        self.assertEqual(self.violations(checker.REQUIRED[2], owned)[0]["rule"], "G3-C03")
        borrowed = """pub(crate) fn target_original(
            &self, owner: &tidepool_repr::execution_schema::CachedHomeOwner,
        ) -> Option<&Arc<ArtifactEntry>> { self.target_original.get(owner) }
        """
        self.assertEqual(self.violations(checker.REQUIRED[2], borrowed), [])
        self.assertEqual(self.violations(checker.REQUIRED[3], borrowed), [])

    def test_deleted_lifecycle_routes_fail(self):
        for source in ("self.resume_superseded_classified(input)", "fn resume_superseded_value() {}",
                       "fn accept_retired_return() {}", "fn restore_lexical_scope() {}",
                       "let stamp = OwnerStamp :: capture(context);", "publication_empty: bool",
                       "owned\n . private = Some(private);",
                       "workbench: Option<crate::ResidentWorkbench>"):
            with self.subTest(source=source):
                self.assertEqual(self.violations(checker.REQUIRED[-1], source)[0]["rule"], "G3-C04")

    def test_cell_guard_fails_but_noncell_guard_is_permitted(self):
        hits = self.violations(checker.REQUIRED[-1], """struct OwnedExecution<H, O> {
    cleanup: crate::resident_workbench::ParkedHoleAbortGuard,
}
""")
        self.assertEqual([(hit["rule"], hit["line"]) for hit in hits], [("G3-C04", 2)])
        self.assertEqual(self.violations(checker.REQUIRED[-1], """
            struct NonCellCustody { cleanup: ParkedHoleAbortGuard }
            fn parked_hole_abort_guard() -> ParkedHoleAbortGuard {
                ParkedHoleAbortGuard::with_retained_latest(context)
            }
        """), [])

    def test_comments_literals_codec_tuples_and_pure_helpers_are_legal(self):
        self.assertEqual(self.violations(checker.REQUIRED[0], """
            -- currentOriginalBindingsExcept was removed
            {- outer {- keepPreparedTop -} CurrentOriginalInventory -}
            codec :: (Text, Text, Text) -> (Text, Text, Text)
            codec value = value
            adapt = T.pack . T.unpack
            historical = "keepPreparedTop -- currentOriginalBindingsExcept"
            tick = 'x'
            codec' = codec
        """), [])
        self.assertEqual(self.violations(checker.REQUIRED[-1], '''
            // resume_superseded_value is historical
            /* outer /* owned.private */ publication_empty */
            let message = r##"OwnerStamp::capture /* owned.private */"##;
            let escaped = "\\\" // resume_superseded_value";
            fn helper<'a>(x: &'a str) -> (&'a str, usize, usize) { (x, 1, 2) }
        '''), [])

    def test_comment_masks_retain_line_numbers_and_adjacent_code(self):
        hits = self.violations(checker.REQUIRED[-1], "/* publication_empty\n nested /* owned.private */ */\nowned.private = None;")
        self.assertEqual([(hit["rule"], hit["line"]) for hit in hits], [("G3-C04", 3)])

    def test_identifier_suffix_is_not_a_legacy_api(self):
        self.assertEqual(self.violations(checker.REQUIRED[2], "fn prior_nominal_product_count() {}"), [])

    def test_missing_required_file_refuses_even_when_glob_has_other_files(self):
        (self.root / checker.REQUIRED[0]).unlink()
        self.write("bridge/haskell/src/Tidepool/Other.hs", "")
        with self.assertRaisesRegex(ValueError, "missing required input.*StageNativeInventory"):
            checker.check(self.root)

    def test_internal_module_is_required_even_if_public_leaf_exists(self):
        (self.root / checker.INTERNAL_MODULE).unlink()
        with self.assertRaisesRegex(checker.MissingInputs, "missing required input.*StageNativeInventory/Internal.hs"):
            checker.check(self.root)

    def test_empty_selector_refuses_instead_of_checking_zero_files(self):
        with patch.object(checker, "RULES", (checker.Rule("G3-C01", "1.1", "test", ("missing/*.hs",), ("legacy",)),)):
            with self.assertRaisesRegex(ValueError, "no required inputs"):
                checker.check(self.root)

    def test_unreadable_input_is_not_success(self):
        with patch.object(Path, "read_text", side_effect=PermissionError("denied")):
            with contextlib.redirect_stderr(io.StringIO()) as error:
                self.assertEqual(checker.main(["--root", str(self.root)]), 2)
        self.assertIn("denied", error.getvalue())

    def test_cli_executes_mutant_and_writes_exact_input_report(self):
        self.write(checker.REQUIRED[2], "receipt_source_member(query)")
        report_path = self.root / "report.json"
        result = subprocess.run([sys.executable, str(SCRIPTS / "check-g3-contracts.py"),
                                 "--root", str(self.root), "--output", str(report_path)],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 1, result.stderr)
        report = json.loads(report_path.read_text())
        self.assertEqual(report["checked_inputs"], sorted(checker.REQUIRED))
        self.assertEqual(report["violations"][0]["rule"], "G3-C03")
        self.assertIn("certified_products.rs:1: G3-C03", result.stderr)

    def test_missing_input_report_retains_existing_violations_and_refuses(self):
        (self.root / checker.REQUIRED[0]).unlink()
        self.write(checker.REQUIRED[2], "receipt_source_member(query)")
        report_path = self.root / "report.json"
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(checker.main(["--root", str(self.root), "--output", str(report_path)]), 2)
        report = json.loads(report_path.read_text())
        self.assertTrue(report["input_errors"])
        self.assertEqual(report["violations"][0]["rule"], "G3-C03")

    def test_report_write_failure_is_a_refusal(self):
        with contextlib.redirect_stderr(io.StringIO()) as error:
            self.assertEqual(checker.main(["--root", str(self.root), "--output", str(self.root / "missing/report.json")]), 2)
        self.assertIn("G3 report:", error.getvalue())

    def test_explicit_workflow_consumer_preserves_native_lint_during_coexistence(self):
        spec = importlib.util.spec_from_file_location("g3_workflow", SCRIPTS / "native-workflow.py")
        workflow = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(workflow)
        empty_roster = {"schema": 1, "packages": {}, "execution_families": {}, "retired_aliases": {}}
        with patch.object(workflow, "roster", return_value=empty_roster) as roster, \
                patch.object(workflow, "buck", return_value=7) as buck:
            self.assertEqual(workflow.main(["g3-contracts"]), 7)
            self.assertEqual(buck.call_args.args, ("build", ["//scripts:g3_contract_check"]))
            roster.assert_not_called()
            self.assertEqual(workflow.main(["lint"]), 7)
            self.assertEqual(buck.call_args.args, ("build", ["//build/rust:native_checks"]))
            roster.assert_called_once_with()


if __name__ == "__main__":
    unittest.main()
