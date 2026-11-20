"""Bounded lifecycle regressions using a stalled CLI and durable owner coordinates."""

import fcntl
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing import campaign, evidence, host


def stop_receipt(run_root, generation):
    (run_root / "run-administration.owner.lock").touch()
    owner = str(uuid.uuid5(uuid.NAMESPACE_URL, str(run_root)))
    campaign.write(run_root / "compiler-owner.json", {"version": 1, "owner": owner})
    cleanup = {key: True for key in evidence.CLEANUP_FLAGS}
    path = run_root / "host-shutdown" / f"{generation}.json"
    cleanup.update(compiler_owner=str(run_root / "compiler-owners" / owner), host_shutdown_receipt=str(path))
    return {"schema": 1, "kind": "exomonad-lifecycle", "operation": "stop", "result": {"outcome": "succeeded",
            "value": {"kind": "stopped", "run_id": run_root.name, "run_root": str(run_root), "cleanup": cleanup}}}


def shutdown(run_root, generation, termination):
    done = {"outcome": "confirmed"}
    path = run_root / "host-shutdown" / f"{generation}.json"
    path.parent.mkdir(exist_ok=True)
    forest = [] if termination == "root_preparation_failed" else [{"outcome": "run_resources", "cleanup": done}]
    campaign.write(path, {"schema": 1, "run": run_root.name, "host_generation": generation,
                          "termination": termination, "cleanup": {"applications": done, "settlement": done, "forest": forest}})


