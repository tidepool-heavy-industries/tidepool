# Task 3.1 — Multi-stage compiler and linker oracle

Status: matrix incomplete; design and tests against available real consumers may
proceed. Final acceptance awaits integrated dependencies. Parent: [Epic 3](../EPIC.md).
Dependencies: design with 1.1/1.2; final execution also requires 1.3/1.4.
Parcel: [3.1.1 generated compiler histories](subtask-3.1.1-generated-compiler-histories/SUBTASK.md)
adds a maintained oracle to this same matrix, designed alongside the inventory.

## Owned files and read-only contracts

bridge/haskell/test-source-boot/RequestInputsTest.hs:2594–2758 and adjacent
World fixtures; Main.hs:25–90 for registration; SourceBootCases.hs original
projection/nullary controls. tidepool/toolchain/src/artifacts/
world_value_selection_tests.rs:1023–1610 and certified_products.rs:19347–19845.
Own generated test resource declarations through their generator.
Read prepareWorldCell, stage/item certificate writer/reader, independent Rust
native linkage and exact input issuers. Do not change production refusal to fit
a fixture or manufacture exact receipts in test helpers.

## Test interface

Register a Tasty group/leaf prefix `G3 compiler history` in the existing
source_boot_product_reuse_test suite. Factor a fixture helper that accepts a
sequence of real World preparation/publication operations and returns their
actual prepared targets, captures and certification outputs. It must not
substitute a direct stagedOriginalExternalDemand helper query for stage 2.

Existing Rust tests real_cached_home_world_item_admits_its_package_roots and
prior_source_home_links_bind_first_packagefree_and_packageful_targets are the
initial consumer gates; extend them or add a focused registered consumer as
needed. A Haskell in-process test does not execute Rust: record the two gates
separately and connect the certified history/premises explicitly.

Both listed Rust cases are ignored without their declared compiler service.
Their resource-bearing native owners are
`toolchain_package_occurrence_linkage_tests` (11 cases, including cached HOME)
and `toolchain_staged_world_first_demands_test` (1 case). Ordinary test-lib
selection without that admission cannot establish execution evidence.

## Matrix obligations

| History | Independent observation |
|---|---|
| Aeson Eq + Core.error + stage-local helper; next declaration and consumer | Entire actual HOME/World conflict journey; no dual standing |
| A -> B -> C compiler World succession, each consuming prior issued results | No stale classification/census after successor and cold/warm reuse |
| Entry + resume/apply auxiliary roots | All emitted groups preserved; entry exists, auxiliary-only package demand retained |
| Declaration exports without __result | Actual exported group roots seed external and packageful/zero-package demand |
| x -> J -> K and retained generation capture | Prior graph reaches runtime captures through authenticated exact edges |
| Literal Bash direct/reexported without retainedCommand/artificial roots | Producer emits required products, selected authority reaches source-less next consumer |
| Same-name historical versions and overlapping group ordinals | Exact destination binding/issuer selected, crossed proof refused |
| Nullary constructors and mixed SCC/retained cases | Local object semantics, whole groups, no spurious Original-use root |

Use real source-root capture, excluding session scratch from CapturedCompilerSources.
Compiler World succession here models the compiler boundary; it does not claim an
actor reload occurred. Task 3.3 owns real A -> B -> C reload.

Keep positive/refusal pairs: missing native/TYPE proof, foreign operand,
conflicting duplicate checked reference, missing local group, unbacked and omitted
Original-use keys, wrong binder/version/ordinal, and source relocation.
Declare actual/source-versus-prior origins in the Eq reproducer. The four-step
missing-binder recovery explanation remains a hypothesis until this history
observes it; do not encode it as an asserted trace by construction.

