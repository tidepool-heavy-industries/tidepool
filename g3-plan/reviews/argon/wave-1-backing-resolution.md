# Argon Wave-1 Interface Decision: Concrete Monomorphic Backing in `StageNativeInventory`

**Reviewer:** Argon
**Dispatch base:** `331c7ad23745662803a35000eacf1f0753d9cbdd`
**Compiler candidate inspected:** `5f53d5c28955eb4234570e9731f9c1b7497f4682` (`/srv/swarm/checkouts/tidepool-g3-w1-compiler-20261026`)
**Responding to:** [Wave-1 checkpoint](../../wave-1-checkpoint.md) and compiler candidate's `issuer-interface-proposal.md`
**Decision:** **Select Option 1 (Concrete, Non-Parameterized Neutral Backing Algebra in `StageNativeInventory` with `StageNativeInventory.Internal` Constructor Fence); Reject Option 2 (Parameterized `StageNativeInventory backing`) and Option 3 (Moving IO/GHC admission workflows downward). Do not mint a new inventory identity.**

---

## 1. Executive Summary: Why Five Representations Don't Need to Become Six

Your instinct is spot-on: parameterizing `StageNativeInventory groupBacking` and `TargetNativeSelection groupBacking` over a private sum in `CompilerProducts` would preserve the existing parallel representations in `CertifiedProducts`, `OriginalProductRoots`, and `ExecutionProjection` while adding a sixth wrapper on top.

When we trace the actual module import graph and consumer requirements on `c07fc9f467` / `331c7ad237`, the apparent dependency cycle disappears:

- Why did `ObservedOriginalProduct` (`CompilerProducts.hs:701`), `AdmittedSourceCandidate` (`GhcPipeline.hs:7805`), and the cross-stage store in `TargetCertificationContext` (`CertifiedProducts.hs:288`) appear to block a lower `StageNativeInventory`?
- **Only because those three wrapper records were declared in upper modules — even though 100% of their constituent field types already live in modules strictly below `StageNativeInventory`!**

Specifically, every type needed to represent admitted backing across all four group origins (`Emitted`, `Candidate`, `Exact`, `Prior`) and external `WorldOriginalReference`s already sits below `StageNativeInventory`:

| Backing Origin | Constituent Field Types | Defining Modules (all below `StageNativeInventory`) |
|---|---|---|
| **Emitted HOME module & group** | `ModuleProductEncoding`, `BS.ByteString` (package sidecar), `Maybe CanonicalInterfaceProof`, `Maybe ProjectionObservation`, `ProjectedGroup`, `[NativeInputRow (Maybe Generation)]`, `([IssuedConstructor], [Effect.YieldSite])` | `Tidepool.ExecutionEncode`, `Tidepool.ExactScope`, `Tidepool.Timing`, `Tidepool.ExecutionSchema`, `Tidepool.ConstructorIdentity`, `Tidepool.EffectSchema` |
| **Candidate HOME module & group** | `ModuleCandidate`, `CandidateGroup`, `[NativeInputRow (Maybe Generation)]`, `PackageImportEvidence`, `CanonicalInterfaceProof`, `CandidateLoading`, `ModSummary` | `Tidepool.ModuleCandidates`, `Tidepool.ExecutionSchema`, `Tidepool.PackageWitness`, `Tidepool.ExactScope`, `GHC.Unit.Module.ModSummary` |
| **ExactScope HOME module & group** | `ExactScope`, `ExactProduct`, `ExactOriginalGroup`, `Native.NativeGroupObservation`, `[NativeInputRow (WitnessOwnerFor WorldOriginalReference)]` | `Tidepool.ExactScope`, `Tidepool.NativeOriginalCensus`, `Tidepool.ExecutionSchema` |
| **Prior Stage HOME group & store** | `PriorHomeGroup` / `NativeGroupKey`, `WitnessOwnerFor WorldOriginalReference`, `CertifiedGroupFor WorldOriginalReference`, `NativeSourceSeals`, `([IssuedConstructor], [Effect.YieldSite])`, captured package `(FilePath, T.Text)` and interface seals | `Tidepool.ExecutionSchema`, `Tidepool.ExactScope`, `Tidepool.ConstructorIdentity`, `Tidepool.EffectSchema` |
| **External World Original** | `WorldOriginalReference` | `Tidepool.ExactScope` |

