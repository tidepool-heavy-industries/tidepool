# Getting started with Exomonad

`exomonad new` creates a project workspace with a pinned shared-source
submodule. `exomonad init` captures its configuration, prompts and source,
compiles the selected AgentSpec, and starts a fresh run.

## What you need

Linux, with Nix 2.27 or newer, systemd user services on cgroup v2, Bubblewrap and
tmux. The embedded backend serves the root conversation in a browser and calls
public Responses through the harness. Authenticate with `exomonad auth login`
using the ChatGPT plan token-sharing setup below.

Agents run shell commands as you. Read
[what Exomonad does not protect you from](../README.md#what-it-does-not-protect-you-from)
before pointing it at anything you care about.

### One-time machine setup: the resource slice

Every run is placed in one systemd user slice, `swarm.slice` by default, so a
swarm has an aggregate memory ceiling however many agents it grows. Give the
slice finite RAM and swap limits before the first run. Exomonad checks placement
before it executes anything and records the limits it found in
`resource-budget.json` in the run directory. `[launch] systemd_slice` in the
workspace config names a different slice.

## Build

Source development uses declared native Buck actions. Nix supplies the pinned
compiler and runtime tool closures; `just` forwards to the owning Buck targets.
Use a real Git checkout with initialized submodules and a provisioned per-checkout
`buck-out` bind mount. On swarm-01, run configure and build commands through
`swarm-build` as `inanna`; the [server build guide](../../docs/swarm-builds.md)
describes admission and output provisioning.

```bash
git clone --recurse-submodules https://github.com/tidepool-heavy-industries/tidepool.git
cd tidepool
# After provisioning this checkout's buck-out mount:
swarm-build bash scripts/buck2-configure.sh
swarm-build just --set native_profile production exomonad-build
```

`just exomonad-build` builds `//build/package:local_runtime` without starting
a run. The local entrypoint selects the host, compiler, stdlib sources and
browser assets from those declared build products. Configure materializes and
roots its selected Nix outputs before publishing `.buckconfig.local`.

From the Tidepool checkout, run the current local products directly:

```bash
swarm-build just --set native_profile production exomonad-run new /path/to/your/project
swarm-build just --set native_profile production exomonad-init \
  --workspace /path/to/your/project --no-attach
```

Use `swarm-build just --set native_profile production exomonad-run COMMAND ...`
for the other operations below. The runtime entrypoint supplies its matching
inputs through `EXOMONAD_RUNTIME_INPUTS`. See [the package guide](../../build/package/README.md)
for the local input contract. Compilation alone does not establish that a live
scenario or its cleanup succeeded.

Nix supplies pinned toolchain and source inputs; project binaries
come from the native actions above. The flake configures the public Cachix cache
for its declared outputs; availability depends on the revision. See the
[binary cache guide](binary-cache.md) for setup and coverage details. Stock
`codex` remains separately installed, with authentication outside project and
deployment artifacts.

## `exomonad new`: write a workspace

From the Tidepool checkout:

```bash
swarm-build just --set native_profile production exomonad-run \
  new /path/to/your/project
```

`exomonad new` takes an empty directory, which it makes a Git repository, or an
existing repository that has no `.exomonad/config.toml`. It refuses, and changes
nothing, when a workspace is already there. It writes:

| Path | What it is |
|---|---|
| `.exomonad/config.toml` | generated model defaults, source roots (`.` and `workspace`), modules, checks, and the jev-dsl flake source |
| `.exomonad/AgentSpec.hs` | generated project agent spec: tool declarations and the after-tool hook |
| `.exomonad/prompts/` | project-owned starter prompts |
| `.exomonad/workspace/` | pinned Git submodule from `tidepool-heavy-industries/exomonad-default-workspace` with shared Haskell modules, checks, and skills |
| `.agents/skills/` | links into `.exomonad/workspace/skills/`, where the client looks for skills |
| `flake.nix`, `flake.lock` | only when the project has none: one input, pinning jev-dsl |

The generated files and submodule pin belong in Git. After cloning, a teammate
runs `git submodule update --init --recursive` and then `exomonad init`.

Jev's operators are compiled from the jev-dsl revision the project's `flake.nix`
pins. When the project already has a `flake.nix`, `exomonad new` leaves it alone
and prints the input line to add and the lock command to run. Until the pin
resolves, a session still starts, without `J`, and the agent is told so.

The run's Compiler tmux window owns one resident GHC process by default.
It starts up to four transaction lanes, limited by the available CPUs.
To select two lanes and a higher rotation ceiling, set these values in
`.exomonad/config.toml` on a host with at least two available CPUs.

```toml
[compiler]
workers = 1
lanes = 2
rss_ceiling_mb = 10240
foreground_jobs = 2
```

`workers` counts GHC processes. Each process admits up to `lanes`
transactions, sharing its resident compiler state and RSS ceiling.
Ordinary World expressions and bindings can compile concurrently. Operations
that require exclusive access, including module declarations, wait for
other active compilations in that process. Cancelling one transaction
normally leaves the others running. A process failure interrupts unfinished
work on every lane in that process. The daemon starts a replacement
for later requests. It never replays accepted work.

`foreground_jobs` limits parallel work within a single foreground request.
A shared process has a fixed number of GHC runtime capabilities. The daemon
also limits the jobs it grants across all processes to available CPUs. A
lane count above one requires at least that many available CPUs.

All four settings must be positive. The rotation ceiling defaults to
7168 MiB per process and foreground requests get up to two jobs. Set
`lanes = 1` to serialize transactions. When you set `workers` above
one, each process defaults to one lane. The enclosing systemd slice limits
aggregate memory.
Measure RSS and rotation on your workload when raising concurrency. The
compiler trace records the daemon epoch, daemon and worker PIDs, worker slot
and lane, queue wait, service time and worker RSS.

An `AgentSpec` declares an agent's hosted tool record and child effect row. Each
typed request supplies raw input and selects its reply type at the compiled
request site. Spawning supplies that actual spec and creates an idle `AgentRef`;
a typed request starts work. Choose `SameDir` when the agent should share the
actual writable files, index, and HEAD. Choose a forked worktree when the task
depends on a selected committed source. Project delivery may use the optional Git
workflow in the workspace skills; general exploration does not require a
project role or delegation hierarchy.

## Agent specification

The conventional `AgentSpec` module exports `agentSpec`; `[haskell] spec` can
select another exported spec. When neither exists, the host installs its supported
notebook spec: `haskell` and `haskell_sync` with context-editing support, otherwise
only `haskell`. The obsolete `[haskell] tools` key is rejected: put the typed tools
record in an `AgentSpec` and configure its exported value. Typed tools and
actor-mailbox records are different DSLs;
malformed tool arguments return typed dispatch errors before the body runs.
Every installed function tool must select its model-facing text with
`presentWith`: use `presentWith id` for `Text` and `presentWith presentJson` for
structured output. The typed result remains separate from that text.

Use record updates on `defaultSpec` to opt into hooks. The generated coding
spec uses `afterTool` for selected command output. To act once per completed
model round, see the `afterTurn` example in
`.exomonad/workspace/skills/exomonad-agent-spec/SKILL.md`. It sends an
ordinary message to the executing agent. No supervisor runs by default.

Programmatic `Tidepool.Introspection.info` and `typeOf` return structured
declarations and canonical types when the notebook admits `Introspection`.
Standalone `exomonad check` is optional for diagnosis; `reload` performs
authoritative candidate validation before publication.

## Typecheck a workspace with `exomonad check`

```bash
swarm-build just --set native_profile production exomonad-run \
  check --workspace /path/to/your/project
```

This resolves the pinned sources and typechecks the configured modules without
starting actors. Add `--recipes` to run the workspace's checks in isolated
actor sessions. They can delegate to workers and use real tools. They make no
model calls.

Each configured check needs at least one counted assertion. Use `check` in
the recipe, `assertCell`, `awaitCell` or `awaitCellBy` for a predicate in an
actor's notebook, or `refuseCell` for an expected compiler rejection. The actor must
expose the notebook tool as `haskell`. A worker's terminal reply can finish
an ordinary `turn`, but it cannot confirm that a predicate returned. A bare
`assertThat` does not count toward coverage.

`Tidepool.Check.restart` closes the recipe's swarm and starts a fresh one
from the edited workspace. The repository and assertion count survive.
Acquire new actor handles after restarting. Resuming a real run uses that
run's captured sources.

## `exomonad init`: start a run


Startup captures the workspace's ordered source roots, pinned dependencies,
prompts and configuration into the new run. It compiles source automatically;
there is no separate preparation command. Each run owns its immutable source
revisions and original compiled entries. Editable files take effect through
explicit source reload or a fresh run.

Restart reopens the run's retained source, configuration and compiled originals.
Missing or changed retained inputs refuse restart; the host never replaces them
with the current project files.

Notebook cells have a cumulative CPU execution budget of 60 seconds by default.
Select a different positive whole number of seconds before starting a run:

```toml
[execution]
cell_cpu_seconds = 60
```

The run freezes this policy at startup and passes it to child actors. Cells,
agent specs and source reload cannot override it. Each cell's items, resumed
continuations and nested rendering share its budget; compiler work, waiting,
publication and cleanup do not consume it. Independent child cells and later
display expansions receive fresh budgets. Exhaustion fails the cell without
publishing its new bindings; prior public state remains usable for the next
cell. Enforcement is cooperative: collection and atomic native operations
finish safely before the cutoff is reported, so the limit is not a hard
wall-clock deadline. Limits must fit unsigned 64-bit nanosecond accounting.

Frozen workspace selection format 13 records the resolved policy. Older
selections require their matching binary or a fresh run; restart never adds a
new policy to an existing selection.

Select the embedded backend in the project's `.exomonad/config.toml`:

```toml
[launch]
backend = "embedded"
```

New workspaces select DeepSeekFlash with high reasoning. Choose the provider at
startup by updating the existing configuration. Preserve unrelated authored
settings, including Haskell source roots and spec selection, model aliases and
prompt paths:

```toml
[defaults]
model = { backend = "deepseek", model = "deepseek-flash" }
reasoning = { backend = "deepseek", effort = "high" }

[launch.embedded]
provider = "deepseek"
listen = "127.0.0.1:8080"
compaction_input_tokens = 500000
```

DeepSeek reads `DEEPSEEK_API_KEY` at dispatch, or an absolute protected
`credential_file` reference. Key contents never belong in configuration.
Optional `[launch.embedded.inference_limits]` overrides `max_output_tokens`
(default 65536), `connect_timeout_secs` (15), `total_timeout_secs` (300), and
`max_inflight` (4). These inference limits are separate from tool budgets.
For the legacy configuration above, model aliases share that declared provider.
An explicit `[inference]` profile instead admits its named providers and models;
its selected primary supplies the default model and reasoning. A catalog-only
configuration does not need a second `[defaults]` selection. A legacy configuration
without `[inference]` must declare `[defaults]`; credentials never select a model.

For an OpenAI run, select an explicit OpenAI model and reasoning pair instead.
For native ChatGPT plan authentication, sign in with a separate Exomonad record:

```bash
swarm-build just --set native_profile production exomonad-run \
  auth login --credential-file /absolute/private/path/chatgpt.json
```

Open the displayed authorization URL in a browser on the same host. The callback
listens on `127.0.0.1:1455/auth/callback`; `--port` selects another port. On a
self-hosted VM, the [official VM guidance](https://developers.openai.com/siwc/token-sharing-open-source/self-hosted-vms)
describes signing in locally and securely transferring the selected credentials
while preserving the VM's separate host ID. An SSH loopback port forward is a
possible alternative for this CLI, but has not been qualified here.

Select the native public Responses route explicitly:

```toml
[defaults]
model = { backend = "chatgpt_plan", model = "gpt-6.1-sol" }
reasoning = { backend = "chatgpt_plan", effort = "high" }

[launch.embedded]
provider = "chatgpt_plan"
credential_file = "/absolute/private/path/chatgpt.json"
```

This uses `https://api.openai.com/v1/responses`, with full request history,
`store = false`, and `stream = true`. The credential record belongs to Exomonad;
existing Codex credentials do not grant this flow's ChatGPT plan permission.
Exomonad uses function tools with direct arguments: notebook cells receive a
`source` string, and authored raw handlers use their declared text field. Each
provider call receives its actual result before the next inference; the provider
does not select a `delivery` mode or receive an `async` declaration. Independent
calls may execute concurrently under their host scheduling rules. A background
command returns its existing job launch receipt; completion arrives separately.
Live provider workflows require their own executed acceptance evidence.

Configure `[launch.embedded]` with `listen`, `credential_file`, and optional
`compaction_input_tokens` (default 500000). This is the reported input-token
threshold for plain-text compaction, not a provider context-capacity limit.
The listener must use loopback or a local Tailscale address. File paths must be absolute;
`asset_root` must contain the verified browser assets. The local runtime
entrypoint supplies its declared assets through `EXOMONAD_RUNTIME_INPUTS`. The host checks
source, schema, and asset identities before listening. Provider authentication is
independent of browser access. Declare the provider explicitly. Legacy configuration
without a provider keeps its OpenAI interpretation; it does not adopt the new
workspace default.
The private Codex inference bridge, `provider = "codex"`, and `codex_auth_file`
configuration have been retired. Migrate with `exomonad auth login` and
`credential_file`; existing Codex credentials are not reinterpreted.
For automatic browser access from your Tailscale devices, pin the browser URL
and configure an explicit numeric Tailscale user allowlist:

```toml
[launch.embedded]
public_origin = "http://swarm-01:8080"

[launch.embedded.browser_auth]
mode = "tailscale"
allowed_user_ids = [123456789]
```

Replace the URL with your listener's browser URL and the ID with your Tailscale
user ID. The pinned URL prevents another website from using browser access
through DNS rebinding. This mode requires a listener
address assigned to `tailscale0`, verifies the actual remote device through the
local Tailscale daemon, and rejects tagged, shared, and local-self peers. It does
not use `session_secret_file`. Access is rechecked during live browser streams.
For secret-based access, omit `browser_auth` and supply an absolute
`session_secret_file`; the browser signs in with that file's contents.
Typed model and reasoning selections remain in `[defaults]`. The workspace's
`[models]` role aliases resolve once at startup; authored children use typed
choices from their admitted family and model grants or inherit their parent's
current selection. A selected inference profile can include several providers;
the frozen catalog and each actor's permissions govern those choices. Changing
that catalog requires a new run. Backend selection is configuration; `init`
has no `--backend` flag.

Provider usage observations retain missing and explicit-null counters separately
from reported zero, including cache hits. The legacy SQL cost field is not a bill;
its zero value does not establish free inference. No price or missing token count
is inferred. Live cache effectiveness and cost require actual provider evidence.

```bash
swarm-build just --set native_profile production exomonad-init \
  --workspace /path/to/your/project
```

The first live run is operator-driven: start it when ready, open the browser
listener reported by the host, authenticate using the configured mode, and submit
the root task there. Embedded implementation and focused checks do not by
themselves establish full engine acceptance. Selecting this backend for a
workspace does not change the generated default or publish a release.

`exomonad init` scaffolds nothing. With no workspace it stops and says to run
`exomonad new`. With one, it captures the workspace, starts a tmux session named
after the project, and prints where things are:

```
log:     …/.exomonad/logs/<run>.jsonl
status:  ~/.local/state/tidepool/exomonad/runs/<run>/status.json
attach:  tmux attach -t exomonad-<project>
stop:    exomonad stop --run-id <run>
```

`XDG_STATE_HOME` replaces `~/.local/state` when set. Its absolute directory must
already exist with a durably established parent link; Exomonad creates and
confirms storage below that boundary. Without it, the existing home directory
owns creation of `.local/state/tidepool`. Explicit `host --run-root` and command
resource service directories must likewise be established by their launch
owner before startup; missing roots are refused before mutation.

Run journals, retained executables and managed worktrees live under this durable
state root; deleting
`~/.cache` does not delete a new run. Older runs remain at their recorded cache
paths. Use their explicit `--run-root` for host recovery or cleanup. If a
workspace still has managed worktrees in the old cache, `exomonad init`
refuses to start a separate state-root run until that work is inspected and
retired; it does not move or delete the old tree automatically. `exomonad proxy`
discovers live sessions in both roots and refuses an ambiguous session name.

The host is a restart-bounded per-run systemd user service. The tmux session has
a `Host` window following that service and a `Compiler` window running the
Haskell compile service. Embedded root and child conversations appear in the
browser.

| Option | Effect |
|---|---|
| `--session NAME` | name the tmux session |
| `--no-attach` | start, print the connection details, and return |
| `--recreate` | replace an existing session of that name |
| `--model`, `--effort` | override the workspace config for this run |
| `--workspace PATH` | start in another project |

## While it runs

**Drive it from a terminal.** `exomonad proxy <session> cell.hs` submits one Haskell
cell to the running session as a resident operator with its own persistent
bindings; `-` reads the cell from standard input and `--actors` prints the actor
graph. See [the operator interface](operator-http.md).

**Change code without restarting.** Edit ordinary `.hs` definitions and workspace
prompt files, then call the authored synchronous reload field (`reload` in the
shipped editable specs). This ordinary `Sync (Call ...)` endpoint uses
`standardReload`; its name is not reserved. `also_check` adds modules to validation.
Synchronous notebook cells can call `reloadSource []` or typed `reloadSourceWith`
options. Custom synchronous handlers can compose `reloadHandler`; asynchronous
cells and programmatic calls cannot activate drafts.
Reload never commits files implicitly; Git commits are a separate choice.
It prepares source, AgentSpec handlers and workspace prompts together. Changed configuration replaces notebook bindings
with a fresh notebook; unchanged configuration preserves them. Keep definitions
you want to retain in `.hs` files. Conversation and the published memory block
persist. Reload does not rerun startup or refresh memory; memory writes need
their own explicit context refresh.

Tool surface changes refuse with a diff by default. Set
`accept_cache_invalidation` to true to approve supported additions, removals,
renames, reordering and schemas after provider validation. Runtime grants and
typed actor protocols remain enforced. Retirement consent is separate: `force`
defaults to false, so active dependent work or registrations refuse reload without
stopping resources. `force: true` authorizes retirement of the captured dependent
set and needs no earlier preview. It does not grant surface consent or authorize
stopping independent resources.

Preparation failure and preflight refusal stop nobody. Read the retirement receipt
for exact blockers and actual stop and cleanup outcomes. A reopened generation can
include settled partial stops; those resources remain stopped. Pending or uncertain
cleanup keeps admission fenced until the owning attempt is reconciled. Read the
publication receipt: a confirmed commit with a projection repair warning is still
committed; an uncertain commit requires reconciliation rather than blind replay. Already-issued
work and existing children remain pinned; fresh-context children select the
published source. Captured-only children remain frozen. Source-backed actors may
add, edit or remove modules inside declared roots; required missing imports fail
without resurrecting old modules. The pinned Tidepool library, root launch
configuration, package pins, external services and capability grants remain fixed
launch inputs.

**See what is live.** The agent's `status` tool, with `view: "detailed"`, shows
which spec is installed and from which file and revision, retained command jobs,
bindings, and whether the
source on disk has drifted from what is loaded.

**Read the trace.** `.exomonad/logs/<run>.jsonl` is a structured trace: run, actor,
tool call, cell, unit. By default it includes cell source and tool results in
full. `EXOMONAD_TRACE=info` leaves content out. The directory is ignored by Git.
Ordinary traces also include compact cell preparation/sealing timings and typed
failure observations. `exomonad run-map RUN_ROOT --json` reports those observations
and the adjacent `<run>-trace-health.json` coverage snapshot. Missing records,
queue loss or an incomplete tail remain unknown coverage, not successful work.

The model-facing Haskell tool accepts source text. A provider's transport may
encode that text in a JSON `source` field; this wire representation alone does
not mean the model generated JSON escapes. Inspect the provider's actual native
request format before attributing escaping cost to the model.

## Lifecycle reports

`check`, `init`, `restart` and `stop` accept `--report /absolute/path.json`.
The destination must be new; it is reserved privately before admission so an
existing receipt cannot trigger a repeated operation. `init --report` also
requires `--no-attach`. Human output remains available for terminal use.

The schema-1 `exomonad-lifecycle` report carries the operation and its typed
result. Startup returns the issued run, status and operator socket; stop confirms
the ordered host, lease, compiler and tmux cleanup observations. A failed check
can retain a completed source action separately from unconfirmed compiler cleanup.
If fresh `init` issues a run and runtime-input retention fails before launch
admission, `result.primary.kind` is `prelaunch_runtime_input_refusal`. Its
`run_id`, `run_root`, `workspace` and `session` identify the attempt. The
`reason` classifies the failure and `message` carries the diagnostic. Cleanup
is `not_requested`. Partially retained runtime products and GC roots can remain.
Keep the report and process exit status together. Missing or incomplete evidence
is not permission to replay; use the recorded run and operator operation identities.

## Stopping and cleaning up

Run startup, restart and stop take a per-run administrative lock. An overlapping operation refuses immediately; the launched host uses its separate lifetime lease.

Use `exomonad restart --run-id <run>` to reopen the same run with its retained source, configuration and runtime products. It verifies and reuses the selected live compiler service. A successor compiler epoch is admitted only after the predecessor has a successful complete retirement receipt. Missing or inaccessible owner evidence, an unexpected endpoint, and unconfirmed compiler-owner loss refuse restart and retain evidence for inspection; automatic recovery from compiler loss is unsupported. `init --recreate` creates a fresh run after orderly retirement of the previous one.

Runs admitted under the previous outer tool-envelope contract cannot resume
under the function-result contract. This is an installed-contract refusal even
when the lifecycle journal is version 5. Preserve the old run and its owner
evidence; use its matching retained runtime for inspection and orderly cleanup,
then start a fresh run from the preserved authored source and memory. Runs
admitted under the current contract retain the same-run restart path above.

After restart, operator workbench IDs belong to the previous host service and
cannot be reused. The proxy preserves and refuses its old Pending or Ready
selection, including with `--fresh`. Use the current socket to create a workbench
or submit ordinary input to the exact resumed model actor; see
[operator attachment](operator-http.md).

A fresh diagnostic run can select the bounded fail-stop profile explicitly:

```toml
[launch]
run_resource_profile = "diagnostic"
```

This profile admits one run slice before starting its compiler. The host and
owned compiler share a 24 GiB aggregate cgroup limit, with `MemoryHigh` equal to
`MemoryMax`, zero swap and a four-CPU quota. There is no lower soft-throttling
band; the kernel may still reclaim memory at the hard boundary. The profile
refuses missing or mismatched controls and never silently raises the limit.
Compiler worker rotation remains separate; the default is one worker, and
`[compiler] foreground_jobs = 2` is appropriate for this diagnostic CPU budget.
The shared command-resource service and its independently granted command
allocations stay outside the run slice and outside its 24 GiB accounting.

Diagnostic hosts do not automatically restart after any failure. Before the
compiler starts, the run registers a process-free systemd failure target. Either
leaf's failure activates this target, which stops the exact run slice and its
host/compiler leaves; each leaf uses `OOMPolicy=kill` and inherits the manager's
normal bounded stop grace (90 seconds on the qualified host). Intentional host
shutdown must finish before the compiler owner closes; the diagnostic profile
does not shorten that graceful-shutdown budget.
The host also binds to the exact once-only compiler scope, so a compiler lost
between readiness verification and host launch cannot be restarted by that
launch. The once-only scope is the launch gate; the failure target is a stop
signal, not a permanent latch against empty-slice activation. Forward process
verification also requires the same active scope invocation. The aggregate hard
limit remains enforced throughout. This is manager-owned
fail-stop, not atomic kernel OOM grouping across sibling units. Killing the
compiler owner can leave retirement unconfirmed. Same-run diagnostic restart is
conservatively refused; retain cleanup evidence and start a fresh run after
explicit recovery instead of replaying previously accepted requests. A SIGKILL alone is not classified as OOM. Inspect the retained systemd
journal, selected `launch.json`, and immutable `run-resource-observations/`
records; `run-resource-observation.json` points to the latest observation.
A missing or inaccessible observation is retained as unavailable, never as
confirmed cleanup. The ordinary profile retains its existing restart policy.
These settings apply only to the new run's runtime-configured child slice;
they do not change infrastructure slices or an existing run's selection.

Use `exomonad stop --run-id <run>` for intentional shutdown. It stops the supervised host, observes physical host lease release, requests STOP for the exact selected compiler epoch, and waits for worker and socket retirement, daemon reap and source settlement before removing tmux. An incomplete cleanup retains the remaining processes and owner evidence. Compiler epoch evidence is selected by `compiler-owner.json` under the run and retained in a fresh `compiler-owners/<UUID>` directory outside the immutable runtime input inventory.

Stopping only tmux leaves the supervised host running. A host failure restarts
with backoff and a finite retry limit. Embedded host recovery reopens the same
run under its exclusive incarnation lock and follows the exact root startup
chain. It verifies the accepted source and compiler-issued bootstrap identity,
then observes the public manifest owner and Store owner independently. The new
root retains its installed executable entry without evaluating it until the
manifest, Store binding, and ApplicationBound journal event are durable. Only
then can the host attach the retained conversation and accept new work.
Actors whose evidence cannot be verified remain visibly unavailable. Run
status records recovered
predecessor and successor identities, lost live state, and a bounded resource
service snapshot with retained allocations and cleanup failures. It also
samples run-directory storage through a bounded walk and reports when that
sample was truncated.
Recovery requires version 5 records in `actor-lifecycle.v2.jsonl`, including
its durable creation marker and atomic root startup intent. Older formats,
including version 4 raw compiled-program hashes, are refused without rewriting
their evidence. There is no automatic journal migration; renaming an old
journal does not make its ownership evidence sufficient. Historical Codex backend records are read-only diagnostic evidence; launches
and recovery are refused without rewriting those records.
Live Haskell values, requests, watches, and bindings are reported lost rather
than reconstructed. Unresolved tool calls are not replayed automatically.

Recovery requires the exact startup chain and independently observed owners.
An initializer whose completion cannot be established is not rerun automatically.
Missing or changed evidence leaves the run unavailable. Retain the failed
run's artifacts for inspection and confirmed cleanup. Host incarnations are
never rolled back to bypass missing ownership evidence.

A stopped run's live heap and handles are gone. Durable command ownership,
cleanup failures, accepted source, and process evidence remain until retirement
is confirmed. The resource service reconciles its journal with delegated
cgroups before granting new work.

Source imports copy tracked working files (including locally edited or ignored
tracked files) and ordinary untracked files. Ignored files are omitted.
Untracked nested repositories require an explicit Git ignore rule or source
exclusion so that their working files are never silently dropped. Tracked
submodules are selected from their own Git
index. Source imports preserve symlinks as links and preserve hard links and
sparse files where supported. Before copying, the host budgets selected logical
file size or allocated blocks, whichever is larger, and requires free space for
that budget plus a reserve. The defaults are 8 GiB per import and 16 GiB free
after import; `[launch.source]` can set `max_import_bytes` and `min_free_bytes`
for a workspace. These are conservative admission policies, not a disk quota
for later actor writes. The host reports the selected budget, free space, and
copy method when admitting or refusing an import. Large build artifacts should
live outside source or in the separately mounted build directory.
`exomonad cleanup` inspects a stopped run's build storage and never touches source
or Git state. `exomonad run-map` reads a run's recorded artifacts without starting
or attaching to anything.

Retired managed worktrees retain sealed source layers rather than eagerly copying
the whole checkout. The [worktree registry](../../exomonad/worktree/src/registry.rs)
records that custody; [retirement and restoration](../../exomonad/worktree/src/create.rs)
preserve the layers and materialize them on demand. A retained checkout path is
not an ordinary readable working tree until restoration finishes. Inspect a
child's committed work through the shared Git namespace and typed observation.

[Copy admission](../../exomonad/node/src/copy_admission.rs) serializes cooperating
copies on a filesystem; [source import](../../exomonad/host/src/actor_host/workspace.rs),
[compaction](../../exomonad/host/src/actor_host/overlay_resource.rs) and worktree
restoration acquire it before materializing files. It does not bound later writes
or total durable retention. Before claiming bounded storage across repeated runs,
retain a repeated fork/retire/cleanup inventory and restart restoration evidence,
including staged and unstaged changes, submodules and untracked work. ENOSPC
checks must exercise import, publication, retirement and journal writes while
preserving the previous authoritative state. Reclaim only after confirming that
live writers, mounts and retained readers no longer depend on the resource.

`exomonad run-map <run-dir> --perfetto` exports recorded host trace metadata for
Perfetto. Use `--since 15m`, `--actor ID@INCARNATION`, `--execution ID`, or
`--call-id ID` to bound the timeline. `--from-unix-ms` and `--until-unix-ms`
accept UTC Unix milliseconds. Selector flags filter timeline events while the
actor inventory and review retain their normal scope. The export includes
trace source file and line references plus counts for time cutoff, selectors,
the timeline limit, and unclassified records. It uses fixed event labels and
exports metadata only; model input, output, errors, and arbitrary log messages
are not included. It draws duration spans only for known tracing close records;
other durations stay attached to instant events. It does not make missing
identifiers into causal links. Usage remains unknown until a harness-owned
evidence export is available.

## Where to go next

- [The workspace package in depth](../examples/workspace/README.md), with a
  fuller example: orchestration modules, prompts, recipe checks.
- The skills, which are the manual an agent reads:
  [Jev](../examples/workspace/.exomonad/skills/exomonad-jev/SKILL.md),
  [the agent spec](../examples/workspace/.exomonad/skills/exomonad-agent-spec/SKILL.md),
  [the workbench](../examples/workspace/.exomonad/skills/exomonad-workbench/SKILL.md),
  [delegating](../examples/workspace/.exomonad/skills/exomonad-agent-work/SKILL.md).
- [The glossary](../../docs/GLOSSARY.md), for what the words mean here.
