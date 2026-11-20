"""Stage a Persona workspace and use its selected production package for lifecycle operations."""

from contextlib import contextmanager
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import signal
import socket
import stat
import subprocess
import time
import tomllib
import uuid

from .evidence import EVIDENCE_ERRORS, UnavailableEvidence, capacity_evidence, parse, preserve_attempt_stop

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
SEED = Path("exomonad/examples/persona/.exomonad")
SCENARIOS = {"diamond", "nested", "callable", "declaration", "shared_worker"}
PROGRAMS = {"host", "frontend", "worker", "view_helper"}


def _read(path):
    return json.loads(path.read_bytes())


def _remaining(deadline):
    if deadline is None:
        return None
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("sharing lifecycle deadline expired")
    return remaining


def _digest(path, deadline):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        while block := source.read(1024 * 1024):
            _remaining(deadline)
            digest.update(block)
    return digest.hexdigest()


def _command(args, cwd, stdout, stderr, deadline):
    _remaining(deadline)
    with subprocess.Popen(args, cwd=cwd, stdout=stdout, stderr=stderr,
                          start_new_session=True) as process:
        try:
            output, _ = process.communicate(timeout=_remaining(deadline))
        except BaseException as error:
            # Stop the CLI and its local helper processes. Detached host/run
            # resources still require the owner's stop receipt.
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
            if isinstance(error, subprocess.TimeoutExpired):
                raise TimeoutError("sharing lifecycle command timed out") from error
            raise
        if process.returncode:
            raise subprocess.CalledProcessError(process.returncode, args)
        return output


def _git(workspace, *args, deadline=None):
    return _command(["git", "-C", workspace, *args], workspace,
                    subprocess.PIPE, None, deadline).decode().strip()


def _package(entry, package, deadline=None):
    selected = _read(package)
    entry = entry.resolve(strict=True)
    if entry != Path(selected["entrypoint"]).resolve(strict=True):
        raise ValueError("entrypoint differs from selected package")
    directory = entry.parent.parent
    descriptor = directory / "share/exomonad/runtime-inputs.json"
    trusted = Path(selected["descriptor"]).resolve(strict=True)
    runtime = _read(descriptor)
    if (entry != directory / "bin/exomonad" or runtime["schema"] != 1
            or runtime["kind"] != "exomonad-local-runtime" or runtime["profile"] != "production"
            or Path(runtime["root"]) != directory or _digest(descriptor, deadline) != selected["sha256"]
            or _digest(trusted, deadline) != selected["sha256"]):
        raise ValueError("production runtime differs from its admitted descriptor")
    hashes = selected["programs"]
    if set(hashes) != PROGRAMS or set(runtime["programs"]) != PROGRAMS:
        raise ValueError("incomplete production program selection")
    for name, program in runtime["programs"].items():
        if hashes[name] != program["sha256"] or hashes[name] != _digest(Path(program["path"]), deadline):
            raise ValueError(f"production {name} differs from admission")
    assets = descriptor.parent
    gitlink = assets / "workspace-gitlink.json"
    pin = _read(gitlink)["revision"]
    bundle = assets / "workspace.bundle"
    bundle_hash = _digest(bundle, deadline)
    inventory = runtime["inventory"]
    if (bundle_hash != inventory["share/exomonad/workspace.bundle"]["sha256"]
            or _digest(gitlink, deadline) != inventory["share/exomonad/workspace-gitlink.json"]["sha256"]):
        raise ValueError("bundled workspace bytes differ from the selected production package")
    heads = _git(REPO, "bundle", "list-heads", str(bundle), deadline=deadline).splitlines()
    source = selected["source"]
    if (not re.fullmatch(r"[0-9a-f]{40}", source) or pin != selected["workspace"]
            or not any(line.split()[0] == pin for line in heads)
            or _git(REPO, "ls-tree", source, "--", ".exomonad/workspace", deadline=deadline).split()[:3]
            != ["160000", "commit", pin]):
        raise ValueError("production source and bundled workspace pin disagree")
    return {
        "source": source, "workspace": pin, "descriptor": str(trusted),
        "sha256": selected["sha256"], "programs": hashes,
        "workspace_bundle_sha256": bundle_hash,
    }


