# Reproduce the demand comparison

Use the [admitted pinned toolchain](../../docs/swarm-builds.md). The commands
below use the production profile. Set `capture` to a **fresh absolute path**
under private development evidence. Size the scratch reservation to current
headroom. These examples assume warm build outputs.

## Three checks

1. Run the report tests and the compiler catalogue. The catalogue compares
   current, imported and retained seeds to a separate closure over projected
   binder and global rows. It requires the recursive dependency to survive.

   ```sh
   swarm-build --disk-growth-gib 1 -- just --set native_profile production test-compiler-reports
   swarm-build --disk-growth-gib 1 -- just --set native_profile production test-native \
     //bridge/haskell:prepared_stg_pipeline_test --pattern '/original product catalogue/'
   ```

2. Run the first-demand [toolchain and runtime histories](epics/V-verification/).
   The toolchain case follows the actual checked entry and ordered code imports
   to a fixed point, compares acquired occurrences and checks the issuer of
   each selected HOME binding. It separately challenges unselected annotations.
   Use this history for earlier stages and historical owners.

3. Capture one warmup and two private guarded integer cells. Require one
   executed test with three correct results and successful cleanup. The
   bounded case emits one grant observation per cell after compiler END.
   The 50-cell measurement omits this diagnostic.

   ```sh
   swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native \
     //tidepool/runtime:tidepool_runtime_owned_tests --ignored \
     --exact session::turn::scaling_tests::resident_capture_cells_2_baseline \
     --expected-count 1 --jobs 1 --retain-artifacts --trace-profile full \
     --output-dir "$capture"
   ```

   Pass the three `stage-0` directories from that capture in execution order.
   The sequential run writes one manifest per transaction. For the untouched
   local capture use the following Bash commands. The comparison rejects
   mismatched observation order. Copied timestamps alone cannot establish order.

   ```bash
   mapfile -t stages < <(find "$capture" -name module-product-manifest.cbor -printf '%T@ %h\n' | sort -n | cut -d' ' -f2-)
   test "${#stages[@]}" = 3 &&
     python3 scripts/world-support-report.py --linked-trace "$capture"/*.stderr.*.log "${stages[@]}"
   ```

The report resolves the exact singleton transfers, then joins TPSTG globals
and top bindings with the item and group witnesses. It checks the prepared
program commitment and recomputes the package stage digest. It follows
recursive groups by original ordinal and package occurrences by stage and
index. Match the Rust HOME grant on unit, module, singleton digest,
original ordinal and entry role. The Rust history separately checks
same issuance and slot order. Only `--linked-trace` supplies actual linked
counts. Compare existing
captures without grant observations using `--execution-demand`. The report
is limited to single-stage, single-item current captures. It cannot validate
publication, historical authority, retained generations or execution results.

## Observed control

Revision `5c1f66d0f06a1398b072783121d5fa5cb98262f6` plus the existing
compiler work. The pre-test patch SHA-256 was
`1ababe14d7bd0f88a12a2f2b7b7a756ae20fdb30be1e268a737ed9ac4f9aefba`.
The final diagnostic run used the tracked working diff (SHA-256)
`6423286508e92d87a41ae7ae5664eb953ca7a6e9f4325dd040a8849692fc561f`
and runtime test executable SHA-256
`73595e08880d02ec22d7e263db9f96ba65b9dd0da25919e1b10d571a20f7faca`.
The capture and cold restart each passed once on that binary. All three
integer cells captured 42. The runner
confirmed process and compiler cleanup. All three stages gave the same
counts. Bytes below are group bodies alone.

| HOME set | Groups | Bytes | Constructor rows | Distinct rows | Type nodes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Materialized | 14,098 | 14,417,100 | 43,012 | 1,125 | 40,357 |
| Projection from local definitions and external imports | 5 | 5,624 | 11 | 4 | 16 |
| Checked entry and external imports, matched to Rust grants | 2 | 2,147 | 4 | 4 | 4 |

The one external HOME import occupies 469 bytes. Four local HOME roots
include the checked entry. The fifth local top group is wired in. The
checked target acquired 13 package occurrences. No group from the 23
support modules entered the projection. The stage packs were 20,822,954,
23,158 and 23,165 bytes. The latter two already avoid transferring the
support bodies. Materialized counts describe logical availability. Measure
work repeated on each turn separately. The checked rows exclude the
separate target program.

Changing the entry flag, HOME product digest, package stage or supplying
the next cell's grants in rotation caused a refusal in every case (12 of
12 controls). The compiler catalogue and report suite each passed. All 13
toolchain tests passed on test executable SHA-256
`e277eb7f3a83ce989665ec90499093c2233642f7a73c6822d831a7f868d15a21`.
That includes the three histories, repeated promotion and nine neighboring
recovery, sharing and refusal cases.

## Warm compiler work

Match the requests in each `resident-performance` row to the physical
worker's `compiler.log` using the daemon epoch, admission and request ordinal.
Within `WorldPreparation`, check that `CompileCycle`, `WorldProjection`
and the subsequent `module_products` / `certify` detail have disjoint
`start_ns` and `end_ns` ranges on that worker. Use process deltas from
those intervals. Do not add nested phases. The certification detail here
is separate from the earlier `ProductCertification` inside projection.

| Interval | Warm 1 ms | Warm 2 ms | Warm 1 MB allocated | Warm 2 MB allocated |
| --- | ---: | ---: | ---: | ---: |
| CompileCycle | 217 | 280 | 308.1 | 308.4 |
| WorldProjection | 442 | 543 | 350.3 | 346.6 |
| module_products / certify | 502 | 509 | 289.1 | 287.0 |
| WorldPreparation total | 1,346 | 1,519 | 1,190.4 | 1,189.0 |

