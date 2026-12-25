# Native Buck build migration

## Approved local workflow on swarm-01

The current accepted workflow uses the checkout's pinned Nix toolchain and
local Buck execution. NativeLink is running, but project closure, isolation and
cache gates remain pending. Keep Buck remote execution disabled with
`--local-only -c remote.enabled=false`; do not use the bootstrap platform file
to configure the project worker.

The checkout must be a provisioned Git checkout with `buck-out` bind-mounted to
its own directory on `/srv/build`. For a new inanna-owned checkout, run
`swarm-checkout-storage provision "$PWD"`; do not hand-create mounts or replace
active outputs. Before any Buck invocation, run `findmnt --mountpoint "$PWD/buck-out"`
and stop if it is not a mount. Develop and build as `inanna`. Use `swarm-build`
for the admitted `build.slice` scope; it enters the scope and runs the command
as `inanna`. The first Buck command, including metadata queries, must run
inside that scope so the Buck daemon shares its admission boundary.

Prepare the selected pinned outputs and configure inside the admitted build
environment. Configure realizes every selected output and registers a durable
Nix GC root before publishing `.buckconfig.local`:

```sh
swarm-build bash scripts/buck2-configure.sh --tests
swarm-build bash scripts/buck2-run.sh build --local-only -c remote.enabled=false \
  //tidepool/repr:tidepool_repr
```

Then retain the unit journal, exact command, source OID, selected and executed
test counts, exit status and log before reporting. Building a `rust_test` target
only links its executable; use an accepted focused runner to execute tests.
Do not claim remote qualification from local results.

### Checkout output custody

`scripts/buck2-run.sh` holds a checkout lease from configuration validation
through command exit. Ordinary `just build //pkg:target`, `just typecheck PACKAGE`,
`just check` and `just exomonad-build` return only a status and share the lease.
Buck schedules
these builds and their dependencies. It can still queue conflicting commands.
Use matching profiles, stable inputs and separate resource admission for each
invocation. Additional flags such as `--out` or `--show-full-simple-output`,
custom configuration files and other command forms take the exclusive lease.

`buck2 run` and `buck2 test` require exclusive access through the last case,
successor executable launch and cleanup. Their runners can reopen paths a
later build would replace. `scripts/buck2-configure.sh` also takes the exclusive
lease after entering its pinned shell and before preparing or publishing a
generation. Use independent provisioned checkouts to overlap such commands.
Source cleanliness remains independent of output custody.

The short-lived Python supervisor owns the `fcntl.flock` descriptor; its children
and Buck daemon do not inherit it. INT/TERM forwards to the command and the lease
remains held until that child exits; cancellation while waiting starts no
command. The existing Buck and native runner owners remain responsible for their
child cleanup. The persistent lock inode is `.buck2-toolchains/output.lock`;
do not delete or replace it while a command may use the checkout.

Use the supported script/Just entrypoints. Direct ambient Buck, sourcing the
entrypoint shell, manual output deletion and raw executables launched from
`buck-out` bypass the lease. Tests holding the lease cannot invoke another build
in the same checkout; use a separate provisioned checkout for that work. The
lease protects synchronous commands, not a service deliberately left running
after its command returns. SIGKILL or a supervisor crash can release the lease
before an orphaned child settles; verify and settle surviving work before
starting another command. The supervisor does not claim arbitrary service cleanup.

### Quick Rust feedback

Use `just typecheck exomonad-workspace` to check a library. For a binary-only
package, `just typecheck exomonad-cli` selects its binaries. Add
`--with-unit-tests` to check the corresponding unit harnesses as well. To check one target, pass a build
label from `just check-plan PACKAGE`, such as
`just typecheck //exomonad/host:exomonad_host`. Multiple selectors share one
Buck invocation. These commands request Rust `[check]` diagnostics. Use the
counted test command for execution and `just check` for full compile coverage.

### Test profiles and link inputs

Ordinary `just test-lib`, `test-target`, `test-bin`, `test-native`, `quick` and
`suite` commands explicitly select and report `fast-dev`. Select production
through the owning family, for example:

```sh
swarm-build just --set native_profile production test-native \
  //exomonad/actor:exomonad_actor_pure_tests \
  --exact after_tool::tests::malformed_annotation_fields_are_refused --expected-count 1
```

Or pass `--profile production` before the command to `scripts/native-workflow.py`.
The same Just variable selects the profile for
`build`, `probe-opacity-check`, the script test recipes and `exomonad-build`;
`just --set native_profile production build LABEL` requests an optimized build.
Raw `buck2` commands select their configuration directly. Frozen qualification
still requires its explicit matching `--expect-profile`; a fast-dev result does
not qualify production bytes.

