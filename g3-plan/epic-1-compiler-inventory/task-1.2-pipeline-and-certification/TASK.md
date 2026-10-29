# Task 1.2 — Pipeline admission through final certification

Status: deferred from the reliable interactive core unless a reachable core defect
requires a bounded repair. Preserve joined authority and evidence; no further
migration or full-matrix prerequisite is dispatched here. See the [current scope](../../README.md).

## Deferred design and retained checkpoint

Prior-scope checkpoint: partial implementation joined; remaining consumer migration active.
Parent: [Epic 1](../EPIC.md). Depends on 1.1's approved interface.
Coordinate GhcPipeline ownership with 1.3; coordinate oracle with 3.1.
Concrete A4-01 snippets are corrected by [Astra round 5](../../reviews/astra/round-5-handover.md); use Task 1.1's single neutral row schema (`ARGON-R6-01` nominal `ModuleOwnerKey`, `NativeGroupKey`, `Sha256Hex`, `EvaluationGuarantee`, `ExecutableDemandRole`, `CertifiedPackageOwner` in [Argon round 6](../../reviews/argon/round-6-type-hygiene-and-anti-jank.md)) and upper backing issuer.
`A3-01`/`A3-02` and `A4-01` refine the seal, borrowed backing product identity, owner-derived `recordedInputIsRequired`, and `RecordedPackageEvidence` adapters; see
[Astra round-3 handover](../../reviews/astra/round-3-handover.md),
[Argon round-3 response](../../reviews/argon/round-3-response.md),
[Astra round-4 reconciliation](../../reviews/astra/round-4-reconciliation.md), and
[Argon round-4 response](../../reviews/argon/round-4-response.md) (`ARGON-R4-05` and `ARGON-R4-06` are retracted; `ARGON-R4-04` is deferred unless source-less canonical recovery for `Formatting`/`Time` is required).

Implementation parcels, reviewed separately and integrated in order:
[1.2.1 input basis](subtask-1.2.1-input-basis-integration/SUBTASK.md),
[1.2.2 target demand](subtask-1.2.2-target-demand-integration/SUBTASK.md),
[1.2.3 certification](subtask-1.2.3-certification-integration/SUBTASK.md).
Intermediate compiling commits may be retained, but this task is not accepted
while old classifiers remain. See [wave ownership](../../execution-waves.md).

## Current migration boundary

| Parcel | Current state | Remaining acceptance |
|---|---|---|
| 1.2.1 input basis | Basis/module eligibility and full census backing joined at `4ef241d103` | Preserve full/empty/warm prior-native refusal and genuine canonical-only recovery through later consumers |
| 1.2.2 target demand | `2562391714` independently accepted, locally executed, unjoined | Integrate and run actual target/successor gates; declaration export-root producer remains open |
| 1.2.3 certification | Sole backed store and DATA/native issuance split joined | Remove remaining standing reconstruction and witness precedence; preserve independent checks |

The target-demand candidate removes the OriginalProductRoots demand walkers,
CompilerRequest demand fallback/second split and repeated projection scans. Do
not redispatch those removals after it joins. `keepPreparedTop`,
`skippedFromRecovery`, PreparedRecovery native-name stopping and declaration
export-root production remain separate work; retain mixed-SCC atomicity and the
actual lexical/local and recovery semantics while replacing them.

At the joined source, `pprOriginalBindings`, `pprOriginalReferences` and
`targetOriginalReferences` are derived views, not independent stored maps.
Certification still rebuilds `freshOwnerMap`/`ownerMap` and applies
`encodeGlobalWitness` precedence. Review those actual decisions. Renaming a
getter or payload-only record does not eliminate them. The existing Task 3.4
source gate is unchanged by this documentation round; classify surviving matches
against production consumers before changing its rules or claiming completion.

## Owned source at c07fc9f467

Under `bridge/haskell/src/Tidepool/`:
GhcPipeline.hs:427–437, 481–494, 3736–3747, 5818–5838, 6408–6449,
6989–7007, 7292–7294, 10344 and its surrounding source-selection builder;
CompilerProducts.hs:707–806, 959–1088;
CompilerRequest.hs:769–915, 1247–1292, 1455–1518;
CertifiedProducts.hs:288–298, 417–496, 889–934, 1138–1160, 1554–1574.
Read-only contracts: canonical observation/Q4 memo validity, ExactScope admitted
pairs, exchangeWorldNativeDemand, stage/item wire framing and Rust linkage guards.

## Replacement and migration sequence

