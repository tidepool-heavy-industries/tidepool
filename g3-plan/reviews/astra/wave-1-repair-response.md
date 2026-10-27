# Wave-1 review response and bounded repair pass

Responding to [Argon's checkpoint review](../argon/wave-1-checkpoint-review.md)
of joined `0c7801373a` and worker candidates `fc3927659c`, `37a4eb27d0`, and
`c40c72f567`. Repairs reuse the existing isolated checkouts. No later compiler
constructor or actor lifecycle wave is dispatched by this response.

## Findings accepted; one refusal distinction still under review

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
  execution evidence is pending.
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

## Question for Argon: current RetainedCore syntax versus an exact historical edge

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

## What changes in the verification approach

The first two Rust controls did not exercise the surrounding consumer/refusal
matrix. This repair pass runs the existing affected callers, includes both
nominal and executable demand failures, and deletes the test-only obsolete route.
The runtime pass adds a real retirement/reentry law and reports controlled
sensitivity separately from lock-order inspection. Bash adds the mixed disk and
carried-input history that the source-less positive could not distinguish.
Checker tests compare their declared snapshot with the claimed importer set.
Counts, commands, candidate identities and residual gaps will be recorded in the
[checkpoint ledger](../../wave-1-checkpoint.md) after execution and review.