Fast-dev compiles test harnesses at O0, including engine unit tests that compile
their owning code again. The production libraries of `tidepool-codegen`,
`tidepool-repr`, `tidepool-heap` and `tidepool-toolchain` remain O3 and are reused by consumers. This
policy follows package identity and rule kind, so renaming a target cannot
change its optimization. Production selects O3 throughout and GHC `-O2`; debug
selects O0 throughout. Third-party Rust targets retain the pinned toolchain's
existing optimization policy.

In fast-dev, `build/native_profile.bzl` enables local rustc incremental
compilation for the resident libraries, their unit harnesses and the CLI.
Buck retains this state per action in the checkout and disables cache uploads
for those actions. Integration tests, third-party code and the production
and debug profiles stay nonincremental. Reuse a configured checkout for
successive edits. A new worktree has to establish its own incremental state.
Output maintenance or checkout retirement can discard that state.

Native linking retains the pinned GCC driver and selects the declared Nix LLD
output through its rooted binary directory. Configure refuses a missing LLD
executable and retains that output with the generation; ambient linkers do not
substitute for it. Reconfigure after this input changes.

Measure first profile materialization, cached compilation, and counted
execution separately. A cold fast-dev graph cannot establish steady-state
edit latency. Native profiles select separate target and execution platform
configurations in the same Buck daemon. Switching profiles preserves the
other profile's materialized outputs, including compiler workers and build
scripts. Budget for a cold build and separate disk use for each profile.
Rebuilding within one profile can still replace its executables. Keep the
checkout output lease through their use. Compiler-free focused cohorts should
declare only their actual runtime resources. Full configure still materializes
its wider selected toolchain and is a separate setup cost.

### Worker builds and parallel acceptance

Workers run their own affected-target builds and focused tests through the
admitted commands. There is no build-owner approval queue. Compile test targets
as soon as a coherent change is ready, including test callers of changed APIs;
then execute the relevant counted tests. Source-only handoffs are explicitly
unqualified, not a default stage that waits for an entire wave to finish.

Before launching expensive work, inspect active jobs, their enclosing cgroups
and host headroom. Run independent work concurrently when measured peaks fit
both the enclosing limits and the host reserve. Coordinate only actual conflicts:
shared writable checkout or output state, configuration publication, overlapping
resource demand, or a frozen acceptance run whose inputs must remain unchanged.
Use provisioned checkouts and stable profiles to preserve Buck reuse. Do not
bypass admission or change host limits to obtain capacity.

For an edit/check loop, select the smallest affected test targets; building a
production library alone does not compile its test callers. The local runtime
is a separate production consumer: build `//build/package:local_runtime` when its
host/compiler/source/assets contract changes, with an explicit native profile.
It has no libtest, automation-browser, fixture or prepared-catalog dependency.
Record a concrete constraint when deferring a check; an idle coordinator or an
inherited single-build convention is not a constraint.

The existing system `build.slice` admits all 32 CPUs for the Buck daemon and its
descendants, with 80 GiB memory high, 96 GiB maximum and 2 GiB maximum swap. The existing user
`tidepool-completion-build.slice` admits all 32 CPUs, with 96 GiB memory high,
104 GiB maximum and 2 GiB maximum swap. These are separate enclosing budgets;
their sum is not additional physical memory. Verify the loaded properties
before using these host-specific values.

Keep Buck clients and the owned Buck daemon in `build.slice`. Launch frozen
acceptance through its canonical qualification owner with explicit `--jobs`,
`--delegated-service` and
`--service-slice tidepool-completion-build.slice`; see
`build/package/README.md`. The client may start through `swarm-build`, while
the existing isolated runner asks the user manager to admit each actual test
and its descendants into a separate service in the larger slice. This
preserves counted execution, per-case deadlines and complete process cleanup.
Verify the test process cgroup rather than inferring it from its client.

Owned resident compilation in a delegated test service places the frontend and
its compiler descendants in `compiler-owner`. The declared isolated runner
execs each libtest in a fresh sibling `test` cgroup after checking its exact
service, parent process and compiler executable. This keeps the delegated
service root empty, so a test can create its production local command resource
owner without adopting a shared external service. The same service deadline
and control-group cleanup cover both subtrees. The case report retains the
child placement and the declared helper/interpreter identities. This path
requires systemd's `DelegateSubgroup` support; failed delegation refuses setup.

Start with three concurrent heavy hosted cases and schedule independent
lighter native work alongside them. Observed hosted cases have reached about
18 GiB per process tree; old live hosts also consume the user slice. Retain
each service's peak before it is collected, monitor both enclosing slices,
and keep roughly 20 GiB host memory available for transient growth, SSH and
the OS. Increase concurrency only when the measured peaks fit. All CPUs may
execute useful independent work; one serial compiler phase does not become
parallel merely by assigning it more CPUs.

Parallel semantic acceptance records shared-load wall times. Dedicated timing
comparisons retain their own admission conditions. Do not rerun already
qualified batteries solely to occupy idle CPUs, or change the bytes or
deadlines of an in-flight frozen cohort.

