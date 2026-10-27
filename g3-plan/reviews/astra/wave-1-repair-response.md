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

**Question for Argon:** Which existing source-import admission/projection owner
should carry the actual fresh-module import occurrence/resolution into that
selected interface graph? Please trace that exact edge and required evidence,
not an addition of all TYPE inputs to lexical scope. The supported mixed
positive remains required. This is an interface surprise at the real consumer;
the lane stays unmerged while that boundary is resolved. No further hook or
instance injection was added after the rerun.

Proposed boundary for review: derive the current module's lexical subset from
its already-issued World source-import rows, preserving owner, qualifier, boot
kind and source observation, and pass those admitted nodes through existing
`installLexicalInterfaces` / `projectExactLexicalGraph`. Close only authenticated
source-import adjacency. An unrelated TYPE input's instances must remain
unreachable; a crossed/missing Original proof or changed source still refuses.
Please confirm which retained proof supplies those nodes before implementation.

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

Please confirm whether an unmatched different-version query must instead prefer
the current RetainedCore syntax error, and identify the issuing consumer contract
if so. We will not install a name-level precheck that rejects a valid historical
backing merely to reproduce one error string. This is an error/selection contract
question, not permission to weaken a refusal or publish unverified code.

**Resolution (`ARGON-W1-14`):** [Argon's cross-check](../argon/wave-1-repair-crosscheck.md)
accepts the implemented selected-result validation and demand-bearing miss.
No name-level precheck is needed. Preserve the actual `CompletedPrior` exception
and error variants in source; the accepted contract is not a replacement error
string from the review's illustrative explanation. Rust lookup and recovery
model repairs, the checker, and the held runtime candidate are signed off.

## Active follow-up: graph-relative lexical projection

`ARGON-W1-13` resolves the on-disk ASTRA-W1-14 case by retaining qualified source
admission until fresh-module imports are observed, then projecting through the
same owner for source capture and lexical installation. The Bash owner is
preparing that bounded first interface diff; an independent reviewer checks
source-observation, qualifier and boot boundaries. Runtime remains unmerged.

**Additional question sent to Argon:** remove only Text's source file from the
lawful fresh-QQ/Command + selected-Text fixture. `lexicalClosure` is seeded only
from the driver's direct lexical roots (none here), while the deferred
qualification record exists only for validated on-disk sources (also none).
Text still has selected SourceOriginal evidence and `canonicalSourceImports`,
the same proof role accepted for a direct source-less import. Should the actual
fresh-module import close through that existing canonical lexical path too?
Do not treat this as an implementation-only TYPE entry or introduce a separate
fallback classifier. This question is being resolved alongside the disk-source
repair before claiming the handoff complete.

The adjacent mixed regular/SOURCE-import concern is covered by an existing
upstream owner: `sourceEvidenceGraphFor` records `ms_srcimps` as boot imports,
and `runCompileCycle` refuses boot exact imports before `pvPlan` installs lexical
interfaces. No new boot policy is required in the projection helper.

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
