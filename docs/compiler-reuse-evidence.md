# Compiler reuse evidence

## Retained HOME interfaces and physical views

The supported GHC 9.12.2 resident compiler runs in `CompManager` with one
definite active HOME unit. The universe retains a fixed boot/package context
and completed version owners, without a last-operation environment. Each
attempt selects exact completed HMIs and receives fresh HOME Finder cells.
Each completed source version retains the actual installed `HomeModInfo`,
checked against its finalized interface; a missing or mismatched HOME produces
a typed refusal. Completion checks the HOME usage, direct-import, orphan and
family-instance closure in the completed HPT. A target reached by that check
remains dependency custody and never becomes a source-memo root. The next
attempt installs its exact current validity-selected versions; historical
target custody does not authorize reuse as the current SOURCE target. GHC
must tie affected SOURCE knots against that current source/boot graph.

GHC typechecks interface declarations lazily. Those actions retain their
original environment and consult the HPT for HOME declarations. Retaining
those actions does not extend the lifetime of temporary interface files:
GHC rejects a `CompManager` HOME filesystem load before its file-reading step.
See the versioned primary sources for
[interface knot tying and lazy lookup](https://github.com/ghc/ghc/blob/ghc-9.12.2-release/compiler/GHC/IfaceToCore.hs),
[HPT declaration lookup](https://github.com/ghc/ghc/blob/ghc-9.12.2-release/compiler/GHC/Driver/Env.hs),
and [HOME interface load refusal](https://github.com/ghc/ghc/blob/ghc-9.12.2-release/compiler/GHC/Iface/Load.hs).

Tidepool HOME recovery therefore consumes captured HPT interfaces rather than
bypassing GHC's refusal with a raw interface-file read. Package recovery uses
the fixed package closure. Temporary make views stay within their compile
cycle; World source/product backing remains with its existing World lease.
The active successful attempt remains available through END. A subsequent
scope starts from the same boot NameCache and package owner with no ambient
HOME table. Finite entrypoints use that same resident kernel for one scope.

## Completed cell-stage inputs

Writing a stage's certified products leaves its compiler cursor pending. The
terminal seal pairs the actual final execution/publication inputs with selected
SOURCE decisions before advancing the prefix. Each produced binder retains
its selected SOURCE uses under the existing completed-prefix owner. A later
stage looks up only its referenced predecessor Names and reissues those exact
uses under the new stage fence before simplification. Native-only decisions
cannot enter this SOURCE capture, and an unused predecessor binder issues no
inherited query. Final execution reachability selects the stage's terminals
again; available capture evidence is not executable demand.

## Direct resident expressions

A resident cell supplies one source, a header and its effect row. GHC checks
the statements together and passes private entry points to STG without
publishing a driver interface. Cranelift executes the result and Rust retains
the values. The header still supplies imports and defaults.
Declaration modules and custom templates retain their own compilation paths.

The production measurements below compare `6d97a9731f` and `3b849d0bb4`.
They precede the separate isolated-notebook and facade fixes. The clock runs
from cell submission to the next scripted model request carrying the display,
excluding inference. Each warm run uses 10 warmups and 50 distinct measured
displays. The comparison checks source digests in order, with minimal tracing
and compiler diagnostics off. Runs were separate and host load can vary.

| Warm display | Previous | Direct |
|---|---:|---:|
| Median / p95 elapsed (ms) | 674 / 921 | 499 / 707 |
| Mean elapsed (ms) | 711 | 547 |
| Mean GHC preparation (ms) | 437 | 336 |
| Mean preparation allocation (decimal MB) | 378 | 327 |
| Mean compile cycle allocation within preparation (MB) | 174 | 143 |
| Median plan input (bytes) | 32,936 | 3,881 |
| Worker request bytes across all 50 turns | 5,612,430 | 2,686,230 |

49 of 50 matched displays finished sooner. Of the 164 ms mean reduction,
113 ms came from shorter compiler service (475 to 362 ms). Time outside
compiler service fell from 236 to 185 ms. In particular, the interval from
worker release to actor output fell from 155 to 117 ms. That interval
includes execution and publication and has no finer attribution here.

A separate pair using the earlier direct build `d45c3e4af0` measured
676 ms and 496 ms medians. A diagnostic smoke
test on that build reduced the display's `turn.cbor` from about 12.6 KB to
18 bytes. That file describes the turn and excludes code and dependencies.
Preparation still allocates hundreds of MB, and the worker still occupies
roughly 3 GiB at completion. Allocation is cumulative work, distinct from RSS.

The scripted Persona history used 13 private drivers. No fresh value
interface decode reads appeared in the trace, down from 51 in the earlier
`09712de118` history. The issuing worker uses its in-memory interfaces and
keeps the serialized ones for other readers. The repeated source display
took 917 ms and the repeated context read took 1,358 ms with full tracing.
The forced worker handoff completed with a typed reply and confirmed cleanup
in 1.25 s, versus 1.27 s on `2221942294`. These are single observations.

### Eight actors sharing two workers

| Ten waves of eight displays | Previous | Direct |
|---|---:|---:|
| Total wave time (s) | 35.24 | 34.63 |
| Endpoint median / p95 (ms) | 2,142 / 3,589 | 2,093 / 3,853 |
| Mean preparation allocation (MB) | 537 | 492 |
| Mean GHC preparation (ms) | 634 | 589 |
| Mean time checking inputs per display (ms) | 23 | 76 |
| Mean physical service per display (ms) | 685 | 687 |
| Continuations moving workers out of 72 | 9 | 19 |
| Input checks / total time (s) | 93 / 1.84 | 103 / 6.04 |

Every observed move involved two input checks. One check after a move for
actor 3 in wave 5 took 2.86 s (zero-based indices, request
`50a0298b3e08c150`). It accounts for 68% of the extra check time.
The trace has no GC breakdown for that request. The higher move count and
the long check make this run inconclusive for throughput. Worker service
can overlap across actors, so subtracting the pause from wave time would
give an unreliable estimate.

The [retained measurements](/srv/swarm/evidence/inanna/expr-dec22/) include
`V/M4s-vs-ED2-warm-direct`, `V/M4q-vs-ED1-warm-direct` and
`V/M4-vs-ED2-eight-direct` with input identities, timings and counters.
The [check records](/srv/swarm/evidence/inanna/expr-direct/parent/) include
`eight.py` for the placement breakdown, the switched-worker control and
`checks-final.json` for component revisions and test commands.

## Planning, projection and installed code before direct expressions

The hosted display clock starts when the scripted actor submits the cell and
ends when the next model request carries its output. It excludes inference.
Use the production profile and the [compiler profiling guide](compiler-profiling.md).
Keep diagnostics off for comparisons. The warm workload measures 50 displays
with distinct sources after 10 warmups. The shared session issues 10 waves of
eight actors on a pool of resident compiler workers. Both use minimal tracing.

The shared-session test scripts the provider. It uses the hosted Engine,
real Haskell tool, retained actor state, compiler, execution and store.
Each actor binds its own `actorSeed` in warmup. All measured cells display
small expressions using that seed. A barrier holds each actor at the next
provider request until all eight finish. Setup, typed replies, verification
between waves and shutdown are outside the measured intervals.
A live swarm also has staggered requests, inference delays and a mix of
cell shapes.

### Controlling for build load

Two executions of the same baseline (`fdce012ca5`) gave 1,069 and 690 ms
median, with the same worker, producer, frontend and host binaries. Median
preparation allocation was 380 and 379 MB. The slower run overlapped a
production build in another checkout. Buck's host user and system CPU
counters showed about 30 busy logical CPUs out of 32 during the first 20
turns, when mean latency was 1,275 ms. Turns 31–35 averaged 754 ms with about
12 CPUs busy. Those observations support contention. They cannot assign a
precise fraction of the slowdown to any one build.

### Warm comparison after the builds finished

The order was baseline, candidate, candidate, baseline. Each run started a
fresh hosted session. Median latency changed from 775 to 676 ms in the first
pair and from 778 to 674 ms in the reverse pair. The candidate finished
sooner on 87 of 100 matched turns. Pooling the two histories per revision
gives the following results. The 100 turns include repeated inputs and
shared worker histories.

| Warm displays | `fdce012ca5` | `6d97a9731f` |
|---|---:|---:|
| Endpoint median / p95 (ms) | 775 / 1,048 | 674 / 890 |
| Endpoint mean (ms) | 825 | 706 |
| Preparation mean including GC (ms) | 485 | 427 |
| Preparation GC elapsed mean (ms) | 123 | 102 |
| Preparation allocation median / mean (decimal MB) | 380 / 399 | 348 / 378 |
| Worker request bytes per display, mean | 225,083 | 112,249 |
| Physical requests across 100 turns | 400 | 300 |

About 30 ms of the 120 ms mean improvement came from shorter intervals
before the plan reservation and between reservations. Staging Original
products inside preparation took 93 ms on average before and 67 ms after.
The GHC compile cycle itself averaged 198 and 194 ms. GC can land in
different phases on different turns. Sampled worker PSS remained around
3.6 GiB, with seven or eight observations per measured history and some
unavailable process readings in the second baseline.

### Which work disappeared

The [warm display and distinct-actor workloads](swarm-builds.md) were part
of an eight-workload comparison of `fdce012ca5` and `09712de118`. It covered
136 measured displays and 272 admissions per revision. The number of
physical requests across those admissions fell from 583 to 425. The
155 input checks previously performed in planning disappeared entirely.
The admission count stayed fixed.

The plan uses lexical input. Each display still needs two reservations,
one to plan and one to prepare. On worker changes, preparation can bear the
cost of loading the World. The two compiler calls now carry binary requests.
The daemon now wakes on socket readiness between retirement checks.

The shared session at `09712de118` had two persistent compiler processes.
Each ran one cell at a time with two GHC capabilities. One compiled 42 cells
and the other compiled 38. All 80 compile summaries reported 80 modules,
with exactly one typecheck, one lowering and one interface emission per cell.
The 256 physical requests comprised 80 plans, 80 preparations and 96 checks.

Total Haskell preparation allocation fell from 43.08 to 42.33 GB. Service
across both processes fell from 64.06 to 63.01 worker-seconds. Time with
both workers active also fell from 27.60 to 25.90 seconds.
Throughput was effectively flat at 1.96 and 1.92 displays per second.
Median latency was 2,423 and 2,398 ms. The p95 was 4,369 and 4,178 ms.
Sampled peak combined worker PSS was 8,951 and 8,694 MiB over eight and
nine samples during measured waves. Placement varied,
and these single runs cannot establish a change in retained memory.

The same-worker and switched-worker controls measured one display each.
The same-worker turn took 976 and 897 ms, and the switched-worker turn
took 2,076 and 1,365 ms. On the switch, exact input checks fell from
154 to 0 ms in planning and rose from 15 to 131 ms in preparation.
Removing the earlier check deferred most of that work.

### Worker assignment and queueing

In the 41.67-second run at `09712de118`, the 80 plans occupied a worker
for about 14 ms each. Mean time from scheduling to a plan reservation
was 624 ms. The accepted plan then spent another 127 ms in the worker
queue on average. The first interval includes host work and retry time.
A minimal trace cannot charge that entire interval to worker contention.

The daemon accepts one extra foreground transaction and immediately puts
it on a particular worker's channel. At that point it knows the workload
and an optional affinity hint. The client learns the actual worker instance
at transaction start and sends the request body later. Delaying worker
selection can preserve the admission ID and resource budget, but the
daemon cannot yet identify a planning transaction from that preamble.

The raw reservation and request intervals showed 2.55 seconds when one
worker was active, its peer had no reservation, and another accepted
transaction was queued behind the active worker. The baseline showed 0.60 s.
In wave 3, admission 104 waited 1,130 ms to plan, including 1,054 ms with
the other worker free. Changing assignment could address these intervals.
It cannot remove the single-actor tail after the other seven actors finish.
A different assignment policy needs a separate measurement.

### Adding a compiler worker

Two runs of the same `6d97a9731f` binary measured the 80 distinct cells.
Only `--compiler-workers` changed. Each worker retained two capabilities
and two jobs. These runs followed the warm comparison after builds ended.

| Eight actors, ten waves | 2 workers | 3 workers |
|---|---:|---:|
| Wave time summed (s) | 35.24 | 28.21 |
| Displays per second | 2.27 | 2.84 |
| Endpoint median / p95 (ms) | 2,142 / 3,589 | 1,867 / 3,223 |
| Mean active workers | 1.56 | 2.10 |
| Physical service (worker-seconds) | 54.80 | 59.14 |
| Prior display on a different worker, out of 72 | 9 | 29 |
| Input checks / worker-seconds | 93 / 1.84 | 113 / 8.01 |
| Compiler cgroup peak including startup (MiB) | 8,213 | 10,870 |

Nine waves ran faster with three workers. One wave accounts for 3.84 s
of the 7.03 s difference, so the throughput gain needs replication.
Each continuation on the previous worker needed one input check. Every
move needed a second check. Two checks on the third worker took 3.76 s
combined. The trace has no GC counters for those checks. The startup
budget of 21 GiB reserves 7 GiB per worker.

### What a warm display reused

The full diagnostic display at `6d97a9731f` reused 79 driver dependencies,
removed 120 private Core groups before simplification and used a held
projection of 680 package groups. Another 18 groups reused individual
products. No group needed fresh package lowering. Rust linked 19 new
occurrences and reused 29 HOME and 659 package occurrences. The measured
closure walk visited 48 nodes and no inherited interior. Those Rust
occurrences and the Haskell projection groups count different things.

On the seed, the compiler read 6,225,081 bytes of package interfaces.
On the following display, `09712de118` still read 1,091,604 bytes across
33 files. Their importers already had finalized Core, so the ordinary
package lookup had never populated their service observations. A verified
physical read now records the digest and size for the exact rooted route.
The warm display at `6d97a9731f` accepted all 6,225,081 bytes from matching
offers and read zero at this boundary. Both versions also carried 7,093,219
bytes from earlier inputs. These counters cover interface capture only.

### The scripted Persona history

On `09712de118`, all 30 admissions for this 13-cell history used one
compiler process. The full trace adds work compared with minimal tracing.
The repeated source display took 888 ms and the repeated context read took
1,470 ms. From display to read, compiler reservations rose from 665 to
781 ms, Rust sealing from 90 to 424 ms and resident checkout from 103 to
227 ms. These are individual turns. The read published three values.

The read issued 28, 27 and 28 physical type rows for generations 41–43.
The observed interface edges identify 30 distinct qualified bindings.
All three values share 26 dependencies. The counters report no candidate
owners visited and no row lookups. Ordered issuance accounts for about
64 MB of repeated promotion reads, 99 MB of repeated hashing and 51 MB
of repeated writes. These are logical operation bytes, with overlapping
categories. Capture took 222 ms including the work that must remain.
The trace cannot identify the particular transition at which each owner
became unreachable.

Across the history the compiler decoded 51 new value interfaces.
[SessionArtifacts](../bridge/haskell/src/Tidepool/SessionArtifacts.hs)
builds a thin interface from existing types and writes it. The
[installation path](../bridge/haskell/src/Tidepool/Session.hs) reads the
bytes, copies them to a temporary file, then reads them through GHC using
the receiver's name cache. This installs global names without recompiling
the expression. Removing the round trip must preserve name identity,
binding evidence and exact agreement with cold recovery.

### What the earlier driver still had to do

A discard still needs an executable entry and exact dependencies. Demand
analysis resolves names to select inputs. The generated driver then
resolves them under the admitted imports and passes through GHC's usual
typechecker and simplifier. Its tidy and interface construction step took
a median 12.5 ms across the 100 warm candidate displays.
The driver interface authenticates the native entry even when no new name
escapes. To remove that work, a private entry would have to carry its own
evidence through linking, installation and recovery. Named bindings would
still need the types and value interfaces that later cells can use.
Sharing physical type rows between sibling values is a separate opportunity.
Only matching dependencies can share custody. The value itself still needs
its own issuer and a checked closure.

### Verification and records

The [retained campaign](/srv/swarm/evidence/inanna/expr-dec22/) includes
commands, revisions, logs, exit codes and artifact identities. Under `V/`,
`M0q-vs-M4q` and `M0s-vs-M4s` cover the warm pairs, `M0-vs-M3` covers
the eight workloads, `pool-M4-M4x` compares pool sizes and `M4-captures`
records the sidecar change. The `noise/` directory holds the host-load and
Persona analyses.

Revision `09712de118` passed the eight hosted workloads, both display
attribution cases, all three scripted harness histories and the authored
Persona startup test. Revision `6d97a9731f` includes the subsequent sidecar
correction. It passed the production display probe, nine source-boot
cases, one finite history, ten runtime cases and 1,052 fixture programs
in 12 cohorts. The focused transport set passed 60 cases on `09712de118`.
Two additional cases, `daemon_integration` and
`production_main_reports_once_after_direct_and_framed_completion`, required
native product configuration absent from their portable fixture. Both
also failed on the earlier `ec6133569e` control. The full daemon suite
and frozen release remain unqualified.

## Hosted World reuse measurements

Sharing the primary decoder removed 83 repeated interface reads on a worker
switch. The warm and eight-actor runs showed no consistent latency improvement.

Each column is one production-profile run per workload on a shared host.
The clock stops at the next scripted model request carrying the display and
excludes inference. The baseline is `140231b445`. The middle column measures
`8a6ed7b76e`, which reuses sibling headers, target-local package tables and
issued native edges. The last column adds only the decoder change.

| Measurement | Baseline | Before decoder sharing | With decoder sharing |
|---|---:|---:|---:|
| Warm median / p95, 50 turns (ms) | 709 / 1,017 | 733 / 929 | 777 / 1,023 |
| Warm mean (ms) | 784 | 775 | 793 |
| Warm median preparation allocation (MB) | 378 | 379 | 380 |
| Eight actors, median / p95, 80 turns (ms) | 2,339 / 4,197 | 2,267 / 3,866 | 2,392 / 4,445 |
| Eight actors, displays per second | 1.99 | 1.99 | 2.05 |
| Eight actors, total preparation allocation (GB) | 48.00 | 44.90 | 44.62 |
| Eight actors, median preparation allocation (MB) | 522 | 532 | 543 |
| Two workers, sampled peak combined PSS (MiB) | 9,447 | 9,571 | 8,902 |
| Switched worker, one turn (ms) | 1,537 | 1,579 | 1,621 |
| Switched worker, preparation allocation (MB) | 914 | 743 | 692 |

Allocation counts bytes allocated during Haskell preparation. Proportional
set size (PSS) measures resident memory. Each eight-actor run yielded 27 paired
samples, eight during display. Two process readings were unavailable during
teardown of the last run. Worker moves varied across runs (18, 22 and 25).

### Why placement matters

In both optimized runs, activation preview ran on the other worker. The
receiving worker decoded 83 interfaces during setup and reused 79 module
headers on the measured turn. Sharing its primary decoder reduced that turn
from 84 interface reads to one new value interface. Verification fell from
91 to 5 ms. The baseline preview warmed the receiving worker, so its two
reads are a poor control for decoder reuse.

Across the three switched turns, preparation took 945, 884 and 870 ms.
The separate exact-input requests took 71, 153 and 226 ms. Each included
a full admission charged for about 17 MB and 942 entries. The measurements
locate an offsetting cost but leave its cause open.

### Reproduction and verification

The decoder comparison used `d1173863a1` in a detached checkout. To recreate
its tree from branch history, start at `8a6ed7b76e` in a clean checkout and
apply the Haskell change from `6cf211df95`.

```sh
git diff 6cf211df95^ 6cf211df95 -- bridge/haskell | git apply --index
git write-tree
```

The resulting tree is `beded5538cb19d1f457b6329f118da704cde115e`.
Follow [compiler profiling](compiler-profiling.md) with the minimal trace
for warm and eight-actor runs and the full trace for the worker switch.
The [retained comparisons](/srv/swarm/evidence/inanna/delta-dec21/V/)
include producer hashes, workload identities and request joins. Compare
`K3-vs-L1` for all eight workloads and `K3-vs-L2-warm-eight-switched-partial`
for the three repeated workloads.

The integrated revision `6cf211df95` also includes the empty package inventory
correction. It passed the hosted display smoke test, eight source-boot cases
and 1,052 fixture programs across 12 cohorts. These checks cover development
builds. Frozen bundle qualification remains separate.

## Reuse tracing

Reuse is a decision at an owning stage, not a synonym for a fast request.
Enable `TIDEPOOL_TIMING=1` before starting a private matched daemon and worker.
Retain the JSON trace with span context, request start/terminal rows, and raw
`tidepool-reuse` lines. Existing latency qualification and source/binary provenance
remain separate requirements; this reporter starts no services and changes no caches.

`Tidepool.Timing.emitReuse` owns the worker grammar. Rust emitters use the same
JSON shape through their existing tracing owner. Each diagnostic line is
`tidepool-reuse ` followed by one JSON object:

```json
{"schema":1,"cycle":7,"purpose":"cell_program","stage":"source_frontend","decision":"hit","reason":"matched","unit":"main","module":"Support","version_kind":"source_fingerprint","version":"actual-owner-fingerprint","items":1,"bytes":null,"observed_ns":12345}
```

Stage tags are `source_frontend`, `interface`, `finalized_core`, `prepared_body`,
`site_witness`, `original_recovery`, `raw_projection`, `artifact_reference`,
`artifact_transfer`, and `native_image`. Decisions are `hit`, `miss`, `work`,
`disabled`, `evicted`, `epoch_rotated`, `complete`, and `not_applicable`. Reasons are `matched`,
`absent`, `changed_source`, `changed_dependency`, `changed_authority`, `th_fresh`,
`epoch`, `recovery`, `cache_disabled`, `evicted`, `stage_complete`, and `check_only`.
Emit reasons where the owner makes the decision. A miss is not work: emit actual
frontend/lowering/preparation work separately when it occurs.

`version` is an opaque owning seal or fingerprint, never a rendered type or graph.
`version_kind` names `source_fingerprint`, `canonical_seal`, `interface_fingerprint`,
`prepared_identity`, or `image_identity`. An interface fingerprint does not prove
body equality; a process-local identity does not establish portable authority.
Do not describe a collision-prone stable-name hash as a unique body seal. Use
null for all four module fields on request-wide events.
Image-wide decisions may instead use null unit/module with `image_identity`
and the actual image key; `ReuseImage` renders that shape without fabricated owners.
Counts are nonnegative actual items; bytes are actual accounted reads/transfers,
or null when unaccounted.
Reference reuse and retransferred bytes remain separate stages; required validation
reads must not be labeled transfer avoidance.

Call `emitReuseComplete` exactly once after the final event of each applicable
instrumented stage for every worker cycle. Each physical worker cycle has one purpose;
conflicting purposes, duplicate completion, or later stage work are refused.
Emit completion including zero work. It emits `complete`/`stage_complete`, zero items, null bytes
and null module fields. A stage without completion or explicit applicability is **UNKNOWN**, not zero.
Completion does not manufacture hit/work events or qualify a whole compile.

After a successful checked-environment cycle, `emitCheckOnlyReuseApplicability`
emits `not_applicable`/`check_only` for `prepared_body`, `site_witness`,
`original_recovery`, and `raw_projection`. These terminal observations have zero
items, null bytes and null owner fields. They must be the stage's only event in
that cycle; decisions, duplicate or contradictory terminal observations are refused.
Refused or interrupted cycles do not emit applicability. Request reports retain
completion and inapplicability cycle counts separately: mixed check/native stages
count only native decisions, and wholly inapplicable stages have status
`not_applicable` with null counts. Purpose names alone never infer applicability.
`cycle_stages` retains the same validated observations for each cycle separately.
A completed early cycle can be inspected even when a later incomplete cycle
leaves the request's aggregate stage unknown. Cycle views do not qualify a
failed request or merge separate physical invocations with the same digest.
The schema-1 diagnostic shape is unchanged; this extends its closed decision and
reason tags. Older strict reporters reject the new tags. Historical traces with
no applicability evidence retain their original completion requirements.
Only a successful physical request terminal can qualify the request; a completed
checking cycle does not hide a later failed native operation.

Counters should be cheap; per-owner detail remains opt-in through the existing
timing switch. There is no telemetry registry or independent validity identifier.

The physical trace envelope supplies daemon epoch, worker PID, admission ID,
request ordinal and compile-request digest. The digest identifies payload bytes,
not a unique invocation. The existing admission identifies the owning transport
transaction; its `transaction` field records whether it spans requests. Worker
`cycle` and `purpose` come from the actual compile owner and pass through completion
inputs and the prepared result. Original-product fallback and recovery retain that
issuing cycle; their actual completion owner emits the stage terminal. A native
compile result alone does not prove original recovery or projection completed.
They are observations and never cache validity. The `prepared_body`,
`original_recovery` and `raw_projection` reuse decisions cover source lowering
and the original-product worklist. Later imported package component recovery has
separately identified task timing spans; these stage counts do not account its
entire closure or infer package cache decisions. Missing linkage remains
incomplete; the reporter does not guess a worker or join by digest alone.

```sh
python3 scripts/compiler-reuse-report.py --trace /absolute/compiler.jsonl \
  --output /absolute/reuse.json --require-stage source_frontend \
  --require-stage prepared_body --workload /absolute/workload.json
```

The report retains each raw parsed event and source row, per-request stage counts,
accounted bytes, reasons, purpose/cycle, service time, admission queue time and
flat phase totals. Input trace path and SHA bind retained raw details. Reuse
events join to a physical request only through its exact daemon epoch, worker,
admission, ordinal, and matching compile-request digest. Trace subscribers may
write those already-correlated events after the worker terminal; the report
retains their `terminal_order` while still requiring one successful request
terminal and each applicable stage completion. Timestamps or row order alone
never qualify an event. Duplicate exact event rows, missing linkage, or
missing/duplicate request terminals keep evidence incomplete. Legacy counts
and compile summaries remain diagnostic data, never substitutes for a completed
stage. Indexed `legacy_observations` retain count and flat-timer rows;
`boundary_status` records delivery relative to the request. Exact physical
identity also permits buffered legacy delivery outside the start/terminal rows.
`legacy_status` requires one successful request and unambiguous observations.
Repeated untimestamped totals can belong to separate cycles and are retained;
only an identical timestamped observation proves a duplicate. Failed, cancelled
and unterminated requests keep request-wide stage and legacy totals unknown.
Timers lacking interval boundaries (including legacy lowering)
are preserved as nonexclusive totals; do not sum overlapping phases. Queue time
belongs to admission and is not additive across requests sharing a transaction.
The current `lowering` owner times `hscDesugar` plus `hscSimplify`; it is not
aggregate native lowering. `prepared_stg` separately owns CorePrep, coreToStg and
stg2stg. Raw phase names remain intact and parent/child totals are not added.

Task spans retain the compile cycle, an execution ID issued by the span owner,
and executor/task-attempt IDs when the compiler executor issued the task. Prepared
unit spans carry their actual `PreparedUnitKey` version, issuing context and
component roster. Source GHC spans use the real module/source fingerprint and
`compile` parent. Task overlap counts concurrent attempts separately from distinct
module owners. Distinct components of one module may execute concurrently; exact
execution duplication is refused. An executor attempt cannot be replayed under
another cycle or owner lineage. Historical overlapping tasks without attempt
identity remain unknown. Resource counters are process-wide and are never added
across overlapping tasks.

`resident-performance-report.py` also includes `compile_reuse`; repeat
`--require-reuse-stage STAGE` to make missing stage evidence fail its gate. No
reuse claim can be recovered from a historical elapsed-only sample.
`profile-compiler.py` consumes this same validator in its capture summary and
readable request report, pairing observations with separately scoped RTS spans
and sampled RSS. Offline timing recovery retains the physical request start and
terminal rows along with selected diagnostics; old captures lacking those rows
remain incomplete until reanalysis from an explicitly retained complete log.

The owning next-run fixture must execute distinct cells, repeated identical cells,
binding growth, and A–B–A on one private worker/epoch, asserting actual semantic
results. Preserve the actual authored inputs. Its workload map uses schema 1:

```json
{"schema":1,"cases":[{"name":"repeat0","scenario":"repeat","step":0,"identity":{"daemon_epoch":"actual-epoch","worker_pid":123,"admission_id":4,"request_ordinal":1},"source":{"path":"/absolute/retained-cell.hs","sha256":"actual-source-sha256"}}],"controls":[{"stage":"source_frontend","normal":"normal-source","disabled":"disabled-source"},{"stage":"prepared_body","normal":"normal-body","disabled":"disabled-body"}]}
```

The example shows shape, not passing evidence. At least two distinct/repeat/growth
cases and exactly A, B, A are required. Each case links a different actual physical
request; source references are checked. Authored step order must follow actual
request-start order, and no physical request may serve as different cases across
scenarios. This validates input relationships, not binding semantics or proof
that a retained file was submitted: the owning runner
must capture inputs at submission and retain its semantic assertions.

Use actual owner-provided source/body disable controls, matched producer and
workload, with retained startup configuration. Each control must show a normal
stage hit, an actual disable decision, matching module/version roster and authored
input, and **nonzero increased actual work**. The disable decision must name each
actual normal-hit owner. Its disabled run must replace those hits with increased
work for that same owner/version, with no surviving hit. Increased work in an
unrelated owner cannot calibrate reuse. Lower latency, a changed miss count,
or an absent work event cannot pass. This reporter checks observation controls,
not native execution qualification; Python regression fixtures are synthetic
parser controls and are never reported as successful live compiles.