Expected closure is derived from scenario semantics and independently emitted
witnesses/reader behavior, not by calling the new inventory twice.
Add the `A3-01`/`A3-02` adapter controls: ordered direct-package rows survive;
old SourceOwner edges retain destination version/ordinal and binder membership;
borrowed exact/prior census groups work without fabricated local code payloads.
Also require retained closure boundaries and unevaluated package dictionary/CAF demand: evaluatedness changes alone cannot suppress executable demand (`A5-01`), enforced at the type level via `EvaluationGuarantee` vs `ExecutableDemandRole` (`ARGON-R6-01` in [Argon round 6](../../reviews/argon/round-6-type-hygiene-and-anti-jank.md)). Preserve certified package owner evidence (`CertifiedPackageOwner`) through borrowed-row adapters.
For Bash, preserve ordinary fixture exact native selection for negatives and use
the genuine published route for positives (`A3-03`). A source-less success must
show the actual World selection, not only authored support closure. Rust lookup
controls include selected CompletedPrior evidence and passive alternative receipts
without a second search (`A3-04`), using `SourceReceiptQuery` and `SourceDemandPolicy` (`ARGON-R6-02`).

The [R6 source corrections](../../reviews/astra/round-6-type-contract-review.md)
add bounded controls to these histories, not another matrix family: preserve
absent provisional versions and the three actual emitted seal digests through
encoding; preserve Bash's retained interfaces/admission proofs; and reject a
crossed Home-query version as well as a crossed Source-query binder/ordinal.
Keep current-cohort authentication and execution-availability refusal distinct
from nominal receipt membership. Digest/newtype parsing never substitutes for
these owner checks. Cover the existing ordinal codec bound without truncation.

## Generated histories and construction boundaries

3.1.1 supplements the bounded actual compiler A -> B -> C histories with generated
queries, narrowing, reuse, refusal/retry and next-consumer certification/linkage
over genuinely issued immutable fixtures. Do not recompile every fixture for every
generated operation; do not describe immutable-fixture replay as fresh GHC work.
The independent index oracle scans original issued rows; the handoff oracle uses
authored scenario expectations plus actual emitted witnesses and the Rust reader.
Neither asks the new inventory to compute its own expected result.

Report successful operations, intended refusals, distinct identity/authority
partitions, minimized trace/seed and sensitivity results. Add deterministic support
checks for required partitions so a generator dominated by refusal cannot pass as
coverage. Retain issuer conflict and malformed-input controls after nominalization.
Review constructor/export fences with the implementation's first real consumer;
separate compile/privacy evidence from dynamic authority checks.

Recovery changes live acquisitions even when recorded facts and selection IDs
are unchanged. A generated history must reopen publication handles from its
recovered context before positive composition, and independently retain the
stale-handle refusal. Do not turn equality of durable facts into physical-owner
substitution. The existing publication-history counterexample and its bounded
model correction are recorded in the
[Wave-1 repair review](../../reviews/astra/wave-1-repair-response.md).

## Exact planned commands

The new prefix is not yet registered; it is required work, not an existing pass:

```sh
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'G3 compiler history'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World carried imports keep exact types and global Names without source'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World carried literal Bash keeps its original quoter without source'
swarm-build just test-native //tidepool/toolchain:toolchain_package_occurrence_linkage_tests
swarm-build just test-native //tidepool/toolchain:toolchain_staged_world_first_demands_test
```

Record selected leaf names/counts and full errors. Run pinned fixture corpus at
the later joined gate after translation changes, not on every test edit.
Do not combine different revisions' passing outputs into a matrix pass.
The declared Rust cohorts own their selectors, counts and resident service: do
not append unsupported filters or hand-supply compiler paths. The 11-case cohort
is a joined linker gate, not a required rerun for every local edit. If focused
iterations need a narrower case target, register it through the existing native
target owner with the same declared resources before claiming execution.

## Deletion and review

Remove the assertion-only producer shortcut and literalBash skip if replaced by
the stronger actual consumer. Remove otherwise-unused fixture imports/helpers.
Review any remaining direct stagedOriginalExternalDemand calls for their distinct
unit-test obligation; they cannot stand in for this matrix.

```sh
rg -n 'unless literalBash|retainedCommand|stagedOriginalExternalDemand' bridge/haskell/test-source-boot
```

Inspect matches by purpose. Sensitivity: re-enable World HOME recovery or strip
a target output root and show the intended consumer fails. Keep independent
writer/reader and linker checks intact. Reviewer signs the exact candidate only
after the real second/third stages execute; list any untested rows explicitly.