## Historical remote-execution evidence

The following is retained as evidence for the exact 2026-09-30 revisions and
environment only. It does not qualify the current checkout, broader targets,
the current host admission path, or NativeLink's pending project isolation and
cache gates.

The focused run used Tidepool
`d9d82f46ff5f702a16257c2dd9e42fe745e27265` and harness
`814b1697226344e8fd16196666e41c184a73531d`, Rust 1.93.0 and GHC 9.12.2.
Rust compilation executed 36 remote actions; the unit test target compiled with
20 remote actions; the Haskell library executed two remote actions. Those builds
had zero local actions. The remote test profile executed the test binary on the
worker with `--remote-only`: all eight tests passed, and the worker journal
records the invocation. A second independent local checkout reused 36 actions
from cache. Changing its Rust source executed two new remote actions; restoring
that source and requesting the Rust and Haskell libraries reused all four
required actions from cache. This is historical evidence for those focused
targets and revisions only.

## Select targets for the claim

Choose the consumer and behavior the change must establish before choosing a
command. A target listing establishes availability, a linked executable
establishes compilation, and a counted run establishes only the selected
executed cases. Component checks, interactions across components, corpus
agreement with GHC, and frozen release qualification answer different questions.
Use the smallest target that can expose the changed behavior and its relevant
failure path; expand when dependencies or unresolved risk justify it.

Trace source registration as well as dependency edges. A passing package command
does not establish that a newly added module, fixture or integration target was
compiled or selected. Verify the production consumer, generated target inputs,
actual test discovery and nonzero execution count. Resolve uncertainty through
the owning metadata or runner rather than another broad build.

The `justfile` is a thin frontend to the declared native Buck graph.
Cargo metadata and `Cargo.lock` remain authoritative for Rust package versions
and dependency edges. `scripts/buck2-first-party.py --package NAME` generates a
bounded set of native Rust targets; `scripts/buck2-reindeer.sh` generates the
locked third-party crate graph. Their `--check` modes fail when the committed
graph is stale. Do not wrap Cargo or Cabal workspace builds in opaque Buck
`genrule` targets.

Regenerate or verify the initial slice in the pinned development shell:

```sh
bash scripts/dev-shell.sh scripts/buck2-first-party.py \
  --package tidepool-atomic-write --package tidepool-repr
bash scripts/dev-shell.sh scripts/buck2-reindeer.sh
```

Add `--check` to either command to verify generated inputs without retaining
regenerated output.

For an unpublished Harness revision, export the exact commit into an absolute
evidence directory. A local Git flake can omit empty gitlink directories that
the GitHub archive retains.

```sh
git -C "$harness_repo" archive --format=tar --prefix=source/ -o "$evidence/harness.tar" "$rev"
nix store prefetch-file --json --unpack --name source "file://$evidence/harness.tar"
```

Use the returned hash for the canonical `harnessWeb` lock and the store path
for `buck2-reindeer.sh --local-harness-source --harness-source-override STORE_PATH`.
Run its `--check` with the same options. Commit the portable graph generated by
`buck2-reindeer.sh` with its default Git source. After publication, compare the
hash against `nix flake prefetch --json "github:tidepool-heavy-industries/exomonad-harness/$rev"`
with a fresh `XDG_CACHE_HOME` to verify a separate public fetch.

The native first-party graph covers the packages in
`scripts/buck2_cargo_features.py`. Local development/backend/test-support
features are retired: unsupported local features fail with package/root/edge
diagnostics rather than entering a global feature union. Dev-only support
remains on dev dependency edges. Source-only generation and target availability
are distinct from accepted execution evidence.

`build/native-targets.json` is generated from Cargo metadata and the reviewed
module ownership walk. Registered native wrappers own libtest discovery,
nonzero counts, bounded isolated execution and reports. Haskell target/module
rosters come from Cabal through `scripts/buck2-haskell-components.py` and execute
shared Tasty trees. Test GHC packages are separate from the production worker's
package environment. Configure with `--tests` to prepare and retain
`.#buck-test-ghc`, `.#buck-haskell-test-closure` and `.#buck-jev-sources`
for host tests. The test runtime closure retains both host and production GHC;
production worker compilation still uses its production toolchain alone.

Generated protocol/effect/fixture/corpus outputs are native provider artifacts.
Fixed prepared fixtures and the twelve corpus cohorts are runtime directories,
rather than Rust embedded blobs. Compile-fail controls are native positive/
negative compiler actions. `just fixtures-check [COHORT...]` selects the
existing cohort targets and their independent native GHC oracle; no updater,
ambient Cargo/Cabal runner or checked-in prepared inventory remains.

