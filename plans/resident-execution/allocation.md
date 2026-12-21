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

## What survived

One resident worker retained most of its heap before the notebook ran its
first display. At each transaction boundary the diagnostic forced a major
collection. Live data counts the surviving GHC heap. Copied bytes describe
that collection. RSS includes resident pages outside the live heap, such
as spare heap space and executable mappings. It excludes other processes.

| After transaction | Live MB | Copied MB | Worker RSS MB |
|---|---:|---:|---:|
| Initial turn | 832.86 | 723.04 | 2,019.76 |
| Source setup | 1,133.39 | 998.34 | 2,655.53 |
| Exact inputs | 1,136.32 | 999.46 | 2,656.67 |
| First plan | 1,136.13 | 999.55 | 2,656.73 |
| First preparation | 1,264.89 | 1,107.88 | 2,802.09 |
| Next plan | 1,265.02 | 1,107.90 | 2,802.49 |
| Warm preparation | 1,268.16 | 1,109.78 | 2,802.08 |

The warm preparation allocated 1,354 MB while the live heap grew by 3.15 MB
between the last two collections. That net change can hide both acquisition
and release. Two turns cannot establish a long-run retention rate.

### Heap samples by closure family

The type census uses a different clock from the transaction log. Matching
mutator CPU time to GHC collection rows puts samples 20 and 28 **inside**
startup and warm projection respectively. Samples 24 and 27 lie at the
source and first-display collections or the adjacent major, with less than
0.05 MB difference between the candidate live totals. There is no typed
sample after the final forced collection. The census leaves 13–16 MB of
the corresponding major's live bytes unattributed.

| Family (MB) | Startup | Source | First display | Warm display |
|---|---:|---:|---:|---:|
| GHC interface syntax and types | 136.04 | 213.83 | 224.06 | 224.08 |
| Raw word arrays | 116.92 | 139.33 | 162.94 | 171.11 |
| List cells | 106.52 | 136.22 | 151.85 | 159.40 |
| GHC identifiers and variables | 87.59 | 107.99 | 111.25 | 111.29 |
| Thunks | 45.92 | 78.21 | 99.80 | 101.35 |
| Core including types and coercions | 55.71 | 74.59 | 79.55 | 80.04 |
| GHC Word64 maps | 45.01 | 49.23 | 63.21 | 64.24 |
| GHC names | 29.87 | 50.46 | 58.58 | 59.38 |
| Tidepool execution schema and extractor | 59.64 | 55.18 | 55.27 | 56.00 |
| GHC STG | 30.90 | 32.08 | 32.09 | 32.10 |
| All sampled families, including those omitted above | 852.95 | 1,119.12 | 1,249.72 | 1,273.11 |

A closure label tells us its representation. It cannot tell us which
reference keeps it alive. In particular the 56 MB identified by Tidepool
constructor names excludes GHC structures, lists, arrays and thunks kept
alive by Tidepool. The full family map and epoch alignment are under
`allocation/live-map` in the private capture.

### Testing retention by changing one owner

Four separate processes ran the same cell with the same diagnostic worker,
seven forced collections and less frequent type sampling. Each changed only
the designated lifetime. The table compares the final collection with
the control, which retained 1,268.44 MB and copied 1,109.90 MB.

| Intervention | Live MB saved | Copied MB saved |
|---|---:|---:|
| Remove 379 external bytecode actions from GHC's package state | 0.14 | 0.05 |
| Exclude decoded extra Core declarations from cached package interfaces and their typechecking input | 34.06 | 33.96 |
| Both | 34.24 | 34.07 |

Only the interface change justified keeping. The original bytes and Core
fingerprint still belong to the issuing context. Clearing GHC's shared
bytecode actions had little effect. The original run of that arm lost its
worker and was excluded. The four matched reruns are `b2-*-2` in the
private capture, with per-boundary comparisons in `b2-table-2.txt`.
