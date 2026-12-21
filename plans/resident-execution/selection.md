# Selecting support for one World executable

**Median delivered display latency fell from 3.59 s to 1.85 s** on the
same 50 inputs. Starting with the entire scaffold, the worker now follows
lowered references to pick support groups. The host checks and issues the
smaller set. GHC still prepares each reached module's STG. Values, effects
and display callbacks remain in the Rust runtime.

## What changed on the wire

In both the warmup and the measured subtraction, the old and new compilers
selected the same 29 supporting groups when traced from all 13 scaffold
groups. The first compiler delivered 16,736 additional groups. The new one
delivered exactly the closure.

| Materialized per stage | Whole support | Selected support |
|---|---:|---:|
| Support modules | 32 | 7 |
| Groups including the scaffold | 16,778 | 42 |
| Encoded group bodies, bytes | 16,767,712 | 163,199 |
| Package occurrences reached by the checked target | 677 | 677 |

The comparison decoded the two complete stage packs on each build. It matched
each support group's owner, original ordinal, body digest and ordered
witnesses. Package positions, owners, interfaces, versions, outgoing edges,
profiles and bodies agreed. The compiler hash changed with the worker.
The [wire contract](../../docs/compiler-work-map.md) keeps a selected row
distinct from complete availability during admission and recovery.

A separate compiler produced the complete original used by the
[three-request test](../../bridge/haskell/test-source-boot/RequestInputsTest.hs).
Request A calls an entry and its helper. B calls an unrelated function in
the same module. A → A+B → B projected 2, 1, 0 new groups. B → A+B → A
projected 1, 2, 0. The ordered bytes and ordinals matched the complete
original in both directions. Reusing a source version now publishes the
additional projection evidence when that owner was acquired. Earlier cells
retain their own dependency choices. A [hosted callback](../../exomonad/host/src/actor_host/documentation_tests.rs)
returned 11 from Store after the current function and input were rebound to
produce 201. Expansion submitted no compiler request.

## Delivered latency

