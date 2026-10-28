# Task 3.4 — Bounded migration contract checks

Status: checker, declared inputs and workflow tests implemented. The historical
diagnostic deletion scan fails; current final gate and lint hookup remain pending.
Parent: [Epic 3](../EPIC.md). The [live ledger](../../wave-1-checkpoint.md) owns
source-specific counts; rerun on the actual integrated candidate before claiming
current counts. This task is independent of hosted qualification.
See [Astra round 6](../../reviews/astra/round-6-type-contract-review.md) and
[Argon round-6 cross-check](../../reviews/argon/round-6-crosscheck.md).

## Owner, scope and read-only contracts

Own `scripts/check-g3-contracts.py`, its unit tests in
`scripts/tests/test_g3_contracts.py`, declared source/test inputs in `scripts/BUCK`,
and minimal integration in `scripts/native-workflow.py`. Read the current
`justfile:61–79`, workflow lint branch (`native-workflow.py:206–207`) and native
check target owner. Do not modify frozen qualification acceptance or production
Haskell/Rust solely to satisfy a syntactic preference.

The task automates reviewed deletion/import checks from Epics 1/2. It does not
infer authority, prove cleanup, classify arbitrary tuples, or replace typechecking
and the compositional matrices. No broad `type_complexity`/`too_many_arguments`
denial is added to whole legacy modules. Existing native lint stays enabled.

## Concrete contract

Use one explicit reviewed list of owning paths and forbidden **legacy API** or
**dependency** names, aligned with the task deletion manifests:

| Rule ID | Owning Task | Checked Files | Enforced Ownership / Deletion Invariant |
|---|---|---|---|
| `G3-C01` | 1.1, 1.2 | `bridge/haskell/src/Tidepool/**/*.hs`, `bridge/haskell/execution-schema/Tidepool/**/*.hs` | Forbidden legacy standing/projection identifiers (`CurrentOriginalInventory`, `currentOriginalBindingsExcept`, `keepPreparedTop`, `skippedFromRecovery`, `pprOriginalReferences`, `ownedPprOriginalReferences`, `pprOriginalBindings`, `ownedPprOriginalBindings`, `actualOriginalNamesRef`, `actualOriginalReferencesRef`, `completionExternalOriginals`, `completionExternalOriginalBindings`, `targetOriginalReferences`) and replaced coordinate/witness definitions (`type NativeGroupKey = (`, `type PriorHomeGroup = (`, `type GlobalWitnessFor reference = (`, `type PackageWitness = (`, `CertifiedPackageEvidence !Text !Text !Text`, `PackageOwner T.Text T.Text T.Text`). |
| `G3-C02` | 1.1 | `bridge/haskell/src/Tidepool/StageNativeInventory.hs`, `bridge/haskell/src/Tidepool/StageNativeInventory/Internal.hs`, declared Haskell importer paths including nested source and test/support modules, `bridge/haskell/execution-schema/Tidepool/ExecutionSchema.hs` | Layering and constructor-fence boundary: `StageNativeInventory.hs` and `StageNativeInventory/Internal.hs` must not import `Tidepool.OriginalProductRoots`, `Tidepool.ExecutionProjection`, `Tidepool.PreparedRecovery`, `Tidepool.GhcPipeline`, `Tidepool.CertifiedProducts`, or `Tidepool.CompilerProducts`; only `StageNativeInventory.hs`, `GhcPipeline.hs`, `CompilerProducts.hs`, and `CertifiedProducts.hs` may import `Tidepool.StageNativeInventory.Internal` ([Wave-1 backing resolution](../../reviews/argon/wave-1-backing-resolution.md) and [concrete corrections](../../reviews/astra/wave-1-backing-review.md)); `ExecutionSchema.hs` must not import `Tidepool.ExactScope`. |
| `G3-C03` | 1.4 | `tidepool/toolchain/src/certified_products.rs`, `tidepool/toolchain/src/declaration_context.rs` | Single prior-product lookup: no `prior_nominal_member`, `prior_program_product(`, `prior_nominal_product`, `receipt_source_member(`, or `Option<PriorNativeProductReference` (including qualified/borrowed/lifetime forms), or the removed owned-result `CertifiedSourceSelection::target_original` selector. The exact-row borrowed accessor on `NativeTransportAvailability` remains legal. Whole-query completeness is enforced by Task 1.4's constructor/API and crossed-coordinate tests, not a wildcard scan. |
| `G3-C04` | 2.1, 2.2, 2.3 | `tidepool/runtime/src/session/**/*.rs`, `exomonad/actor/src/**/*.rs` | Single return/lifecycle authority: no `resume_superseded_classified`, `resume_superseded_value`, `accept_retired_return`, `restore_lexical_scope`, `OwnerStamp::capture`, `publication_empty`, `owned.private`, `workbench: Option<ResidentWorkbench>`, or cell-terminal `ParkedHoleAbortGuard` on `OwnedExecution`. |

