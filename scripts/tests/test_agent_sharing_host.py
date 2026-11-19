"""Bounded lifecycle regressions using a stalled CLI and durable owner coordinates."""

import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest.mock import patch
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from agent_sharing import campaign, evidence, host


def stop_receipt(run_root, generation):
    cleanup = {key: True for key in evidence.CLEANUP_FLAGS}
    path = run_root / "host-shutdown" / f"{generation}.json"
    cleanup.update(compiler_owner=str(run_root / "compiler-owners/worker"), host_shutdown_receipt=str(path))
    return {"schema": 1, "kind": "exomonad-lifecycle", "operation": "stop", "result": {"outcome": "succeeded",
            "value": {"kind": "stopped", "run_id": run_root.name, "run_root": str(run_root), "cleanup": cleanup}}}


def shutdown(run_root, generation, termination):
    done = {"outcome": "confirmed"}
    path = run_root / "host-shutdown" / f"{generation}.json"
    path.parent.mkdir(exist_ok=True)
    campaign.write(path, {"schema": 1, "run": run_root.name, "host_generation": generation,
                          "termination": termination, "cleanup": {"applications": done, "settlement": done, "forest": []}})


class HostDeadlineTests(unittest.TestCase):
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
        seed = root / "seed"
        (seed / "Persona").mkdir(parents=True)
        (seed / "prompts").mkdir()
        (seed / "AgentSpec.hs").touch()
        original_run = host._run

        def launch(exe, args, cwd, log, deadline):
            if args[0] == "new":
                (workspace / ".exomonad").mkdir(parents=True)
                return
            session = args[args.index("--session") + 1]
            coordinates = root / "tidepool/exomonad/runs" / run_id
            coordinates.mkdir(parents=True)
            (coordinates / "launch.json").write_text(json.dumps(
                dict(run_id=run_id, workspace=str(workspace), session=session)))
            original_run(exe, args, cwd, log, deadline)

        with (patch.object(host, "SEED", seed),
              patch.object(host, "_package", return_value=selection),
              patch.object(host, "_project_config", return_value=""),
              patch.object(host, "_git", return_value="selected"),
              patch.object(host, "_run", side_effect=launch)):
            with self.assertRaises(TimeoutError):
                host.start(root, "declaration", entry, root / "config", package=root / "pkg",
                           config_sha256="0" * 64, deadline=time.monotonic() + 1)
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