Native formatter/Clippy and optimizer-probe actions preserve the corresponding
source obligations. `just check` links native consumers without running tests;
`just verify` is broad integration, reserved for integration boundaries.
Empty Cargo harnesses remain compile-only and cannot count as passing tests.
See `bridge/haskell/tests.md` for current suite/resource interfaces.

Use `just check-plan PACKAGE...` to inspect a bounded package selection and
`swarm-build just check PACKAGE...` to compile its production, unit, binary-test
and integration consumers from `build/native-targets.json`. Dependencies compile
as libraries; their own `cfg(test)` and integration targets enter the check only
when their packages are selected. For an API change, inspect callers in test
modules too and include their owning packages in `check-plan`. Omitting packages
retains the complete compile check. A focused `test-lib` run does not compile
integration callers of the same public API; include their owning packages in
the compile selection when that API changes. The generated roster and runner
discovery own target labels and test names; do not infer a `:unit_tests` label
from a package name. Continue with the smallest counted behavioral selections
after compilation.

Additional focused execution targets include:

| Target | Execution boundary |
| --- | --- |
| `//tidepool/codegen:codegen_publication_preparation_tests` | Six counted promotion, exact visibility, custody and mutation-witness tests; no compiler worker |
| `//tidepool/runtime:runtime_admission_tests` | Six counted admission and native-root tests; no compiler worker |
| `//exomonad/host:facade_source_revision_tests` | Five counted source publication/recovery tests; no compiler or browser resources |
| `//exomonad/host:facade_owned_compiler_admission_tests` | Two counted rooted-service controls: actual issued check endpoint and native runtime-driver compilation |
| `//exomonad/host:facade_process_tests` | Six counted framing and process cleanup tests |
| `//exomonad/host:facade_host_tests` | Three real host tests; compiler and browser assets |
| `//exomonad/host:facade_late_output_test` | One retained-output/compaction test |
| `//exomonad/host:facade_browser_test` | One explicitly selected ignored Chromium journey |
| `//bridge/haskell:planned_declaration` | Original declaration/interface authority suite |
| `//bridge/haskell:source_boot_product_reuse` | SOURCE/boot product reuse and invalidation suite |

The package owner supplies the local runtime and retained input contract; see
`build/package/README.md` for its build, startup and verification commands.
Builds, input-record checks and CLI entrypoint controls do not establish a live
Persona workflow. Retain executed workflow and cleanup evidence for the exact
source/profile/runtime selection; portable distribution remains deferred.

Rust execution requirements belong to canonical test families declared by
`scripts/buck2-first-party.py`. The generator emits each family's fixed compiler,
resource bindings, process isolation and disposition into its Buck target and
`build/native-targets.json`. Selection aliases narrow a family; they cannot
supply a different compiler or resource setup.

For a measured history that exceeds its family's per-process watchdog, declare
an exact `case_timeouts` entry in that family. Discovery checks the name against
the real binary. Other members keep the family timeout. An explicit
`--case-timeout NAME=SECONDS` overrides the declared budget for a selected case.

Shared actor, host and runtime binaries may be built or listed directly. Mixed
binaries require a named family for execution; generic execution refuses before
Buck with the owning family commands. For example:

```sh
swarm-build just test-native //exomonad/host:exomonad_host_hosted_tests \
  --exact actor_host::recipe_checks::tests::recipe_preparation_uses_one_runtime_source_transaction \
  --expected-count 1
```

The scripted display workloads have separate full and minimal measurements. Both
use the same source catalog, production HTTP/Engine/Store path, and exact
operation-to-compiler request checks. For a low-overhead warm run use:

```sh
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native \
  //exomonad/host:exomonad_host_latency_measurements_tests \
  --exact actor_host::m1_host_tests::warm_cell_performance::production_engine_store_warm_display_cells_50_minimal \
  --expected-count 1 --retain-artifacts --compiler-diagnostics off --output-dir /absolute/evidence/warm
```

The swarm cases under `actor_host::m1_host_tests::eight_actor_performance` use
eight child actors and ten measured waves. The original
`production_engine_store_eight_actors_sequential_cells_minimal` gives each
actor the same expression in a wave. In
`production_engine_store_eight_actors_distinct_cells_minimal` each actor
captures its own seed during warmup and uses it in ten different expressions.
Each row records its own request latency and the shared wave duration from
release to the last provider observation. Count the latter once per wave.
Compare each workload against its own baseline. Use `--compiler-workers` for
GHC process count and `--compiler-lanes` for transactions per process. Both
default to one on the daemon transport. Hold job grants and the total
transaction count constant to compare two processes against one shared
process. CPU, GC and allocation deltas reported by concurrent requests
cover the whole GHC process and can overlap. Do not sum them across lanes.
For detailed attribution, select the corresponding case without the `_minimal`
suffix in `//exomonad/host:exomonad_host_measurements_tests`. The warm module also
provides `production_engine_store_display_attribution_smoke` and its `_minimal`
counterpart. Each runs the first two real display inputs, one warmup and one
measured operation, through the same Store and compiler checks. Each family fixes
its compiler trace profile. The independent `--compiler-diagnostics off`
switch uses ordinary scratch lifetimes in either family.