The call/definition checks
must cover the intended implementation paths; comments/history and permitted
non-cell custody helpers must not be treated as a competing implementation.
Do not maintain a second compiler ownership graph in this script.

The C03 wildcard refinement is source-backed: `certified_products.rs:13158`
forwards the entire `source @ ReceiptImportOwner::Source { .. }`, while
`declaration_context.rs:1813` only dispatches the already-held import. Neither
drops query coordinates. Keep both patterns legal. An actual lossy query must
fail Task 1.4's construction/consumer tests, rather than trigger a general parser
project here. C01's replaced-definition patterns are bounded migration searches;
they do not prove that a renamed or reformatted competing classifier is absent.
See [correctness enforcement](../../reviews/astra/round-7-correctness-enforcement.md) and [Argon round-7 cross-check](../../reviews/argon/round-7-crosscheck.md).

Each rule has an ID, owning task and bounded semantic purpose. If a rule would
require a general Haskell/Rust parser, use the pinned compiler/opacity boundary
or manual review for that property instead of inventing an approximate parser.
Typed records/enums constrain production APIs; malformed-input and crossed-owner
tests establish their admission semantics. Raw tuples in codecs, ordinary pure
code and test scenarios remain legal. So do legitimate GHC/Text adapters and
issuer validation. No whole-file ban on `T.pack`, `T.unpack`, wildcard patterns,
digest parsing, numeric arity or optional fields.

The checker returns nonzero on a matched prohibited route, reports exact file/
rule/line, and rejects missing required inputs instead of silently checking zero
files. Unit fixtures cover intended failures, allowed comments/formatting and
permitted exceptions. Do not claim completeness beyond the checks implemented.
Keep rules in one owner; avoid a growing ad hoc exemption list.

## Integration and deletion gate

The expanded constructor fence uses `//bridge/haskell:g3_contract_haskell_sources`
as its declared all-Haskell importer roster, shared by the checker action and
script tests. The qualification snapshot omits two example modules and is not
the complete importer roster. Compare the action and script-test snapshots with
the intended checkout source/test/example set. A top-level
`src/Tidepool/*.hs` scan cannot claim to exclude nested or test-module imports.
Exercise a forbidden importer in each included class and an allowed issuer;
do not silently skip an absent Internal module once that implementation lands.

The existing declared Buck action is `//scripts:g3_contract_check`; workflow
script tests already include its unit fixtures. `native-workflow.py` exposes the
`g3-contracts` route and explicitly defers lint integration until deletion passes.
Preserve those owners and declared inputs. After the migration passes, attach
this same action to lint alongside existing native checks; do not build another
checker or inspect undeclared ambient files.

The current four rules remain unchanged by this plan revision. A derived getter
match does not establish a second stored authority, but classification alone
is not an exemption or a passing deletion gate. Review actual consumers, migrate
obsolete surfaces/decisions, and adjudicate any necessary rule change with source
and falsifying evidence. Renaming an independent classifier does not satisfy it.

Do not implement the superseded `check-g3-anti-jank.py` blanket syntax gate in
parallel. One checker covers the bounded migration checks. No `<10ms` acceptance
claim: retain measured warm/cold cost and keep work proportional to the explicit
source set. Linking, checking syntax and executing tests remain separate evidence.

## Acceptance

Existing commands; their execution on the final joined source remains required:

```sh
swarm-build just build //scripts:g3_contract_check
swarm-build just test-workflow-scripts
```

Show that an actual deleted API reintroduced in a temporary source fixture fails
the intended rule, while an allowed codec tuple and a documented non-cell helper
pass. Verify a prohibited lower-to-upper import fails. Compile/execute the changed
workflow tests with nonzero counts. Review the joined source manually for bypasses
and preserve the Epic 1/2 semantic matrices; a clean scan alone cannot accept them.
Record source/candidate, declared checked inputs, command/result, tests, measured
cost and limitations. This gate does not authorize hosted/provider execution.
