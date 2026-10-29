# Compiler history oracle design checkpoint

Historical broader design, deferred from the reliable interactive core. The
[current subtask](SUBTASK.md) governs any bounded reuse; this document is not an
active dispatch or a full-matrix release prerequisite.

Design base: `331c7ad23745662803a35000eacf1f0753d9cbdd`.
Production baseline: `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.
Owner: Wave-1 compiler-oracle lane; integration owner: coordinator.
Owned change: this note only. No production or test source is changed. The
coordinator's dispatch lifts the planning pause for this bounded design work.
Task contracts in this directory and Tasks 1.1/1.4 govern over older review prose.

This is a source-backed design, not an implemented or executed property. Proposed
operation/type names below are test-local design vocabulary, not existing APIs or
compiled Haskell examples. First real inventory/lookup interfaces still require
review before a replay driver is written. Fixture compilation, generated replay,
sensitivity, fresh GHC succession and Rust consumer execution are all unrun.

## Two claims and their independent inputs

1. **Adapter/index fidelity.** Capture original authenticated rows immediately
   before each inventory adapter. Compare the resulting inventory queries and
   closure with a simple list scan and fixed point over those captured rows.
   This detects dropped coordinates, reordered rows and incorrect indexing; it
   does not prove upstream issuance or reproduce GHC semantics independently.
2. **Compiler handoff.** Start with authored scenario obligations, compile through
   the genuine issuer, inspect emitted witnesses, then certify/link and consume
   the result at the next real stage. This detects compiler/publication/linkage
   failures the row oracle can share with its producer. Bounded fresh A -> B -> C
   histories remain separate from immutable-fixture replay.

Neither expected result calls `StageNativeInventory`, its exact selector,
`requiredOriginalExternalDemandForSeeds`, `stagedOriginalExternalDemand`,
`OriginalValidationInventory`, or a production closure helper. Calling a helper
under a different name does not supply independence.

## Independent state

Use a small list-based model whose identity domains are separate from production
handles: fixture, physical issuer, module version, group, symbol, target and
produced result. A fixture's intended symbol and version are selected by the
authored recipe, never inferred from a returned group's ordinal. Before recording
handle correspondence, assert each expected emitted binder maps to exactly one
actual group and each logical issuer maps to the intended distinct issuance.
An unexpected collision is a setup failure before any map insertion.

An observed model group retains:

- Logical issuer and exact `(unit, module, optional version, ordinal)` coordinate.
- Origin: current HOME, recovered HOME, candidate, exact scope or prior stage.
- Ordered binder list and **ordered** input list, preserving duplicate slots.
- Each input's symbol, representation, optional signature and evaluatedness.
- Owner-specific input evidence: exact HOME destination coordinate and binder;
  World Original reference plus symbol; retained generation; or package owner
  with interface seal, distinct from fresh unresolved package demand.
- A correspondence to its validated origin-specific backing. Emitted groups
  require real local payload correspondence; borrowed groups retain their
  authenticated product/census/context, without fabricated local code.

Model state stores passive custody separately from available offers, current
namespace selection, output-root selection, narrowed authority and successfully
produced next-stage results. Hidden retained dependencies are not selected roots.
Equal bytes under different issuers remain different model facts. Explicit
`None` versions remain distinct from known versions and missing query references.

Expected closure is recomputed from scratch after an operation: scan for every
root in the selected namespace; repeatedly scan complete groups and their ordered
rows until no exact group is added. Follow HOME edges only to their **recorded**
destination coordinate and binder, not through the current symbol namespace.
Refuse a missing or multiply issued selected match. Stop at retained-generation
edges. Preserve external Original uses as opaque reference/symbol obligations;
do not invent their hidden groups in Haskell. Record package slots with their
containing group and input position; compare slot order/multiplicity before any
derived package-set comparison. Requiredness follows owner kind: HOME, Original
and package inputs need executable definitions; retained inputs form boundaries.
Evaluatedness cannot change that choice.

Compare missing **and extra** groups, roots, boundary uses and package obligations.
SCCs remain atomic. Entry, auxiliary and declaration-export root obligations are
checked separately, including declarations without `__result`. Nullary local
objects remain owning-component tests; random row rewriting cannot establish
their GHC/lowering premises.

## Original rows and existing API anchors

These are existing source observations at the design base, not the new interfaces:

| Origin/boundary | Pre-adapter facts and real consumer |
|---|---|
| Fresh/recovered HOME | `ExecutionSchema.ProjectedGroup` binder/body rows, with `GlobalDecl` fields; preserve recovery origin separately. `OriginalProductRoots.projectedOriginalGlobalDemand` currently demonstrates owner-generation versus evaluatedness distinction. |
| Candidate | Genuine `ModuleCandidate` / `CandidateGroup` / `CandidateGlobal` rows from its issuer. Do not construct a new candidate from model records. |
| Exact scope | `ExactScope.scopeAvailableNativeGroupObservations :: ExactScope -> Either String [(ExactProduct,[NativeGroupObservation])]` (`ExactScope.hs:637`). `scopeNativeOriginalResolution` checks exact source group, input index, binder and import against the captured resolution. |
| Prior | `TargetCertificationContext.targetGroupWitnesses` keyed by `BinderOwner`, containing `CertifiedGroupFor` ordered binders/globals (`CertifiedProducts.hs:296,633–649`). `SourceOwner` already carries version/ordinal; `PackageOwner` carries unit/module/seal. |
| Rust exact lookup | At base `CompletedNativeProductAvailability::select_prior` receives receipt iterator plus `InventoryOperation`; its independent expected answer scans the fixture's original receipt list. Tasks 1.4's coupled result must replace the old split lookups before driver implementation. |
| Rust consumer | `products.linked_native_target()`, `target.acquired()`, `NativeCodeGrant::Home { binding, product, .. }`, `target_native_inputs().certified_groups().get(binding)`, `product.same_issuance(issued)`, actual ordered acquired imports. |

Capture row observations at the actual private adapter callsite or owning-module
test, before conversion. An accessor on the new inventory alone cannot check its
adapter. Do not add a public decoded-row-to-authenticated-inventory conversion or
a test authority factory. If the first interface lacks an observation point,
resolve it with the owner before claiming adapter coverage. New neutral schema
accessors may render admitted facts; they cannot issue admitted facts.

## Concrete replay operations

The future small enum has the following variants. Logical operands resolve
deterministically to existing fixtures; unmet prerequisites are explicit model
outcomes, never silently skipped operations.

| Operation | Premise and observable result |
|---|---|
| `SelectRoots(target, roots)` | Use genuine target/output-root owner. Compare complete local groups and external obligations with scan closure; entry/auxiliary/export obligations remain distinguishable. |
| `RepeatReference(reference, count)` | Repeat an already issued exact use. Semantic selection stays stable; ordered input rows retain their own multiplicity. |
| `NarrowFromIssuedSelection(selection, allowed)` | Use the owning narrowing operation; resulting authority is an intersection of that same issuance. Broader custody cannot supply an excluded group. |
| `QuerySource(selection, query, policy)` | Exact query retains unit/module/version/ordinal/binder. Test both nominal metadata and executable demand; nominal success does not select Full execution. |
| `QueryHome(selection, version, ordinal)` | Preserve supplied historical version constraint and exact ordinal. Metadata equality cannot select another version. |
| `AddPassiveCustody(selection, fixture)` | Add only noncompeting passive custody via a real owner operation; keep selected authority fixed. Expected answer stays unchanged. |
| `PermuteNoncompetingCustody(selection, order)` | Reorder passive independent receipts only. Ordered import/package rows are never permuted by this law. |
| `QueryCrossed(selection, field)` | Substitute a binder, version or ordinal from a different genuinely issued fixture. Assert intended typed refusal, then valid retry against unchanged selection. Cases with a wrong value accidentally valid elsewhere are distinct support partitions. |
| `CertifyAndLink(selection, target)` | Pass selected/narrowed result to the actual certificate reader/linker and compare acquired binding/issuer plus package slots. An internal selector query is insufficient. |
| `ReuseProduced(result, next)` | Feed actual produced result into the next legal stage's admission; observe its real target and source-less use. Reuse only where its production lifetime permits. |

The exact-current branch is authoritative: an unversioned or matching-version
query denied executable permission must refuse immediately, even with a Full
historical alternative in custody. An explicit different version may select its
exact authenticated historical evidence. Selected `CompletedPrior` and advertised
fallback remain distinct results. Current-child lookup returning no new child
for inherited sources is different from required exact authentication refusing.
Competing physical issuers must refuse rather than choose list order.

Fresh mutable replay state includes selection/certification state and an
`InventoryOperation::new(limits)` accounting owner. It persists for the whole
modeled production operation, including retries where the real owner does so;
never reset its budget between helper calls to evade cumulative charging.
Different generated histories start independent operations. Capture
`InventoryOperation::work_usage()` before/after as accounting observation, not an
RSS measurement. Budget exhaustion has its own refusal partition and does not
establish semantic rejection of the queried identity.

## Genuine fixture recipes and retained owners

Prepare a bounded fixture pool once **per suite invocation**, not in a persistent
cache. Each independent issuer requires its own production issuance, even for
equal authored source. Retain a fixture manifest with authored source digests,
actual producer identity, product/interface/certificate digests and observed exact
coordinates. Original paths and their custody remain live; moving bytes does not
reissue certificates.

1. **Published source groups and packageful/zero-package uses.** Existing
   `real_cached_home_world_item_admits_its_package_roots` (`world_value_selection_tests.rs:1178`)
   creates a runner-owned directory, writes `CachedPackageWorldHome` and entry,
   calls `FrozenEntrySources::capture`, then
   `test_support::prepare_frozen_production_entry`. Call
   `entry.products().published_source_original_selection(revision, owner)` and
   `ExactDeclarationContext::new(...).with_published_source_originals(...)`.
   Real World compilation imports that published module. The authored identity
   function supplies the zero-package control; the text function supplies the
   packageful control. Assert actual premises after optimization, without assuming
   an ordinal from a spelling. Reuse full immutable products, publication and
   context; do not retain just a descriptor or bare group row.
2. **Distinct roots and shared dependency.** Existing
   `test_support::prepare_source_publication_entry_fixture` (`artifacts.rs:11769`)
   retains `_directory`, `ProductionEntryOutput`, actual root/helper entries and
   distinct emitted ordinals for exported `first`/`second`. The source has `first`
   independent and `second` using `PublicationHelper`. This is a suitable existing
   issued recipe for narrowing/repeated references, not a new authority issuer.
3. **Prior-stage packageful, package-free and unused groups.** Preserve the real
   five-stage `prior_source_home_links_bind_first_packagefree_and_packageful_targets`
   (`world_value_selection_tests.rs:1344`) and its `PriorSourceModule` /
   `PriorSourceFirstDemands` sources. They establish actual current/prior unused
   groups, ordered package occurrences, first-target absence and subsequent exact
   HOME acquisition. Retain its complete checked/program owners and actual
   completed products. This existing gate is fresh GHC work, not a generated
   replay pass. A pool extracted through its real owners may support cheaper
   selector replay once the new private API exists.
4. **Historical/retained boundaries.** Existing checked value dependency/captured/
   historical pair recipes (`world_value_selection_tests.rs:77–123`) issue real
   value TYPE artifacts and nominal dependencies. They are useful retained TYPE
   controls, but **do not establish historical native group alternatives** by
   themselves. Issue separate published native versions with the production
   recipe for that partition; assert same nominal owner, distinct actual version
   and overlapping ordinals from emitted membership before crossing queries.
5. **Bounded compiler succession and Bash.** Keep real World source capture,
   preparation/publication and A -> B -> C fresh recompilation through the
   Task 3.1 helper. `RequestInputsTest.compileDeclarationWith` (`:2947`) currently
   performs real World plan/admission/checked compilation but only accepts
   declaration slots. It is a source example, not yet the general history helper.
   Its direct `stagedOriginalExternalDemand` check (`:2736`) cannot replace stage
   2. Coordinate with the Bash owner instead of editing this file concurrently.
   The positive literal Bash path must use genuine published selection, retain
   interfaces/admission proofs and demonstrate the actual source-less next
   consumer; ordinary exact selection remains useful for negative controls.

Rust lifetimes are concrete: `test_support::compiler_input_directory`
(`artifacts.rs:11724`) requires `TIDEPOOL_TEST_ARTIFACT_ROOT`, disables local
cleanup and records the isolated runner as input-tree cleanup owner. The fixture
pool also retains its `TempDir` parents, sealed `ProductionEntryOutput`, published
selection, `Arc<ExactDeclarationContext>`, captured source owner, `Arc<CompilerWorld>`,
checked/program and issued offer/context owners needed by each consumer. Source
capture keeps an `Arc` to its directory (`open_world_with_primary_and_module`,
`:1682`). `settle` checks `CompilerTransactionClose::Clean` and returns the real
`HostAdmissionCancellation` used by `prepared.seal(&admission)` (`:1727`). A clean
END token is not interchangeable with another operation's token. No local drop
or unwind may erase runner-retained compiler inputs, even with diagnostics off.

Haskell fixtures keep `withScratch`, retained fixture-handle brackets and the
request/compiler scope alive for effects. `capturePreparedFixture`
(`SourceBootFixtureSupport.hs:57`) captures actual prepared outputs; immutable
observations may outlive a scope, while live interface/projection effects may
not. Fresh World succession uses real bound requests, stage inputs and completed
products; it cannot reuse a released compiler allowance as authority.

## Shrinking and mandatory coverage

Generate short legal histories over a small fixed fixture family. Embed required
counterexamples in arbitrary legal prefixes/suffixes. Resolve operands by stable
logical ID, not modulo the changing production inventory. Shrink by removing
unrelated operation ranges, reducing repetitions and shrinking root subsets,
then simplifying the changed query field. Keep the paired original/crossed
issuer or version, successful setup and refusal->valid-retry transition. Never
shrink a different-version edge into an unversioned namespace query or remove
the auxiliary root whose loss is under test. Revalidate semantic premises for
each candidate; classify a lost premise as shrink rejection, not product success.

Deterministic support histories must reach: all five row origins where genuinely
issued; current vs historical Home/Source query; same ordinal across versions;
same bytes across issuers; current `CompletedPrior`; partial/Full availability;
passive alternatives with unchanged selection; retained boundary vs executable
edge; package-free vs ordered packageful group; repeated reference; narrowing;
entry+auxiliary and exports without `__result`; typed refusal then valid retry;
successful certification/linkage and actual next-stage reuse. Count unsupported
fixtures as missing partitions, not successful generated cases. The owning
nullary/mixed SCC and dictionary/CAF cases remain mandatory even if not generated.

Report configured cases, actual replay callbacks (including shrink/replay),
successful selections, narrowing, next consumers, each intended typed refusal,
valid retries, reached origins/identity partitions, closure depth, root/group
counts and retained/executable/package slot counts. A refusal-dominated campaign
fails support checks. Persist source/fixture manifest, seed, minimized logical
trace and failure classification through existing QuickCheck/Proptest and counted
runner facilities. Honor explicit campaign controls, including zero-case replay;
setup failure means zero generated cases.

## Sensitivity and cost gates

Use separate recorded mutable source intervals/worktrees for isolated mutants:

- Restore World HOME recovery: real source-less next consumer must fail or
  reveal the forbidden dual classification, while TYPE observation stays legal.
- Strip one target auxiliary/entry/export root: compare missing local root and
  force the actual consumer to expose the omission.
- Drop Home/Source version constraint or exact destination binder: crossed issued
  historical fixture must select the wrong issuer/edge and the oracle must fail.
- Add demand for an available but unselected group: extra-root comparison must
  fail even if the final value is unchanged.
- Reorder/drop an ordered package input or reopen a retained-generation edge:
  ordered-row/boundary comparison must fail at the relevant handoff.

Retain a saved minimized failure and show replay still fails with zero fresh
cases, then restore the exact source and rerun. If a mutant survives, distinguish
unreachable generator support, shared oracle defect, blind observation and a
nonviolating mutant before changing product conclusions.

Time/space reporting separates fixture GHC compilation/publication, pure row
scan/model work, production query/certification/linker replay, actual fresh GHC
successor work, and shrinking/replay callbacks. Record process/cgroup peaks and
artifact sizes when running; operation accounting is not RSS. No timing or
resource improvement is claimed by this design. Reusing immutable fixtures
reduces repeated setup structurally but remains unmeasured.

## Review questions and pending execution

1. **Failure category prevented/detected:** proposed enforcement detects adapter
   loss, namespace/history conflation, permission widening, issuer reselection,
   wrong-demand roots and broken next-consumer handoff. No runtime prevention or
   executed detection is claimed at this checkpoint.
2. **Old decision-maker deleted:** none in this documentation parcel. Tasks 1.1
   and 1.4 own deletion of the old independent classifiers/split lookup routes;
   the test must observe their actual replacements before executable acceptance.
3. **Discriminating counterexample/mutant:** explicit historical version/binder
   crosses, unchanged selection under extra custody, output-root loss, retained
   closure reopening and extra-demand mutations above. All are designed, unrun.
4. **Remaining dynamic checks/limits:** real constructor/export fences, exact
   current/prior permission checks, bounded operation charging, GHC issuance,
   Rust certification/linkage, cleanup and A -> B -> C/Bash histories remain
   runtime-checked or unproven. This note does not qualify a bundle or hosted run.

After owner interface review, implement only a coherent test-owned slice and
register its declared inputs/resources with the existing native target generator.
Planned commands from the task remain **not executed**:

```sh
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'G3 compiler history'
swarm-build just test-native //tidepool/toolchain:g3_native_selection_history_tests
```

The second target is proposed, not yet registered at the design base. Parent
package-occurrence and staged-first-demands cohorts remain separate joined gates.
No configure, build, test, mutant or native compiler service was started here.