To check same-process progress and cancellation use
`//exomonad/host:exomonad_host_measurements_tests` with
`--exact actor_host::m1_host_tests::eight_actor_performance::production_engine_store_captured_actor_shared_worker`,
`--expected-count 1 --compiler-workers 1 --compiler-lanes 2 --foreground-jobs 2 --preparation-jobs 2`.
The test holds a sibling transaction open after the worker acknowledges its
start, cancels the other lane and checks a captured display on the rearmed
lane in the original process.

For context sensitivity use the same full-profile warm module and compare
`production_engine_store_display_attribution_smoke` with
`production_engine_store_display_after_128_messages`,
`production_engine_store_display_after_128_bindings` and
`production_engine_store_display_after_128_messages_and_bindings`.
All measure the same second cell. The message controls verify the scripted
history in the provider input. The binding controls demand all declarations
in the warmup. These single observations are diagnostic.

Add `--transaction-gc-diagnostic` to a retained single-lane full run to force a major
collection before each orderly compiler END. In this mode the client gives
the END receipt the bounded compiler I/O window because a forced collection
of a populated actor heap can exceed the normal five-second close budget.
Cancellation and interrupted transactions keep their normal deadlines.
The runner checks the worker
and daemon observations by process and transaction ordinal. Compare live
bytes, RSS before and after collection, collection time and worker rotations.
Keep these runs separate from latency baselines. Context and forced-GC rows
use the `-diagnostic` suffix on the performance log prefix.

Full cases and `production_engine_store_display_attribution_smoke_minimal`
write `operation-timings.jsonl` in the case artifact directory.
Each row binds the measured display's complete operation and actor execution to
the World output's exact physical request, four workbench wall-clock boundaries,
one preparation summary, one post-END seal, the checkout or native turn that
owns native execution, and aggregated image registry decisions. Nested phases
are inclusive. Thread CPU covers the observed thread. Registry buckets distinguish
decisions observed between the same execution’s bootstrap start and completion
from decisions observed before or after it. Their durations include waiting.
`compiler_admissions` pairs preflight and transaction admission in whole
milliseconds with the first request of each admission. `resident_checkouts`
records the other checkout intervals in nanoseconds. The native summary
already includes the bootstrap checkout. The 50-turn and eight-actor
minimal cases keep host timing collection disabled.

The runtime `durable_measurements` family requires an explicit existing absolute
parent through `--retained-workspace /absolute/evidence/parent`. The frontend
validates it before Buck starts, and the runner binds only that declared path
into the delegated child. An ambient workspace variable does not satisfy the
requirement. Each case creates and retains its own `durable-workspace-*` child;
the runner does not invent a retained evidence destination.

Actual libtest discovery requires every case to belong to exactly one family,
rejects stale selectors and refuses empty selections. Ordinary families run all
members, including resource-dependent ignored tests. Suite and verify enumerate
ordinary canonical families once. They report omitted measurement and child
support families separately. Measurements require deliberate named selection;
child support entrypoints require their actual parent and refuse public runner
execution. Compiler and delegation overrides are unavailable.

Family runs retain `discovery/family-discovery.json` with actual discovered
counts and dispositions. Linking, listing, omitted families and zero selections
are not passing execution. Runtime and host families share their package's
linked `*_unit_tests` binary; each selected case executes in a separate bounded
process with timeout and cancellation cleanup. Toolchain unit tests separate
ordinary `owned` and `active_only` histories, parent-issued packet/process helpers,
and opt-in retained diagnostics. The `active_only` family fixes original-input
retention at zero; its worker residency assertions remain part of the test.
Compiler-free members still inside `owned` pay its per-case compiler startup
cost until their source module boundary is split; this cost is unmeasured.

Haskell test fixture trees are declared filegroups copied into private scratch
before execution. Changing a fixture does not relink its test binary. Compiler,
browser and process resources belong to the groups that use them, so a process
framing test does not build Chromium or start GHC.
Native Rust wrappers declare single-path inputs in `resource_env`, separately
from flags, commands and path lists in `env`. The counted runner makes those
resource paths absolute against its Buck launch directory before discovery or
execution, preserving Buck symlink paths and refusing missing resources.

## Toolchain and output setup

The flake pins Buck2, Reindeer, Rust, GHC, C/C++, and the action support tools.
Configure prepares the exact outputs selected by its existing flags:

```sh
bash scripts/buck2-configure.sh
```

