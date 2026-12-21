# Interactive performance after World support and source reuse

The baseline is `6577d96824`, whose code is unchanged through `0d76085346`.
The integrated compiler and Rust host are `84a00e421a`. All measurements
use the production profile. A turn ends at delivery to the next model
request and excludes inference. Full tracing and concurrent builds affect
individual timings. Phase totals nest.

## Warm display

| 50 turns with minimal tracing | Before | After |
| --- | ---: | ---: |
| Delivery p50 / p95, ms | 1,244 / 2,201 | 1,207 / 1,928 |
| Sum of delivery intervals, s | 65.1 | 63.2 |
| Compiler service p50, ms | 919 | 873 |
| Outside compiler service p50, ms | 320 | 325 |
| Preparation p50, MB allocated | 1,000 | 896 |
| Compile cycle p50, MB allocated | 501 | 499 |
| Projection p50, MB allocated | 169 | 158 |
| Turns exceeding 1 s of preparation GC | 3 | 2 |

The median improved by 3% in this sample. A repeated single-item display
already selected support before this change. The compile cycle still
allocates about half a gigabyte per turn. Its median wall time was
355 ms before and 371 ms after. The next investigation should separate
the work inside that cycle from preparing whole support owners on first
demand and after worker changes.

## Longer histories

Each row is one full-trace observation after the indicated warmup.
The additional bindings and messages were varied independently.
The allocation change is consistent. The latency differences have
mixed signs and one sample cannot establish a regression or a speedup.

| Added context | Delivery before → after, ms | Preparation before → after, MB |
| --- | ---: | ---: |
| Neither | 1,728 → 1,287 | 1,157 → 1,056 |
| 128 model messages | 1,476 → 1,588 | 1,158 → 1,054 |
| 128 Haskell bindings | 1,442 → 1,512 | 1,157 → 1,055 |
| Both | 1,514 → 1,389 | 1,155 → 1,053 |

Adding bindings grew the warmup scaffold from 13 groups to 143. Each
measured display reused 29 support groups across seven owners. The linker
observed 29 HOME and 659 package occurrences in each measured case.

## Eight actors

Ten waves of eight actors ran with two compiler workers, two foreground
jobs and two preparation jobs. Throughput counts each wave interval once.
The measured turns covered 160 admissions and 363 physical requests on
the new revision. Both campaigns had an incomplete aggregate grant
summary. The individual grants, requests and releases reconciled.

| 80 turns | Before | After |
| --- | ---: | ---: |
| Delivery p50 / p95, ms | 6,286 / 12,412 | 4,693 / 10,274 |
| Total wave time, s | 121.1 | 93.0 |
| Turns per second | 0.6605 | 0.8600 |
| Compiler service p50 / p95, ms | 1,672 / 4,939 | 1,348 / 3,553 |
| Preparation p50 / p95, MB allocated | 2,028 / 7,288 | 1,195 / 2,041 |
| Largest request-completion RSS, MiB | 8,534 | 7,242 |
| Worker rotations including setup and teardown | 2 | 1 |
| Worker changes across 72 transitions | 22 | 23 |

On the new revision, 49 turns stayed on the same process after the
initial wave. Their median was 4.67 s. The 23 that moved took 6.72 s
at the median. In 19 of those the previous process was still serving.
The only first turn on a replacement took 22.01 s, including 10.71 s
of queueing, and allocated 9.24 GB in preparation. Placement and
replacement costs still matter. The change in rotation count in a single
campaign does not establish a sustained rate.

## Removed work

A checked import or pragma prologue can precede the only executable stage.
At that point the compiler knows the union of executable roots, and Rust
can verify every stage reservation and item proof. A declaration can give
later code a reason to demand another export. Those cells still keep the
complete owner. The [wire contract](../../docs/compiler-work-map.md)
describes selection, proof reuse and cold admission.

A production run isolating this change used the same
captured actor as the [previous campaign](reuse.md). Revision
`a447586517` has the same product code as the measured `45fd8b33c7`.
The two rows cover the executable stages of supervisor setup and launch.
Counts exclude generated entry groups. Allocation covers the entire
`prepared_original_demand` interval, including preparing STG.

| Stage | Successful support groups before → after | Refused before → after | Allocation before → after, MB | Wall before → after, ms |
| --- | ---: | ---: | ---: | ---: |
| Setup | 16,765 → 29 | 11 → 0 | 11,177 → 4,271 | 5,887 → 2,766 |
| Launch | 18,535 → 953 | 23 → 0 | 13,021 → 6,498 | 5,373 → 4,333 |

Both stages still prepared their reached owners from scratch. The first
prepared seven modules, the next 23. All 29 groups from setup appeared
again on the same process in launch. The first stage acquired prior source
bodies. The second acquired canonical versions. Matching interface
fingerprints alone cannot establish that both routes acquired the same
original.

In [CompilerProducts](../../bridge/haskell/src/Tidepool/CompilerProducts.hs),
`acquirePrior` admits the captured source and prepares its body as a miss.
It has no callback to retain the result. `stageWorldProducts` publishes
only versions available from `lookupStageCanonical`. Setup therefore
published zero canonical recovery roots for those seven bodies. The next
question is whether the earlier admission can issue the same exact version
that launch requires. Overlapping task intervals share the process
allocation counter, so adding their individual deltas overstates work.

Both integrated placements reproduced the 29 and 953 successful groups.
The delayed projection decisions now carry the interface identity acquired
by the worker. In each placement all 30 setup support owners matched their
preparation tasks. The selection-only trace required joining those records
independently because its delayed decisions omitted the owner.

## Evidence transfer