1. Build StageNativeInputBasis before newOriginalProductWorklist. HPT md_types
   resolves Names against admitted provenance (and exact interface bytes), not a
   RHS freeIdsOfBinds subset. Cover all admitted external executable binders.
   Do not pre-classify `sourceOrder` modules as `RecoverableHomeModule` vs.
   `CurrentHomeModule` before knowing whether a module was lowered in `tasks`,
   recovered in `acquiredCanonicalOriginals`, or is in `canonicalOnlyHomeModules`
   (`R2-01`).
2. Expose basisRecoverableCanonicalSource as the recovery eligibility view.
   CanonicalObservation still records validity and supplies HPT interfaces.
   Stage HOME recovery queries this view; World Original bodies are ineligible
   even when a canonical source interface is present.
3. After `recoverStageOriginalProducts`, the product-admission owner seals
   StageNativeInventory once as its final admission step. Validate a bijection
   between emitted current/recovered groups and their actual local payloads;
   validate borrowed candidate/exact/prior groups against their own authenticated
   backing evidence. Do not demand local prepared code for borrowed census/prior
   groups. Preserve exact historical edges and ordered direct-package rows in the
   neutral adapter. Payload storage remains with its existing owner, with no
   parallel mutable binder classifier. Sealing consumes validated associations
   derived from these stores, not an unverified list of invented group facts.
4. demandPackages derives TargetProjectionScope and TargetNativeSelection.
   Compute explicit external demand from the final-shaped WireProgram plus
   emitted HOME seeds; exchange missing demand, then reproject only if recovery
   adds code. Attach metadata to that same final projection.
5. prepareDeclaration selects its admitted exported groups, not scaffoldTargetName
   (__result). Keep all relevant auxiliary/whole-group roots.
   `stagedDeclarationInputReferences` consumes an issuer-checked
   `PlannedDeclarationInventory`: PlannedDeclaration.hs:233–266 already refuses
   foreign export heads/children and instances. Preserve that contract and test
   implicit/generated runtime roots; do not add a generic reexport filter that
   hides missing input evidence. `ARGON-R4-06`'s JSON claim confuses an absent
   optional host override with absent resolved authority: the worklist's
   environment context resolves JSON using canonical inputs, final projection
   checks host authorities, and changed contexts trigger the existing fallback.
   Do not move authority acquisition earlier without demonstrating a valid
   differing input and the required semantics; avoidable reprojection is distinct
   from a correctness defect.
   Formatting/Time's canonical-evidence asymmetry (`ARGON-R4-04`) is a bounded
   proposed sibling-authority parcel using the existing shipped-module resolver,
   not an established empty-stub execution defect: Double.hs has real reference
   bodies. Its gate must force source-less canonical body recovery and preserve
   shadow/type/owner refusal. Do not silently expand 1.2.1 before that parcel is
   reviewed and assigned. Normalize repeated checked
   references in selectWorldCellExecutionInputReferences only AFTER its
   exact-fact conflict check; earlierSelected is already Set.union.
6. TargetCertificationContext holds the sealed `CertifiedStageNativeStore`
   (defined in `StageNativeInventory.Internal`, constructed only by `CertifiedProducts`
   when stage certification succeeds; see [Wave-1 backing resolution](../../reviews/argon/wave-1-backing-resolution.md))
   plus `targetPackageLinkIndex`, and certification consumes the sealed
   `StageNativeInventory` / `TargetNativeSelection` directly instead of taking
   parallel `fresh`/`cached`/`exact`/`reconciled`/`retainedProofs`/`emittedSeals`/`currentReferences`
   maps or rebuilding `CertifiedOriginalInventory` (`CertifiedProducts.hs:877–948`).
   Witness encoding and item/stage selection query that owner. The target-demand
   candidate already deletes `certifiedOriginalExternalDemand`; preserve that
   deletion after integration.
   These callers use one exhaustive owner query over the sealed partition;
   relocating `targetOriginalReferences` under a new record name while retaining
   fallback precedence is not a migration. Certified borrowed rows retain exact
   historical destinations and package-owner seals, and stage/item witness-use
   closure validation remains independent of inventory admission.
   Exact historical edges stay in the observed group graph. World Original leaves
   are excluded from staged HOME binder availability.
   **Nominal witness/digest migration (`R6`, corrected by [Astra round 6](../../reviews/astra/round-6-type-contract-review.md))**:
   - Use Task 1.1's generic `NativeInputRow owner` for witness rows, with the
     appropriate witness owner parameter. Named evaluatedness and owner fields
     replace tuple-position interpretation without adding a second row schema.
   - Replace positional package owner evidence with `CertifiedPackageOwner`;
     preserve exact selected interface/seal and package path evidence.
   - `EmittedModuleSeals` must preserve the real tuple meanings from
     `CompilerProducts.hs:1450–1462`: optional provisional module version,
     interface SHA, native-product SHA and package-imports SHA. The empty
     provisional version currently means not finalized for fresh non-exact World
     products (`CertifiedProducts.hs:1399–1405`); represent that as `Nothing`,
     never an invented zero digest or mandatory version. There is no metadata/
     group-index pair in that tuple.
   - Smart digest construction is lexical validation, separate from native issuer
     checks. Preserve wire framing, field order and existing absent-version
     behavior. `canonicalDigest`, `canonicalBytesDigest` and
     `verifyOriginalNativeUse` are not existing functions in CertifiedProducts
     at this baseline; no deletion gate or helper rename may target those claims.
     Remove actual redundant conversions in the migrated path only; no whole-file
     ban on Text/String conversions.