None of those modules import `OriginalProductRoots`, `ExecutionProjection`, `PreparedRecovery`, `GhcPipeline`, `CertifiedProducts`, or `CompilerProducts`.

---

## 2. Full Consumer Trace: What Lower and Later-Prior Consumers Actually Require

Tracing every consumer after `GhcPipeline` and `CompilerProducts.admitCurrentOriginalProducts` proves that lower consumers **do** need origin-specific backing fields (ruling out Option 2), and that those fields are completely neutral (making Option 1 self-contained):

1. **`ExecutionProjection.projectPreparedPackageProjection` (`ExecutionProjection.hs:1014–1150`)**:
   - **What it actually needs:**
     - `TargetProjectionScope`: which HOME/Original `Name -> SymbolIdentity` bindings are imported vs kept local (`projectionCurrentOriginals`), and
     - For each reached current-stage HOME group `(unit, name, ordinal)` in `OriginalExternalDemand`, its ordered direct package-import globals `[SymbolIdentity]` (`packageTargetHomeImports`, `ExecutionProjection.hs:1064–1134`).
   - **What it currently does instead:** Takes three separate inputs (`homeProducts :: Map Module (Map Word32 ProjectedGroup)`, `cached :: [ModuleCandidate]`, `exactInputs :: ReconciledOriginalProducts`) and scans `homeProducts` **twice** (`preparedHomeImports` at `1064–1090` and `productHomeImports` at `1091–1103`), `cached` once (`1104–1121`), and `exactInputs` once (`1122–1129`). It never reads the STG body of `ProjectedGroup`!
   - **With concrete backing in `StageNativeInventory`:** `StageNativeInventory` already holds the ordered `NativeInputRow (Maybe Generation)` for every current HOME group (Emitted, Candidate, Exact) and `CertifiedGroupFor WorldOriginalReference` for every Prior HOME group. `TargetNativeSelection` computes the reached current HOME groups' ordered direct package globals in the same traversal that already computes `priorOriginalHomeGroups` (`OriginalProductRoots.hs:114`). The 4-way scan in `ExecutionProjection.hs:1064–1134` and the `homeProductGroups` map (`CompilerRequest.hs:792–795`) disappear completely.

2. **`OriginalProductRoots` / `TargetNativeSelection` demand traversal (`OriginalProductRoots.hs:164–245`, `CompilerRequest.hs:800–816`)**:
   - **What it actually needs:**
     - One binder-to-group index across Emitted, Candidate, Exact, and Prior HOME groups, plus `originalReferences :: Map SymbolIdentity WorldOriginalReference` and `retainedGenerations`.
   - **What it currently does instead:** `CompilerRequest.hs:800–816` rebuilds `originalProducts :: [(String, String, Either String [ProjectedGroup])]` and `exactOriginals :: [(String, String, [(Word, [SymbolIdentity], [(SymbolIdentity, Bool)])])]`, passes them into `requiredOriginalExternalDemandForSeeds` (which rebuilds `indexed` from scratch on line 174), and passes a callback `\identity -> ... stagedOriginalExternalDemand priorNative identity` to reach back up into `CompilerProducts` -> `CertifiedProducts.certifiedOriginalExternalDemand` for prior-stage groups!
   - **With concrete backing in `StageNativeInventory`:** Because `StageNativeInventory` includes `PriorGroupBacking` (from `CertifiedStageNativeStore`) alongside `EmittedGroupBacking`, `CandidateGroupBacking`, and `ExactGroupBacking`, the entire current + prior group graph is indexed once when `StageNativeInventory` is sealed. The upward callback `stagedOriginalExternalDemand` disappears.