def _provider_config(template, config_sha256):
    data = template.read_bytes()
    if hashlib.sha256(data).hexdigest() != config_sha256:
        raise ValueError("provider configuration differs from the frozen input")
    return tomllib.loads(data.decode("utf-8"))


def _authored_inputs(source, scenario, deadline):
    """Read the seed and trial from the selected commit, even in another checkout."""
    paths = [SEED / name for name in ("config.toml", "AgentSpec.hs", "Persona", "prompts")]
    trial_path = Path("scripts/agent_sharing/scenarios") / scenario / "Trial.hs"
    if scenario != "declaration":
        paths.append(trial_path)
    git = ["git", "--no-replace-objects"]
    listing = _command([*git, "ls-tree", "-rz", "--full-tree", source, "--", *paths],
                       REPO, subprocess.PIPE, None, deadline)
    files = {}
    missing = set(paths)
    for row in listing.split(b"\0"):
        if not row:
            continue
        header, name = row.split(b"\t", 1)
        mode, kind, oid = header.split()
        path = Path(os.fsdecode(name))
        if mode not in (b"100644", b"100755") or kind != b"blob":
            raise ValueError(f"unsupported authored input {path}")
        target = Path("Persona/Trial.hs") if path == trial_path else path.relative_to(SEED)
        if target in files:
            raise ValueError(f"duplicate authored input {target}")
        files[target] = _command([*git, "cat-file", "blob", oid], REPO, subprocess.PIPE, None, deadline)
        missing.discard(path)
        missing.difference_update(path.parents)
    if missing:
        raise ValueError(f"selected source lacks authored inputs: {sorted(missing)}")
    return files


def _project_config(private, scenario, key, port, seed):
    inference = private["inference"]
    profile = inference["profiles"][inference["profile"]]
    model = inference["models"][profile["default"]]
    provider = inference["providers"][model["provider"]]
    if (profile["default"] not in profile["allowed"] or provider["backend"] != "deepseek"
            or model["model"] != "deepseek-flash" or model["effort"] != "high"):
        raise ValueError("pilot requires a selected DeepSeek Flash/high profile")
    credential = Path(provider["credential_file"])
    if not credential.is_absolute() or not credential.is_file() or not os.access(credential, os.R_OK):
        raise ValueError("provider credential-file reference unavailable")
    hs = seed["haskell"]
    modules = list(hs["modules"])
    if scenario != "declaration":
        modules.append("Persona.Trial")
    quote = json.dumps
    lines = [
        "[haskell]", f"source_roots = {quote(hs['source_roots'])}",
        f"modules = {quote(modules)}", f"spec = {quote(hs['spec'])}",
        "[haskell.flake_sources]",
        *(f"{quote(k)} = {quote(v)}" for k, v in hs["flake_sources"].items()),
        "[prompts]", *(f"{k} = {quote(v)}" for k, v in seed["prompts"].items()),
        "[launch]", 'backend = "embedded"',
        f"systemd_slice = {quote(private['launch']['systemd_slice'])}",
        "[launch.embedded]", 'public_origin_scheme = "http"',
        f'listen = "127.0.0.1:{port}"', f"session_secret_file = {quote(str(key))}",
        "[inference]", 'profile = "trial"', "[inference.providers.deepseek]",
        'backend = "deepseek"', f"credential_file = {quote(str(credential))}",
        "[inference.providers.deepseek.inference_limits]",
    ]
    for name, value in provider.get("inference_limits", {}).items():
        if type(value) is not int:
            raise ValueError("noninteger provider inference limit")
        lines.append(f"{quote(name)} = {value}")
    lines += [
        "[inference.models.flash]", 'provider = "deepseek"', 'model = "deepseek-flash"',
        'effort = "high"', "[inference.profiles.trial]", 'default = "flash"', 'allowed = ["flash"]',
    ]
    return "\n".join(lines) + "\n"


def _run(entry, args, cwd, logfile, deadline):
    _remaining(deadline)
    with logfile.open("xb") as log:
        _command([entry, *args], cwd, log, subprocess.STDOUT, deadline)


def _success(report, operation, kind):
    body = _read(report)
    value = body["result"].get("value", {})
    if (body["schema"] != 1 or body["kind"] != "exomonad-lifecycle"
            or body["operation"] != operation or body["result"]["outcome"] != "succeeded"
            or value.get("kind") != kind):
        raise ValueError(f"missing successful {operation} receipt")
    return value


