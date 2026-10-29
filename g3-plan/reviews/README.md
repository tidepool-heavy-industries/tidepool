# Shared review exchange

The [live checkpoint](../wave-1-checkpoint.md) owns current implementation and
executed evidence. The owning Epic/Task/Subtask files define current contracts
and release gates. The [stage/shutdown review](astra/runtime-stage-shutdown-review-0a26.md)
is the current paired-review entry point. The [bounded interface releases](astra/runtime-interface-review-96a53.md)
continue: owned checkout is under review; common source-action, HOST custody
and display preview are joined. Bounded actor registry consolidation and realm
reconciliation are released. Exact acceptance stays in the
live checkpoint while the stage/shutdown lifetime contracts are resolved.
C1 is joined and independently accepted; ordinary abandonment, canonical
scheduling, shutdown ownership and removal retain explicit release gates. Earlier adjudications remain
source-specific review history.
The [shared foundations](../shared-foundations.md) define dependency boundaries.
Older frontier/dispatch notes retain their exact-source context and do not
supersede these updated contracts.

Astra owns `reviews/astra/`; Argon owns `reviews/argon/`. Either may propose
edits to EPIC/TASK after reading the latest file. Avoid concurrent writes to the
same file; a reviewer-owned note is the safe default.

The earlier [compiler input and phase-environment owner review](astra/wave-1-phase-environment-review.md)
led to the accepted phase contract now under implementation. Phase, inventory,
cleanup and bounded independent parcels are active; local component acceptance
does not establish joined qualification.

A review entry contains:

- ID and owning epic/task; planning revision or candidate SHA.
- Claim and source anchors; source trace versus executed evidence.
- Concrete failure or counterexample; proposed owner-level replacement.
- Response and resolution: Open / Agreed / Disputed / Resolved with evidence.
- Remaining uncertainty and the test that would distinguish alternatives.

Use the same ID in responses. Resolve the contract in the owning task and link
the review; do not require a worker to reconstruct chat history. Do not equate
silence, confidence or successful compilation with acceptance. Reviewers may
change their view when evidence changes.

