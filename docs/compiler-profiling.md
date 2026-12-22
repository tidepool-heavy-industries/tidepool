# Resident compiler profiling

Use the [compiler work and authority map](compiler-work-map.md) to locate current
owners, admission boundaries and remaining routes before attributing a profile.

## Choose the question and measurement

Start with an observed workload and a decision the profile could change. Retain
the request shape, relevant source, expected outcome, producer and workload
history. Trace the request through its production consumer before choosing a
probe; the slowest visible step may be waiting for work owned elsewhere.

| Observation or hypothesis | Discriminating evidence |
|---|---|
| Wall time grows without similar worker CPU growth | Admission and phase timing, IO or wait evidence, and cgroup pressure; include work outside the sampled worker before blaming its code |
| A phase repeatedly consumes CPU | Leaf samples qualified by invocation and phase, plus exact symbols; use a controlled change to test the suspected algorithm or repeated work |
| Allocation grows while apparent retained size stays stable | Allocation and GC counters with their collection epochs; distinguish transient churn, retained live data and process RSS |
| Warm requests improve but cold requests do not | Matched producer-specific cohorts and explicit warmup histories; separate setup, compilation and reuse |
| Identical content is repeatedly read or hashed | Total versus unique bytes and invocation identity; check required validation and invalidation before proposing memoization |

Use cost decomposition and Amdahl's law to prioritize: reducing one phase has
limited end-to-end value when other work dominates. Investigate retention and
throughput as well as latency; a faster request can retain more memory or shift
cost to the next one. Start with existing phase evidence, then collect the
smallest additional measurement that distinguishes competing explanations.

## Measure host preparation and compiler residence

Finish builds before comparing latency. Repeat the same binary and reverse
the order of paired runs when machine load varies. For each measured window
record other work on the host. An overlapping Buck log's one-second
`Snapshot` records can recover average busy logical CPUs from the change
in `host_cpu_usage_user_ms` plus `host_cpu_usage_system_ms` divided by
elapsed milliseconds. Check the timestamps cover the window and the
counters are monotone. A cgroup's CPU pressure alone misses competition
for shared cores and caches.

