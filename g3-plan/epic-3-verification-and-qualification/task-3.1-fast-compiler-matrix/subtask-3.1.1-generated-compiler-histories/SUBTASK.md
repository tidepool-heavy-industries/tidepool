# Subtask 3.1.1 — Generated selection histories and independent compiler oracles

Status: model/test work against available real issuers may proceed; full generated
history acceptance remains pending. Parent: [Task 3.1](../TASK.md).
Proposed implementer: Sol high; reviewer: Epic 1 owner plus independent reviewer.
Baseline: c07fc9f467; contracts from Tasks 1.1/1.2/1.4 and accepted Wave-0/R6/R7 ([Astra round 7](../../../reviews/astra/round-7-correctness-enforcement.md), [Argon round-7 cross-check](../../../reviews/argon/round-7-crosscheck.md)).
This adds executable enforcement, not a new compiler architecture.

## Owned boundary and dependencies

Own the parent's assigned RequestInputsTest/adjacent fixture helpers and the
generated-history test in `tidepool/toolchain/src/artifacts/world_value_selection_tests.rs`.
Coordinate any owning-module property in OriginalProductRoots tests with Task 1.1;
do not concurrently edit Task 1.4's resolver. Register test/fixture inputs through
the existing native target owner/generator. Read [property testing](../../../../docs/property-testing.md).
Model/oracle design can proceed beside implementation; execution requires the
real constructors and consumers. The parent owns the shared fixtures and matrix.

## Two bounded observations

1. Inventory/index properties compare migrated lookup/closure with a simple
   scan/fixed point over the original authenticated rows, before their inventory
   adapter. Preserve exact coordinates, ordered package slots, retained closure
   boundaries and origin-specific backing. This can detect adapter/index errors;
   it does not independently establish that the upstream rows were correctly issued.
2. Compiler handoff histories use authored source expectations, emitted witnesses
   and the Rust certificate reader/linker. They traverse preparation/publication,
   target selection and the actual next consumer. Keep the real bounded GHC
   A -> B -> C histories; a pure graph model or linker replay cannot replace them.

Do not compute expected results using StageNativeInventory, the new exact selector,
or the same closure helper under another name. Maintain model symbols/versions
independently and check uniqueness before recording their relation to issued handles.
Where GHC optimization changes group structure, test the authored semantic
obligation/real witnesses rather than predicting an ordinal from a symbol's name.

## Reusable issued inputs and generated operations

Compile a small fixture family through genuine production issuance and publication,
retaining its immutable outputs and required custody once per suite invocation.
Include packageful and zero-package uses, auxiliary roots, two historical versions,
retained inputs, and available-but-unselected groups. The existing preparation
at `world_value_selection_tests.rs:1193–1254` is a source example, not a new issuer.
Each replay gets fresh mutable selections/operation budgets and isolated state.
Reuse only inputs whose production contracts permit reuse; source changes still
require real recompilation. Do not create a new production fixture cache/registry.

Use a small explicit test operation enum covering:

- Repeated references, target/root selection and owner-issued narrowing.
- Exact current/prior queries, including Home version constraints.
- Added/reordered unrelated, noncompeting passive custody while keeping selected
  authority fixed; selection must not widen merely because more custody exists.
- Wrong binder/version/ordinal query followed by a valid query using real issued
  handles; refusal must not poison unchanged valid inventory/selection.
- Next-consumer certification/linkage of the selected or narrowed result, and
  reuse of that resulting product in the next legal stage.

Preserve ordering where the contract requires it; do not apply a commutativity
law to ordered input/package rows or competing issuers. Same bytes under distinct
issuers remain distinct. Vary evaluatedness only in a valid owning-component
fixture; retain production dictionary/CAF and retained-generation controls so
generation cannot accidentally make requiredness equal evaluatedness everywhere.
Malformed wire mutations belong to explicit decoder/refusal tests, paired with
valid owner-issued controls; never forge production authority to ease setup.

## Shrinking, coverage and sensitivity

Use existing QuickCheck/Proptest facilities at the owning boundary. Generate
short histories over small domains and embed the fixed counterexamples in legal
prefixes/suffixes. Shrink operations/operands while preserving the tested identity
distinction; report an invalidated premise as such, not a product failure or skip.
Persist minimized trace, seed and source/fixture identity using the repository's
configured runner. Honor campaign controls; compile setup is not generated coverage.

Count actual callbacks, successful selections/consumers, intended typed refusals,
refusal->valid-retry, retained vs executable inputs and historical/selected cases.
Deterministic support checks must reach every mandatory partition. More random
iterations cannot compensate for a missing operation or unreachable consumer.

Use the parent's recovery/output-root mutants, plus an isolated lost-version or
extra-demand mutation, to prove the expected consumer fails. Check both missing
and extra roots. Cost reporting separates fixture compilation, generated replay
and shrinking; no unmeasured 'runs in seconds' or compile-every-case requirement.

## Executable gate and handoff

Register a focused resource-bearing native case target for the generated Rust
history using the existing counted runner and the parent cohorts' declared
owned-resident compiler resources. Proposed name and reserved test:

```text
//tidepool/toolchain:g3_native_selection_history_tests
artifacts::world_value_selection_tests::g3_generated_native_selection_histories
```

Planned commands after registration (not existing passes):

```sh
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'G3 compiler history'
swarm-build just test-native //tidepool/toolchain:g3_native_selection_history_tests
```

Run the parent's actual linker cohorts once on the joined candidate. No ordinary
test-lib invocation of an ignored service-dependent case counts as execution.
Delete superseded producer-only/skip helpers when their meaningful obligations
are exercised here; preserve independent format tests. Report the source/candidate,
declared inputs, commands/counts, model independence, covered partitions, minimized
replay, sensitivity and remaining untested boundaries in this subtask's evidence.