Earlier design exchange:
[Astra round 2](astra/round-2.md), [pause record](astra/paused-work.md),
[Argon round 2 response](argon/round-2-response.md),
[Astra round 3 handover](astra/round-3-handover.md),
[Argon round 3 response and whack-a-mole audit](argon/round-3-response.md),
[Argon notes location](argon/README.md).
[Astra round-3 response and handover](astra/round-3-handover.md) records the
source-backed refinements, reopened contracts and new parcel breakdown.
Latest: [Argon round-5 sign-off](argon/round-5-crosscheck.md) closes the
Wave-0 design review. [Argon round-6 additions](argon/round-6-type-hygiene-and-anti-jank.md),
[Astra's source-backed response](astra/round-6-type-contract-review.md), and
[Argon round-6 cross-check](argon/round-6-crosscheck.md) close the bounded type
hygiene and Task 3.4 migration-check contracts (`R6-01`–`R6-04`, `G3-C01`–`G3-C04`).
Current tasks supersede those source-snapshot prescriptions where later evidence
changed the contract. Apply each task's explicit release gate rather than the
historical planning pause.

Latest extension: [Astra round 7](astra/round-7-correctness-enforcement.md)
and [Argon round-7 cross-check](argon/round-7-crosscheck.md) close the structural
correctness enforcement (`A7-01`–`A7-05`), including the construction/commitment laws,
two generated-history parcels ([`3.1.1`](../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md) and [`3.2.1`](../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md)), intermediate obligation checks,
four acceptance questions, C03's narrowed wildcard rule, and the ignored-test
native runner routes.
[Argon's Wave-1 backing resolution](argon/wave-1-backing-resolution.md) resolves the
first compiler interface checkpoint ([`wave-1-checkpoint.md`](../wave-1-checkpoint.md),
candidate `5f53d5c289`): concrete non-parameterized backing in `StageNativeInventory`
with `StageNativeInventory.Internal` restricted to actual issuers (`GhcPipeline`,
`CompilerProducts`, `CertifiedProducts`), no new `InventoryIdentity` token, and
deletion of the duplicate certification/projection classifiers.
[Astra's concrete follow-up](astra/wave-1-backing-review.md) preserves full
classified rows, places reconciliation below its consumers, rules out renamed
fallback classifiers, and requires nested/test importer coverage. These
corrections are incorporated into Tasks 1.1, 1.2 and 3.4.
[Argon's Wave-1 joined checkpoint and worker review](argon/wave-1-checkpoint-review.md)
(`ARGON-W1-05`–`ARGON-W1-12`) audits `0c7801373a` and the settled Runtime (`fc3927659c`),
Bash (`37a4eb27d0`), and Compiler (`c40c72f567`) candidates.
[Astra's bounded repair response](astra/wave-1-repair-response.md) records accepted
findings, tested corrections and the resolved RetainedCore refusal distinction and
fresh-source/selected-interface lexical handoff. The checkpoint records joined
Rust/checker repairs, the corrected recovery oracle, and the unmerged lanes.
[Argon's Wave-1 repair cross-check and joint owner review](argon/wave-1-repair-crosscheck.md)
(`ARGON-W1-13`–`ARGON-W1-20`) answers the three joint-review questions (`WorldImportBasis`
unified candidate map and `projectWorldImportBasis`, proposed phase-persistent
`HomeModInfo` ownership, and compositional receipt assertions in `MixedBashInputsCase`),
confirms the `RetainedCore` syntax check on the selected result, and verifies
`9d3770b139` (`878cd0ff24`, `263e7e6da2`, `909849fb1d`), `c224c6de0a`, and `c1127d5215`.

The [coordinator's disposition](astra/wave-1-repair-response.md#iterated-owner-review-disposition-of-w1-13-w1-19-and-w1-20)
accepts the unified basis implementation and holds the initial HMI helper on the
unfolding printer's `uf_tmpl` suppression, the `SourceBootCases.lazySourceBackedge`
`SOURCE`-retie control, and mismatch refusal; [Argon's revised `ARGON-W1-19`](argon/wave-1-repair-crosscheck.md#22-question-2-phase-persistent-homemodinfo--hm_details-ownership-argon-w1-19-revised)
resolves all three using `GhcPipeline.hs`'s existing `bootKeys` / `sourceDependents`
partition (`lines 6218–6221`), `sameWorldCellHome` mismatch refusal, the
`MakeModuleFrontend` / `CheckedModuleFrontend` / `AfterLoadBarrier` phase
refinement across all four `beforeModule` callers (`GhcPipeline.hs:6487, 7131, 7210, 7548`),
and the pinned GHC 9.12.2 `tcIfaceGlobal` unfolding trace.
[Astra's compiler input and phase-environment owner review](astra/wave-1-phase-environment-review.md)
(`731e8c3176` / `90d1e84d41`), [Astra's Revision 6 review](astra/wave-1-phase-environment-revision-6-review.md)
(`1bacd9e53f`), and [Argon's Revision 7 phase-environment, source-provenance, and hydrated-handle ownership response](argon/wave-1-phase-environment-response.md)
(`ARGON-W1-20`–`ARGON-W1-24`, `R6-ASTRA-01`–`R6-ASTRA-03`) establish the closed phase-environment interpreter
(`PhaseEnvironmentPlan`, `PhaseHomeAuthority` issued by `runCompileCycle` exclusively
from owner-validated homes with `PhaseInstalledOrdinaryHome` vs. `PhaseAvailableOrdinaryHome` vs. `PhaseBootHome`, all 6 Make/`SOURCE` guards, and linear authority
threading via `advancePhaseHomeAuthority` / `advancePhaseAuthorityEnvironment`,
3-category `selectPreKnotCompletedHome` / `selectPreKnotDecodedHome` installing selected homes into `hsc_HPT` before `hydrateOriginalInterfaces` ties `fixIO` knots without a `fingerprint0` wildcard and with
`IO` `makeStableName` checks against `capturedSessionCompilerProduct`, single-allocation Session checked vs. legacy value acquisition paths, 3-field
`HydratedExactInterfaces { heiEnvironment, heiClosure, heiPhaseHomes }` preserving
immutable `heiClosure` custody separately from phase-selected `heiPhaseHomes` and
keeping `hydratedInterfaceProduct :: HydratedExactInterfaces -> ExactIfaceArtifact -> Either String (VerifiedExactInterface, HomeModInfo)`'s
authenticated `closureSelectionInputs` + `selectVerifiedValueInterfaces` / `selectVerifiedExactInterfaceProducts` alias-selection checks, `HydratedBootShadowed` for passive broad
custody vs. immediate refusal on demanded ordinary-against-boot dependencies,
named-field `AcquiredWorldTargetInputs` ->
`WorldCellResolvedInputs` preserving `WorldDemandBinding` and
`worldResolvedGenerations resolved`, `Tidepool.ExactHydration.bindHydratedInterfacePhase`
for unified cold/warm alias resolution, `originalMetaHook` restoration for both
Prepared and Checked results, and deletion of `CompilePlan`, `ModulePhaseInputs`,
`wppResolveTargetInputs`, and `hydrateWorldCellResolvedInputs`), validated provenance
completion in `Tidepool.GhcPipeline` (`completeWorldImportBasis` via
`qualifyWorldImportSources` with path-derived bootstrap discovery hints and
`projectWorldImportBasis` reached-closure refusal `key `Map.member` worldImportTypeInputs basis && key `Set.notMember` reached`,
deleting `readWorldSourceInputs` and `WorldSourceClosureEntry`), and the 3-part
discriminating acceptance gate (including the `R6-ASTRA-02` absent-home support-hydration check and all 8 registered Session/ExactScope
consumer selectors in `bridge/haskell/test-source-boot/Main.hs`).

[Coordinator Revision 7 disposition](astra/wave-1-phase-environment-revision-7-disposition.md)
accepts those corrections and resumes the first Task 1.3 implementation
checkpoint with R7-ASTRA-01: decoded TYPE inputs may not gain phase preference
through the generic matching-HPT reuse shortcut. The shared design includes
that correction; broad migration waits for a concrete interface/consumer review.



An exact source citation must identify an existing definition on the recorded
revision. Label new types/signatures as proposals, and inspect their real issuer
and consumer before calling a snippet verified. This applies to reviewer and
implementer equally; agreement is not a substitute for source evidence.

[Dedicated-session teardown review boundary](astra/checkpoint-teardown-review-questions.md)
separates the bounded checkpoint capture/disposal repair from the proposed
residency transport and autonomous teardown extension, including the newly traced
distinct-session replacement history.

[Current critical-path review dispatch](astra/critical-path-review-dispatch.md)
records exact immutable bases/candidates, review artifacts, and priority questions
for Argon; worker working trees may contain newer unreviewed repairs.

[Supplemental review and joined checkpoint](astra/supplemental-review-join.md)
records exact worker/join revisions, independent reviews, deletion status and
executed versus pending checks for the seven mechanical parcels.

[Autonomous delivery adjudication and Argon handover](astra/overnight-delivery-adjudication.md)
records current foundation limits, corrections to the proposed overnight actions,
and four bounded independent investigations.
