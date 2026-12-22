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