Each preparation writes an ignored checkout-owned directory under
`.buck2-toolchains/generations/`. Its `owner` records the checkout, Unix UID,
flake selection, selection mode, checkout-derived toolchain-input tree and flags;
`outputs.tsv` records each selected output's name,
flake reference, resolved store path and indirect GC-root link. `status` records
preparation success or failure, and `config` retains the published configuration.
The configuration comment and command output identify the exact generation.
Output realization, root/path validation and GHC libdir validation precede the
atomic configuration switch. A failed preparation preserves the prior config
and retains its partial roots and evidence for inspection.

Previous generations stay rooted by default. Before explicitly retiring one,
inspect its recorded paths against active Buck configurations, retained runs
and live processes. Do not delete the generation directory or its root links
while any consumer still needs them. Configuring a new generation does not
retire old roots, and checkout roots do not replace the independent retention
owned by each run's runtime-input record. `nix build --no-link`
provides no durable retention and is not the checkout preparation workflow.
The pinned Buck CLI is a selected, rooted output alongside the action tools.
`scripts/buck2-run.sh` verifies the published generation, checkout and user,
unchanged checkout-derived toolchain-input tree, retained roots and declared
executable/PATH, then executes that CLI directly. Ordinary native commands do not
enter a Nix dev shell. A missing or stale generation fails with an explicit configure
instruction; it never selects an ambient Buck or prepares tools implicitly.
Configurations predating the rooted CLI require one admitted reconfiguration.
The default checkout-derived selection requires committed toolchain inputs;
unrelated source commits reuse the generation. An explicit immutable
`TIDEPOOL_DEV_FLAKE` selection owns its tools independently of local toolchain
edits. Resource admission remains with `swarm-build`, and the launcher preserves
that process's cgroup and exit status.

Optional host Haskell test outputs require `--tests`. Browser driver and Chromium
outputs require `--browser`, independently of `--tests`; select it for native
browser tests or the explicit broad host test group. Local runtime assembly uses
web application assets and does not require the browser automation closure.
Ordinary configuration leaves optional resources empty, and targets requiring
them refuse a missing selection.

The default development shell selects the production Haskell package environment.
`bash scripts/dev-shell.sh --tests COMMAND...` selects the additional Tasty providers and
QuickCheck packages from the same pinned compiler/package universe. Configure
enters the default shell and realizes its explicit `--tests` outputs separately.

First-party Rust and Haskell actions use the Buck `tidepool.profile` setting.
The checked-in default, `fast-dev`, preserves the existing per-crate Rust
optimization and leaves GHC at its normal development level. Use `debug` to
compile all first-party Rust at opt-level 0 and leave GHC unoptimized, or select
`production` for opt-level 3 Rust and `-O2` GHC. Rust test binaries follow the
selected profile so optimized host tests exercise the same first-party code as
the shipped host. Compiler flags are explicit action inputs: each profile has
its own Buck action key and reuse remains at the current crate/component action
boundaries. The pinned Nix compilers remain unchanged. Reindeer dependency libraries,
proc macros and build-script binaries use explicit O2 in fast-dev/production
and O0 in debug. The maintained pinned Harness package is explicitly selected
by its Reindeer fixup for O0 in fast-dev/debug and O2 in production, matching
its standalone profile. The fixup marker is build-policy metadata consumed
before compiler environment construction; it does not change package identity.
Compiler toolchains supply no optimization flags.

For the local source-backed runtime, build `//build/package:local_runtime` in
one selected native profile. It owns the matching host/view helper, frontend,
worker, stdlib/actor sources, web assets, runtime tools and pinned starter Git
resource. `just --set native_profile production exomonad-init FLAGS...` uses
that same action's entrypoint. `just exomonad-run COMMAND...` routes other CLI
operations through the same input owner. No operator freeze or workspace prepare
step is required. Portable shipping is deferred.

The existing `build/package/qualification.py` filename now owns local runtime
input verification and the compiler package-source lifecycle. At run admission
it retains programs at final run paths before issuing the matched compiler
source configuration, copies source/assets/issuer inputs and pins complete Nix
runtime roots. It publishes one run-owned input record only after retention.
Service epochs retain their separate acquisition/release receipts. Same-run
restart verifies the original run record and source; it does not follow newer
Buck products or ambient compiler selections. See `build/package/README.md` for
the record and ownership contract.

Production uses O3 Rust and O2 GHC; fast-dev host/libtest use O0 and can have larger
poll frames. Use production and ordinary CLI thread policy for the real
DeepSeek-primary trial. Profile changes select different action keys; warm
fast-dev output does not establish production build cost or startup safety.
A test with an explicitly larger stack is separate evidence.

Nix supplies the pinned tools and third-party assets; native actions build the
runtime and web application. Configuration retains `.#buck-exomonad-runtime-tools`,
including the Python used by the existing entrypoint. Stock Codex and its
credentials retain their separate owner. Built inputs and verified records do
not establish executed hosted behavior or the live coding trial; retain actual
source/profile, nonzero test counts, terminal outcomes and cleanup evidence.

