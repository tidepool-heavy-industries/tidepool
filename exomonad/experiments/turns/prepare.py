"""Overlay a fresh, disposable 'exomonad new' project for one coding trial."""

import argparse
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys

HERE = Path(__file__).resolve().parent


def prepare(workspace, credential, systemd_slice):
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
    if "[launch." in source or source.count(original) != 1 or (workspace / "challenge").exists():
        raise SystemExit("This experiment requires a new project")
    spec = project / "AgentSpec.hs"
    base = spec.read_text()
    if base.count("module AgentSpec") != 1 or "afterTurn" in base:
        raise SystemExit("Expected the original workspace spec without a turn hook")
    secret = workspace.with_name(workspace.name + ".browser-secret")
    with secret.open("x") as out:
        out.write(secrets.token_urlsafe(32))
    with (project / "BaseSpec.hs").open("x") as out:
        out.write(base.replace("module AgentSpec", "module BaseSpec"))
    with (project / "TurnEvents.hs").open("x") as out:
        out.write((HERE / "TurnEvents.hs").read_text())
    spec.write_text((HERE / "AgentSpec.hs").read_text())
    with config.open("a") as out:
        if systemd_slice:
            out.write(f"\n[launch]\nsystemd_slice = {json.dumps(systemd_slice)}\n")
        out.write('\n[launch.embedded]\nprovider = "deepseek"\nlisten = "127.0.0.1:0"\n')
        out.write(f"credential_file = {json.dumps(str(credential))}\n")
        out.write(f"session_secret_file = {json.dumps(str(secret))}\n")
    subprocess.run([sys.executable, "-B", HERE / "case/exercise.py", "setup", workspace], check=True)
    git("add", "--", ".exomonad/AgentSpec.hs", ".exomonad/BaseSpec.hs",
        ".exomonad/TurnEvents.hs", ".exomonad/config.toml", "challenge")
    git("-c", "user.name=Turn experiment", "-c", "user.email=experiment@example.invalid",
        "commit", "-m", "Seed coding trial and enable event annotations")
    print(git("rev-parse", "HEAD"))


if __name__ == "__main__":
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workspace", type=Path)
    parser.add_argument("--credential", type=Path, required=True)
    parser.add_argument("--systemd-slice", help="existing user slice with finite memory limits")
    args = parser.parse_args()
    prepare(args.workspace.resolve(), args.credential.resolve(), args.systemd_slice)