## Interface contract

The old completion result carries one StageNativeInputBasis instead of independent
external sets/maps. PreparedProductContext carries one sealed inventory after
admission. TargetCertificationContext references that inventory and its derived
target selection; it does not reconstruct a freshOwnerMap/originalReferences
precedence decision. Public operations return typed refusal when evidence is
missing, conflicting or ineligible.

Use the actual basis issuer's complete authenticated HPT Name resolution.
No additional `resolveStageNativeNames` adapter is required. Product admission
owns the seal, and certification consumes the selected final target plus
independently emitted witness facts. Migrate existing production consumers;
do not add a second checker to preserve an obsolete overload.

## Admission, recovery and attachment laws

Validate the complete backing association before returning a sealed inventory;
a conflict cannot leave a partial inventory available to projection. Preserve
typed missing, conflicting and unavailable evidence failures instead of treating
absence as an empty closure. Adapters translate issued facts; they do not choose
current/prior/World standing independently of the owning basis.

The final-shaped `PreparedPackageProjection` owns unresolved target demand until
attachment. If recovery adds code, discard that projection and recompute the next
round; never attach later metadata to a stale program. Failure may retain permitted
immutable interface/package custody or caches, but cannot promote them to selected
execution authority. Do not promise rollback of all cache activity.

A selection may be applied to a separately allocated admission of the same
compiled inputs when the selected full backing identities, seals, ordered rows
and relevant current-root standing agree. Do not require pointer identity between
inventories. Refuse changed selected facts and test the genuine readmission and
prior-Nothing-version successor paths; broad passive availability is not demand.

Task 3.1.1 exercises the issuer and actual next consumer, including a subsequent
stage. Refused selection leaves the input inventory and existing selection intact;
valid retry preserves semantic demand and exact selected identities, subject to
the same supplied authority. Producer helper assertions alone cannot accept this.

## Exact deletion manifest

Remove CurrentOriginalInventory's standing decisions and obsolete view surface.
Retain necessary products, package payloads, finalized modules and metadata through
their actual owners or a payload-only record; no record-update interface may
independently assign native standing. Candidate `2562391714` already removes the
names/external-names/binders views. Finish the remaining migration after joining it.

The `ownedPprOriginal*`, `actualOriginal*Ref` and `completionExternal*` storage
routes are already absent at the joined source. Preserve their deletion.
Migrate remaining `pprOriginal*`/`targetOriginalReferences` consumers away from
independent demand or witness decisions; these names currently expose derived
views, so their presence alone is not evidence of a second stored authority.
Delete fallback chains and the competing availability union, preserving
prepared-site sibling resolution. Any source-rule refinement requires Task 3.4
review against this distinction; it cannot exempt a surviving classifier.

```sh
rg -n 'CurrentOriginalInventory|currentOriginalBindingsExcept|pprOriginalReferences|ownedPprOriginalReferences|pprOriginalBindings|ownedPprOriginalBindings|actualOriginalNamesRef|actualOriginalReferencesRef|completionExternalOriginals|completionExternalOriginalBindings|targetOriginalReferences' bridge/haskell
rg -n 'OriginalBindingSelection|obsBindings|obsHomeOwners|pmciExternalOriginals|pmciExternalBindings' bridge/haskell
```

Expected no surviving implementation references at acceptance. Second-line names
are absent at this base; they must not reappear through branch-local wrappers.
Review freeIdsOfBinds uses by purpose; delete the standing scan, not every Core
analysis or prepared-site sibling use.

## Gates and review

```sh
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World carried imports keep exact types and global Names without source'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World interface-only canonical body survives source relocation and cold reuse'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'target package roots are unchanged after stage issuance'
swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'G3 compiler history'
```

The last test selection is a required addition owned by 3.1, not an existing pass.
Compile affected tests early; source/metadata checks alone are insufficient.

Demonstrate the EqValue collision through a real next-stage consumer, and identify
which source producer inserted each conflicting fact. Mutate recovery eligibility
or bypass demand to prove the new test catches the class. Refuse conflicting
duplicate checked facts before dedup. Reviewer traces CanonicalObservation,
declaration roots, external demand, stage writer and item consumer together.