def _key_path(session):
    if not re.fullmatch(r"sharing-[0-9a-f]{32}", session):
        raise ValueError("invalid pilot session")
    return Path(os.environ["XDG_RUNTIME_DIR"]).resolve(strict=True) / (session + ".key")


def _stage_project(workspace, files, deadline):
    paths = {Path(".exomonad") / path: contents for path, contents in files.items()}
    for path, contents in paths.items():
        target = workspace / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(contents)
    _git(workspace, "add", "--force", "--", *paths, deadline=deadline)
    _git(workspace, "-c", "user.name=Persona Qualification", "-c", "user.email=trial@localhost",
         "commit", "--quiet", "-m", "Stage Persona sharing pilot", deadline=deadline)
    revision = _git(workspace, "rev-parse", "HEAD", deadline=deadline)
    for path, expected in paths.items():
        stored = _command(["git", "--no-replace-objects", "cat-file", "blob", f"{revision}:{path}"],
                          workspace, subprocess.PIPE, None, deadline)
        if stored != expected or (workspace / path).read_bytes() != expected:
            raise ValueError(f"staged workspace differs from selected input {path}")
    return revision


def start(root: Path, scenario: str, entry: Path, config: Path, *, package: Path, config_sha256: str,
          deadline: float | None = None) -> dict:
    if deadline is None:
        deadline = time.monotonic() + 600
    _remaining(deadline)
    root = root.resolve(strict=True)
    entry = entry.resolve(strict=True)
    if scenario not in SCENARIOS:
        raise ValueError("unknown sharing scenario")
    selection = _package(entry, package, deadline)
    workspace = root / "workspace"
    if workspace.exists() or (root / "trial.json").exists():
        raise FileExistsError("trial workspace already staged")
    session = "sharing-" + uuid.uuid4().hex
    key = _key_path(session)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    private = _provider_config(config, config_sha256)
    files = _authored_inputs(selection["source"], scenario, deadline)
    defaults = tomllib.loads(files.pop(Path("config.toml")).decode("utf-8"))
    project = _project_config(private, scenario, key, port, defaults)
    _run(entry, ["new", workspace], root, root / "new.log", deadline)
    authored = workspace / ".exomonad"
    if _git(authored / "workspace", "rev-parse", "HEAD", deadline=deadline) != selection["workspace"]:
        raise ValueError("scaffold installed another workspace pin")
    files[Path("config.toml")] = project.encode("utf-8")
    revision = _stage_project(workspace, files, deadline)
    trial = {
        "scenario": scenario, "session": session, "base": selection["source"],
        "pin": selection["workspace"], "workspace": revision,
        "exe": str(entry), "runtime_descriptor_sha256": selection["sha256"],
        "workspace_bundle_sha256": selection["workspace_bundle_sha256"],
        "port": port, "key": str(key),
    }
    with (root / "trial.json").open("x") as receipt:
        json.dump(trial, receipt, indent=2)
    with os.fdopen(os.open(key, os.O_CREAT | os.O_WRONLY | os.O_EXCL, 0o600), "w") as secret:
        secret.write(secrets.token_urlsafe(48))
    _run(entry, ["init", "--workspace", workspace, "--no-attach", "--session", session,
                 "--report", root / "init.json"], workspace, root / "init.log", deadline)
    started = _success(root / "init.json", "init", "started")
    run_id = str(uuid.UUID(started["run_id"]))
    run_root = Path(started["run_root"]).resolve(strict=True)
    if (started["workspace"] != str(workspace) or started["session"] != session
            or run_root.name != run_id or Path(started["runtime_inputs"]) != run_root / "runtime-inputs.json"
            or (authored / "sessions" / session / "run-id").read_text().strip() != run_id):
        raise ValueError("init returned another run or workspace")
    runtime = _read(run_root / "runtime-inputs.json")
    if (runtime["kind"] != "exomonad-run-runtime" or runtime["schema"] != 1
            or runtime["profile"] != "production" or runtime["run_root"] != str(run_root)
            or {k: v["sha256"] for k, v in runtime["programs"].items()} != selection["programs"]):
        raise ValueError("run-owned programs differ from admitted package")
    _remaining(deadline)
    return dict(schema=1, scenario=scenario, run_id=run_id, run_root=str(run_root),
                workspace_path=str(workspace), authored_workspace=trial["workspace"],
                config_sha256=config_sha256, **selection)


