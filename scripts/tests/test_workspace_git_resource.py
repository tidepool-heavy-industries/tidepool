"""Exercise resource admission with the actual declared workspace commit."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


resource = load("workspace_git_resource", ROOT / "scripts/workspace-git-resource.py")
qualification = load("workspace_qualification", ROOT / "build/package/qualification.py")


class WorkspaceGitResourceTests(unittest.TestCase):
    def setUp(self):
        self.storage = tempfile.TemporaryDirectory()
        self.addCleanup(self.storage.cleanup)
        self.root = Path(self.storage.name)
        self.bundle = Path(os.environ["EXOMONAD_WORKSPACE_GIT_BUNDLE"]).resolve(strict=True)
        self.record = qualification.workspace_gitlink(Path(os.environ["EXOMONAD_WORKSPACE_GITLINK"]))
        self.git = Path(shutil.which("git"))

    def run_git(self, directory, *arguments):
        return subprocess.check_output([str(self.git), "-C", str(directory), *arguments], text=True).strip()

    def source(self):
        source = self.root / "source"
        source.mkdir()
        self.run_git(source, "init", "--quiet")
        descriptor = source / "build/native-workspace-gitlink.json"
        descriptor.parent.mkdir()
        qualification.write_json(descriptor, self.record)
        self.run_git(source, "add", "build/native-workspace-gitlink.json")
        self.run_git(source, "update-index", "--add", "--cacheinfo",
                     f'160000,{self.record["revision"]},.exomonad/workspace')
        self.run_git(source, "-c", "user.name=Resource test", "-c", "user.email=resource@example.invalid",
                     "commit", "--quiet", "-m", "Record original workspace Gitlink")
        workspace = source / ".exomonad/workspace"
        workspace.parent.mkdir()
        self.run_git(source, "-c", "protocol.file.allow=always", "clone", "--quiet", "--",
                     str(self.bundle), str(workspace))
        for relative in resource.PUBLISHED_SKILLS:
            template = source / "exomonad/examples/workspace/.exomonad/skills" / relative
            template.parent.mkdir(parents=True, exist_ok=True)
            template.write_bytes(subprocess.check_output([
                str(self.git), "-C", str(workspace), "show",
                f'{self.record["revision"]}:skills/{relative}',
            ]))
        return source, workspace

    def test_declared_bundle_has_the_real_gitlink_commit_and_complete_objects(self):
        qualification.verify_workspace_bundle(self.bundle, self.record, self.git)

    def test_declared_model_call_source_preserves_haskell_suffix_and_selected_bytes(self):
        _, workspace = self.source()
        exported = Path(os.environ["EXOMONAD_WORKSPACE_MODEL_CALL_SOURCE"])
        self.assertEqual(exported.suffix, ".hs")
        expected = subprocess.check_output([
            str(self.git), "-C", str(workspace), "show",
            f'{self.record["revision"]}:Examples/ModelCallWorkflow.hs',
        ])
        self.assertEqual(exported.read_bytes(), expected)

    def test_missing_bundle_refuses(self):
        with self.assertRaises(subprocess.CalledProcessError):
            qualification.verify_workspace_bundle(self.root / "missing.bundle", self.record, self.git)

    def test_different_gitlink_refuses(self):
        with self.assertRaisesRegex(ValueError, "differs from its exact recorded Gitlink"):
            qualification.verify_workspace_bundle(self.bundle, self.record | {"revision": "0" * 40}, self.git)

    def test_provision_preserves_original_objects_and_excludes_dirty_working_bytes(self):
        source, workspace = self.source()
        original_tree = self.run_git(workspace, "rev-parse", self.record["revision"] + "^{tree}")
        tracked = self.run_git(workspace, "ls-files").splitlines()[0]
        (workspace / tracked).write_text("uncommitted bytes cannot enter the resource\n")
        output = self.root / "resource"
        resource.provision(source, output, str(self.git))
        qualification.verify_workspace_bundle(output / "workspace.bundle", self.record, self.git)
        restored = self.root / "restored"
        self.run_git(self.root, "-c", "protocol.file.allow=always", "clone", "--quiet", "--",
                     str(output / "workspace.bundle"), str(restored))
        self.assertEqual(self.run_git(restored, "rev-parse", "HEAD^{tree}"), original_tree)
        self.assertNotEqual((restored / tracked).read_bytes(), (workspace / tracked).read_bytes())
        self.assertEqual(json.loads((output / "workspace-gitlink.json").read_text()), self.record)

    def test_provision_exports_selected_sources_despite_a_different_dirty_checkout(self):
        source, workspace = self.source()
        selected = {
            path: subprocess.check_output([
                str(self.git), "-C", str(workspace), "show", f'{self.record["revision"]}:{path}',
            ])
            for path in resource.selected_source_paths(source, str(self.git))
        }
        self.run_git(workspace, "checkout", "--detach", self.record["revision"] + "^")
        for path in selected:
            (workspace / path).parent.mkdir(parents=True, exist_ok=True)
            (workspace / path).write_bytes(b"mutable checkout is not the selected source\n")
        (workspace / "Project/Untracked.hs").write_text("module Project.Untracked where\n")
        (workspace / "Project/Work.hs").unlink()
        self.assertEqual(resource.selected_source_paths(source, str(self.git)), tuple(sorted(selected)))
        output = self.root / "resource"
        resource.provision(source, output, str(self.git))
        for path, expected in selected.items():
            self.assertEqual((output / "source" / path).read_bytes(), expected)
        self.assertEqual(
            {path.relative_to(output / "source").as_posix()
             for path in (output / "source").rglob("*") if path.is_file()},
            set(selected),
        )

    def test_authored_tree_uses_the_recorded_commit_for_sources_and_runtime_inputs(self):
        source, workspace = self.source()
        paths = self.run_git(workspace, "ls-tree", "-r", "--name-only", self.record["revision"]).splitlines()
        expected = {
            relative: subprocess.check_output([
                str(self.git), "-C", str(workspace), "show", f'{self.record["revision"]}:{relative}',
            ])
            for relative in paths
        }
        for relative in ["Exomonad/Contrib/Types.hs", "config.toml", "WORKBENCH.md", "checks/checked-review-fixture.sh"]:
            self.assertIn(relative, expected)
            (workspace / relative).write_text("dirty bytes cannot replace the selected authored package\n")
        output = self.root / "resource"
        resource.provision(source, output, str(self.git))
        actual = {path.relative_to(output / "authored").as_posix(): path.read_bytes()
                  for path in (output / "authored").rglob("*") if path.is_file()}
        self.assertEqual(actual, expected)
        self.assertEqual((output / "source/Exomonad/Contrib/Types.hs").read_bytes(),
                         actual["Exomonad/Contrib/Types.hs"])

    def test_provision_refuses_a_symbolic_link_source_before_output(self):
        source, workspace = self.source()
        projected = "Examples/ModelCallWorkflow.hs"
        self.run_git(workspace, "rm", projected)
        (workspace / projected).symlink_to("../Project/Work.hs")
        self.run_git(workspace, "add", projected)
        self.run_git(workspace, "-c", "user.name=Resource test", "-c", "user.email=resource@example.invalid",
                     "commit", "--quiet", "-m", "Replace projected source with symlink")
        revision = self.run_git(workspace, "rev-parse", "HEAD")
        qualification.write_json(source / "build/native-workspace-gitlink.json", self.record | {"revision": revision})
        self.run_git(source, "add", "build/native-workspace-gitlink.json")
        self.run_git(source, "update-index", "--cacheinfo", f'160000,{revision},.exomonad/workspace')
        self.run_git(source, "-c", "user.name=Resource test", "-c", "user.email=resource@example.invalid",
                     "commit", "--quiet", "-m", "Select symlink source")
        with self.assertRaisesRegex(ValueError, "not an ordinary committed file"):
            resource.provision(source, self.root / "resource", str(self.git))
        self.assertFalse((self.root / "resource").exists())

    def test_authored_tree_preserves_committed_executable_mode(self):
        source, workspace = self.source()
        script = "checks/checked-review-fixture.sh"
        self.run_git(workspace, "update-index", "--chmod=+x", script)
        self.run_git(workspace, "-c", "user.name=Resource test", "-c", "user.email=resource@example.invalid",
                     "commit", "--quiet", "-m", "Select executable authored input")
        revision = self.run_git(workspace, "rev-parse", "HEAD")
        record = self.record | {"revision": revision}
        qualification.write_json(source / "build/native-workspace-gitlink.json", record)
        self.run_git(source, "add", "build/native-workspace-gitlink.json")
        self.run_git(source, "update-index", "--cacheinfo", f"160000,{revision},.exomonad/workspace")
        self.run_git(source, "-c", "user.name=Resource test", "-c", "user.email=resource@example.invalid",
                     "commit", "--quiet", "-m", "Record executable workspace input")
        output = self.root / "resource"
        resource.provision(source, output, str(self.git))
        self.assertEqual((output / "authored" / script).stat().st_mode & 0o777, 0o755)
        self.assertEqual((output / "authored/AgentSpec.hs").stat().st_mode & 0o777, 0o644)

    def test_provision_refuses_a_descriptor_outside_the_committed_gitlink(self):
        source, _ = self.source()
        qualification.write_json(source / "build/native-workspace-gitlink.json", self.record | {"revision": "0" * 40})
        with self.assertRaisesRegex(ValueError, "differs from the committed source Gitlink"):
            resource.provision(source, self.root / "resource", str(self.git))
        self.assertFalse((self.root / "resource").exists())

    def test_provision_refuses_an_uninitialized_submodule(self):
        source, workspace = self.source()
        shutil.rmtree(workspace)
        workspace.mkdir()
        with self.assertRaisesRegex(ValueError, "initialize the recorded workspace submodule"):
            resource.provision(source, self.root / "resource", str(self.git))
        self.assertFalse((self.root / "resource").exists())

    def test_provision_refuses_an_index_gitlink_outside_the_committed_source(self):
        source, workspace = self.source()
        previous = self.run_git(workspace, "rev-parse", self.record["revision"] + "^")
        self.run_git(source, "update-index", "--cacheinfo", f'160000,{previous},.exomonad/workspace')
        with self.assertRaisesRegex(ValueError, "differs from the source index"):
            resource.provision(source, self.root / "resource", str(self.git))
        self.assertFalse((self.root / "resource").exists())

    def test_provision_refuses_unpublished_template_changes_before_output(self):
        source, _ = self.source()
        templates = source / "exomonad/examples/workspace/.exomonad/skills"
        for relative in resource.PUBLISHED_SKILLS:
            with self.subTest(skill=relative):
                template = templates / relative
                original = template.read_bytes()
                template.write_bytes(original + b"\nUnpublished edit.\n")
                with self.assertRaisesRegex(ValueError, "publication differs from its authored template"):
                    resource.provision(source, self.root / "resource", str(self.git))
                self.assertFalse((self.root / "resource").exists())
                template.write_bytes(original)

    def test_provision_checks_published_objects_not_dirty_workspace_skill_bytes(self):
        source, workspace = self.source()
        for relative in resource.PUBLISHED_SKILLS:
            (workspace / "skills" / relative).write_bytes(b"uncommitted workspace skill\n")
        output = self.root / "resource"
        resource.provision(source, output, str(self.git))
        qualification.verify_workspace_bundle(output / "workspace.bundle", self.record, self.git)

    def test_provision_refuses_missing_authored_template_before_output(self):
        source, _ = self.source()
        template = source / "exomonad/examples/workspace/.exomonad/skills" / resource.PUBLISHED_SKILLS[0]
        template.unlink()
        with self.assertRaises(FileNotFoundError):
            resource.provision(source, self.root / "resource", str(self.git))
        self.assertFalse((self.root / "resource").exists())

    def test_runtime_inventory_carries_workspace_bundle_and_command_tools(self):
        frozen = self.root / "frozen"
        shared = frozen / "share/exomonad"
        shared.mkdir(parents=True)
        copied = shared / "workspace.bundle"
        shutil.copyfile(self.bundle, copied)
        service = frozen / "compiler-service"
        service.mkdir()
        (service / "compiler-service-source.bin").write_bytes(b"environment projection input")
        tools = Path(os.environ["TIDEPOOL_RUNTIME_TOOLS"]).resolve(strict=True)
        (shared / "runtime-tools").symlink_to(tools)
        environment = qualification._runtime_environment(
            frozen, shared / "runtime-inputs.json", tools, self.root,
            {"frontend": {"path": str(frozen / "bin/tidepool-extract")},
             "worker": {"path": str(frozen / "bin/tidepool-extract-worker")}},
            shared, service,
        )
        self.assertEqual(environment["EXOMONAD_WORKSPACE_GIT_BUNDLE"], str(copied))
        search = self.root / "search"
        search.mkdir()
        (search / "input.txt").write_text("packaged search witness\n")
        command_environment = {"PATH": environment["PATH"], "LC_ALL": "C"}
        self.assertEqual(subprocess.check_output(
            [str(tools / "bin/bash"), "-c", "rg --fixed-strings --line-number 'packaged search witness' ."],
            cwd=search, env=command_environment, text=True).strip(), "./input.txt:1:packaged search witness")
        self.assertEqual(subprocess.check_output(
            [str(tools / "bin/bash"), "-c", "find . -type f -name input.txt"],
            cwd=search, env=command_environment, text=True).strip(), "./input.txt")
        original = qualification._runtime_inventory(frozen, ["share/exomonad"])
        bundle_entry = "share/exomonad/workspace.bundle"
        self.assertEqual(original[bundle_entry]["sha256"], qualification.sha256(copied))
        with copied.open("ab") as altered:
            altered.write(b"changed object bytes")
        changed = qualification._runtime_inventory(frozen, ["share/exomonad"])
        self.assertNotEqual(changed[bundle_entry], original[bundle_entry])
