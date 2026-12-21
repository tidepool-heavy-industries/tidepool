# Where does an interactive cell spend its time?

The [group selection and GC measurements](selection.md) compare the next
compiler revision against this baseline.

At `f2ca518d25`, a private integer took **576 and 849 ms** on two warm
turns. A hosted display still took **3.59 s median** across 50 turns.
With eight actors sharing two workers the median rose to **16.90 s**.
These workloads have different inputs and endpoints. The private
integer needs no support modules. The hosted display still brings 32
into preparation, even when the compiler can reuse their proofs.

[Hosted timings](#hosted-display) · [Worker placement](#eight-actors-on-two-workers) ·
[Reproduction](#reproduce-the-measurements)

## What survives compilation

Consider a plain nullary marker declaration followed by a display.

* GHC checks names, types, constructors, instances and imports. The next
  cell needs this environment even if it never calls a function defined
  here. A checked interface and recoverable definitions can answer different
  questions. Keeping them available does not require generating executable
  bodies for all of them now.
* In Core, pattern matches have become cases and class constraints can be
  explicit arguments. A dictionary is a value containing methods. A
  type representation requested at runtime is also a value. Either can
  carry real code dependencies.
* In [PreparedStg](../../bridge/haskell/src/Tidepool/PreparedStg.hs),
  CorePrep arranges applications and bindings, then GHC lowers and
  processes STG. Here we can see closures, captured variables, thunks,
  constructors, primitive operations, cases and helper bindings that
  lowering itself introduced. The compiler still has typed identifiers
  and representation information. Tidepool uses type and effect evidence
  before erasing it. The Rust program has no need to evaluate type
  arguments, equality proofs or source ticks.
* [Projection](../../bridge/haskell/src/Tidepool/ExecutionProjection.hs)
  gives those operations concrete slots, layouts and dependencies.
  A binding group can be available for later cells without being selected
  for this execution. A selected branch can also be untaken. Linking a
  reference does not establish how often that code runs.

Three separate questions follow. Which definitions must stay available to
the compiler? Which bodies have to be prepared and certified together?
Which ones must be linked for this cell? The first-use change reduces how
many modules reach the second step. Within each reached module, the
certificate still covers whole groups beyond this cell's needs.

## Private cell and staged history

Production profile, code revision `f2ca518d25`. The [verification recipes](epics/V-verification/)
name the targets and inputs. The private integer baseline is the four
warm cells from [the prior comparison](evidence.md#warm-support-reuse),
with source matching `d0f3e8fdb4`.
The new run has one warmup followed by two warm observations. Durations
are milliseconds, allocations are decimal MB. Nested intervals overlap.

| Guarded integer | Previous warm range | Warm 1 | Warm 2 |
|---|---:|---:|---:|
| Complete private session turn | 2,020–2,187 | 576 | 849 |
| Compiler preparation | 1,249–1,390 | 419 | 692 |
| Compile cycle | 228–304 | 256 | 536 |
| Projection | 273–351 | 30 | 27 |
| Module certification | 538–561 | 18 | 20 |
| Host sealing | 614–696 | 34 | 30 |
| Preparation allocation | 1,048–1,052 | 508 | 504 |
| Certification allocation | 285–288 | 10 | 10 |

The cold turn took 9.53 s, including 8.53 s in the compile cycle.
The first pack shrank from 20.82 MB to 23 KB. Both versions already
wrote about 23 KB on subsequent turns. A warm cache hit used to bring
23 support modules and 14,084 groups into consideration. Now there is
one scaffold of 14 groups and zero support rows, cold and warm. The
independent traversal agreed with actual Rust grants on every turn,
including two HOME groups and 13 package occurrences. The private trace
lost nine host events per cell but retained the completed seal intervals.
Separate complete observations supply the prepare and turn times.

The [staged history](../../tidepool/runtime/src/session/fixtures/staged-world-first-demands.hs)
mixes effects, declarations, value dependencies and display. Each row is
one compiler stage from the same first request with full tracing. These
are single observations. They exclude host delivery. A stage shared by
several items has no reliable per-item time split.

| Stage | Total ms | Compile cycle ms | Projection ms | Allocation MB | Newly certified HOME groups |
|---|---:|---:|---:|---:|---:|
| Print and bind seed | 8,602 | 7,942 | 459 | 10,278 | 15 |
| First marker declaration | 2,536 | 240 | 1,730 | 3,152 | 870 |
| Print and use imported helper | 350 | 228 | 51 | 213 | 27 |
| Second marker declaration | 338 | 172 | 21 | 218 | 19 |
| Text helper, display and two results | 2,737 | 229 | 2,234 | 1,928 | 19 |

That prepare request took 14.65 s. Across the entire test including
second histories and reopen, six prepare requests took 20.51 s and
declaration interface requests took another 7.54 s of compiler service.
Warm consumption took 869 ms of prepare service. Consumption after
reopening the Rust runtime took 878 ms. The trace shows one compiler
worker throughout, so this does not measure compiler restart.

### Two reasons a small display reaches a large graph

1. **Module coverage.** Follow the certificate edges from all 19 groups
   of the first marker declaration. The generated Display instance is the
   only group that refers out. It reaches nine library groups in total,
   five in Tree, three in Display and one in View.Types. Whole-module
   coverage adds 851 library groups, including 529 in Display alone. Keep
   the instance visible to typechecking. Narrowing the unit of preparation
   and certification is the direct way to avoid the extra siblings.
2. **An untaken branch.** Select item 5 from the final stage, validate its
   package commitment and traverse both its direct imports and those of
   its selected HOME groups. The display reaches 14 HOME groups and 619
   package occurrences. Text concatenation can reach
   `GHC.Internal.Err.error` through both `Data.Text.overflowError` and
   `Data.Text.Internal.append1`. Repeat the traversal while keeping that
   error node and skipping its outgoing edges. The result is 77 occurrences.
   The 542 exclusive descendants account for shared paths correctly.
   Items 4, 6 and 7 reach 19, 20 and 9 respectively and do not take this
   dependency. These are graph counts. They establish neither the cost of
   the removed edges nor the safety of substituting a terminal.

## Hosted display

The scripted provider issues a raw Haskell tool call. The clock stops when
the next provider request contains the expected display. This includes
local HTTP, Engine and Store work and excludes model inference. For the
[50-cell case](../../exomonad/host/src/actor_host/m1_warm_cell_workloads.json),
one actor and one compiler worker complete ten warmups, then 50 distinct
measured cells. Both builds used the minimal trace profile.

Across those 50 calls, elapsed time summed to **208.34 s before and 187.23 s
after**. Compiler service fell from 120.79 to 103.70 s. Median time outside
service barely changed. The earlier [hosted baseline](evidence.md#hosted-baseline)
predates several changes, including warm graph reuse. This comparison
measures their combined result on one run per build.

| Per warm display | Earlier p50 | Current p50 | Earlier p95 | Current p95 |
|---|---:|---:|---:|---:|
| Turn, ms | 3,803 | 3,589 | 5,581 | 4,684 |
| Worker service, ms | 2,139 | 1,896 | 3,663 | 3,041 |
| Outside service, ms | 1,666 | 1,661 | 2,543 | 1,824 |
| World preparation, ms | 2,089 | 1,849 | 3,569 | 2,943 |
| Compile cycle, ms | 506 | 505 | 845 | 560 |
| Projection, ms | 781 | 590 | 1,121 | 676 |
| Stage Original products, ms | 580 | 553 | 1,738 | 1,668 |
| Preparation allocation, MB | 2,141 | 1,940 | 2,151 | 1,946 |

Every turn used two admissions with four physical requests. Median service
was 2 ms across two input checks, 16 ms for planning and 1,877 ms for
preparation. The daemon recorded zero queued milliseconds at p50 and p95.
The table below uses medians in ms and decimal MB. The phase and
allocation columns refer to the current build. The last two columns show
turn times for the eight-actor workload described below. Those use eight
expressions per family with actor-specific seeds. Queueing and placement
can dominate those differences.

| Workload | Warm n | Earlier turn | Current turn | Service | Cycle | Projection | Prep MB | Earlier swarm | Current swarm |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Integer addition | 5 | 3,876 | 3,630 | 1,918 | 498 | 543 | 1,940 | 12,832 | 18,848 |
| Integer subtraction | 5 | 3,728 | 3,648 | 1,908 | 518 | 608 | 1,939 | 13,994 | 18,308 |
| Integer multiplication | 5 | 3,761 | 3,761 | 2,005 | 523 | 584 | 1,940 | 13,099 | 17,413 |
| Integer quotient | 5 | 3,830 | 3,609 | 1,875 | 506 | 592 | 1,940 | 11,817 | 16,950 |
| Integer remainder | 5 | 3,790 | 3,562 | 1,858 | 498 | 553 | 1,940 | 14,689 | 16,742 |
| Integer comparison | 5 | 4,129 | 3,571 | 1,894 | 495 | 595 | 1,946 | 21,310 | 14,047 |
| Conditional branch | 5 | 3,736 | 3,536 | 1,878 | 484 | 597 | 1,940 | 11,116 | 12,883 |
| Tuple projection | 5 | 3,868 | 3,736 | 2,053 | 497 | 597 | 1,939 | 15,748 | 21,667 |
| List sum | 5 | 4,193 | 3,563 | 1,924 | 519 | 590 | 1,943 | 16,245 | 16,549 |
| List length | 5 | 3,787 | 3,574 | 1,892 | 510 | 569 | 1,942 | 15,494 | 16,107 |

### Growing model history and Haskell bindings

Each full trace measures the same subtraction after one warmup. The
message cases check the extra history in the provider input. The binding
cases force every declaration in the warmup. Setup time falls outside
the measured turn. Each row is a single observation, too few to estimate
a slope or conclude that combining histories improves performance.

| Messages | Bindings | Earlier turn ms | Current turn ms | Service ms | Seal ms | Native ms | Preparation MB |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 0 | 0 | 4,295 | 3,957 | 2,268 | 1,398 | 55 | 2,169 |
| 128 | 0 | 4,192 | 3,944 | 2,231 | 1,395 | 86 | 2,170 |
| 0 | 128 | 5,096 | 4,477 | 2,522 | 1,568 | 110 | 2,170 |
| 128 | 128 | Failed | 3,689 | 1,918 | 1,465 | 62 | 2,166 |

The earlier combined case timed out after a capacity refusal and left
hosted cleanup unknown. Its failed attempt contributes no timing.
All four current cases recorded 32 raw module hits, one newly projected
module, one encoded module row and a 104 KB pack. The host reused proofs
for 16,765 groups, then linked 30 HOME and 677 package occurrences.

The control spent **798 ms of its 1,398 ms seal** establishing native
availability. Issuing the current cohort took 463 ms and carrying
completed availability took 275 ms. Sealing visited 68,988 exact selection
nodes and 36,076 scope proofs. With 128 bindings these counts rose to
77,260 and 37,116, independently of message history. The seal recorded
18.94–19.30 MB of frontier decode input per display. These counters
measure repeated work and can count the same data many times.

A separate capture of the control retained the stage manifests. Its pack
fell from 23.84 MB at warmup to 103,991 bytes on the measured turn. Both
stages made 16,778 HOME groups available, including 13 scaffold groups.
A traversal from the checked entry reached 30 groups and 153,298 bytes
of group bodies out of 16.77 MB. Two of those groups were in
`Tidepool.Effects.Core`, which supplied 11,141 groups in total. The
host's counts agree with the traversal. Only the private capture above
matches individual Rust grants. This diagnostic took 4,263 ms and is
excluded from the timing matrix.

## Eight actors on two workers

After a warmup, each actor uses its own seed in ten
[distinct expressions](../../exomonad/host/src/actor_host/m1_distinct_actor_workloads.json).
Each of ten waves releases eight calls together. The roles of actors
and compiler workers are independent. Across 80 displays, the median
turn lengthened by 1.63 s. Throughput fell from 0.289 to 0.272 displays
per second across the measured waves.

| Per display, unless marked | Earlier p50 | Current p50 | Earlier p95 | Current p95 |
|---|---:|---:|---:|---:|
| Turn, ms | 15,270 | 16,903 | 33,514 | 36,423 |
| Worker service, ms | 4,658 | 4,978 | 12,755 | 11,952 |
| Queue after reservation, ms | 194 | 206 | 8,783 | 9,751 |
| Outside service and recorded queue, ms | 7,355 | 6,787 | 17,280 | 23,650 |
| Preparation allocation, MB | 3,848 | 3,612 | 15,498 | 15,237 |
| Complete wave, ms | 24,917 | 25,944 | 40,817 | 48,503 |

Compare each actor's preparation worker PID with its previous measured
preparation. Excluding the first wave leaves 72 transitions per run.
The values after the counts are medians.

| Build | Preparation worker | Turns | Turn ms | Service ms | Projection ms | Projection MB | Preparation MB |
|---|---|---:|---:|---:|---:|---:|---:|
| Earlier | Same | 46 | 13,087 | 3,697 | 786 | 699 | 3,782 |
| Earlier | Changed | 26 | 21,788 | 6,880 | 3,029 | 6,229 | 9,802 |
| Current | Same | 41 | 14,156 | 3,711 | 732 | 525 | 3,541 |
| Current | Changed | 31 | 19,863 | 8,160 | 3,559 | 6,470 | 9,587 |

Of the 31 changes, 20 occurred by planning and 10 between planning and
preparation. One turn used three different workers across those points.
One of the 41 repeat preparations also went elsewhere for planning.
All 31 changes involved five to seven physical requests. The extra
requests were input checks. Across all waves the same 160 admissions
carried 361 requests before and 370 after.

There were five worker replacements across the earlier run and six in
the current one, including setup. The largest observed worker RSS was
8,070 and 8,166 MiB respectively against a 7,168 MiB rotation threshold.
A PID change can reflect replacement or placement. Busy workers,
scheduling and the work already assigned to an actor can all affect the
outcome. Test a change in placement on the same inputs and worker budget,
checking complete wave times alongside projection and queueing. A lower
move count alone cannot establish a speedup.

## Reproduce the measurements

Use source `f2ca518d253396c1e68a5ab01d1e60e77f1f8f3e` in an
[admitted checkout](../../docs/swarm-builds.md) with its pinned tools.
Set `OUT` to a fresh absolute private evidence directory. The reservations
assume warm build outputs. The two runtime measurements use the
[private integer recipe](evidence.md#three-checks) and the staged target
below. The hosted families fix their trace profiles. Keep forced GC off
and retain compiler scratch only for the separate capture.

```bash
set -eu
: "${OUT:?set OUT to a fresh absolute evidence path}"
mkdir -m 700 "$OUT"
swarm-build --disk-growth-gib 1 -- just --set native_profile production test-native \
  //tidepool/runtime:runtime_staged_world_first_demands_test \
  --expected-count 1 --jobs 1 --retain-artifacts --trace-profile full \
  --output-dir "$OUT/coldfull"

measure_hosted_case() {
  local name=$1 target=$2 case_name=$3 diagnostics=$4
  shift 4
  swarm-build --disk-growth-gib 2 -- just --set native_profile production test-native \
    "//exomonad/host:exomonad_host_${target}_tests" \
    --exact "actor_host::m1_host_tests::${case_name}" --expected-count 1 \
    --retain-artifacts --compiler-diagnostics "$diagnostics" --output-dir "$OUT/$name" "$@"
}
display=warm_cell_performance::production_engine_store_display
measure_hosted_case display measurements "${display}_attribution_smoke" capture
measure_hosted_case control measurements "${display}_attribution_smoke" off
measure_hosted_case warm latency_measurements \
  warm_cell_performance::production_engine_store_warm_display_cells_50_minimal off
measure_hosted_case messages measurements "${display}_after_128_messages" off
measure_hosted_case bindings measurements "${display}_after_128_bindings" off
measure_hosted_case both measurements "${display}_after_128_messages_and_bindings" off
measure_hosted_case eight latency_measurements \
  eight_actor_performance::production_engine_store_eight_actors_distinct_cells_minimal off \
  --jobs 1 --compiler-workers 2 --foreground-jobs 2 --preparation-jobs 2
```

### Reconstruct a sample

1. Require one selected, executed and passing case per runner report and
   confirmed cleanup. Read `resident-performance` or `actor-performance`
   JSON rows from the case stderr, including the `-diagnostic` variants.
   Require a completed display, unique operation and matching catalog
   source digest. Match builds by actor, index or sequence, workload,
   digest and both history counts. Use the row's `elapsed_ns` for the turn.
2. Match every `compiler_requests` entry to one successful
   `compiler request finished` event in `artifacts/compiler/compiler.jsonl`
   by `daemon_epoch`, `admission_id`, `request_ordinal` and `compile_request`.
   Sum the events' `elapsed_ns` for service and read the `worker_pid` from
   `world_cell_prepare`. Count `compiler job dequeued`'s integral `queue_ms`
   once per distinct admission. The clock starts after slot reservation.
   Earlier waits and retries remain in the residual with host work and
   delivery. Subtract within each turn before aggregating.
3. For that preparation request, read `tidepool-compiler-summary` lines
   from the compiler timing events. Use `wall_ns` and RTS process
   `allocated_bytes` for `WorldPreparation`, `CompileCycle` and
   `WorldProjection`. Use the `StageOriginalProducts` phase under
   `WorldStage`. These inclusive counters can overlap. Allocation measures
   bytes allocated during the interval, distinct from retained memory.
   In full traces join `artifacts/operation-timings.jsonl` by operation ID,
   verify `checked_world_request` and use the completed `seal` and `native`
   summaries. Some group-level log lines interleaved and failed to parse.
   Use completed work counters and manifest counts for reuse.
4. Take the median for p50 and the nearest rank for p95, rounding only
   the displayed result. Actor times overlap. Count `wave_elapsed_ns`
   once per sequence from release to last provider observation. Divide 80
   by the sum of ten wave durations in seconds for throughput. This
   excludes warmup and checks between waves.

### Evidence identity

Private evidence sets `generation-dec20` and `demand-dec20` retain the
runner reports, invocation logs and source patches. The earlier hosted
build used `5c1f66d0f06a1398b072783121d5fa5cb98262f6` plus patch SHA-256
`1ababe14d7bd0f88a12a2f2b7b7a756ae20fdb30be1e268a737ed9ac4f9aefba`.
The current private integer capture used `dee2b9a407` plus the complete
diff to `f2ca518d25`. The staged and hosted runs used that commit directly.
All nine current cases passed once with confirmed process and compiler
cleanup. All seven hosted cases also confirmed hosted cleanup. These are
production-profile test executables. Release qualification is separate.

| Runner | SHA-256 from launch inputs |
|---|---|
| Earlier hosted | `e3d58a1f677706fe5d290bdf0a30cad4e4f4637ed222c18e23ab20698051930c` |
| Earlier hosted worker | `4e348e7b2e6bb98f2bd5f8061a3b0d064da9751420300af2748d15e26e08c5d3` |
| Current hosted | `4282518b5bf97532fa70a41bcc6ff678c862e6f7291ea1f710818dab78620b98` |
| Current runtime | `171e38a1f76c3cc37d84461d36b060e8d71ee2936dba11b386f2d783b7f1c01a` |
| Current worker for both runners | `851bca178371421ba05fbbf8505f96acfd865fd519536887f604dab7407e95f0` |