`buck-out` must be a bind mount of a per-checkout directory on `/srv/build`; a
symlink is not supported. Check `findmnt --mountpoint "$PWD/buck-out"` before
any Buck invocation. Do not run Buck metadata queries or builds from an
unadmitted agent shell. For initial validation use the admitted build slice and
keep execution local while NativeLink gates remain pending:

```sh
bash scripts/buck2-run.sh build --local-only -c remote.enabled=false //tidepool/repr:tidepool_repr
bash scripts/buck2-run.sh test --print-passing-details --local-only -c remote.enabled=false \
  //bridge/atomic-write:tidepool_atomic_write_unit_tests \
  //bridge/atomic-write:strict_directory \
  //tidepool/repr:tidepool_repr_unit_tests \
  //tidepool/repr:repr
```

Report the source OID, exact command, selected/executed test count, exit status,
and retained log. Building a test binary is not running it. When investigating
build reuse, compare the unchanged-input repeat, a controlled source or fixture
change, and its restoration in an owned checkout. Distinguish a warm dependency
graph from action-cache hits and verify the affected dependency closure. These
controls test reuse and invalidation; routine source checks need no extra rebuild
once their evidence is sufficient.

The exact Prelude bundled with Buck snapshot `20260926-200119` uses one
`haskell_compile_*` action for all sources of each target/link style. Its
`haskell/compile.bzl` gathers the target's Haskell sources and hidden boot inputs,
then submits a single compiler action (inspected locally after materialization;
SHA-256 `04bf88781d70b603d4ca7679d11efb72c8b35fab965c82103f0f5186559e2f27`).
Per-module Haskell cache granularity is therefore still open. Model import,
Template Haskell and boot/SCC dependencies explicitly before replacing that
boundary; splitting target names alone does not establish independent caching.
Generated worker artifacts, test fixtures, browser assets, and web `dist`
outputs are separate declared actions with explicit source, resource and
toolchain inputs. Remote execution remains disabled until its independent
closure, isolation, reuse, and cancellation checks pass.

## Diagnose the failed stage

Preserve the first failing action and complete stderr before retrying. Different
stages call for different evidence:

| Failure | First discriminator |
|---|---|
| Missing or stale toolchain generation | Compare the retained owner, selection, input tree, roots and status with this checkout; no project build has been established |
| Analysis, compilation or linking | Inspect the declared action and its inputs, source registration and first diagnostic; distinguish a missing input from a source or compiler defect |
| Empty or wrong test selection | Compare exact runner discovery with the expected module and target; a zero-test run is no behavioral evidence |
| Executed assertion or property failure | Retain the input, seed or history and matched artifact; minimize through the owning component before expanding the run |
| Timeout, process death or incomplete cleanup | Inspect retained execution and cleanup outcomes, descendant cgroups and memory events; preserve unknown outcomes rather than reporting a test verdict |

Before starting preparation or an expensive rebuild, inspect existing work and
resource headroom. Coordinate with another worker only when the operations
conflict. Share a completed compatible generation; serialize large closure
realization and avoid competing publication of checkout configuration.
Preserve failed generations and live artifacts for
their owners. Repeat a command or increase a deadline when it tests an explanation
or follows a repaired precondition; investigate cache behavior with controlled
inputs and owned artifacts while preserving shared caches.

## Daemon lifetime and cache reuse

Keep this checkout's Buck daemon inside the admitted `build.slice`. The first
metadata query starts it, so launch that query from an admitted scope
that owns the checkout's builds. From the provisioned checkout, use the
current admission launcher:

```sh
swarm-build bash scripts/buck2-run.sh targets -c remote.enabled=false \
  //bridge/atomic-write:
```

Inspect the scope cgroup and daemon PID before builds. Run build and test
clients in the same admitted slice so they can reuse the daemon. Do not restart
a daemon with active work; coordinate any restart of an idle daemon owned by
this checkout. Remote execution remains gated on the recorded platform identity;
the shared action cache below never executes work remotely.

### Local action reuse across daemon restarts

The checked-in `buck2.sqlite_dep_file_state` policy uses the pinned Buck's local
SQLite action-result store alongside its default materializer inventory. It is
independent of remote execution and the shared action cache. An initial build
populates the store; later daemon instances can reuse identical actions after
validating exact command/input digests and the materializer's recorded output
identities. Anonymous/BXL actions and outputs with artifact dependencies are not
persisted by this pinned implementation. Materialized files alone are not an
action-result cache.

The policy is read when the daemon starts, without command configuration
overrides. Qualify changes across an owned idle-daemon restart. This preserves
the existing immutable-output contract: neither in-memory nor persisted reuse
repairs arbitrary external deletion or editing of materialized files. Remove
outputs only through owner-supported maintenance, not manual per-file deletion.

