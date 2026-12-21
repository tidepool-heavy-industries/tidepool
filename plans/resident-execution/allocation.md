# Where a warm display allocates 1.35 GB

The second display in the [production attribution smoke test](usage.md#reproduce-the-measurements)
runs the same subtraction each time. This page covers **GHC preparation**,
from the WorldPreparation start counter to its end counter. It excludes Rust,
planning, inference and the forced collection after the transaction. MB are
decimal. See [the earlier investigation](selection.md) for the original collector
and path measurements.

## What changed

The earlier worker allocated 1,854,524,776 bytes. The intermediate worker
allocated 1,354,477,696 bytes, a reduction of 500,047,080 bytes (27%).
Both runs recorded full traces, GHC collection statistics and a heap census.
Both forced a major collection at transaction boundaries. The new worker
included the changes to local HOME recovery, header and roster reuse and
path encoding. Canonical support selection was still disabled. These are
combined measurements, so a change in an interval can include indirect
effects of the other changes.

| Disjoint interval | Earlier MB | New MB | Observation |
|---|---:|---:|---|
| Recovery outside its two nested projection calls | 223.18 | 56.60 | Four local groups in one owner, zero scope fallbacks |
| GHC source downsweep | 294.25 | 156.88 | 74 physical summaries reused, five files with warning options preprocessed |
| After GHC load through the last hydration before graph preparation | 147.38 | 22.27 | 78 consecutive checked HOME roster reuses, two checked preparations remain |
| Dependency evidence | 108.64 | 25.52 | Same ordered negative candidates, shared escaped roots and suffixes |

The last row includes the production evidence writer. A separate single-thread
replay of 4,603 candidates under eight synthetic 327-character roots allocated
103,899,320 down to 14,819,784 bytes for construction and encoding together.
Both encoded 1,664,027 bytes. Forcing all paths into character lists still
allocated 89,852,760 bytes on the new code. Consumers needing real filesystem
paths still pay that cost.

## Where the rest goes

The measured **compile cycle** accounts for 701.26 MB including downsweep.
GHC load accounts for 169.32 MB including the target frontend. Another
202.69 MB falls between the last hydration and graph preparation. This
interval contains 79 memoized and one freshly finalized module in the
debug census, with 25,638 identifiers counted. It also includes sibling
resolution for typed effect sites. Event timestamps alone cannot decide
how much a lazy binding allocated when forced.

**World projection** accounts for 320.65 MB including recovery. Its two
nested projection calls account for 101.60 MB. A separate 67.65 MB goes
to package targets. The trace records 698 fact admissions and zero new
recovery unit preparations. The host reused 680 parsed package bodies.
That reuse does not eliminate the compiler work of constructing executable
groups and issuing the current envelope.

**Publication** has two large gaps. From certification to revalidation
the worker allocated 73.39 MB. From the end of revalidation to the stage
boundary it allocated 111.69 MB. Neither number identifies a particular
encoder. A retained full-artifact example contains two identical ordered
680-row package path and digest tables in TPCERT15. Each occupies 83,643
encoded bytes. Measure processing cost separately from byte size before
changing the wire format or dropping a consistency check.

## Check the accounting

1. Run the full display attribution case with retained artifacts, compiler
   diagnostics off and the transaction GC diagnostic. The private experiments
   also enabled GHC `-S` and `-hT` on one worker. Check one selected and
   executed test, confirmed cleanup, one worker PID, seven orderly ends,
   the same source digest and a returned preparation in admission seven.
2. Match the worker's cumulative collection counters against the per-GC
   rows and validate the summed allocation difference. For this capture
   rows 7,663 through 7,962 account for all 1,354,477,696 bytes. The wider
   interval between END 6 and END 7 accounts for 1,400,675,896 bytes.
3. Assign each collection once to its innermost measured interval. Keep
   gaps between markers separate. Simply adding phase details counts
   500.70 MB twice and misses 533.53 MB. These are process counters at
   collection boundaries, so small individual deltas can move by a nursery
   between adjacent phases. A zero delta does not prove zero allocation.
4. Compare with the same workload under minimal tracing. Worker
   `331d351400ba` and host `1502d090c0` allocated 1,197,191,752 bytes in
   preparation with minimal tracing and no debug census. That comparison
   changes logging and RTS diagnostics together. Use ordinary runs for
   latency.

A repeat with less frequent heap sampling changed allocation by under 0.1%.
One run copied 1,246.69 MB during preparation and the other 123.66 MB.
A single major collection in the first run copied 1,124.62 MB. Assigning
the pause to the algorithm active at that instant would misidentify the
cost of the algorithm.

Private evidence in `resident-dec21` includes `b2-control`, `b2-control-2`,
`control-min`, the source patch, the file manifest and the replay scripts
under `allocation/`. The baseline is `demand-dec20/gc-end`. Raw traces
can contain source and request data and stay out of Git.
