# Wave-1 review response and bounded repair pass

Responding to [Argon's checkpoint review](../argon/wave-1-checkpoint-review.md)
of joined `0c7801373a` and worker candidates `fc3927659c`, `37a4eb27d0`, and
`c40c72f567`. Repairs reuse the existing isolated checkouts. No later compiler
constructor or actor lifecycle wave is dispatched by this response.

## Reviewed findings and subsequent resolutions

- **W1-05:** The wire-receipt wrapper loses executable-demand context by calling
  the resolver with `NominalMetadataOnly`. The repair must carry actual demand
  through selection failures as well as successful permission checks. Wire syntax
  validation and normalized-query validation remain distinct; both consume one
  selected backing without repeating the candidate walk.
- **W1-06:** Delete `CertifiedSourceSelection::target_original` and migrate its
  real callers. Do not retain it under `cfg(test)`. There are three callers of
  this obsolete selector. The cited stage-anchor caller uses
  `NativeTransportAvailability::target_original`, an exact-row accessor that
  remains a useful independent expected-entry observation. Similar spelling does
  not make it the deleted competing selector. Test names must be rediscovered at
  the actual candidate; several review line anchors name different test bodies.
- **W1-07/08:** Expand recursive input coverage and the four-module Internal
  importer fence, including the OriginalProductRoots upward-import ban. The
  qualification input snapshot contains 750 of 752 tracked Haskell files; it
  omits `examples/model-turns/{ContextWorkflow,Coordination}.hs`. Use one declared
  checker-owned all-Haskell snapshot for both the checker and its tests instead
  of claiming the qualification snapshot already covers every importer.
- **W1-09:** Delete the separate `validate_reentry` route. Hold prefix/private
  exclusion and the appropriate source gate through the actual Parked-to-Running
  mutation. Rejected returns must still preserve the unconsumed hole. Direct and
  independent source review of the first repair agrees with this boundary;
  seven distinct runtime controls now pass on `c224c6de0a`. An instrumented
  old-window mutant fails at the intended rejected-versus-consumed assertion;
  restored source passes. This candidate remains unmerged pending child
  transport and actor cleanup.
- **W1-11:** Selected implicit Bash inputs cannot disappear because a source
  file exists. Admission is per input: a selected input needs its own Original
  proof; a carried quoter requires its implicit recipe inputs. A freshly compiled
  quoter can still combine a selected Text input with fresh Command source.
  Requiring the entire recipe to be carried merely because any recipe module is
  selected would introduce a new restriction. The initial repair was corrected
  before fixture expansion.
- **W1-10/12:** Child transport and actor cleanup remain unimplemented join
  dependencies. Runtime stays unmerged. The compiler preparatory branch remains
  superseded by the accepted concrete backing contract; its next implementation
  must expose read-only queries, not test constructors. The lifecycle model now
  states the abort/drain-before-private-settlement precondition explicitly.

## Adjacent consumer regression: ASTRA-W1-13

The broader review found a second Rust receipt-authentication regression in
`ResolvedSourceOwner::authenticates`. The first migration accepted a binder
directly from any resolved artifact entry and bypassed the caller's supplied
`SourceGroupMap`. Before migration, that map was required except for an actual
completed prior-program proof. Artifact membership alone does not replace that
consumer's admitted source closure.

A real Input selection with an empty or excluding supplied map reproduced the
regression: both executable receipt resolution and nominal metadata
authentication returned success. The repair keeps the selected backing and
allows the map exception only for its actual completed-prior receipt. Other
origins require the exact supplied tuple, plus physical membership when a
physical entry is available. Target/dependency consumers keep their own checks;
there is no new candidate search or broader prior fallback. This finding belongs
to Task 1.4's preservation of surrounding workflow contracts. Its counterexample
and restored controls are part of the repair evidence, not a new owner refactor.

## Adjacent Bash handoff: ASTRA-W1-14

The new supported mixed history (fresh quoter and Command source, selected Text)
gets beyond root admission but loses Text in a later GHC phase environment.
`restoreWorldImportBasis` returned the phase environment unchanged when lexical
imports were empty, even when the admitted TYPE basis was nonempty. The existing
nonempty-lexical branch already restores those same admitted interfaces through
`restoreHydratedInterfaceEnvironment` before installing lexical visibility.

Use that same restoration owner for the empty-lexical case. It checks the
NameCache and existing module/source-kind/interface-hash association, then
restores the actual captured HMI knots. This adds no new selection, source
fallback or lexical instance edge. The positive must still compile; paired
missing-proof and changed-source cases must refuse at their own boundary.
The pre-fix supported-composition failure is retained. Candidate execution is
reported in the checkpoint rather than inferred from the small diff.

The rerun at `1f2a6859d9` gets past missing HMI but fails with missing `T.Pack`
instances in fresh Time/Aeson dependents. The bounded trace distinguishes the
two obligations: `readWorldImportBasis` has no selected direct lexical root
because QQ is fresh; the implicit selected Text is in its TYPE basis. The
fresh modules really import Text, but Text source is excluded from downsweep,
and no selected lexical row connects those imports to Text in the graph used
by `exactHomeInstancesFor`. Restoring HMI alone cannot grant instance reachability.

Independent review identifies the existing edge owner:
`ExactHydration.projectExactLexicalGraph` derives source-to-admitted-interface
edges from each actual `ModSummary.ms_textual_imps`. The World producer already
records per-source resolved imports in `captureHeldWorldSourceSelection` /
`sourceEvidenceGraphFor`; `restoreWorldImportBasis` currently consumes only the
root-derived `worldLexicalImportGraph`. The missing handoff is between these
existing owners, not a missing global instance registry.

**Resolved by `ARGON-W1-13`:** retain the existing validated source admission
until the actual fresh-module graph is available, then project its qualified
lexical rows through `projectWorldQualifiedSources`. The candidate and the
separate source-less authority distinction are recorded below. No global
instance injection or promotion of all TYPE inputs is authorized.

## Recovery oracle correction: ASTRA-W1-15

The declared native publication-history gate exposed a fixture error on both
repair `bc6c8a7ed6` and a controlled replay of exact pre-repair `e1f3daaacf`
source: minimized history `(0, [Recover])`, followed by the mandatory demand
and composition suffix, tries to compose the original live publication into a
recovered context. The production refusal is `acquired HOME binding has
competing physical occurrences`.

`PublishedSourceOriginalSelection` deliberately separates recorded facts from
authenticated selection. Recovery reacquires physical owners; equal durable
facts are not permission to substitute the old acquisition. An existing
physical-issuance negative control requires this refusal, and a sibling recovery
history already reopens the publication from the recovered context.

Repair the generated model's live handle at that recovery boundary, keeping
durable selection/record observations independent. Pair recovered-handle
composition with stale pre-recovery-handle refusal and unchanged-context checks.
Keep separately retained physical output cohorts as their own target oracle;
do not transplant them into restored custody. No production identity or
admission check changed. At `74def66013` the corrected model passes the native
2-case gate with 257 generated callbacks and 872 paired stale refusals/recovered
compositions; it is joined as `878cd0ff24`.

The first correction's full-record assertion compared an older publication
prefix with the post-recovery projection after intervening Demand. That was too
strong: the context's retained records can grow within an acquisition epoch.
Both coordinator and source reviewer missed this test premise; the executed
history caught it. Compare owner-projected publication records immediately
before and after the same recovery, while retaining the original independent
publication-role/root/group assertions. Do not weaken `same_recorded_facts` or
rebind the physical output oracle to make the comparison pass.

## Resolved: current RetainedCore syntax versus an exact historical edge

The proposed unconditional precheck of `self.modules[(unit,module)]` appears
stronger than the accepted different-version historical lookup rule. An explicit
historical Source edge is resolved using version, ordinal and binder, not merely
the current module name. `retainedNativeVersions` on the Haskell side distinguishes
unversioned local owners from explicit historical versions. However, we have not
yet established a production-issued history combining such an edge with a
different current RetainedCore selection: current/prior producer collision guards
may exclude some constructions. A hypothetical map insertion is not evidence.

The bounded repair currently validates wire syntax on the actual selected result:
explicit version + selected current RetainedCore still refuses with
`retained source version must be derived`; an authenticated historical result
retains its own origin; an unmatched explicit historical version reports
`SourceOutsideCompilerSelection` with the caller's actual demand ordinal.

**Resolution (`ARGON-W1-14`):** [Argon's cross-check](../argon/wave-1-repair-crosscheck.md)
accepts the implemented selected-result validation and demand-bearing miss.
No name-level precheck is needed. Preserve the actual `CompletedPrior` exception
and error variants in source; the accepted contract is not a replacement error
string from the review's illustrative explanation. Rust lookup and recovery
model repairs, the checker, and the held runtime candidate are signed off.

## Active follow-up: graph-relative lexical projection

`ARGON-W1-13` resolves the on-disk ASTRA-W1-14 case by retaining qualified source
admission until fresh-module imports are observed, then projecting through the
same owner for source capture and lexical installation. Candidate
`c1127d5215d6f375df47a42437804bade761d387` compiles; direct and independent
source review accept its bounded interface. The same projection also supplies
`WorldImportContext` prerequisites after downsweep. The mixed-input test failed
after ten internal variants (twelve declaration attempts) completed: selected
Text now reaches the graph, but reading its `lines` unfolding reports that
`main:Tidepool.Data.Text` is not loaded. No completed source-selection receipt
was produced. The owner is tracing that environment handoff before another edit.

**Source-less contract under revised review (`ARGON-W1-13b`):** Argon revised
section 2.5 after the same-packet clarification. The first exclusion answer
and the coordinator's agreement did not distinguish implicit recipe admission
from arbitrary TYPE availability. The revised proposal authenticates a candidate
closure from `lexicalRoots` plus admitted `quoteRoots`, walking canonical imports
and stopping at declaration facades. Actual fresh-module imports then select
only reached members of that admitted closure. They must never seed unrestricted
closure over `worldImportTypeInputs`.

Review the revised interface before implementing it: preserve direct authored
source-less refusal, keep implementation-only TYPE entries unavailable, and
use one projection owner across source-present and source-less edges. A reached
source-less Original contributes a virtual lexical edge, never a physical
source receipt; a reached validated physical source contributes both. Avoid
parallel maps that independently classify the same member, and retain the
exact admitted proof. The same-packet Text.hs omission is again a proposed
positive under this narrower recipe-root contract, not a settled test result.
Also check the accepted mixed history's source-selection receipt, not only
Finder paths and instance resolution. Runtime remains unmerged.

The adjacent mixed regular/SOURCE-import concern is covered by an existing
upstream owner: `sourceEvidenceGraphFor` records `ms_srcimps` as boot imports,
and `runCompileCycle` refuses boot exact imports before `pvPlan` installs lexical
interfaces. No new boot policy is required in the projection helper.

## Iterated owner review: disposition of W1-13, W1-19 and W1-20

The diagnostic replay of exact `c1127d5215` is complete; its temporary changes
are removed. The single-map replacement is now implemented at source candidate
`3551b392797f2b9bb5141f65b2ec42a1ba230d44` (evidence-only tip
`10ae30be88edadbc2e3bd604e0f7af1f41945e7d`). Its affected test binary compiles;
the carried source-less Bash and exact-metadata controls pass, one case each.
The expanded mixed history and its completed-receipt assertions remain unrun
at this candidate. No passing mixed history is claimed.

**Resumption decision:** the single-map first diff has passed direct and
independent review. Resume a bounded W1-19 helper using the revised SOURCE
ownership rule plus the explicit phase distinction below. Blanket replacement
remains rejected. Review its first diff before behavioral testing; W1-20's
compositional receipt assertions remain required.

The repeated failure sequence is now evidence about the handoff, not a reason
to assume each subsequent symptom needs an independent patch:

1. Selected implicit Text disappeared at admission when its source existed.
2. Restoring its HMI exposed missing lexical instance reachability.
3. Projecting actual fresh-module imports restored that reachability, then
   Effects.Core simplification forced a Text `lines` unfolding whose captured
   environment reports Text absent. The actual knot issuer is still unknown.
4. The source-less review initially conflated recipe admission with general
   TYPE visibility. `ARGON-W1-13b` corrects that distinction, but its proposed
   early qualification call still checks only `baseDeclarations`: a validated
   physical parent with a source-less child is refused before the later mixed
   projection can run. One projector must serve early header roots and all
   graph-relative consumers.

Questions for the joint review:

- **Admitted basis and derived selection:** Can we specify one import-basis
  contract with provenance-specific backing for carried declaration facades,
  source-less canonical closure admitted from lexical/recipe roots, and
  independently validated physical sources? Define which roots grant candidate
  availability and which actual imports select lexical visibility. Keep arbitrary
  implementation TYPE inputs outside that graph. A genuine validated physical
  source must not lose its existing import permission merely because it was not
  reached from a recipe root. The new basis should replace the old closure
  route and positional pending record, not preserve both as fallback classifiers.
- **Interface lifetime through compiler phases:** Which existing owner retains
  the exact HMI/details knot and its environment through `load'`, per-module
  hooks and simplification? Does the diagnostic identify a lost dependency in a
  Make-produced knot or in retained hydration? Current HPT presence and matching
  interface hashes alone do not prove the environment captured by an earlier
  lazy action. Specify the producer-to-consumer lifetime before choosing a repair.
- **Compositional acceptance:** What is the smallest production history that
  proves admission, instance reachability, unfolding use and emitted source/native
  receipts together? Cover the physical mixed positive, the source-less recipe
  positive, a physical-parent/source-less-child closure, and paired unselected
  native/implementation-only TYPE/direct-authored-source-less/drift refusals.
  Reuse genuine producer artifacts; inspect completed receipts independently.
  Do not add a test helper that only re-runs the same projector. A counter or
  successful Finder lookup is not a completed handoff oracle.

### Accepted import-basis replacement

One nominal stage record feeds one sealed `WorldImportBasis` candidate map.
Declaration facades, canonical source-less candidates and validated physical
sources have distinct backing and seed eligibility. Pending physical backing
must not remain representable in the sealed basis. Derive temporary validator
proof inputs from the stage owner; do not retain a second module classifier.
Keep the TYPE-input map for hydration, not lexical authority. One projector
serves the early header roots and all three later consumers.

Preserve genuinely admitted facade children as terminal nodes. The old projector
accepts a physical source's child already in the carried lexical rows, including
an authenticated declaration facade. The illustrative W1-13 `validChild` sum
would newly reject that case. Candidate membership and exact backing remain
required; the walk stops at the facade and never exposes its implementation
TYPE requirements. No new restriction is inferred from that snippet.

Delete positional `PendingWorldImportBasis`, `worldImportBaseLexical`,
`worldImportQualifiedSources`, `WorldQualifiedSourceAdmission`, the old
`lexicalClosure`, and standalone `projectWorldQualifiedSources`. Keep
`WorldQualifiedSourceImports` as a derived receipt, not a second admitted store.
The owner will show the first diff and compile production/affected test targets
before expanding the fixture. No HMI replacement is bundled into that diff.

### W1-19: revised ownership rule and remaining phase distinction

1. **The diagnostic did not necessarily force the template.** Pinned GHC 9.12.2
   `GHC.Core.Ppr`'s `Outputable Unfolding` prints `uf_tmpl` only for stable
   unfoldings and subject to suppression. The actual probe used
   `ppr (realIdUnfolding identifier)`. Returning 127 characters therefore does
   not establish that Text's body was healthy or that the failing occurrence
   belongs to Prelude. Prelude's INLINE alias and Effects.Core's call are a
   credible hypothesis; attribution remains unproved. A corrected probe must
   observe the actual template and exact defining owner, not diagnostic length.
2. **Retained HMI does not universally own current details.** The existing
   `SourceBootCases.lazySourceBackedge` control (7623–7671 at the candidate)
   changes the target representation from Int to Bool while reusing an unchanged
   dependency frontend/interface. Make reties current details to Bool; the old
   retained HMI must continue to observe Int. Reinstalling `selectedLoadHomes`
   would overwrite that legitimate current knot despite matching interface
   hashes. Candidate SOURCE controls exercise the same relationship.
3. **Mismatch must remain a refusal.** The proposed `mergeAuthoritativeHome`
   fallback `_ -> home` overwrites a present different unit/source-kind/hash.
   Running it before the existing World post-load invariant check erases the
   conflict that check is intended to detect. Validate the present association
   before any details/linkable replacement.

Argon's revised section 2.2 supplies the needed graph evidence:
`sourceLoadDependencyGraph` includes textual/SOURCE edges and boot/ordinary
sibling links; reverse closure from actual planned boot nodes identifies the
SOURCE-dependent owners whose details Make must retain. Accept this distinction,
exclude accepted candidates (which retain their own installer), and consolidate
the old `restoreMemoHome` and separate World finalized-home loop into one helper.
The Prelude alias is a credible failing call path, but pinned lookup order and
HPT presence do not turn the shallow diagnostic into a direct template-force
observation. Behavioral acceptance must exercise the real mixed consumer.

One refinement to the proposed helper is required before its strict ordinary
comparison: a current Make HPT entry can be the owner's **boot** sibling while
the retained memo entry is its ordinary HMI. These intentionally have different
source kinds and fingerprints. Preserve this Make-owned state only during the
actual Make frontend, with the same exact Module, an actual planned/observed
boot node, and membership in the SOURCE-dependent region. An ordinary mismatch
still refuses. A boot entry at checked compilation or the post-load completion
barrier is not accepted as an ordinary completion.

Use named phases, provisionally `MakeModuleFrontend ModSummary`,
`CheckedModuleFrontend ModSummary`, and `AfterLoadBarrier`; `beforeModule` is
called from both Make and later `compileChecked`, so its name alone is not
evidence of an intermediate Make state. Frontend restoration touches only
already-present entries. Missing ordinary homes may be restored after load.
For a present ordinary entry, require exact owner/source-kind/interface
agreement before preserving SOURCE details or replacing ordinary details;
retain the current linkable. No module-name or World-only exception is needed.

The reviewer traced this phase distinction through pinned Make's dependency
HUG and resolved-cycle path. The existing one-boot tests alone do not establish
the memo/boot overlap: the request target is excluded from memo, and an all-memo
warm cycle can skip `T_Hsc`. A genuine two-boot warm history with one fresh
request target and the other ordinary module memo-selected is the proposed
discriminator; it has not been executed. Do not report a speculative
outside-root history as a reproduced failure.

Next evidence: compile the reviewed helper, run the three maintained
SOURCE-retie controls, add the bounded phase discriminator if their actual
coverage misses it, and run the mixed consumer with completed receipt checks.
The import-basis candidate already deletes all six replaced admission paths.
HMI restoration deletion and behavioral acceptance remain pending.

The first helper diff also preserves both post-load ordering obligations.
`cpAfterLoad` needs missing memo homes restored before its consumers run, but
World prefix and operand restoration can then write complete TYPE-support
closures, beyond the lexical/root owners excluded from downsweep. Equal
fingerprints do not prove that these writes preserve a fresh details knot.
Apply the **same helper** before and after `cpAfterLoad`, replacing the old
distinct implementations without deleting the post-installer handoff. Each
invocation takes one completed-module snapshot; `beforeModule` uses that same
snapshot for restoration and `ModulePhaseInputs` so concurrent Make finalization
cannot supply two different rosters to a single phase. Preserve the existing
World-only summary-cardinality check; a new non-World cardinality rule has not
been established for exact canonical/fresh-provider plans.

Independent review of first helper candidate `6355e41390` found the analogous
per-module transition: the World `cpBeforeModule` wrapper also installs complete
prefix/import/operand closures. Seal its returned frontend environment with the
same helper, phase and completed-module snapshot after that hook, as well as
before it. This makes the actual frontend consumer observe the selected details
without adding another classifier. `resolveInputs` inside the hook performs
its own demand hydration and annotation/renaming; the current change does not
claim to prove every internal hydration lifetime. The mixed history exercises
that path. There is no evidence here to extend the repair into a separate
demand-resolution mechanism.

Argon's concurrent cross-check accepts this phase refinement and the two-boot
test design. All four `beforeModule` call sites are migrated: only `T_Hsc` uses
`MakeModuleFrontend`; both executable projection loops and `compileChecked` use
`CheckedModuleFrontend`. Add its nonzero transient-boot interface hash condition
(`mi_iface_hash /= fingerprint0`) to refuse unfinished placeholders. The phase
test's sensitivity still requires execution; design agreement is not a passing
history or a guarantee that the chosen fixture reaches the intended branch.

The required regression controls already exist: `lazy SOURCE backedge follows
the current target after END`, `candidate deferral reties selected SOURCE memo
backedge`, and `candidate deferral reties acyclic transitive SOURCE memo
backedges`. Preserve these alongside the mixed ordinary World history and
mismatched-interface refusal. Source-only independent review is retained at
`/srv/swarm/evidence/inanna/g3-wave1-20261026/compiler-oracle/text-lines-knot-review/W1-19-REVIEW.md`.
No new execution of those controls is claimed.

Runtime remains held pending its existing child and cleanup contracts;
joined Rust/checker acceptance is unaffected.

## What changes in the verification approach

The first two Rust controls did not exercise the surrounding consumer/refusal
matrix. This repair pass runs the existing affected callers, includes both
nominal and executable demand failures, and deletes the test-only obsolete route.
The runtime pass adds a real retirement/reentry law and reports controlled
sensitivity separately from lock-order inspection. Bash adds the mixed disk and
carried-input history that the source-less positive could not distinguish.
Checker tests compare their declared snapshot with the claimed importer set.
Counts, commands, candidate identities and residual gaps are recorded in the
[checkpoint ledger](../../wave-1-checkpoint.md), with worker and joined evidence
kept distinct.
