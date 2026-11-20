"""Local runtime admission, mutation refusal and independent run retention."""
import contextlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[2] / "build/package/qualification.py"
SPEC = importlib.util.spec_from_file_location("local_runtime_owner", SCRIPT)
owner = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(owner)


class LocalRuntimeTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.tools = Path(sys.executable).resolve().parent.parent
        self.ghc = self.root / "ghc"
        self.ghc.mkdir()
        self.declarations = []
        self.verifications = []
        self.root_checks = []
        self.pins = []
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        stack.enter_context(patch.object(owner, "native_runtime_tools", return_value=self.tools))
        stack.enter_context(patch.object(owner, "nix_path", side_effect=lambda path: path.resolve(strict=True)))
        stack.enter_context(patch.object(owner, "verify_workspace_bundle"))
        stack.enter_context(patch.object(owner, "declare_compiler_service_source", side_effect=self.declare))
        stack.enter_context(patch.object(owner, "_verify_package_source_record", side_effect=self.verify_source))
        stack.enter_context(patch.object(owner, "_package_loader_roots", return_value=[self.tools]))
        stack.enter_context(patch.object(owner, "pin_nix_closure", side_effect=self.pin))
        stack.enter_context(patch.object(owner, "nix_metadata", side_effect=lambda tools, roots: {"roots": roots}))
        stack.enter_context(patch.object(owner, "verify_registered_gc_roots", side_effect=lambda tools, roots, diagnostics: self.root_checks.append(roots)))
        self.inputs = self.root / "inputs"
        self.inputs.mkdir()
        programs = {}
        for name in owner.RUNTIME_PROGRAMS:
            path = self.inputs / name
            path.write_bytes((name + " compiled bytes").encode())
            path.chmod(0o755)
            programs[name] = path
        sources = self.inputs / "sources"
        for name in ("lib/Tidepool/Prelude.hs", "actors/Tidepool/Actors/Role.hs"):
            path = sources / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("module Declared where\n")
        assets = self.inputs / "assets/web"
        assets.mkdir(parents=True)
        (assets / "index.html").write_text("declared web application")
        gitlink = self.inputs / "gitlink.json"
        gitlink.write_text(json.dumps({"schema": 1, "path": ".exomonad/workspace", "mode": "160000", "revision": "a" * 40}))
        bundle = self.inputs / "workspace.bundle"
        bundle.write_text("pinned local starter")
        entrypoint = self.inputs / "entrypoint"
        entrypoint.write_text("#!/usr/bin/env bash\nexec package-owner\n")
        self.manifest = owner.assemble_local_runtime(SimpleNamespace(
            output=self.root / "local-runtime", host=programs["host"], view_helper=programs["view_helper"],
            frontend=programs["frontend"], worker=programs["worker"], sources=sources,
            assets=assets.parent, workspace_gitlink=gitlink, workspace_git_bundle=bundle,
            runtime_tools=self.tools, ghc_libdir=self.ghc, entrypoint_template=entrypoint, profile="production"))
        self.run = self.root / "run"
        self.run.mkdir(mode=0o700)

    def declare(self, args):
        """Issuer seam; package-source behavior is independently exercised by its tests."""
        self.declarations.append(args)
        args.output.mkdir()
        source = {"source_id": "a" * 64, "profile_id": "b" * 64, "build_profile": args.profile,
                  "frontend_path": str(args.frontend), "worker_path": str(args.worker),
                  "ghc_libdir": str(args.ghc_libdir), "runtime_tools": str(args.runtime_tools),
                  "nix_closure": {"roots": [str(self.tools)]}}
        (args.output / "compiler-service-source.json").write_text(json.dumps(source))
        (args.output / "compiler-service-source.bin").write_text(str(args.output))
        (args.output / "compiler-package-profile-v1").write_bytes(b"original package profile")
        (args.output / "qualification.py").write_bytes(SCRIPT.read_bytes())
        authority = args.output / "compiler-deployment.json"
        authority.write_text(json.dumps({"schema": 2, "frontend_path": str(args.frontend), "worker_path": str(args.worker)}))
        return authority

    def verify_source(self, args):
        self.verifications.append(args.record)
        self.assertEqual(owner.sha256(args.record), args.record_sha256)
        return json.loads(args.record.read_text()), self.tools

    def pin(self, root, tools, selected, diagnostics):
        self.pins.append(selected)
        return {"roots": [str(self.tools)]}, [{"path": str(root / "retained-root"), "store_path": str(self.tools)}]

    def retain(self, expect_host=None):
        record = owner.verify(self.manifest)
        return owner.retain_run_runtime(SimpleNamespace(runtime=self.manifest, run_root=self.run,
            expect_host=expect_host or Path(record["programs"]["host"]["path"])))

    def test_run_reopens_after_original_action_and_inputs_are_removed(self):
        launch = self.retain()
        declaration = self.declarations[-1]
        self.assertEqual(declaration.frontend, self.run / "bin/tidepool-extract")
        self.assertEqual(declaration.worker, self.run / "bin/tidepool-extract-worker")
        self.assertEqual(declaration.output, self.run / "compiler-service")
        self.assertEqual(set(launch["environment"]), owner.RUNTIME_ENVIRONMENT)
        self.assertTrue(self.pins)
        self.assertNotIn(str(self.manifest.parent), json.dumps(launch))
        issued = len(self.declarations)
        shutil.rmtree(self.root / "local-runtime")
        shutil.rmtree(self.inputs)
        reopened = owner.verify_run_runtime(self.run)
        self.assertEqual(reopened, launch)
        self.assertEqual(len(self.declarations), issued, "reopen must never redeclare")
        self.assertTrue(self.root_checks, "reopen checks registered durable roots")
        self.assertTrue((self.run / "compiler-service/compiler-package-profile-v1").is_file())
        self.assertTrue((self.run / "compiler-service/qualification.py").is_file())

    def test_wrong_running_host_refuses_before_creating_run_inputs(self):
        impostor = self.root / "impostor"
        impostor.write_bytes(b"other build")
        with self.assertRaisesRegex(ValueError, "running host differs"):
            self.retain(impostor)
        self.assertEqual(list(self.run.iterdir()), [])

    def test_path_bound_local_record_cannot_follow_a_relocated_output(self):
        original = self.root / "local-runtime"
        published = self.root / "content-addressed-output"
        original.rename(published)
        moved = published / owner.LOCAL_RUNTIME
        with self.assertRaises((ValueError, OSError)):
            owner.verify(moved)

    def test_program_source_assets_and_issuer_mutations_refuse_before_admission(self):
        record = owner.verify(self.manifest)
        for relative in ("bin/exomonad-unwrapped", "share/exomonad/sources/lib/Tidepool/Prelude.hs",
                         "share/exomonad/web/index.html", "share/exomonad/qualification.py"):
            target = Path(record["root"]) / relative
            original = target.read_bytes()
            target.write_bytes(original + b"changed")
            with self.subTest(relative=relative), self.assertRaisesRegex(ValueError, "inventory changed"):
                self.retain()
            target.write_bytes(original)
        self.assertEqual(list(self.run.iterdir()), [])

    def test_run_refuses_binary_profile_and_service_config_mutations(self):
        self.retain()
        for relative in ("bin/exomonad", "compiler-service/compiler-package-profile-v1",
                         "compiler-service/compiler-service-source.bin", "runtime/web/index.html"):
            target = self.run / relative
            original = target.read_bytes()
            target.write_bytes(original + b"changed")
            with self.subTest(relative=relative), self.assertRaisesRegex(ValueError, "inventory changed"):
                owner.verify_run_runtime(self.run)
            target.write_bytes(original)
        owner.verify_run_runtime(self.run)

    def test_changed_environment_and_inventory_scope_cannot_hide_a_mutation(self):
        self.retain()
        path = self.run / owner.RUN_RUNTIME
        original = path.read_text()
        for change in (lambda value: value["environment"].update(DEEPSEEK_API_KEY="forbidden"),
                       lambda value: value["environment"].update(TIDEPOOL_PRELUDE_DIR="/other/source"),
                       lambda value: value.update(scopes=["runtime"])):
            record = json.loads(original)
            change(record)
            path.write_text(json.dumps(record))
            with self.assertRaises(ValueError):
                owner.verify_run_runtime(self.run)
        path.write_text(original)

    def test_partial_issuer_failure_retains_inputs_and_never_publishes_launch(self):
        with patch.object(owner, "declare_compiler_service_source", side_effect=OSError("producer failed")):
            with self.assertRaisesRegex(OSError, "producer failed"):
                self.retain()
        self.assertTrue((self.run / "bin/exomonad").is_file())
        self.assertFalse((self.run / owner.RUN_RUNTIME).exists())

    def test_missing_registered_root_is_a_refusal_not_a_successful_restart(self):
        self.retain()
        with patch.object(owner, "verify_registered_gc_roots", side_effect=FileNotFoundError("root missing")):
            with self.assertRaises(FileNotFoundError):
                owner.verify_run_runtime(self.run)

    def test_cli_emits_structured_missing_input_error(self):
        result = subprocess.run([sys.executable, str(SCRIPT), "verify-run-runtime", "--run-root", str(self.root / "absent")],
                                capture_output=True, text=True, check=False)
        self.assertEqual(result.returncode, 1)
        error = json.loads(result.stderr)
        self.assertEqual(error["kind"], "runtime-input-error")
        self.assertEqual(error["error"]["kind"], "Io")
        self.assertEqual(result.stdout, "")

    def test_dispatch_credentials_survive_while_ambient_compiler_routes_are_removed(self):
        record = owner.verify(self.manifest)
        selected = {"TIDEPOOL_OWNED_COMPILER_SERVICE": "old-test-service",
                    "TIDEPOOL_EXTRACT_REQUIRED_DAEMON_ENDPOINT": "old-endpoint",
                    "TIDEPOOL_EXTRACT_DAEMON_SOCKET": "old-socket",
                    "TIDEPOOL_TOOLCHAIN_STAMP": "old-stamp",
                    "TIDEPOOL_TOOLCHAIN_HANDSHAKE": "old-handshake",
                    "LD_LIBRARY_PATH": "/ambient/loader",
                    "DEEPSEEK_API_KEY": "dispatch-only"}
        with patch.dict(os.environ, selected, clear=True):
            environment = owner.execution_environment(record)
        self.assertEqual(environment["DEEPSEEK_API_KEY"], "dispatch-only")
        self.assertNotIn("dispatch-only", json.dumps(record))
        for name in selected.keys() - {"DEEPSEEK_API_KEY"}:
            self.assertNotIn(name, environment)
        self.assertEqual(environment["TIDEPOOL_EXTRACT"], record["programs"]["frontend"]["path"])