class HostDeadlineTests(unittest.TestCase):
    def test_prelaunch_runtime_refusal_accounts_for_host_capacity_and_retains_staged_inputs(self):
        with tempfile.TemporaryDirectory() as temp, patch.dict(os.environ, XDG_STATE_HOME=temp, XDG_RUNTIME_DIR=temp):
            root = Path(temp)
            run = str(uuid.uuid4())
            stage = root / "tidepool/exomonad/runs" / run
            stage.mkdir(parents=True)
            guard = stage / "run-administration.owner.lock"
            guard.touch()
            retained = stage / "runtime-admission-error.json"
            retained.write_bytes(b"retained diagnostic")
            (stage / "runtime-inputs.json").write_text("{}")
            entry = root / "exomonad"
            entry.touch()
            session = "sharing-" + "a" * 32
            key = host._key_path(session)
            key.touch()
            workspace = root / "workspace"
            (workspace / ".exomonad/sessions" / session).mkdir(parents=True)
            trial = {"session": session, "key": str(key), "exe": str(entry)}
            campaign.write(root / "trial.json", trial)
            primary = {"kind": "prelaunch_runtime_input_refusal", "run_id": run, "run_root": str(stage),
                       "workspace": str(workspace), "session": session, "reason": "owner_command",
                       "message": "runtime input owner refused"}
            result = {"outcome": "failed", "primary": primary, "cleanup": {"outcome": "not_requested"},
                      "completed_action": None, "status_publication_error": None, "observation_error": None}
            report = {"kind": "exomonad-lifecycle", "schema": 1, "operation": "init", "result": result}
            campaign.write(root / "init.json", report)
            with patch.object(host, "_run") as cli:
                with guard.open("rb") as active:
                    fcntl.flock(active, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    with self.assertRaises(BlockingIOError):
                        host.stop(root, entry)
                for field, wrong in (("workspace", str(root)), ("session", "sharing-" + "f" * 32),
                                     ("run_id", str(uuid.uuid4())), ("run_root", str(root))):
                    with self.subTest(field=field):
                        campaign.write(root / "init.json", {**report, "result": {**result,
                            "primary": {**primary, field: wrong}}})
                        with self.assertRaises((ValueError, FileNotFoundError)):
                            host.stop(root, entry)
                campaign.write(root / "init.json", report)
                with self.assertRaisesRegex(ValueError, "external admission"):
                    host.stop(root, entry, admitted={"run_id": run})
                for malformed in ({**result, "value": {}}, {**result, "cleanup": {"outcome": "succeeded"}},
                                  {**result, "primary": {**primary, "reason": "unknown"}},
                                  {**result, "primary": {key: val for key, val in primary.items() if key != "message"}}):
                    campaign.write(root / "init.json", {**report, "result": malformed})
                    with self.assertRaisesRegex(ValueError, "inconsistent prelaunch"):
                        host.stop(root, entry)
                campaign.write(root / "init.json", report)
                for name in ("launch.json", "compiler-owner.json", "host-incarnation.owner.lock", "host-incarnation.json"):
                    (stage / name).touch()
                    with self.assertRaisesRegex(ValueError, "issued launch coordinates"):
                        host.stop(root, entry)
                    (stage / name).unlink()
                guard.rename(stage / "unrelated.lock")
                guard.symlink_to(stage / "unrelated.lock")
                with self.assertRaises(OSError):
                    host.stop(root, entry)
                guard.unlink()
                (stage / "unrelated.lock").rename(guard)
                peer = stage.parent / str(uuid.uuid4())
                peer.mkdir()
                coordinates = {"version": 2, "run_id": peer.name, "workspace": str(root / "other"), "session": "other"}
                path = peer / "launch.json"
                for conflict in ({"workspace": str(workspace)}, {"session": session}):
                    campaign.write(path, {**coordinates, **conflict})
                    with self.assertRaisesRegex(ValueError, "admitted workspace or session"):
                        host.stop(root, entry)
                campaign.write(path, {})
                with self.assertRaisesRegex(ValueError, "inconsistent run launch coordinates"):
                    host.stop(root, entry)
                path.unlink()
                path.symlink_to(peer / "missing")
                with self.assertRaisesRegex(ValueError, "regular file"):
                    host.stop(root, entry)
                self.assertTrue(key.exists())
                path.unlink()
                campaign.write(path, coordinates)
                proof = host.stop(root, entry)
                self.assertEqual(proof, {"outcome": "host_not_admitted", "staging_run_id": run,
                    "session": session, "workspace": str(workspace),
                    "init_sha256": campaign.digest(root / "init.json")})
                self.assertEqual(host.stop(root, entry), proof)
                cli.assert_not_called()
            self.assertFalse(key.exists())
            self.assertEqual(retained.read_bytes(), b"retained diagnostic")

    def test_failed_application_can_release_only_its_own_stopped_generation(self):
        with tempfile.TemporaryDirectory() as temporary, patch.dict(os.environ,
                XDG_STATE_HOME=temporary, XDG_RUNTIME_DIR=temporary):
            root = Path(temporary)
            run_id, compiler = str(uuid.uuid4()), str(uuid.uuid4())
            owner = root / "tidepool/exomonad/runs" / run_id
            owner.mkdir(parents=True)
            (owner / "run-administration.owner.lock").touch()
            session = "sharing-" + "0" * 32
            workspace = root / "workspace"
            marker = workspace / ".exomonad/sessions" / session / "run-id"
            marker.parent.mkdir(parents=True)
            marker.write_text(run_id)
            launch = dict(version=2, run_id=run_id, workspace=str(workspace), session=session)
            campaign.write(owner / "launch.json", launch)
            campaign.write(owner / "host-incarnation.json", {"version": 1, "last_incarnation": 1})
            campaign.write(owner / "compiler-owner.json", {"version": 1, "owner": compiler})
            shutdown(owner, 1, "intentional_drain")
            path = owner / "host-shutdown/1.json"
            issued = campaign.read(path)
            issued["cleanup"] = {"forest": [{"outcome": "run_resources", "cleanup": {"outcome": "confirmed"}}],
                                 "applications": {"outcome": "unconfirmed", "detail": "driver failed"},
                                 "settlement": {"outcome": "unconfirmed", "detail": "driver failed"}}
            campaign.write(path, issued)
            entry = root / "host"
            entry.touch()
            key = host._key_path(session)
            key.touch()
            (root / "init.log").touch()
            campaign.write(root / "trial.json", {"session": session, "exe": str(entry), "key": str(key)})
            stages = ["host_stop", "host_release", "compiler_retirement", "tmux_removal"]
            cleanup = {"outcome": "failed", "stage": "host_cleanup", "confirmed_stages": stages,
                       "compiler_owner": str(owner / "compiler-owners" / compiler), "host_shutdown_receipt": str(path)}
            report = {"schema": 1, "kind": "exomonad-lifecycle", "operation": "stop", "result": {
                "outcome": "failed", "primary": {"kind": "cleanup", "stage": "host_cleanup"}, "cleanup": cleanup}}
            admitted = dict(run_id=run_id, run_root=str(owner), workspace_path=str(workspace))

            def stopped(exe, args, cwd, log, deadline):
                campaign.write(args[-1], report)
                raise subprocess.CalledProcessError(1, args)

            with patch.object(host, "_run", side_effect=stopped) as command:
                proof = host.stop(root, entry, admitted=admitted)
                self.assertEqual(proof["outcome"], "released")
                self.assertEqual(proof["settlement"], "failed")
                self.assertEqual(host.stop(root, entry, admitted=admitted), proof)
                self.assertEqual(command.call_count, 1)
            self.assertFalse(key.exists())
            self.assertEqual(evidence.stop_evidence(root, admitted)[0], "failed")
            key.touch()
            with (owner / "run-administration.owner.lock").open("rb") as restart, patch.object(host, "_run") as cli:
                fcntl.flock(restart, fcntl.LOCK_EX | fcntl.LOCK_NB)
                with self.assertRaises(BlockingIOError):
                    host.stop(root, entry, admitted=admitted)
                self.assertTrue(key.exists())
                cli.assert_not_called()
            for field, wrong, reason in (("confirmed_stages", stages[:-1], "shutdown stages"),
                                        ("compiler_owner", str(owner / "compiler-owners" / str(uuid.uuid4())), "retired compiler"),
                                        ("host_shutdown_receipt", str(path.with_name("2.json")), "last issued")):
                with self.subTest(field=field):
                    modified = {**report, "result": {**report["result"], "cleanup": {**cleanup, field: wrong}}}
                    campaign.write(root / "stop.json", modified)
                    with self.assertRaisesRegex(ValueError, reason):
                        evidence.capacity_evidence(root, admitted)
            campaign.write(root / "stop.json", report)
            campaign.write(owner / "launch.json", {**launch, "run_resources": {"run_id": run_id, "slice": "run.slice"}})
            with self.assertRaisesRegex(ValueError, "shutdown stages"):
                evidence.capacity_evidence(root, admitted)
            campaign.write(owner / "launch.json", launch)
            issued["cleanup"]["forest"][0]["cleanup"] = {"outcome": "unconfirmed", "detail": "resource remained"}
            campaign.write(path, issued)
            with self.assertRaisesRegex(ValueError, "run resources"):
                evidence.capacity_evidence(root, admitted)
            campaign.write(owner / "host-incarnation.json", {"version": 1, "last_incarnation": 2})
            with self.assertRaisesRegex(ValueError, "last issued"):
                evidence.capacity_evidence(root, admitted)

            campaign.write(owner / "host-incarnation.json", {"version": 1, "last_incarnation": 1})
            shutdown(owner, 1, "intentional_drain")
            success = stop_receipt(owner, 1)
            campaign.write(root / "stop.json", success)
            self.assertEqual(evidence.capacity_evidence(root, admitted)["settlement"], "confirmed")
            campaign.write(owner / "launch.json", {**launch, "run_resources": {"run_id": run_id, "slice": "selected.slice"}})
            with self.assertRaisesRegex(ValueError, "retired run slice"):
                evidence.capacity_evidence(root, admitted)
            success["result"]["value"]["cleanup"]["run_slice_retired"] = "selected.slice"
            campaign.write(root / "stop.json", success)
            self.assertEqual(evidence.capacity_evidence(root, admitted)["settlement"], "confirmed")
            campaign.write(owner / "compiler-owner.json", {"version": 1, "owner": str(uuid.uuid4())})
            with self.assertRaisesRegex(ValueError, "retired compiler owner"):
                evidence.capacity_evidence(root, admitted)

    def test_unissued_host_stop_requires_current_compiler_and_configured_slice(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            owner = root / str(uuid.uuid4())
            owner.mkdir()
            admitted = {"run_root": str(owner), "run_id": owner.name}
            session = "sharing-" + uuid.uuid4().hex
            campaign.write(root / "trial.json", {"session": session})
            campaign.write(owner / "launch.json", {
                "version": 2, "run_id": owner.name, "workspace": str(root / "workspace"), "session": session,
                "run_resources": {"run_id": owner.name, "slice": "selected.slice"},
            })
            campaign.write(root / "init.json", {"schema": 1, "kind": "exomonad-lifecycle", "operation": "init",
                           "result": {"outcome": "failed", "completed_action": None}})
            stop = stop_receipt(owner, None)
            cleanup = stop["result"]["value"]["cleanup"]
            cleanup.update(host_shutdown_receipt=None, run_slice_retired="selected.slice")
            campaign.write(root / "stop.json", stop)
            proof = evidence.capacity_evidence(root, admitted)
            self.assertEqual((proof["host_generation"], proof["settlement"]), (None, "confirmed"))
            cleanup.pop("run_slice_retired")
            campaign.write(root / "stop.json", stop)
            with self.assertRaisesRegex(ValueError, "retired run slice"):
                evidence.capacity_evidence(root, admitted)
            cleanup["run_slice_retired"] = "selected.slice"
            campaign.write(root / "stop.json", stop)
            campaign.write(owner / "compiler-owner.json", {"version": 1, "owner": str(uuid.uuid4())})
            with self.assertRaisesRegex(ValueError, "retired compiler owner"):
                evidence.capacity_evidence(root, admitted)

    def test_selected_commit_supplies_seed_and_scenario_despite_checkout_drift(self):
        with tempfile.TemporaryDirectory() as temporary:
            repo = Path(temporary)
            seed = repo / host.SEED
            trial = repo / "scripts/agent_sharing/scenarios/nested/Trial.hs"
            files = [seed / "AgentSpec.hs", seed / "config.toml", seed / "prompts/base.md",
                     seed / "Persona/FileTools.hs", trial]
            for path in files:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(f"selected {path.name}\n")
            subprocess.run(["git", "init", "--quiet"], cwd=repo, check=True)
            subprocess.run(["git", "add", "."], cwd=repo, check=True)
            subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                            "commit", "--quiet", "-m", "original inputs"], cwd=repo, check=True)
            source = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
            for path in files:
                path.write_text("changed checkout")
            (repo / ".git/info/attributes").write_text("**/base.md export-ignore\n")
            with patch.object(host, "REPO", repo):
                inputs = host._authored_inputs(source, "nested", None)
            self.assertEqual(inputs[Path("Persona/FileTools.hs")], b"selected FileTools.hs\n")
            self.assertEqual(inputs[Path("Persona/Trial.hs")], b"selected Trial.hs\n")
            self.assertEqual(inputs[Path("config.toml")], b"selected config.toml\n")
            self.assertEqual(inputs[Path("prompts/base.md")], b"selected base.md\n")

    def test_staged_commit_contains_selected_ignored_files_and_refuses_changed_contents(self):
        with tempfile.TemporaryDirectory() as temporary:
            workspace = Path(temporary)
            subprocess.run(["git", "init", "--quiet"], cwd=workspace, check=True)
            (workspace / ".git/info/exclude").write_text(".exomonad/Persona/Trial.hs\n")
            path = Path("Persona/Trial.hs")
            contents = b"module Persona.Trial where\n"
            revision = host._stage_project(workspace, {path: contents}, None)
            stored = subprocess.check_output(["git", "cat-file", "blob", f"{revision}:.exomonad/{path}"],
                                             cwd=workspace)
            self.assertEqual(stored, contents)
            (workspace / ".git/info/attributes").write_text("**/Trial.hs text eol=lf\n")
            with self.assertRaisesRegex(ValueError, "staged workspace differs"):
                host._stage_project(workspace, {path: contents + b"value = 42\r\n"}, None)

    def test_changed_provider_config_is_refused_before_workspace_creation(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = root / "config"
            frozen = hashlib.sha256(b"original template").hexdigest()
            config.write_bytes(b"replacement template")
            with (patch.dict(os.environ, XDG_RUNTIME_DIR=temporary),
                  patch.object(host, "_package", return_value={}),
                  patch.object(host, "_run") as launch):
                with self.assertRaisesRegex(ValueError, "differs from the frozen input"):
                    host.start(root, "declaration", config, config, package=root / "package",
                               config_sha256=frozen)
            launch.assert_not_called()
            self.assertFalse((root / "workspace").exists())

    def test_stalled_admission_and_cleanup_preserve_retryable_owner(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with patch.dict(os.environ, XDG_STATE_HOME=temporary, XDG_RUNTIME_DIR=temporary):
                self.exercise_retry(root)

    def exercise_retry(self, root):
        entry = root / "entry"
        entry.write_text("#!/bin/sh\necho entered\nsleep 60\n")
        entry.chmod(0o700)
        run_id = str(uuid.uuid4())
        workspace = root / "workspace"
        selection = dict(workspace="selected", source="origin", sha256="descriptor",
                         workspace_bundle_sha256="bundle")
        config = root / "config"
        config.touch()
        original_run = host._run

        def launch(exe, args, cwd, log, deadline):
            if args[0] == "new":
                (workspace / ".exomonad").mkdir(parents=True)
                return
            session = args[args.index("--session") + 1]
            coordinates = root / "tidepool/exomonad/runs" / run_id
            coordinates.mkdir(parents=True)
            (coordinates / "launch.json").write_text(json.dumps(
                dict(version=2, run_id=run_id, workspace=str(workspace), session=session)))
            original_run(exe, args, cwd, log, deadline)

        with (patch.object(host, "_authored_inputs", return_value={Path("config.toml"): b""}),
              patch.object(host, "_package", return_value=selection),
              patch.object(host, "_project_config", return_value=""),
              patch.object(host, "_stage_project", return_value="selected"),
              patch.object(host, "_git", return_value="selected"),
              patch.object(host, "_run", side_effect=launch)):
            with self.assertRaises(TimeoutError):
                host.start(root, "declaration", entry, root / "config", package=root / "pkg",
                           config_sha256=hashlib.sha256(b"").hexdigest(), deadline=time.monotonic() + 1)
        self.assertEqual((root / "init.log").read_text().strip(), "entered")
        trial = host._read(root / "trial.json")
        key = Path(trial["key"])
        self.assertTrue(key.is_file())
        with self.assertRaises(TimeoutError):
            host.stop(root, entry, deadline=time.monotonic() + 0.5)
        self.assertTrue(key.is_file())
        self.assertEqual((root / "stop.log").read_text().strip(), "entered")
        self.assertFalse((root / "stop.json").exists())

        def finish(exe, args, cwd, log, deadline):
            self.assertEqual(args[:3], ["stop", "--run-id", run_id])
            owner = root / "tidepool/exomonad/runs" / run_id
            campaign.write(owner / "host-incarnation.json", {"version": 1, "last_incarnation": 1})
            shutdown(owner, 1, "intentional_drain")
            campaign.write(args[-1], stop_receipt(owner, 1))

        with patch.object(host, "_run", side_effect=finish) as stop:
            host.stop(root, entry)
            host.stop(root, entry)
        self.assertEqual(stop.call_count, 1)
        self.assertFalse(key.exists())
        self.assertEqual(len(list(root.glob("stop-*.log"))), 1)
