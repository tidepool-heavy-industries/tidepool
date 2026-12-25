"""Install the coding harness in a temporary Git workspace."""

import io
import json
import subprocess
import tempfile
import tomllib
import unittest
from contextlib import redirect_stdout
from pathlib import Path

import prepare

HERE = Path(__file__).resolve().parent
SPEC = "module AgentSpec (agentSpec) where\nagentSpec = ()\n"
CONFIG = '''[haskell]
modules = ["Project.Work"]
spec = "AgentSpec.agentSpec"
checks = [
  "Project.CollaborationChecks.collaboration",
]
'''


def git(repo, *args):
    return subprocess.check_output(["git", "-C", repo, *args], text=True).strip()


def init_repo(directory):
    directory.mkdir()
    git(directory, "init", "-q")
    git(directory, "config", "user.name", "Fixture")
    git(directory, "config", "user.email", "fixture@example.invalid")


class PrepareTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        self.workspace = root / "work"
        init_repo(self.workspace)
        self.project = self.workspace / ".exomonad"
        self.project.mkdir()
        (self.project / "config.toml").write_text(CONFIG)
        (self.project / "AgentSpec.hs").write_text(SPEC)
        git(self.workspace, "add", ".exomonad")
        git(self.workspace, "commit", "-qm", "Scaffold workspace")
        self.credential = root / "dummy-credential"
        self.credential.write_text("dummy\n")

    def install(self, example=False):
        output = io.StringIO()
        with redirect_stdout(output):
            prepare.prepare(self.workspace, self.credential, None, example=example)
        self.assertEqual(output.getvalue().strip(), git(self.workspace, "rev-parse", "HEAD"))
        self.assertEqual(git(self.workspace, "status", "--porcelain"), "")

    def test_default_setup_commits_sources_and_preserves_shared_workspace(self):
        shared = self.workspace.with_name("shared")
        init_repo(shared)
        (shared / "Lib.hs").write_text("module Lib where\n")
        git(shared, "add", "Lib.hs")
        git(shared, "commit", "-qm", "Initialize shared source")
        git(self.workspace, "-c", "protocol.file.allow=always", "submodule", "add",
            "-q", shared, ".exomonad/workspace")
        git(self.workspace, "commit", "-qm", "Pin workspace")
        pin = git(self.workspace, "ls-tree", "HEAD", ".exomonad/workspace")
        self.install()
        self.assertEqual(git(self.workspace, "ls-tree", "HEAD", ".exomonad/workspace"), pin)
        self.assertFalse((self.workspace / "challenge").exists())
        base = (self.project / "BaseSpec.hs").read_text()
        self.assertEqual(base, SPEC.replace("module AgentSpec", "module BaseSpec"))
        config = (self.project / "config.toml").read_text()
        installed = tomllib.loads(config)
        self.assertEqual(installed["haskell"], {
            **tomllib.loads(CONFIG)["haskell"],
            "checks": ["Project.ForkChecks.mixed", "Project.ForkChecks.joined",
                       "Project.CollaborationChecks.collaboration"],
        })
        self.assertEqual(installed["launch"]["embedded"]["inference_limits"]["max_inflight"], 7)
        self.assertIn(f"credential_file = {json.dumps(str(self.credential))}", config)
        modules = ["Browse.hs", "Project/Tools.hs", "Project/Forks.hs", "Project/ForkChecks.hs",
                   "AgentSpec.hs", "TurnContext.hs", "TurnEvents.hs", "Cartridges.hs"]
        sources = [HERE / m for m in modules] + list((HERE / "Cartridges").rglob("*.hs"))
        for source in sources:
            relative = source.relative_to(HERE)
            with self.subTest(source=relative):
                git(self.workspace, "ls-files", "--error-unmatch", ".exomonad" / relative)
                self.assertEqual((self.project / relative).read_bytes(), source.read_bytes())

    def test_example_opt_in_seeds_challenge(self):
        self.install(example=True)
        for name in ("check.py", "evidence.py", "samples.json"):
            expected = (HERE / "case/seed" / name).read_bytes()
            self.assertEqual((self.workspace / "challenge" / name).read_bytes(), expected)

    def test_dirty_workspace_is_refused_without_changes(self):
        spec = self.project / "AgentSpec.hs"
        spec.write_text(SPEC + "-- local edit\n")
        head = git(self.workspace, "rev-parse", "HEAD")
        before = git(self.workspace, "status", "--porcelain")
        with self.assertRaisesRegex(SystemExit, "clean"):
            self.install()
        self.assertEqual(git(self.workspace, "rev-parse", "HEAD"), head)
        self.assertEqual(git(self.workspace, "status", "--porcelain"), before)
        self.assertEqual(spec.read_text(), SPEC + "-- local edit\n")
        self.assertFalse(self.workspace.with_name("work.browser-secret").exists())