def _state_runs():
    state = Path(os.environ.get("XDG_STATE_HOME", Path.home() / ".local/state"))
    return state / "tidepool/exomonad/runs"


def _launches(directories, deadline):
    for directory in directories:
        _remaining(deadline)
        if not stat.S_ISDIR(directory.lstat().st_mode) or directory.resolve(strict=True) != directory:
            raise ValueError("unexpected run directory")
        path = directory / "launch.json"
        try:
            info = path.lstat()
        except FileNotFoundError:
            continue
        if not stat.S_ISREG(info.st_mode):
            raise ValueError("run launch coordinates must be a regular file")
        launch = parse(path, path.read_bytes())
        session = launch.get("session")
        workspace = launch.get("workspace")
        if (type(launch.get("version")) is not int or launch["version"] not in (1, 2)
                or launch.get("run_id") != directory.name or str(uuid.UUID(directory.name)) != directory.name
                or not isinstance(workspace, str) or not Path(workspace).is_absolute()
                or not isinstance(session, str) or not re.fullmatch(r"[a-zA-Z0-9_-]+", session)):
            raise ValueError("inconsistent run launch coordinates")
        yield directory, launch


def _cleanup_owner(workspace, session, deadline):
    marker = workspace / ".exomonad/sessions" / session / "run-id"
    runs = _state_runs()
    # init publishes immutable coordinates before writing the workspace's run-id.
    try:
        expected = str(uuid.UUID(marker.read_text().strip()))
    except FileNotFoundError:
        directories = runs.iterdir()
    else:
        directories = [runs / expected]
    matches = [{"run_id": launch["run_id"], "run_root": str(directory)}
               for directory, launch in _launches(directories, deadline)
               if launch["workspace"] == str(workspace) and launch["session"] == session]
    if len(matches) > 1:
        raise RuntimeError("init attempted without unique admitted launch coordinates; cleanup unconfirmed")
    return matches[0] if matches else None


