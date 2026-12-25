"""Overlay a fresh, disposable 'exomonad new' project for one coding trial."""

import argparse
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent


def prepare(workspace, credential, systemd_slice, example=False):
    def git(*args):
        return subprocess.check_output(["git", "-C", workspace, *args], text=True).strip()

    if not credential.is_file() or credential.is_relative_to(workspace):
        raise SystemExit("Supply an external DeepSeek credential file")
    if git("rev-parse", "--show-toplevel") != str(workspace) or git("status", "--porcelain"):
        raise SystemExit("Expected a clean, freshly scaffolded workspace")
    project = workspace / ".exomonad"
    config = project / "config.toml"
    source = config.read_text()
    original = 'spec = "AgentSpec.agentSpec"'
    checks = "\nchecks = [\n"
    if ("[launch." in source or source.count(original) != 1 or source.count(checks) != 1
            or (workspace / "challenge").exists()):
        raise SystemExit("This experiment requires a new project")
    spec = project / "AgentSpec.hs"
    base = spec.read_text()
    if base.count("module AgentSpec") != 1 or "afterTurn" in base:
        raise SystemExit("Expected the original workspace spec without a turn hook")
    secret = workspace.with_name(workspace.name + ".browser-secret")
    modules = ["Browse.hs", "Project/Tools.hs", "Project/Forks.hs", "Project/ForkChecks.hs",
               "TurnEvents.hs", "TurnContext.hs", "Cartridges.hs"]
    destinations = [secret, project / "BaseSpec.hs", project / "Cartridges",
                    *(project / module for module in modules)]
    conflicts = []
    for destination in destinations:
        if os.path.lexists(destination):
            conflicts.append(destination)
        elif os.path.lexists(destination.parent) and not destination.parent.is_dir():
            conflicts.append(destination.parent)
    if conflicts:
        listed = ", ".join(dict.fromkeys(str(path) for path in conflicts))
        raise SystemExit(f"Experiment destination already exists or is blocked: {listed}")
    with secret.open("x") as out:
        out.write(secrets.token_urlsafe(32))
    with (project / "BaseSpec.hs").open("x") as out:
        out.write(base.replace("module AgentSpec", "module BaseSpec"))
    for module in modules:
        (project / module).parent.mkdir(exist_ok=True)
        with (project / module).open("x") as out:
            out.write((HERE / module).read_text())
    shutil.copytree(HERE / "Cartridges", project / "Cartridges")
    spec.write_text((HERE / "AgentSpec.hs").read_text())
    with config.open("w") as out:
        out.write(source.replace(
            checks, checks + '  "Project.ForkChecks.mixed", "Project.ForkChecks.joined",\n'
        ))
        if systemd_slice:
            out.write(f"\n[launch]\nsystemd_slice = {json.dumps(systemd_slice)}\n")
        out.write('\n[launch.embedded]\nprovider = "deepseek"\nlisten = "127.0.0.1:0"\n')
        out.write(f"credential_file = {json.dumps(str(credential))}\n")
        out.write(f"session_secret_file = {json.dumps(str(secret))}\n")
        # One coordinator can continue while six independent workers infer.
        out.write("\n[launch.embedded.inference_limits]\nmax_inflight = 7\n")
    if example:
        subprocess.run([sys.executable, "-B", HERE / "case/exercise.py", "setup", workspace], check=True)
        git("add", "--", "challenge")
    git("add", "--", ".exomonad/AgentSpec.hs", ".exomonad/BaseSpec.hs",
        ".exomonad/Cartridges", ".exomonad/config.toml", *(project / name for name in modules))
    git("-c", "user.name=Turn experiment", "-c", "user.email=experiment@example.invalid",
        "commit", "-m", "Seed coding trial and enable event annotations")
    print(git("rev-parse", "HEAD"))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workspace", type=Path)
    parser.add_argument("--credential", type=Path, required=True)
    parser.add_argument("--systemd-slice", help="existing user slice with finite memory limits")
    parser.add_argument("--example", action="store_true", help="also seed the receipt exercise")
    args = parser.parse_args()
    prepare(args.workspace.resolve(), args.credential.resolve(), args.systemd_slice, args.example)