The [measurement recipes](usage.md#reproduce-the-measurements) use a
scripted provider, real local transport, Engine and Store. The clock stops
when the following model request contains the expected display. It excludes
inference. The production profile compared `f2ca518d25` and `6e807cd781`.
Both minimal traces have ten warmups, one worker and the same 50 source
digests in order. Times are milliseconds, MB are decimal. The p95 is the
nearest rank. Phase intervals overlap. Compute residuals before aggregating.

| Warm display | Before p50 | After p50 | Before p95 | After p95 |
|---|---:|---:|---:|---:|
| Delivered turn | 3,589 | 1,852 | 4,684 | 3,078 |
| Compiler service | 1,896 | 1,394 | 3,041 | 2,584 |
| Outside service | 1,661 | 446 | 1,824 | 574 |
| Preparation allocation, MB | 1,940 | 1,700 | 1,946 | 1,709 |
| Preparation GC | 327 | 310 | 1,401 | 1,505 |

The 50 calls took 187.23 s and 100.66 s in aggregate. Service accounted
for 103.70 s and 77.62 s. The highest observed worker RSS was 4,300 and
4,396 MiB. Memory consumption remains a problem.

A separate, fully traced subtraction with artifacts captured took 4,263 ms
and 2,138 ms. Host sealing fell from 1,471 to 229 ms, including the nested
issuance interval of 1,051 and 71 ms. Native execution took 72 and 81 ms.
The full trace without the extra compiler artifact capture took 3,957 and
2,160 ms. These are individual samples.

## Why 113 MB can coincide with a one-second pause

Two intermediate probes used the same worker build (`9cd97682dc47`)
and cell in separate processes. One retained compiler artifacts. Both ran
with two capabilities. The raw compiler logs located the difference inside
`module_products.dependency_evidence`, which rechecks sources and writes
the stage's dependency document.

| During that interval | Ordinary scratch | Captured scratch |
|---|---:|---:|
| Allocated bytes | 112,920,712 | 112,902,040 |
| Minor / major collections | 25 / 1 | 26 / 0 |
| Wall time | 1,345.7 | 66.4 |
| GC elapsed | 1,303.6 | 29.5 |
| Wall time less GC | 42.1 | 36.8 |

Heap histories had already diverged during bootstrap. The major collection
reported 1,314,547,448 live bytes. The original logs give aggregate GC
time and no per-collection copy count. They cannot identify the allocation
that triggered the major or establish that capturing artifacts caused the
difference. On the final worker both equivalent intervals had only minor
collections and took 69–76 ms.

### What the path builder allocates

The [writer](../../bridge/haskell/src/Tidepool/DependencyEvidence.hs)
expands 174 resolution rows under eight search roots into 4,603 paths,
including 4,524 negative candidates. In the final captured run, 163
resolutions had candidates and 11 referred only to packages. The
1,883,468-byte document used 327-character roots. The earlier captured
run used 324-character roots and wrote 1,868,114 bytes. In each run the
ordered resolution arrays were identical across both turns. Only one of
80 module rows changed.

An isolated allocation probe replayed the module names, qualifiers,
selected positions and extension order with synthetic ASCII root names.
It used the production `dependencyCandidates` and `encodeDependencyEvidence`
and read `getAllocationCounter` on one Haskell thread. It forced all path
lengths before a separate encode, then repeated with fresh lazy inputs.
The replay encodes only resolutions. It excludes source reads, validation,
other document fields and writing the file.

| Root length | Force candidate paths, MB | Encode forced rows, MB | Fresh combined, MB |
|---|---:|---:|---:|
| 327 characters | 91.48 | 12.43 | 103.90 |
| 324 characters | 90.70 | 12.42 | 103.11 |
| 32 characters | 14.76 | 5.31 | 20.06 |

At 324 characters the probe reproduced the earlier capture’s total of
1,591,955 candidate characters. Encoding those rows with empty candidate
arrays
allocated 0.69 MB. This isolates a source of allocation. The host
[checks negative lookups](../../tidepool/toolchain/src/cache.rs) to detect
new shadows even when both cache flags are false. A compact World encoding
would have to preserve that check, including selected-last order,
out-of-domain selections and inaccessible files. The separate selected
Original proof has its own authority.

### What the collector copies

Three diagnostic replays used worker `a48d4cdcf73a` and the same hosted
subtraction. Matching GHC `-S` rows to compiler epochs accounted for
24,136 collections over the three process lifetimes. All three dependency
writer spans had only minor collections and copied 37–38 MB each.
The table covers the **entire measured preparation**.

| Diagnostic | Minor / major | Allocated MB | Copied MB | GC elapsed |
|---|---:|---:|---:|---:|
| Per-collection statistics | 419 / 0 | 1,859 | 224 | 303 |
| Also sample the live heap | 419 / 1 | 1,859 | 1,350 | 1,708 |
| Also collect after each transaction | 418 / 1 | 1,855 | 1,341 | 1,536 |

Sampling changes collection timing. In the second replay a single major
inside `capture_finalization` copied 1,126 MB in 1,437 ms. In the third,
the forced collection **after** the measured transaction copied a further
1,109 MB in 1,334 ms and left 1,267 MB live. The preceding planning
transaction's forced collection copied 1,107 MB to reduce the last reported
live size by about 1 MB. The post-collection live size was already
1,133 MB after source setup. It was 1,264 MB after the first display
and 1,267 MB after the second. This history establishes a large
resident graph. It is too short to establish long-run growth.

The measured `-hT -i1.0` census during finalization covered 1,270 MB of
live objects.
Direct GHC interface constructors accounted for 224 MB, raw arrays 167 MB,
list cells 161 MB, Id and IdInfo 103 MB, and thunk classes 101 MB.
The last census during source setup already counted 214 MB of interface
constructors. Object classes do not identify which cache retains them.

In each unprofiled 50-turn run, six preparations recorded over one second
of GC. On the new build the two groups of turns had similar median
allocation (1,702 versus 1,700 MB) and very different median delivery times
(3,064 versus 1,828 ms). Cutting repeated allocation and shrinking the
long-lived graph address different parts of the problem.

## Follow-up investigations

The [subsequent reuse measurements](reuse.md) cover source qualification,
whole-stage selection and controlled removal of two retained products.
The following leads came from the earlier single-item measurements.

* Compare the lifetime of decoded interface declarations with their
  [recovery contexts](../../bridge/haskell/src/Tidepool/FatIface/Internal.hs).
  Retain exact source, interface and Core identities. Use a controlled
  removal and a post-release census to test which data this owner pins.
* Check the [executable recovery view](../../bridge/haskell/src/Tidepool/ExecutionProjection.hs).
  The seven selected owners contain 12,296 omitted groups. A complete STG
  roster still enters recovery. The current filter removes imported groups,
  leaving bodies outside the selection visible to reference discovery.
  Measure reached definitions and reference visits before cutting those
  bodies. Keep identities, local roots, site evidence and nullary workers.
* Check the [source graph](../../bridge/haskell/src/Tidepool/GhcPipeline.hs).
  Full probes recorded 79 reused source products and 81 phase preparations.
  Source downsweep allocated about 300 MB. Separate the validity checks
  needed for the new scaffold from rebuilding unchanged HOME state.

Private evidence in `demand-dec20` includes the original and
`demand3-*` reports, `next-control` and `next-display`, the
`gc-sample`, `gc-census`, `gc-end` and `gc-allocate` diagnostics,
and the temporary instrumentation patches and analysis scripts. Probes
used counted native tests under the ordinary build and service limits.
The diagnostic instrumentation was removed before integration checks.