For a two-worker run, intersect physical service intervals with each wave.
Two simultaneous calls count twice in worker time and once in elapsed time.
Split single-worker intervals by whether the peer has a reservation and
whether a second accepted transaction is queued. This distinguishes a
straggler after other actors finish from a queue pinned to a busy worker.
The [hosted comparison](compiler-reuse-evidence.md#worker-assignment-and-queueing)
shows how a reduction in worker time can coincide with lower throughput.

The hosted display benchmarks emit `hosted-campaign-phases` after
shutdown. Join the recorded operation IDs and physical compiler requests
to the same daemon epoch. Setup, warmup seeds, measured waves, replies and
shutdown each have a disjoint wall interval or sum of intervals. For
concurrent cells the interval runs from the first issue to the last display.
`between_waves_ns` covers the remaining time, including placement and
verification. The launch operation can span child waves. Attribute its
compiler work by request ID and its elapsed time by the actual wave clock.

A daemon reservation may be released before any dequeue. Account for that
release separately. A measured compiler request still requires its own
dequeue and terminal outcome. With full tracing, keep worker diagnostics
within their daemon epoch. Match shared responses by `admission_id` and
`request_ordinal`, and verify `worker_pid` and `worker_lane` against the
dequeue. Serial responses instead carry `transaction_ordinal`. Resolve it
with the worker PID against that process's dequeue before matching the
request ordinal. Compare
`worker_response` events for `encode_started`, `encoded`, `put_returned`
and `flush_returned` with the daemon's waiting and first positive read
events. A partial status header can account for that first read. A missing
event alone does not identify where a worker blocked.

Normal run traces include compact INFO `invocation_summary` records (schema 2)
for `cell.prepare` and `cell.seal`. They distinguish preparation before END from
post-END sealing, retain sequential phase totals and unaccounted wall time, and
include bounded nested phase aggregates and counters recorded by the work owner.
Current-thread CPU is available only for synchronous work; it is not process CPU
or async task CPU. An absent counter means unobserved, not zero. Error, early-exit
and panic summaries retain partial work without asserting completion.

Use `exomonad run-map RUN_ROOT --json` to inspect these observations with their
recorded run, request, execution and call IDs. `--call-id ID` filters exact IDs;
records without that ID are not inferred to belong to the call. Sequential phase
totals and nested aggregates describe different coverage: do not sum inclusive
parent and child durations. Fine-grained DEBUG spans remain opt-in.

With `exomonad_harness::timing=debug`, the synchronous resident checkout owner
also aggregates `runtime.resident_checkout` work, separating its callback from
settlement through actual restore or retirement. Queue waiting remains outside
this observation. `runtime.source_custody` separates source and
lexical walks, issuer collection and lock acquisition, pre-validation, callback
`action`, and post-validation. `runtime.source_gates` measures gate traversal.
The `SourceDag*`, `LexicalDag*` and `GateDag*` counters count distinct discoveries,
prerequisite edges, duplicate encounters and actual linear membership comparisons
per traversal, summed over the observation. They are not standing graph sizes.
Lexical original sources enter as source roots; edges count same-kind
prerequisites. Distinct lexical leases remain distinct even when sharing a gate.
Callback time can contain nested admissions: its inclusive duration is not graph
walking time. Refused or unwound callbacks preserve partial observations. These
measurements do not count unconfirmed-custody recursion or establish leaked roots.
The checkout observer does not propagate to standalone off-machine parser,
World-acquisition or publication-certification wrappers. Work outside an
observing owner needs its own explicit observation; absent counters there mean
unmeasured work, not zero. Existing enclosing wrapper timings remain available.

The Haskell worker's `tidepool-compiler-summary` records are enabled by
`TIDEPOOL_TIMING_SUMMARY=1` or `TIDEPOOL_TIMING=1` and retained by the minimal
host profile. A closed set of operation owners and phase keys bounds each
aggregate independently of module count. Records carry worker PID, invocation
identity, monotonic interval, process CPU and available RTS deltas; phases are
inclusive, including native callback waits. `returned` means the operation
returned normally, not that its typed result was successful. Synchronous errors
retain partial measurements; cancellation can leave no terminal summary.
Compare the union of recorded intervals with physical request service time;
missing coverage is not zero work. Keep compiler and host clocks and CPU scopes
explicit when correlating records.

With `TIDEPOOL_TIMING=1`, `identity_resolver_capture` counts actual resolver
captures; the `identity_resolver_capture_source_module`,
`identity_resolver_capture_recovered_home`, and
`identity_resolver_capture_recovered_package` counters classify prepared-body
captures. The total also includes other capture callers, such as session binding
publication. These are acquisition counts, not retained snapshot counts.

Additionally setting `TIDEPOOL_RESOLVER_CENSUS=1` enables
`raw_projection_resolver_census`, one module aggregate at the existing raw
projection completion boundary, measured inside `raw_resolver_census`. Its scope
is successful groups' issued constructor references. `observed_resolver_indices`
counts distinct demanded resolver objects. `indexed_resolver_owners` counts the
visible module keys once per resolver, including all its snapshots. Snapshots
share GHC's immutable package index and overlay the captured HOME and defining
interfaces. These counts cannot establish physical memory consumption.

`demanded_owner_rows` and `demanded_interface_alternatives` cover only owner
rows already traversed by successful non-wired constructor identity issuance.
The census compares physical interface identity only within those rows.
A repeated row contributes once per resolver. Repeated alternatives within a
row remain separate references. The index census enumerates keys without
reading unrelated interface payloads.

Wired-in constructors do not demand a resolver lookup. Their
`unobserved_resolver_references` cannot establish a distinct resolver count.
Prepared modules without emitted constructors, refused groups, the whole-program
resolver union and its input-reference multiplicity, and constructor consumers
outside this raw module projection boundary are outside coverage. StableName
buckets live only for one census and do not alter resolver keys, authority,
strictness, or retained compiler state. Census-disabled execution does not enter
the observer. Compare census overhead using its inclusive timing; never sum
per-module physical counts as a process-wide unique census. A raw-cache hit
which does not enter this forcing boundary emits no retrospective census.

For a component comparison, `exomonad check --recipe RECIPE` inherits this flag
directly and prepares the selected configured recipe for native execution. Use
a deterministic recipe without providers or external effects, keeping the exact
owned runtime, source and `TIDEPOOL_TIMING=1` identical between executions.
Require successful recipe assertions, confirmed compiler retirement, observed
worker flags and nonzero census rows in the enabled run. Plain `exomonad check`
only typechecks: its `check_only` projection decision does not exercise this
observer and cannot measure census overhead. Component evidence does not prove
flag forwarding into a separately launched resident host or a notebook history.

Passive candidate/canonical observations and actual phase preparations have
separate counters. The prepared result also carries its structural preparation
counts when logging is disabled. Declaration aggregates distinguish setup,
body, forced receipt encoding, writing and scope release. These complement the
existing detailed timings; neither their nested phases nor host callback waits
should be added to their enclosing operation.

The report separates compiler endpoint-submission, transaction-wrapper and
physical-span observations using
the producer's recorded execution layer. Their inclusive durations overlap;
never add these layer totals or interpret observation counts as distinct compiler
executions. Missing or unrecognized layers remain in the legacy/unknown bucket.

The adjacent `<run>-trace-health.json` reports appender queue loss and observed
write/flush errors independently of the lossy JSONL channel. Its timestamp and
`startup`, `interval` or `owner_dropped` snapshot identify when it was observed.
Neither zero errors nor `owner_dropped` proves complete delivery: appender shutdown
has a bounded wait, and abrupt process loss can leave an old snapshot. `run-map`
also reports reader-side malformed lines, incomplete tails, filtering and limits.
Keep both forms of coverage evidence with the report.

The `exomonad_harness::timing` debug target includes nested spans for
`cell_program.prepare`, `products.cell_program`, `products.seal`,
`exact.program_context`, and `exact.compiler_inputs`. Retain span NEW and CLOSE
events along with their parent context. These spans cover early errors as well
as successful returns. Their durations are inclusive: take interval unions or
subtract child intervals; do not add them to the existing `turn stage` rows.
In particular, context preparation before materialization and sealing after
`products.target_admission` have their own spans.

Post-compiler native admission has four nested synchronous phase sequences:

| Sequence | Work distinguished |
| --- | --- |
| `products.segment_originals` | Product certification, package availability, source membership, artifact/value entries, native availability and final assembly |
| `products.segment_native_availability` | Initial interface admission, continuation, metadata projection and receiving completed availability, and finishing new products |
| `products.native_selection` | Projection, continuation rows, input custody, complete-product selection/issuance, coverage and final offer custody |
| `products.complete_native_availability` | Projection, entries, requirements and dependency catalog, namespace admission, complete issuance, body validation, custody and normalized rows |

These use `InvocationTiming`: wall time and current-thread CPU are observed
only with the timing target enabled. Early return and panic close the current
interval without claiming successful completion. Phases within a sequence are
sequential; nested sequences are inclusive and must not be added to their
parents. Retain the enclosing invocation/cell spans when grouping them. A phase
boundary does not itself identify the work count: use the owning operation's
counters, not graph traversals added just to measure graph size.

Host topology counters record the actual exact-selection and scope-ancestry
walks, including duplicate pending entries. Closure-construction node and slot
counts sum its separate construction, validation and fact-recording passes.
Operation-local batches publish partial counts on refusal, cancellation and
unwinding; a count does not establish completion.

For a bounded ownership sample around compiler-support completion, set
`TIDEPOOL_OWNERSHIP_CENSUS_ROWS` to a positive row budget before starting the
host, and enable `exomonad_harness::timing=debug`. The budget is read once per
process; absent, invalid or zero disables the census. The
`compiler_ownership_census` records distinguish before/after and complete,
error, early exit or panic. `census_json` contains fixed primitive counts,
sampling wall time, rows examined and explicit budget/lock coverage.
Run an observer-off control to assess total overhead.

This census covers the existing inventory's weak view registry and retained
proof table. Snapshot counts describe the registry's retained snapshots, which
may precede a private initializer's updates to the current lease snapshot.
Dead read-cache slots still retain their registered snapshots until ordinary
new-view pruning; the census counts those owners without pruning the registry.
It reads only initialized caches and never derives a closure,
initializes a scope encoding or calls inventory `metrics()`. Logical reference
sums and allocation-unique counts are separate. Byte counts cover only existing
encoded scope leaves; they are not allocator capacity or process RSS. Detached
metadata, installed targets, acquired closure record bytes and materialization
files are outside this sample. Lease counts, payload membership per view and
materialization sources are explicitly unavailable: observing leases through
additional weak references would change their uniqueness contract. A row-budget
result is a lower bound, and
concurrent drops make these observations non-atomic. Lifecycle tests can call
the same inventory census explicitly after dropping or retiring their owners;
support-completion records alone do not prove their release.

`recovery.store` separates synchronous `ensure_ready` and `get_block` calls.
Each interval includes request submission, owner queueing, storage work and the
reply wait; it is not an exclusive SQLite or filesystem timer. The phase count
records calls, and an error remains an error even when its reply arrived normally.
`RecoveryPendingBlockHit` and `RecoveryStoredBlockRead` distinguish the graph's
pending-memory and store routes after the existing readiness check succeeds.
The latter counts attempted reads, including missing blocks. These observations
do not remove readiness checks or change store liveness policy. They nest inside
materialization or recovery and must not be added to those enclosing durations.

The `harness-performance-persona` cohort is a scripted, prepared-workspace
13-cell workload. Its name does not establish execution of an authored
`Persona.Spec`. Use it for matched workload comparisons and retain separate
actual authored-Persona startup/history acceptance.

`compiler_transaction.scope` measures the host owner, including work before
worker admission. Use `compiler_endpoint.bind`, `compiler_transaction.begin`,
the existing admitted event, ordered `compile_request` spans, and
`compiler_transaction.close` to separate acquisition, submitted requests, host
work between requests, and END/retirement. A scope by itself does not prove a
worker was acquired. Endpoint submissions to a daemon are not physical worker
execution; retain the daemon's correlated events too. Bounded stderr excerpts
can omit compiler phases, so report that coverage separately from complete host
span capture.

Startup work uses the production `compile_root`, `workspace_toolsets_prepare`,
and `actor_application_prepare` spans. The last carries the exact actor and
actor path; the canonical path `root` distinguishes root activation from child installation.
`child_launch` carries its parent actor and includes workspace admission,
custody transfer and waiting for the child's startup. These durations overlap
the child's own preparation. Shared toolset preparation retains the first
issuer's span and tracing dispatcher across its async and blocking tasks;
another waiter does not issue another physical compilation. Attribute startup
requests using that ancestry and the exact daemon request identity, never by
matching counts or assuming everything within a host's lifetime is startup.

`exomonad_actor::toolset_preparation` records the preparation identity shared by
new, pending-join and ready-hit callers. Each caller's wait records its execution
and disposition; `call timing` includes `preparation_wait_ms` and
`preparation_wait_count` separately from `compile_ms`. Producer and blocking
service intervals are emitted once per preparation, including failure or
abandonment. Their spans carry that identity into compiler request observations.
Service includes native host preparation and is not synonymous with daemon
compiler service. Wait, producer and service intervals overlap; never sum them.
Restoring a completed original has its own identity and `restore` wait, and can
perform authentication without submitting a physical compiler request.

## Prepare matched producers

Use a separate compiler producer and fresh request cohort. Debug information
changes worker bytes and therefore its producer identity: neither old exact
scopes nor a private compilation cache from another producer can be reused.
Keep the live compiler and its caches running unchanged.

The native `//bridge/haskell:tidepool_extract_bin_profile` target uses the same
selected native optimization profile as `tidepool_extract_bin`. It adds `-g3`,
`-fexpose-internal-symbols` and `-finfo-table-map` to both the internal library
and executable. Installed Nix libraries retain their own existing symbols;
this target does not rebuild those dependencies. Default `fast-dev` currently
has no Haskell optimization flag. Select the same profile explicitly for both
sides of a comparison; do not compare a debug `fast-dev` worker to an `-O2`
production worker and attribute the difference to a source repair.

Build inside the admitted build environment, after checking the checkout's
`buck-out` mount and materializing its declared closure:

```sh
swarm-build bash scripts/buck2-run.sh build --local-only -c remote.enabled=false \
  //bridge/haskell:tidepool_extract_bin_profile \
  --build-report target/compiler-profile-build.json
```

Freeze the worker output and its matched frontend together in a private run
directory. With `TIDEPOOL_EXTRACT_WORKER` selecting that worker and the matched
GHC libdir environment, generate a deployment manifest through the frontend's
existing `--compiler-deployment-manifest PATH` command. Record source revision,
any dirty source hashes, build report, compiler flags and binary hashes. Start
a privately owned daemon with one worker, a fresh socket and cache directory,
and `TIDEPOOL_TIMING=1` set **before startup**. Warm it only with requests created
by that producer. Record the exact commands and warmup requests. Changing an
environment variable in a client does not change a resident worker environment.

For before/after comparisons, construct equivalent requests separately under
each matched producer. Keep optimization profile, workload semantics, warmup,
resource admission and observation settings comparable; record host contention
and repeat observations when variation could change the conclusion. A source
change that removes a dependency is a structural saving; quantify its runtime
benefit separately. Report instrumentation overhead or altered forcing when it
could affect the behavior under investigation.

## Capture the request

Find the private worker PID from the daemon's process tree, verify ownership,
and capture one explicit request command:

```sh
python3 scripts/profile-compiler.py \
  --pid WORKER_PID --output target/compiler-profile-capture \
  --perf /path/to/pinned/perf --duration 120 \
  --timing-log /path/to/private/compiler.jsonl \
  --worker-build-identity /path/to/frozen/build-identity.json \
  --request-id REQUEST_ID \
  --retain-file /path/to/immutable/request-manifest \
  --retain-file /path/to/immutable/execution-graph \
  -- /path/to/request-command ARGUMENTS
```

The request command must target that same private daemon. The script accepts a
same-user PID and fences PID reuse by process start ticks. It waits for perf's
explicit enable acknowledgement before launching the command, records UTC and
`CLOCK_MONOTONIC` anchors, and samples RSS from `/proc` every 50 ms. Recording
uses userspace `cpu-clock` at 199 Hz, no inherited tasks and no call graph.
Perf uses eight ring-buffer pages per CPU by default. `--mmap-pages` selects
a power of two between one and 1024. Smaller buffers reduce locked-memory
demand for parallel captures; report lost samples rather than assuming that
the smaller buffer is sufficient. An mmap allocation failure is a capture
failure, not evidence that the compiler request failed.
Pass no command to capture externally submitted work for a bounded duration.
The script owns and terminates its request command on timeout or output overflow.
If sampling ends early, including when a worker rotates, the command can finish
within its original deadline. The capture remains incomplete and no replacement
worker is sampled. Startup failures prevent command launch. The script never
terminates the selected worker or changes OS settings.

Evidence is private (directory mode 0700 and files 0600). Perf data is bounded
to 64 MiB and the capture to five minutes. Derived perf text is bounded to
16 MiB per file; overflow leaves the raw recording, reports incomplete analysis,
and exits unsuccessfully. Timing-log tails retain at most 16 MiB, including a
bounded prefix with explicit omitted bytes on overflow. The summary retains at
most 8192 completed spans and 256 invocation/phase groups, and is itself bounded
to 16 MiB. Any omitted spans, groups, or summary details make phase analysis
incomplete. RSS sampling intervals cannot be shorter than 10 ms. Command output and each opt-in input
are retained up to four MiB; oversize output ends capture and retains a bounded
prefix. The input set is limited to eight MiB. Immutable files must still exist
when capture begins. Successful browser requests currently clean up their
request-local scopes; `--retain-file` alone cannot recover those files afterward.
State unavailable exact input evidence explicitly. Do not substitute an unrelated
scope or snapshot for the measured request.

## Read the evidence

For stage-specific reuse decisions and cache-disable controls, use the
[reuse evidence report](compiler-reuse-evidence.md). Latency alone does not
establish compile reuse; absent stage completion remains unknown.

The profiling capture also consumes that same schema-1 reuse validator in
`summary.json` under `compile_reuse`, with a readable `request-report.txt`.
It preserves physical requests (epoch, PID, admission and ordinal), including
repeated executions of the same input digest. Worker cycles retain separate
stage decisions and rebuild reasons; request stage aggregates remain separate
from those cycle views. Missing, duplicate or nonfinal stage completion is
`UNKNOWN`, with null counts. A cancelled, failed or unterminated request cannot
qualify a frontend work total, even if an earlier cycle completed. Successful
output alone supplies no reuse evidence. Capture truncation and recovery errors
remain report errors alongside any individually completed requests.
Legacy count and flat-timer aggregates require one successful request terminal
and exact physical-request correlation. Buffered delivery before the start or
after the terminal remains inspectable through its boundary status. Missing or
duplicate terminals, conflicting observations and failed requests leave these
quantities unknown. Repeated untimestamped totals are diagnostic cycle
observations rather than evidence of duplicate execution. The shared reuse
report retains each raw observation without presenting a partial subtotal as a
full request count.

`source_frontend_work_items` counts actual completed stage work items, not a
whole-request cache status. `activation_preview_frontends` is a separate
observed counter when its producer emits it. Executable selection counters
(`candidate_executable_required` and `exact_execution_original_load_owners`)
describe selected requirements/owners. Completed `retained_source_bytecode`
and `retained_finalized_bytecode` timers describe reconstruction operations;
they neither count all bytecode modules nor prove linkage. `actually_linked`
is null/`UNKNOWN`: the current diagnostic grammar has no owning linkage event.
Missing reconstruction observations are likewise unknown, not zero. Reports
never equate selected executable owners with linked or demanded bytecode.

Each request lists completed resource spans with their parent, monotonic
boundaries and available process CPU, RTS allocation and GC counters. It does
not add child counters to parent counters or manufacture request resource
totals. Explicit `unavailable` RTS counters and GC gauges become null in JSON
and `UNKNOWN` in the readable counter view while available wall/CPU measurements
are retained. Required timing fields still reject nonnumeric values.
Task overlap uses actual execution/task-attempt identity, cycle and prepared
unit component facts. It counts tasks and distinct module owners separately;
concurrent components of one owner are valid. A duplicate exact execution is
incomplete evidence. Historical overlaps lacking identity remain unknown.
Missing RTS fields are unknown; allocation counters can lag until a GC
accounting boundary. Request RSS observations select worker samples inside the
union of its completed resource spans, count each sample once and explicitly
describe that scope. Their sampled peak is not the full request peak, retained
heap size, or memory allocated by that request. Missing samples leave the peak
unknown. Capture-wide RSS and shared ancestor-cgroup context stay separate.
Raw log and RSS artifacts retain the underlying evidence. The JSON report binds
its retained timing input by path and SHA-256. Detail overflow reports omissions
instead of returning a complete accounting claim.

`capture.json` records the exact command, process identity, worker hash, request
linkage, clock anchors, exit status and errors. Optional `--worker-build-identity` binds
source provenance to the sampled worker hash; the current checkout OID is
recorded separately and does not identify an already running worker. `summary.json` records samples,
lost samples, unknown leaf symbols, RSS samples, and CPU samples overlapping
completed instrumented spans. JSON and text daemon trace envelopes preserve
request digest, worker PID, daemon epoch, admission ID, request ordinal and
transaction identity; rows with another worker PID are excluded. The quoted
text diagnostic is decoded separately from its envelope, and malformed numeric
fields are rejected and counted. Bare stderr without a PID
is explicitly marked as assuming the selected worker. Operator `--request-id`
labels remain distinct from observed compiler request IDs. `samples.txt`, `report.txt`, `cpu.perf.data`,
`rss.jsonl` and the selected log suffix retain the underlying evidence. Timing
log replacement or truncation is reported, rather than silently accepted.

`capture.json` also records the selected worker's unified cgroup path and
bounded start/end snapshots for up to 16 ancestors. The snapshots read
`cpu.stat`, `memory.events`, current/max/high memory values, and CPU, memory,
and IO pressure when those files are available. Cumulative CPU, event and
pressure `total` counters include deltas; memory values and PSI averages remain
start/end gauges. A counter decrease is reported as a reset. Missing,
unreadable, oversized or disappeared cgroup data is retained as an explicit
status. If the worker's unified path changes, deltas are omitted. Parent
cgroups are shared context and their counters cannot be attributed to this
worker or request; start/end snapshots can also miss brief pressure spikes.
Offline reanalysis retains these original snapshots and does not resample the
cgroup.

`phase_leaf_groups` reports up to eight leaf symbols and DSOs for each qualified
invocation and phase, plus unknown, unparsed and remaining sample counts.
Repeated spans of the same group use the union of their intervals so a CPU
sample is counted once within that group. Nested groups still overlap and are
not additive. Request digests identify inputs; admission IDs and ordinals
distinguish separate executions of the same inputs.

## Recover phase analysis

Recover phase analysis from an explicitly supplied retained daemon log into a
new directory, without changing the original capture or rerunning its workload:

```sh
python3 scripts/profile-compiler.py \
  --reanalyze target/original-capture --output target/recovered-analysis \
  --timing-log /path/to/retained/compiler.jsonl --perf /path/to/pinned/perf
```

Recovery scans at most 64 MiB of that log and selects worker invocations with
completed spans intersecting the original monotonic sampling window. It retains
at most 16 MiB of their diagnostics, records the scanned source hash and bounds,
and reports source changes, invalid records or omissions as incomplete. Daemon
diagnostics can be flushed after their spans end; log timestamps alone do not
establish CPU overlap. Recovery retains the original workload outcome and
measurement anchors. It cannot recover spans that the worker never completed.
`recovery_complete` and `recovery_errors` describe this recovery separately from
the original capture's timing-log error, retained in `original-capture.json`.
`phase_analysis_complete` also checks parsed records and report bounds. A span
extending outside the recorded window is marked as having partial CPU sampling;
its resource deltas still cover its complete span.

## Interpret phases, allocation and samples

Existing `tidepool-timing-detail` diagnostics now include monotonic start/end,
process CPU, allocation and GC deltas. Nested phases overlap; never add children
to their parent. Flat phases measured through `timePhase` have a corresponding
resource detail. GHC setup and dependency loading have explicit resource spans;
their existing flat timings differ slightly because sampling adds overhead.
For a live World stage, join the compiler's counts to the host event
`World stage module product handoff resolved` by physical prepare and stage.
`original_module_rows_reused` counts previously encoded singletons selected
again by the compiler. `original_pack_rows` counts bodies the recipient needed.
A new worker can encode a singleton that the recipient already holds.
Compare `original_manifest_written_bytes` and `original_pack_written_bytes`
with the host's authenticated `manifest_bytes` and `pack_bytes`. The host's
`expanded_bytes` covers every selected singleton. For a closed fresh support
prefix, `version_reused_singleton_bytes` measures bytes skipped by the Rust
module version computation. A transfer hit alone says nothing about hashing.
Correlate resource observations with successful Store publication when
scoring whole displays.

Compare these observations on the same driver, worker and source domain.

* Pair `exact_iface_decode_reads` with `exact_iface_decode_reuse` by owner.
  The selected primary can lend raw decodes across successors and fresh
  admissions in the same NameCache. Each reader supplies its own token.
  For worker switches, match the worker that ran activation preview and the
  available retention budget. Compare the same worker's earlier and later
  requests by module. An earlier preview can warm the original-image decoder
  independently of the selected primary.
* `world.cell.committed_driver_reused_modules` counts a successful join with
  a committed graph. `world.cell.qualified_driver_reused_modules` counts a
  join with this operation's canonical qualification. That qualification
  may itself borrow the graph. Avoid adding these counts to
  `world.cell.committed_qualification_reused_modules` as distinct modules.
  A committed sibling can supply headers and edges on a worker that
  has never seen this exact World. Check `world.cell.canonical_headers_parsed`
  on the receiving request. `world.cell.committed_qualification_homes`
  counts locally available HOME allocations offered before declaration
  hydration. Only actual overlap selects them. A declaration can require
  the canonical sources before the driver's imports are qualified. The
  worker can tie a closed set of source originals separately so their
  details can outlive the request without its private declarations or
  values. Compare the offer with `exact_scope.typechecked_interfaces`.
  Each successful nonempty batch reports how many interfaces GHC actually
  typechecked during exact hydration. For a successful request, a complete
  detailed trace with no such event means no new batch ran. GHC can still
  force lazy details later.
* `world.cell.checked_expressions` counts successful direct expression checks.
  One multi-statement segment has one check, even when it produces several
  executable entries. Count declarations and support frontends separately.
* `world.cell.direct_driver_modules` counts the checked support roster
  underneath a fresh driver that bypassed Make. Compare actual target
  frontends, demand resolutions, rebindings and post-load work.
  `world.cell.extended_driver_dependencies` counts the reused support rows
  and `world.cell.extended_driver_sources` counts the new source observation.
  A direct driver can still need a fresh dependency observation.
* Compare `package_declaration.catalog_reused` with
  `package_declaration.interface_read` per phase. Resolving a previously
  unrepresented import can read an interface after recovery hit its catalog.
* `world.cell.sibling_tickets_examined` counts tickets scanned for initial
  qualification or the first local body miss. Both can use the same scan.
  `world.cell.sibling_donor_rank.*` counts the chosen body donor's
  position among other Worlds, including pending plans. Correlate a
  contribution with that stage's projection work.
* Compare `package_source.acquired`, `package_source.reused` and
  `package_source.unqualified` on the same worker. These measure digest
  observations. Decoding the contents of a package interface for GHC is a
  separate operation. Compare recovery's
  `prepared_recover_package_expansion_hits` with actual plan and unit work
  after the first demand. Changed roots can still require another expansion.
* Compare `finalized_package_encoding_attempts` with
  `finalized_module_capture_reuses` for the same set of finalized owners.
  Count generated drivers, validation-only imports, and body promotions
  separately. An unchanged total with fewer encodings demonstrates a
  change in work per owner.

Use `python3 scripts/world-support-report.py STAGE0 STAGE1 ...` on retained
World stage directories in execution order, starting with the cold transfer.
The report expands local witness indices before comparing groups and computes
the support context from the transmitted facts. For package links v7 it checks
the stage commitment and resolves each target table by role, digest and
length from this stage or an earlier transfer. It checks local edges before
rebasing them and verifies that each root falls within its target's range.
Historical v6 captures use one table for the stage. Compare logical
`package_relation_bytes` with physical `package_relation_file_bytes`.
The worker counter `world_package_relation_reused` records a complete
hit before envelope construction. A partial hit can reuse a target table
even if a preceding target changed. Compare `package_relation_seals` in
target order. Physical delivery depends on the host's file offer.
Compare `WorldPackageBodyReuse` with
`WorldPackageRelationRowReuse` and `WorldPackageProductReuse` to distinguish
individual parses from a complete retained relation. A stage can use a
host-held relation on a different worker.

On detailed runs, `certified_item_reused_global_witnesses` and
`certified_item_reused_original_uses` count evidence carried into
executable item certification. Pure discards have no executable item
encoding. Include the next cell when checking for deferred costs.

In the host seal phase, `NativeClosureDemandNodeVisit` and
`NativeClosureDemandEdgeVisit` measure reachability. `NativeClosureReuseNode`
and `NativeClosureReuseEdge` count inherited members and edges checked by
their common issuer. Construction counters now exclude the demand walk.
Report both counts. Older construction totals included three passes over
selected members and excluded the earlier root selection.
`NativeDependencyImageRequest` counts distinct dependency image requests per
plan and installation, including registry hits and required byte producers.
`NativeSlotAnchorHit` counts acquisition and domain pairs where an installed
instance stopped descent. `NativePackageSourceSelection` counts package
acquisitions assigned fresh source custody. These counts have different units
when acquisitions share code. Compare `NativeApplySupportPrepared` and
`NativeApplySupportPinned` on cold and repeated turns.

A physical `world_cell_plan` should have no World acquisition in its
admission. Compare the sum of acquisition time across both admissions
and the actual worker identities. A switch can move work into preparation.
Compare `worker_encoded_bytes` on corresponding request modes. The v35
worker pipe carries binary fields, while older runs counted hex text.

`world.cell.driver_groups_removed` counts groups removed before simplification.
`package_projection.held_groups` counts groups attached together after a
validated expansion. Compare it with the per-group `package_projection.reused_groups`.
`certified_package_capture_read_bytes` and `certified_package_capture_reused_bytes`
separate fresh interface reads from the work skipped by exact file offers.
`NativeClosureWholeOwnerReuse` counts whole inherited package subsets.
`NativeClosureInheritedInteriorVisit` counts visits that still reach inside.
Canonical record encoding and the logical budget can still cover all rows.

On a detailed run, `world_support_groups_reused`
counts groups that avoided encoding. In operation timings, compare
`WorldProjectedGroupReuse` (singleton projection) with
`WorldSupportReceiptModuleReuse` (decoded module tables),
`WorldSupportProofModuleReuse` and `WorldSupportProofGroupReuse` (admitted
Original facts), and `WorldSupportGraphGroupReuse` (checked availability
reacquired with the current producer and payloads). Promoted retained Core
can reuse proofs and graphs even when its receipt is inline. A graph hit
still requires current package and selection validation.
`OriginalNativeProductByteCopy` counts the bytes copied when
issuing new Originals. A stable support seal alone establishes none of these hits.

For the private two-cell integer diagnostic, follow the
[execution demand comparison](../plans/resident-execution/evidence.md).
`--execution-demand` distinguishes external HOME imports, target-local
definitions and the checked entry. `--linked-trace` checks the predicted
HOME coordinates, entry and package occurrences against actual Rust grants
in the same run. The shape counts describe group bodies only. A distinct
constructor record is a complete wire row, independent of its issuing
scope. Never use the diagnostic to authorize reuse.

For each completed target compare `NativeTargetSelectedHomeGroup` with
`NativeTargetLinkedHomeOccurrence` and `NativeTargetLinkedPackageOccurrence`.
The first counts selected HOME bindings. The latter two count the transitive
closure after pruning, including historical dependencies. The timing debug
events `native module availability` and `native module demand` break these
stages down by unit and module. A linked group can remain unevaluated.

When support hits disappear, compare `original_module_row_memo_charged_bytes`
with `original_module_row_memo_residual_budget` at the preceding preparation.
A successor shares its immutable source namespace and directory lease.
`worlds.live_backing_bytes` measures source copies in worker scratch and
should be zero. `worlds.live_backing_nodes` counts two directories per live
backing including active-only leases. These counters exclude generated
drivers, temporary products, GHC heap and the retained capture. The indexed
cache charges the captured source bytes once for each distinct backing. Passive successors also share their authenticated
compiler payload until its last indexed owner leaves. Each realization still
reserves its own demand index. `world.cell.sibling_canonical_bodies` counts
eligible bodies imported from another resident World. Compare
`world.cell.sibling_projection_offers` with `original_rebound_group_hits`
to distinguish validation from actual reuse. Check Core decodes and
preparation hits separately. For recovery compare
`prepared_recover_package_owner_loads` with
`prepared_recover_package_root_additions` within a single demand batch.

Per-module `typecheck` spans include parsing, classification, transformation,
typechecking and family validation. `checked_typecheck` spans cover that work
only when a checked candidate needs fresh typechecking; reused candidates do
not emit a synthetic span. Planning between setup and loading remains outside
those spans. Product construction also records per-module interface serialization,
product and package-bundle encoding, dependency-evidence construction, certificate
input reads, and certification. Certification includes encoding and the output
write so lazy serialization is charged to that phase. These spans nest inside
`module_products`; their times must not be added to the parent. Interface
sidecars and remaining digest work belong to the surrounding product-writing
span, rather than the individual interface span. Other manually accumulated flat phases have no inferred resource
span. An action that throws before completion has no completed span; missing
phases are unmeasured, not zero. `allocated_bytes` follows RTS accounting and
can lag until GC; these counters do not force collection. `major_gcs` and
`minor_gcs` distinguish collection counts, but do not split GC CPU by generation.
`last_gc_*_before` and `last_gc_*_after` are snapshots of the last completed
collection, not instantaneous heap measurements. Equal epochs mean no newer
collection; epoch zero has no heap details. A minor collection's live estimate
includes uncollected generations. `process_highwater_*` describes process-lifetime
RTS maxima, not phase peaks or native RSS. The live maximum updates at major
collections. Keep these gauges separate from the sampled RSS and cgroup limits.
Enabled package measurements force the validation verdict and digests before
closing the span, so lazy hashing is charged to its owner. This diagnostic
forcing can change evaluation order on rejection paths. Hash byte counters
identify contents and purpose; their total and unique byte counts distinguish
repeated verification. Exact-scope counters count successful hash checks.
When a counter includes `count_ns`, `phase_hash_groups` attributes its emission
to containing intervals with the same invocation identity and reports total
versus unique content bytes. Nested groups overlap. The timestamp locates the
count event, not the duration of hashing. Older untimestamped counters remain
request-only, with their count reported explicitly; log order is not used to
guess a phase.
Interface hydration retains GHC's lazy knot: its timer covers immediate
construction, not all later evaluation of interface details.
Source-free declaration operations additionally emit `declaration_join` spans
for export and inventory observations, package visibility, selected
instance and retained-family consistency, fingerprints, interface writing,
package sealing and artifact revalidation. Enabled measurements force their
scalar observations and rejection decisions within the owning phase; they do
not deep-force `HscEnv` or the hydrated interface knot. This can move lazy work
earlier on instrumented rejection paths. The `build_interface` envelope includes
its nested phases, whose times must not be added to it. Source-free helpers
borrow the resident compiler's fixed package facts through its guarded scope;
they clear home visibility without creating a second EPS or unloading code.
GC CPU is aggregate CPU and GC elapsed is wall time. Neither can be subtracted
from another differently scoped measurement to manufacture mutator time.
Sampling RSS can miss a brief peak; `/proc`'s VmHWM is a process lifetime high
water mark, not necessarily the measured request's peak.

Use the recorded leaf instruction address with the frozen worker's `nm`,
`objdump` and `addr2line`/DWARF records to establish attribution. Large offsets
from a nearest exported symbol are not caller evidence. Haskell tail calls do
not preserve ordinary frame-pointer call chains. This recipe deliberately
reports leaf CPU sample share, not caller time or wall time. DWARF sampling can
be a separate experiment, with its unwinding failures reported explicitly.
Installed libraries without useful debug information remain unattributed at
source level. A zero-event capture, unrecognized loss record, command failure,
missing log or incomplete phase evidence must remain visible in the report.

## Test sensitivity and deliver the comparison

Before using absent samples or spans to rule out a cost, establish that the
capture covered the intended worker and request, that the operation ran, and
that the observation can resolve it. A known CPU-active request on the private
worker can check sample collection; it cannot prove that every short phase is
measurable. Missing symbols, worker rotation, lost samples, incomplete spans and
short observation intervals limit negative conclusions. Improve the capture or
report the blind spot rather than attributing it to a fast or idle compiler.

Deliver the decision, matched input and producer identities, workload outcomes,
measurement settings, absolute measurements and variability, and links to the
retained capture. State which explanation the comparison supports, plausible
alternatives it leaves open, and the next discriminator if needed. Reuse the
retained recording for new analysis; collect another workload only when the
existing evidence cannot answer the question.