### Shared action cache

`TIDEPOOL_BUCK_CACHE=true` configures a local-execution platform that reads and
populates the host's NativeLink action cache:

```sh
swarm-build bash -lc 'TIDEPOOL_BUCK_CACHE=true bash scripts/buck2-configure.sh --tests'
swarm-build just build //bridge/atomic-write:tidepool_atomic_write
```

Every action still runs on this host. The execution platform enables
`remote_cache_enabled` and `allow_cache_uploads`, and the same configure run
emits the root `[buck2] default_allow_cache_upload = true` knob that the action
planner consults before uploading a locally executed result. Both are required;
either alone leaves uploads disabled. `TIDEPOOL_BUCK_REMOTE=true` is the
unrelated remote-execution mode, and the two are mutually exclusive.

A running Buck daemon builds its RE client once at startup from the
configuration present then. Configure therefore stops this checkout's
default-isolation daemon after writing the file, so the next invocation starts
with the new client. Without that restart, builds still succeed but every
upload fails with `No engine address` and the cache never fills.

Use the ordinary Just commands in a configured checkout. In cache mode
`scripts/buck2-run.sh` removes the local-only Buck overrides while preserving
program arguments after `--`. Local incremental actions keep their state in
that checkout. Qualify cache sharing for the intended targets by comparing
action digests and execution counts in two checkouts, including a source edit
and restore. Report configure time separately. The following measurements
cover one target at `7b4d4111a0` on 2026-10-19.

| Case | Executed | Cache hits | Wall |
|---|---|---|---|
| Cold `//tidepool/repr:tidepool_repr` | 152 local | 0% | 28 s |
| Second checkout, same inputs | 0 | 100% | 0.8 s |

The cold run uploaded 144 MiB into `/srv/build/nativelink/{ac,cas}`; inspect
`sudo du -sh` growth there and `buck2 log what-ran` when a hit rate is
unexpected.

### Resource closeout

Warm caches support repeated checks. Give each retained daemon and output tree
an owner and a next use: accumulated daemons without a continuing owner consume
memory and inotify watches even while no command runs.

Each lane's review or qualification handoff reports the checkout and source OID,
Git/WIP disposition, daemon owner/PID/cgroup/isolation, active commands, exact
outputs needed by runtime or evidence consumers, retained reports, and the next
expected build. The coordinator keeps active delivery warm, including pending
checks and repairs. When the owner confirms there is no near-term rebuild,
release that lane's idle daemon with its pinned checkout entrypoint. Confirm its
identity and empty `active_commands` immediately before stopping it; also inspect
process working directories, open files and mapped executables for current owners
or jobs using the checkout and scratch paths. A quiet CWD inventory alone does
not establish idle ownership.

For an already observed daemon in the usual `v2` isolation, inspect status without
printing its local authentication token:

```sh
swarm-build bash scripts/buck2-run.sh --isolation-dir v2 status | python3 -c '
import json, sys
s = json.load(sys.stdin)
print(json.dumps({k: s[k] for k in
    ("project_root", "isolation_dir", "active_commands", "forkserver_pid")}
    | {"daemon_pid": s["process_info"]["pid"]}))'
swarm-build bash scripts/buck2-run.sh --isolation-dir v2 kill
```

Use the recorded isolation for a nondefault daemon. A status query can start a
missing daemon, so observe its PID first. Stop only the accepted checkout's
owned daemon; verify daemon and forkserver exit and retain the receipt. Keep
shared compiler, Nix, NativeLink and live runtime services under their own owners.

Scratch reclamation is a separate, authorized action. Record the exact mounted
scratch identity, source/WIP, accepted evidence and retained-product dependencies
before deleting selected disposable output subtrees. Preserve referenced artifact
directories in place and inspect their relative symlink closure, declared runtime
resources, manifests and loader dependencies. ELF `NEEDED` entries alone do not
establish the complete runtime closure. Recheck open references after daemon
exit; avoid symlink traversal, preserve protected paths and their ancestors, and
verify retained hashes, links, source/Git state and mounts afterward. Retain bytes
freed and unresolved dependencies. Leave a subtree intact when its retention
boundary is uncertain. Source, Git, WIP and evidence have separate dispositions.

Stopping a daemon or reclaiming selected outputs leaves the checkout registration
and mount in place. Full retirement follows the infrastructure repository's
`docs/checkout-retirement.md`: self-service registrations use
`swarm-checkout-storage retire NAME --confirm-idle` after its idle checks;
declarative mounts require the infrastructure owner. Resource metadata and
closeout checks do not establish compilation, executed tests or release acceptance.

Codex is deprecated and excluded from this migration. Its existing build path
is retained separately. Toolchain-only Nix evaluation uses the repository's
committed toolchain source so Buck setup does not fetch or build Codex.