The private warm turns took 2,525 and 2,651 ms including four physical
requests each. The table covers the preparation request within each turn.
Each warm turn had 23 raw module cache hits and one newly projected module.
The producer reused 23 encoded module rows and encoded one. These counters
come from the individual `original_*` count records. The allocation numbers
cover the process during each interval, including package work. They cannot
tell us how much disappears with a smaller HOME selection. Check the
[certification cost](epics/B3-fragments/) alongside demand discovery.

## Deriving versions after support selection

The first follow-up uses `19edc42b6acce89b82c115e860a50e1f3c7721dc` plus
the compiler and test diff with SHA-256
`b87011b1d61cdd805492153d737bbec0a0899f0c8663316220393108863b79fe`.
The Rust binary stayed the same. The extractor worker changed from
`4e348e7b2e6bb98f2bd5f8061a3b0d064da9751420300af2748d15e26e08c5d3`
to `b54961d54d9b94d6b7544d53451802368e762568703a7eb8d453a665f2e26667`.

The three split receipts each had 23 support owners with 20,799,731
singleton bytes. Admission retains the version inputs. Selecting the support
version avoids deriving a discarded stage version over those same bytes.
The group counts, grants and 12 refusal controls matched the control.

| Warm observation | Control 1 | Control 2 | Follow-up 1 | Follow-up 2 |
| --- | ---: | ---: | ---: | ---: |
| Preparation allocation, MB | 1,190.4 | 1,189.0 | 1,182.0 | 1,180.7 |
| Preparation, ms | 1,346 | 1,519 | 1,475 | 1,737 |
| Private turn, ms | 2,525 | 2,651 | 2,670 | 2,884 |

Both follow-up turns were slower. These two samples per build cannot
isolate the latency effect of version derivation. Certification still
resolves package owners and processes the full set of group witnesses.
Measure those costs separately when comparing selective issuance.

## Warm support reuse

Repeat the private integer capture above twice per build. Compare the four
warm results for each implementation, excluding both cold starts. The source
inputs match `10effb1363` and `d0f3e8fdb4` respectively. The captured
production binaries had these SHA-256 digests.

| Input | Runtime test executable | Extractor worker |
| --- | --- | --- |
| Earlier | `73595e08880d02ec22d7e263db9f96ba65b9dd0da25919e1b10d571a20f7faca` | `e294f92093b27e89117786446914a597aff16d47763041f849aec999349e9bb8` |
| With index and graph reuse | `22f334d2063b111e2eebd284c02b47fd476649a8873448e8e6e35707f2d4ec59` | `6c267b04671ac38546fc4ae4ecf089fcc86c5b43d9522cdd5637ee20608b11c0` |

| Median per warm turn | Earlier | With reuse |
| --- | ---: | ---: |
| Compile cycle allocation, MB | 308.1 | 307.7 |
| Projection allocation, MB | 346.8 | 216.2 |
| Certification after projection, MB | 286.0 | 285.4 |
| Preparation allocation including projection, MB | 1,176.2 | 1,050.8 |
| Original groups with reused proofs | 14,084 | 14,084 |
| Original groups with reused availability graph | 0 | 14,084 |
| Scope proof dependency edges visited | 30,758 | 28 |
| Exact selection nodes visited | 50,075 | 5,284 |
| Current cohort issuance, ms | 469 | 142 |
| Cell sealing including issuance, ms | 1,205 | 646 |
| Private integer turn, ms | 3,848 | 2,125 |

Each warm preparation used 23 cached rosters and one fresh roster. Closing
support over three additional TYPE-only owners still gave zero graph hits
in the intermediate run. A diagnostic trace showed a cold scope with 49
carriers. The warm request inherited 26 interfaces and issued the other
23 carriers in a different scope. Issuing the closed interfaces first
preserves the exact Original identities across that transition. All four
warm requests then reused the graph. Both captures agreed with the linked
grants on all three stages and rejected all twelve mutations per capture.
Each stage still made 14,098 HOME groups available and linked two HOME
groups and thirteen package occurrences.

The timings are small, sequential samples on a shared host. Earlier turns
ranged from 3.02 to 4.22 s, later ones from 2.02 to 2.19 s. Each correlation
dropped nine host events but included one completed `cell.seal` measurement.
Use its own counters. Complete host attribution and the effect on hosted
latency remain open. The four later preparation requests took 1.25–1.39 s.
Their `module_products` / `certify` intervals alone took 538–561 ms and
allocated 285–288 MB. Removing all of that interval would still leave over
a second on this workload.

## Hosted baseline

The prior 50-display one-worker run on the pre-test patch measured 3.803 s
median and 5.581 s p95 through the next request. Mean elapsed time was
4.167 s including 2.416 s summed physical compiler service per display.
For each display, join all four requests to the unique successful
`compiler request finished` events in `compiler.jsonl` by daemon epoch,
admission ID, request ordinal and compile request. Subtract the four
`elapsed_ns` values from the enclosing turn before taking the median.
Across 200 requests the median compiler service per turn was 2.139 s and
the median remainder was 1.666 s. The latter includes waits and delivery.
It does not isolate Rust execution. The eight-actor run on the same host
and worker binaries used two workers for 80 turns, with a median of
15.270 s and p95 of 33.514 s. Requests can overlap there.

A separate detailed display had 30 selected and 30 linked HOME groups,
677 linked package occurrences, 70,579 exact node visits and 36,984 proof
visits. The 128-binding plus 128-message attempt had a capacity refusal
and supplies no latency observation. Recheck cleanup before reusing that
environment. Follow [V](epics/V-verification/) for the paired matrix.