A separate two-cell capture matched all 80 normalized source inputs at
each stage. Both versions issued seven support modules and 29 support
groups. Of 1,129 output files on the second cell, 1,120 were identical.
The compiler reused 1,041 before and all 1,120 after. The additional 79
were source certificates totaling 81,007 bytes. The enclosing receipt
grew from 163,554 to 163,791 bytes because held files include their sizes.

The stage certificate fell from 401,663 to 317,898 bytes. The 680-row
package table alone occupied 83,643 bytes in each of its former two
locations. The live reader now uses the linkage table for both consumers.
The new live formats require a matched compiler and host. Self-contained
finite and cold formats keep their previous checks.

This capture had empty selected-source claims. The actor launch exercised
nonempty evidence, including a reuse hit on the second stage. The
carried-import history and the physical offer tests independently exercise
this path, changed claims and earlier candidates appearing on disk.

## Two worker placements

These are single observations of the same captured actor and display.
Both workers were already running. One received the display on the
worker with its prior preparation. The other received it on the worker
with the sibling preparation.

| Display | Same worker before → after | Switched worker before → after |
| --- | ---: | ---: |
| Delivery, ms | 2,151 → 1,656 | 4,038 → 3,933 |
| Input requests, ms | 11 → 12 | 185 → 1,692 |
| Preparation, ms | 1,633 → 1,233 | 3,312 → 1,714 |
| Preparation, MB allocated | 2,129 → 1,260 | 3,608 → 2,054 |
| Projection, MB allocated | 133 → 127 | 1,015 → 211 |
| Demand, MB allocated | 16.6 → 9.8 | 886.8 → 95.4 |

On the original worker, qualification still covered 79 headers, with
74 physical reuses and five preprocessing passes. The driver reused all
79 summaries. The previous driver repeated that header pass. Source
selection went from 409 to 74 MB, source discovery from 161 to 57 MB
and final source revalidation from 185 to 6.6 MB. Physical source hashes
and the earlier import candidates are still checked.

On the sibling worker, all seven prepared bodies supplied their structural
indexes. Three could offer only structure. The compiler still had to
validate each group's current dependencies. The baseline and the first switched run
both recorded 336 input misses for 15,553,326 bytes during planning. One interval
between successive input counters took 1,525 ms on the new build. The
trace lacks phase-specific GC evidence for that interval.

A second switched run of the same build delivered in 2,221 ms. Its
input requests took 152 ms. It again reused seven indexes, with three
structure-only offers, and allocated 2,020 MB for preparation and 99 MB
for demand. The worker had different retained inputs, with 92 misses for
11,038,069 bytes. This confirms the reduction in preparation allocation
under a second observed history. It does not establish the cause of the
long pause or a stable switched-worker latency.

## What stays live

A separate diagnostic worker based on `0d76085346` committed the same
captured display on the worker with the seven inherited versions. It ran
major collections after acknowledgement, before the next compiler scope.
Each step removed a particular set of references, then collected again.
The table shows the drop from the immediately preceding collection in
decimal MB. Counts describe retained references, which can share bodies.

| Retained population | Intervention in order | Drop in live MB | Drop in copied MB |
| --- | --- | ---: | ---: |
| 7 Worlds, 14 canonical references | Discard interface snapshots | 0.7 | 0.1 |
| Same run | Discard raw projections | 17.9 | 16.3 |
| Same run | Discard prepared bodies | 135.9 | 135.7 |
| 7 Worlds, 14 canonical references, separate run | Discard prepared bodies first | 131.3 | 130.7 |
| Same run | Discard raw projections | 22.6 | 21.3 |
| 9 Worlds, 56 canonical references, including setup | Discard all canonical recovery | 501.7 | 477.8 |
| Same run | Discard source versions and home package tables | 1.1 | 0.9 |

The approximately 154 MB released in each child-only experiment is a
much smaller target than the entire compiler. After the broader cuts,
including process-owned source state and package checkpoints, about
1.64 GB remained live. These cuts left process RSS essentially flat.
The worker still held the boot environment, interpreter, current request
inputs and physical backing. Splitting decoded Core from prepared STG
would establish which part of a prepared cache entry is worth retaining.
The evidence gives little reason to shrink interface snapshots or change
worker limits.

The experimental schedule differs from the standard
one-collection-per-transaction contract. The four underlying hosted
cases passed and confirmed cleanup. The standard diagnostic wrapper
rejected all four. An independent check matched worker executable,
workload, transaction, retained versions, collection sequence and cleanup.
The diagnostic worker is excluded from the product and timing results.

## Reproduction and verification

Use the [placement probes](reuse.md#reproduction-and-scope) and the
[hosted measurement commands](usage.md#reproduce-the-measurements)
with fresh private output directories for each revision. Keep forced
collections off. Run the warm and eight-actor histories with minimal
tracing. Use compiler capture only for the separate two-cell comparison.
The two stage directories, ordered by issue time, are inputs to
`python3 scripts/world-support-report.py --execution-demand`.

The production-profile checks for `84a00e421a` included 31 Rust cases,
48 Haskell case executions across overlapping selections, and
`fixtures-check` with 1,004 programs in the main target and 48 across
eleven additional targets. The local runtime target built. The checks
did not include freezing a release bundle or deploying it.

The private `frontier-dec21` evidence directory on swarm-01 retains
the commands, source revisions, test logs and runner reports.
`account.json` records hashes of the integrated logs, hosted test reports,
worker and host. The placement pair and the eight-actor run use one
matched host, producer, compiler frontend and worker.
Use the `match-*` execution logs for the integrated checks. The `final`
directory holds the hosted campaign. The `repeat` directory contains
the second switched run. The `analysis` scripts join the physical
requests. The `heap` directory contains the diagnostic patch and checks.
The baseline reports are in `verified-dec21/staged`.