@contextmanager
def _administration_lock(stage):
    path = stage / "run-administration.owner.lock"
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as guard:
        info = os.fstat(guard.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
            raise ValueError("invalid run administration lock")
        fcntl.flock(guard, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if not os.path.samestat(info, path.lstat()):
            raise ValueError("run administration lock was replaced")
        yield


def _prelaunch_refusal(root):
    path = root / "init.json"
    try:
        contents = path.read_bytes()
    except FileNotFoundError:
        return None
    try:
        report = parse(path, contents)
    except ValueError:
        return None  # A lost init report may still have independently admitted launch coordinates.
    result = report.get("result")
    primary = result.get("primary") if isinstance(result, dict) else None
    if not isinstance(primary, dict) or primary.get("kind") != "prelaunch_runtime_input_refusal":
        return None
    reasons = {"missing_selection", "read", "decode", "unsupported_format", "invalid_path", "invoke",
               "owner_invalid_inputs", "owner_io", "owner_command", "protocol", "invalid_projection", "ambient_override"}
    if (set(report) != {"schema", "kind", "operation", "result"} or type(report["schema"]) is not int
            or report["schema"] != 1 or report["kind"] != "exomonad-lifecycle" or report["operation"] != "init"
            or set(primary) != {"kind", "run_id", "run_root", "workspace", "session", "reason", "message"}
            or primary["reason"] not in reasons or not isinstance(primary["message"], str)
            or result != {"outcome": "failed", "primary": primary, "cleanup": {"outcome": "not_requested"},
                          "completed_action": None, "status_publication_error": None, "observation_error": None}):
        raise ValueError("inconsistent prelaunch runtime-input refusal")
    return primary, hashlib.sha256(contents).hexdigest()


def _unadmitted_capacity(root, trial, refusal, key, deadline):
    primary, digest = refusal
    workspace = root / "workspace"
    run_id = str(uuid.UUID(primary["run_id"]))
    stage = (_state_runs().resolve(strict=True) / run_id)
    if (primary["run_id"] != run_id or primary["run_root"] != str(stage) or stage.resolve(strict=True) != stage
            or primary["workspace"] != str(workspace) or primary["session"] != trial["session"]):
        raise ValueError("prelaunch refusal identifies another workspace, session or staging root")
    session_dir = workspace / ".exomonad/sessions" / trial["session"]
    if session_dir.resolve(strict=True) != session_dir:
        raise ValueError("prelaunch session directory differs from the issued workspace")
    with _administration_lock(stage):
        # A refused retention can leave complete input products. Only later launch
        # and host authority contradict the lifecycle owner's observation.
        authorities = ("launch.json", "host-incarnation.owner.lock", "host-incarnation.json", "host-shutdown",
                       "compiler-owner.json", "compiler-owners", "compiler.sock", "resource-budget.json", "status.json")
        for path in [stage / name for name in authorities] + [session_dir / "run-id"]:
            try:
                path.lstat()
            except FileNotFoundError:
                continue
            raise ValueError("prelaunch refusal conflicts with issued launch coordinates")
        for _, launch in _launches(stage.parent.iterdir(), deadline):
            if launch["session"] == trial["session"] or Path(launch["workspace"]).resolve() == workspace:
                raise ValueError("prelaunch refusal conflicts with an admitted workspace or session")
        key.unlink(missing_ok=True)
        return {"outcome": "host_not_admitted", "staging_run_id": run_id, "session": trial["session"],
                "workspace": str(workspace), "init_sha256": digest}


def stop(root: Path, entry: Path, *, admitted: dict | None = None, deadline: float | None = None) -> dict | None:
    # Cleanup has an independent envelope even after the admission budget expires.
    if deadline is None:
        deadline = time.monotonic() + 180
    _remaining(deadline)
    root = root.resolve(strict=True)
    init_attempted = (root / "init.log").exists() or (root / "init.json").exists()
    if not (root / "trial.json").exists():
        if admitted is not None or init_attempted:
            raise ValueError("init attempted without a trial identity")
        return
    trial = _read(root / "trial.json")
    key = _key_path(trial["session"])
    entry = entry.resolve(strict=True)
    if str(entry) != trial["exe"] or str(key) != trial["key"]:
        raise ValueError("cleanup entrypoint or session differs from staged trial")
    if not init_attempted:
        if admitted is not None:
            raise ValueError("admitted host lacks local lifecycle coordinates")
        key.unlink(missing_ok=True)
        return
    workspace = root / "workspace"
    refusal = _prelaunch_refusal(root)
    if refusal is not None:
        if admitted is not None:
            raise ValueError("prelaunch refusal conflicts with the external admission")
        return _unadmitted_capacity(root, trial, refusal, key, deadline)
    owner = _cleanup_owner(workspace, trial["session"], deadline)
    if owner is None:
        raise RuntimeError("init attempted without unique admitted launch coordinates; cleanup unconfirmed")
    if admitted is not None and (admitted["workspace_path"] != str(workspace)
            or any(admitted[field] != value for field, value in owner.items())):
        raise ValueError("cleanup owner differs from the external admission")
    if (root / "result.json").is_file():
        preserve_attempt_stop(root)
    report = root / "stop.json"
    log = root / "stop.log"

    def release_after_observation(*, cli_failed=False):
        # Restart can select a new compiler before its host issues the next epoch.
        with _administration_lock(Path(owner["run_root"])):
            proof = capacity_evidence(root, owner)
            if cli_failed and proof["settlement"] != "failed":
                raise ValueError("stop exit disagrees with its settlement receipt")
            key.unlink(missing_ok=True)
            return proof

    if report.exists():
        try:
            return release_after_observation()
        except BlockingIOError:
            raise
        except EVIDENCE_ERRORS:
            pass
    if report.exists() or log.exists():
        attempt = uuid.uuid4().hex
        for previous in (report, log):
            if previous.exists():
                previous.rename(root / f"stop-{attempt}{previous.suffix}")
    try:
        _run(entry, ["stop", "--run-id", owner["run_id"], "--report", report], workspace, log, deadline)
    except subprocess.CalledProcessError:
        if not report.is_file():
            raise
        # The CLI also exits nonzero after a physically settled application failure.
        return release_after_observation(cli_failed=True)
    else:
        try:
            return release_after_observation()
        except UnavailableEvidence as error:
            raise RuntimeError(str(error)) from error