3. **`CertifiedProducts.encodeCertifiedOriginalProductsWithPrior` (`CertifiedProducts.hs:751–1235`)**:
   - **What it actually needs:**
     - Admitted emitted modules (`ModuleProductEncoding`, package sidecar `BS.ByteString`, `Maybe CanonicalInterfaceProof`, `EmittedModuleSeals`) and their groups' already-validated `NativeInputRow (Maybe Generation)` rows;
     - Admitted candidates (`AdmittedSourceCandidate`: `ModuleCandidate`, `PackageImportEvidence`, `CanonicalInterfaceProof`);
     - Reconciled `ExactScope` products (`[ExactProduct]`) and their validated `Native.NativeGroupObservation` rows;
     - The already-validated unified `ownerMap :: Map SymbolIdentity NativeGroupKey`, `originalReferences :: Map SymbolIdentity WorldOriginalReference`, `homeModules :: Set ModuleOwnerKey`, `nativeOwners :: Set ModuleOwnerKey`, and prior `CertifiedStageNativeStore`;
     - `FinalizedModuleArtifacts`, `PackageLinkIndex`, and `[PreparedPackageTarget]`.
   - **What it currently does instead (`CertifiedProducts.hs:799–948`)**:
     - Takes 10 separate arguments for the inventory and **reconstructs the entire stage inventory from scratch** (`freshProducts`, `cachedProducts`, `admittedBinders`, `binders`, `freshOwnerMap`, `originalReferences`, `ownerMap`, `nativeOwners`, `homeModules`, `nativeObservations`) and re-runs `DuplicateOriginalBinder`, `PriorBinderOwnerConflict`, `PriorOriginalReferenceConflict`, `OriginalBinderReferenceConflict`, and `PriorNativeOwnerConflict`!
   - **With concrete backing in `StageNativeInventory`:** All of `CertifiedProducts.hs:877–948` (the second inventory construction and binder/owner conflict classifier) is performed **once** when `StageNativeInventory` is sealed, and `CertifiedProducts` consumes the sealed inventory directly to resolve package witnesses, validate target/package closure, compute `retainedNativeVersions` / `finalizedSeals`, and seal the new stage's `CertifiedStageNativeStore`.

