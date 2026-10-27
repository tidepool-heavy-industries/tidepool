# Wave 1 first checkpoint — partial

Base: `331c7ad23745662803a35000eacf1f0753d9cbdd`.
Tested code: `c67621e51ecc3a01a020e9f95f64cc5a9b3c679f`.
Checkout/branch: `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026`,
`g3/w1-bash-20261026`.
Private logs: `/srv/swarm/evidence/inanna/g3-wave1-20261026/bash/`.
This checkpoint is not Task 1.3 acceptance or joined linker qualification.

## Delivered boundary

`BashQuoteAuthority` names the actual quoter, command, text-pack and retained
interface/admission fields. One audited recipe supplies both producer dependency
metadata and consumer required owners. Producer observations come from each
actual `ModuleObservation`: fresh acquisition facts or a borrowed canonical
proof and its captured TYPE closure. The pure dependency helper grants no
expansion authority. Fresh raw GHC facts are not unforgeable; the pipeline caller
derives them from its actual acquisition. The consumer retains full source,
owner, selected-interface, defining-export and hydrated Name checks.

`OptimizeCoreReachable` includes HOME reexport owners and the authenticated
recipe dependencies. `readWorldImportBasis` keeps lexical and implicit recipe
roots distinct, requiring a selected WorldOriginal for unshadowed replacement
owners before TYPE hydration. Missing recipe selection refuses unsupported
syntax; a same-spelled unknown/shadowed quoter cannot become merely unavailable.
No canonical HPT installation or external Original body recovery was added.

The positive fixture uses `FixtureIntent::Published` through the genuine sealed
entry and source-publication owners, with a direct facade import. Deleted:
`retainedCommand`, `bashOwners`, and the facade's artificial Command/Text
imports. Ordinary exact selection and its native-owner equality checks remain
unchanged. The Published helper now rejects canonical work paths inside captured
include roots before staging its packet/package-source inputs; its original
overlapping-layout counterexample executes as a preflight refusal.

## Commands and outcomes

All builds/tests used the admitted local, fast-dev repository workflow. The
checkout bind mount and daemon/compiler `build.slice` placement were observed.

| Command | Outcome | Evidence |
| --- | --- | --- |
| `swarm-build just build //bridge/haskell:source_boot_product_reuse_test_bin` at `fcb5c2251e` | Exit 3; production internal compiled, three fixture-scope errors in test code | `compile-source-boot.log` |
| Same command at `d00951d61e` | Exit 0; test executable compiled/linked; zero tests executed | `compile-source-boot-repair.log`, build `4d501f0b-8950-4296-b001-d6cd0776d60d` |
| `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World carried literal Bash keeps its original quoter without source'` at `d00951d61e` | One outer case failed during fixture source capture; packet work overlapped source root | `test-carried-bash.log` |
| Same test at `86b5ef055e` | Genuine Published issuer passed; consumer compiled; erroneous exact final-symbol assertion failed | `test-carried-bash-layout-repair.log` |
| Same test at `cb3080030c` | Same oracle failure, with bounded optimized Core evidence | `test-carried-bash-optimized-evidence.log`, `optimized-bash-core.txt` |
| Same test at `c67621e51e` | Exit 0; **1 case passed**, 69.99 seconds; nested genuine issuer **1 passed** | `test-carried-bash-corrected-boundary.log`, build `dccdb3f0-3288-4262-932f-cc542bf05274` |
| `git diff 331c7ad237..HEAD --check` | Exit 0 | Source review |
| `swarm-command python3 scripts/integration-status.py --strict --candidate HEAD` | Exit 1: isolated clone has no local `main`; cached tracking ref only, no fetch or integration | `integration-status.txt` |

Final test executable SHA-256:
`555638c42e7b41b96705bc477bb949a4e47cfab6a407fc99ab3980fb7972a7ff`.
Artifact path is retained in `compiled-artifact-final.sha256`.
The checkout's `buck-out` measured 2.7 GiB; shared scratch remained at least
115 GiB during final observation, above the coordinated 105 GiB floor.

The successful existing case executes cold/warm source-less quote declarations,
exact recipe Names in the target's `tcg_dus`, an independent Core free-Id scan
versus native command references, exact selected Original comparisons,
TYPE-only query controls, carried lexical-edge checks and newly authored
source-less import refusal. Callback stdout is suppressed by the existing quiet
compiler wrapper; these subclaims are executed assertions, not printed counters.

The bounded diagnostic run showed the actual optimized call to
`Tidepool.Command.Types.bashCommand1`; the original `bashCommand` call and class
method `pack` do not both survive optimization. The Core retains the literal
dollar sign, variable spelling and backticks. Requiring executable imports for the original
recipe Names was a mistaken test premise. The corrected check keeps recipe
type uses separate from actual surviving native dependencies; it adds no
NOINLINE or dummy binding.

## Four acceptance questions

1. **Failure category prevented/detected:** producer pruning no longer loses
   reexported audited expansion dependencies; TYPE custody alone cannot supply
   selected expansion Original authority. The positive Published route detects
   the removed fixture rescue. Exact selected-input refusal remains dynamic.
2. **Old decision-maker removed:** the fixture's manual native-root rescue and
   dummy command/imports are gone. Core references are no longer the sole input
   to producer reachability; BashQuote remains the one recipe owner. The larger
   inventory migration remains separate and incomplete.
3. **Discriminating counterexample:** the genuine source-less Published facade
   succeeds without those workarounds. The actual optimized `bashCommand1`
   observation falsified the original exact-final-symbol oracle. The original
   overlapping fixture layout now refuses before invoking the issuer.
4. **Remaining checks/limits:** full consumer authority checks remain. Borrowed
   recipe roots currently traverse/read overlapping TYPE closures separately;
   that cost is unmeasured and no cache was added. Explicit missing Command/Text
   TYPE/native-selection, foreign/shadowed-quoter and splice controls, the
   separate exact-Bash metadata case, corpus checks and actual final
   certification/linker next-consumer evidence remain unqualified here. Tasks
   1.2/3.1 own joined migration/consumer evidence; tests still use the interim
   `pprOriginalBindings`/`pprOriginalReferences` surface pending that migration.

The coordinator reviewed the first interface and real producer/Published
consumer before the bounded execution pass. Stop here for first handover;
do not infer another wave or release acceptance from this checkpoint.

Cleanup: `swarm-build bash scripts/buck2-run.sh kill` exited 0 after the case
settled. The owned idle checkout daemon, PID 2169626, exited; outputs and source
remain retained. See `idle-daemon-stop.log`.