4. **Later-stage and post-certification prior consumers (`CompilerProducts.hs:335–345, 430–448, 458–524, 1281–1330`, `CertifiedProducts.hs:417–505, 1247–1323`)**:
   - **Within Stage $N$ after certification:**
     - `selectItemPackage` and `encodeCertifiedItemProductsWithInputs` (`CertifiedProducts.hs:417–450, 1247–1323`) need `TargetCertificationContext` (which pairs the sealed `CertifiedStageNativeStore` with the stage's `PackageLinkIndex`).
     - `stagedDeclarationInputReferences` (`CompilerProducts.hs:1311–1330`) and `stagedSourceDependencyOutputs` (`CompilerProducts.hs:335–345`) call `certifiedBinderInputClosure`, which only needs `targetBinderOwners` and `targetGroupWitnesses` from `CertifiedStageNativeStore`.
     - `stagedOriginalEntryOrdinal` (`CompilerProducts.hs:458–465`) looks up the entry symbol's group ordinal in the stage's admitted emitted modules.
   - **In Stage $N+1$ (as `prior`):**
     - `lookupStageGroupMetadata` (`CompilerProducts.hs:430–448`) looks up `PriorHomeGroup -> ([IssuedConstructor], [Effect.YieldSite])`.
     - Demand and certification read the predecessor's `CertifiedStageNativeStore` (`targetBinderOwners`, `targetOriginalReferences`, `targetHomeModules`, `targetModulePackages`, `targetNativeOwners`, `targetInterfaceSeals`, `targetGroupWitnesses`, `targetNativeSourceSeals`) and `Name -> SymbolIdentity` bindings.

---

## 3. Comparison of the Three Options

| Criterion | Option 1: Concrete neutral backing in `StageNativeInventory` (+ `.Internal` fence) | Option 2: Parameterized `StageNativeInventory backing` (sum in `CompilerProducts`) | Option 3: Move IO/GHC admission workflows below `CertifiedProducts` |
|---|---|---|---|
| **Module DAG & `G3-C02`** | Clean: `StageNativeInventory` imports only lower schema/provenance modules | Clean on paper, but `CertifiedProducts` cannot unpack `backing` | Violates `G3-C02` or drags `Ghc`/worklist/CBOR into the leaf |
| **Deletes duplicate inventory in `CertifiedProducts.hs:877–948`?** | **Yes** — `CertifiedProducts` reads concrete sealed backing & maps from `StageNativeInventory` | **No** — `CertifiedProducts` cannot unpack `CompilerProducts` backing without callbacks or keeping raw parallel arguments | Yes, but at the cost of a monolith module |
| **Deletes callback `stagedOriginalExternalDemand`?** | **Yes** — `CertifiedStageNativeStore` is part of `StageNativeInventory` | **No** — `TargetCertificationContext` stays above `StageNativeInventory` | Only by merging certification into the leaf |
| **Deletes 4-way scan in `ExecutionProjection.hs:1064–1134`?** | **Yes** — `TargetNativeSelection` supplies reached HOME group package globals directly | Requires adapter callbacks | Yes |
| **Turns 5 representations into 6?** | **No — collapses 5 into 1 (`StageNativeInventory` + post-cert `CertifiedStageNativeStore`)** | **Yes** — adds a polymorphic wrapper over existing upper records | No, but collapses module boundaries |

---

## 4. Concrete Backing Design (`StageNativeInventory.Internal`)

### 4.1 Constructor fence (`Tidepool.StageNativeInventory.Internal`)
- `Tidepool.StageNativeInventory.Internal` exports the concrete data constructors and raw sealing helpers.
- `Tidepool.StageNativeInventory` re-exports the **opaque** types and read/query operations only.
- **Allowed importers of `Tidepool.StageNativeInventory.Internal` (enforced by Task 3.4 `G3-C02`):**
  1. `Tidepool.StageNativeInventory` (public facade)
  2. `Tidepool.GhcPipeline` (issues `AdmittedSourceCandidate` and `StageNativeInputBasis`)
  3. `Tidepool.CompilerProducts` (seals `StageNativeInventory` after `admitModuleProducts` and metadata sealing)
  4. `Tidepool.CertifiedProducts` (seals `CertifiedStageNativeStore` at the end of `encodeCertifiedOriginalProductsWithCapture`)
- Neither `OriginalProductRoots`, `ExecutionProjection`, `PreparedRecovery`, `CompilerRequest`, nor any test module may import `Tidepool.StageNativeInventory.Internal`.

### 4.2 Concrete backing records in `StageNativeInventory`
1. **`AdmittedSourceCandidate`** (moved from `GhcPipeline.hs:7791–7811` into `StageNativeInventory.Internal`):
   ```haskell
   data CandidateLoading = CandidateInterfaceOnly | CandidateLoadForExecution
     deriving stock (Eq, Show)

   data AdmittedSourceCandidate = AdmittedSourceCandidate
     { admittedCandidateOriginal :: !ModuleCandidate
     , admittedCandidateRoots :: !PackageImportEvidence
     , admittedCandidateLoading :: !CandidateLoading
     , admittedCandidateProof :: !CanonicalInterfaceProof
     , admittedCandidateSummary :: !ModSummary
     }
   ```
   All five field types already live below `StageNativeInventory`. Moving the definition down (while keeping construction inside `GhcPipeline.certifyModuleCandidates` via `.Internal`) eliminates the `(ModuleCandidate, PackageImportEvidence)` tuple unpacking at `CompilerProducts.hs:1472`.

2. **`AdmittedEmittedModule`** (replaces `ObservedOriginalProduct` in `CompilerProducts.hs:701` and unifies `currentOriginalProducts`, `currentOriginalPackages`, `currentOriginalMetadata`, and `retainedProofs`):
   ```haskell
   data AdmittedEmittedModule = AdmittedEmittedModule
     { emittedModuleOwner :: !ModuleOwnerKey
     , emittedModuleEncoding :: !ModuleProductEncoding
     , emittedModulePackageBytes :: !BS.ByteString
     , emittedModuleCanonicalProof :: !(Maybe CanonicalInterfaceProof)
     , emittedModuleObservation :: !(Maybe ProjectionObservation)
     , emittedModuleGroupMetadata :: !(Map.Map Word ([IssuedConstructor], [Effect.YieldSite]))
     }
   ```

3. **`CertifiedStageNativeStore`** (splits the cross-stage native store out of `TargetCertificationContext` in `CertifiedProducts.hs:288–299, 633–649, 1355`):
   - Move `WitnessOwnerFor`, `CertifiedGroupFor`, `NativeSourceSeals`, `NativeSourceSealFailure`, `lookupNativeSourceSeal`, and `mergeNativeSourceSeals` into `StageNativeInventory`.
   - `CertifiedStageNativeStore` holds the immutable cross-stage certified facts (`certifiedStoreBinderOwners`, `certifiedStoreOriginalReferences`, `certifiedStoreHomeModules`, `certifiedStoreModulePackages`, `certifiedStoreBinderAvailability`, `certifiedStoreNativeOwners`, `certifiedStoreInterfaceSeals`, `certifiedStoreGroupWitnesses`, `certifiedStoreNativeSourceSeals`, and `certifiedStoreGroupMetadata :: Map.Map PriorHomeGroup ([IssuedConstructor], [Effect.YieldSite])`).
   - In `CertifiedProducts.hs`, `TargetCertificationContext` becomes a thin stage-local pair:
     ```haskell
     data TargetCertificationContext = TargetCertificationContext
       { targetCertifiedStore :: !CertifiedStageNativeStore
       , targetPackageLinkIndex :: !PackageLinkIndex
       }
     ```

4. **Concrete `AdmittedHomeGroup` & `StageNativeInventory` (no `groupBacking` type parameter):**
   ```haskell
   data AdmittedHomeGroupBacking
     = EmittedHomeGroupBacking !AdmittedEmittedModule !ProjectedGroup !([IssuedConstructor], [Effect.YieldSite])
     | CandidateHomeGroupBacking !AdmittedSourceCandidate !CandidateGroup
     | ExactHomeGroupBacking !ExactScope !ExactProduct !ExactOriginalGroup ![NativeInputRow (WitnessOwnerFor WorldOriginalReference)]
     | PriorHomeGroupBacking !CertifiedStageNativeStore !(CertifiedGroupFor WorldOriginalReference) !([IssuedConstructor], [Effect.YieldSite])

   data AdmittedHomeGroup = AdmittedHomeGroup
     { admittedGroupKey :: !NativeGroupKey
     , admittedGroupBinders :: ![SymbolIdentity]
     , admittedGroupInputs :: ![NativeInputRow (Maybe Generation)]
     , admittedGroupBacking :: !AdmittedHomeGroupBacking
     }
   ```
   When `CompilerProducts.admitCurrentOriginalProducts` seals `StageNativeInventory`:
   - It runs `reconcileOriginalProducts`, `projectedNativeInputRows` (on emitted groups), and `ExactScope` census observation validation once;
   - It checks `DuplicateOriginalBinder`, `PriorBinderOwnerConflict`, `PriorOriginalReferenceConflict`, `OriginalBinderReferenceConflict`, and `PriorNativeOwnerConflict` once;
   - It records `inventoryGroups :: Map NativeGroupKey AdmittedHomeGroup`, `inventorySelectedBinders :: Map SymbolIdentity NativeGroupKey`, `inventoryOriginalReferences :: Map SymbolIdentity WorldOriginalReference`, `inventoryHomeModules :: Set ModuleOwnerKey`, `inventoryNativeOwners :: Set ModuleOwnerKey`, `inventoryEmittedModules :: [AdmittedEmittedModule]`, `inventoryCandidates :: [AdmittedSourceCandidate]`, `inventoryReconciledExact :: ReconciledOriginalProducts`, `inventoryFinalized :: FinalizedModuleArtifacts`, and `inventoryPriorStore :: Maybe CertifiedStageNativeStore`.

### 4.3 No New Inventory Identity
- Do **not** mint a new `InventoryIdentity` token.
- `HomeModuleProjectionScope` is derived directly from `StageNativeInputBasis`; `TargetProjectionScope` and `TargetNativeSelection` retain the `StageNativeInventory` value from which they were derived.
- `selectItemPackage context target` (`CertifiedProducts.hs:417–450`) already validates `packageTargetImports`, `packageTargetOriginalImports`, and `packageTargetPriorHomeImports` against `targetPackageLinkIndex context` (`packageLinkIndexStageId`).

---

## 5. Exact Deletion Manifest Under This Decision

By choosing Option 1 with concrete lower backing, the following competing records, fields, and lookup routes are **deleted** (not wrapped):

1. **`CompilerProducts.hs`**:
   - Delete `CurrentOriginalInventory` (all 8 fields, `707–719`), `ObservedOriginalProduct` (`701–705`), `currentOriginalBinders` (`725–730`), `currentOriginalBindingsExcept` (`734–745`), `currentOriginalGroupMetadata` (`721–723`).
   - Delete `stagedOriginalExternalDemand`, `stagedOriginalReference`, and `validateStagedPriorHomeGroups` (`500–524`) as separate `TargetCertificationContext` forwarders (queries go directly through `StageNativeInventory` / `CertifiedStageNativeStore`).
2. **`GhcPipeline.hs`**:
   - Delete `pprOriginalBindings`, `ownedPprOriginalBindings`, `actualOriginalNamesRef`, `pprOriginalReferences`, `ownedPprOriginalReferences`, `actualOriginalReferencesRef` (`489–490, 531–540, 7004–7005`).
   - Delete `completionExternalOriginals` and `completionExternalOriginalBindings` (`431–432`).
   - Move `AdmittedSourceCandidate` and `CandidateLoading` (`7791–7811`) to `StageNativeInventory.Internal`; delete duplicate accessors `preparedCandidateOriginal`, `preparedCandidateProof`, `preparedCandidateRoots` (`545–552`).
3. **`CompilerRequest.hs` & `OriginalProductRoots.hs`**:
   - Delete `homeProductGroups` (`CompilerRequest.hs:792–795`), `originalProducts` (`800–803`), `exactOriginals` (`804–808`), and the `originalPackageGlobals` callback adapter (`809–816`).
   - Delete the duplicate binder-index builder in `OriginalProductRoots.hs:174–202` and legacy wrappers `requiredOriginalPackageGlobals`, `requiredOriginalPackageGlobalsWithExact`, `requiredOriginalPackageGlobalsWithRetained`, `requiredOriginalExternalGlobalsWithPrior`, `requiredOriginalExternalDemandWithPrior` (`68–155`).
4. **`ExecutionProjection.hs`**:
   - Delete the 4-way HOME package-import scan (`preparedHomeImports`, `productHomeImports`, `cachedHomeImports`, `inputHomeImports` at `ExecutionProjection.hs:1064–1134`) in `projectPreparedPackageProjection`; use the reached current HOME group package globals already computed by `TargetNativeSelection`.
   - Delete `keepPreparedTop` and `skippedFromRecovery` (`1882–1885, 3158–3185`).
5. **`CertifiedProducts.hs`**:
   - Delete the duplicate stage-inventory reconstruction and conflict classifier in `encodeCertifiedOriginalProductsWithCapture` (`admittedBinders`, `binders`, `freshOwnerMap`, `previousReferences`, `originalReferences`, `priorOwners`, `ownerMap`, `nativeOwners`, `homeModules`, `DuplicateOriginalBinder`, `PriorBinderOwnerConflict`, `PriorOriginalReferenceConflict`, `OriginalBinderReferenceConflict`, `PriorNativeOwnerConflict`, `889–948`); consume the sealed `StageNativeInventory` directly.
   - Delete uncalled wrappers `encodeCertifiedProductsWithOriginals` and `encodeCertifiedOriginalProducts` (`702–748`).
