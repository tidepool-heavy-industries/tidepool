# Argon Wave-1 Repair Cross-Check & `ASTRA-W1-14` / `RetainedCore` Resolution

- **Integration Checkpoint Reviewed**: `9d3770b139` (`9d3770b139fb48b3c8151ff97bfe09745b07e5f4`, integrating `878cd0ff24`, `263e7e6da2`, and `909849fb1d` from dispatch base `331c7ad23745662803a35000eacf1f0753d9cbdd`)
- **Worker Checkouts Inspected**:
  - `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026` (`23ea5c1e3b`, `c1127d5215`, and diagnostic replay `/srv/swarm/evidence/inanna/g3-wave1-20261026/bash/argon-w1-13-diagnostic-replay.log`)
  - `/srv/swarm/checkouts/tidepool-g3-w1-rust-lookup-20261026` (`74def66013`, joined as `878cd0ff24`)
  - `/srv/swarm/checkouts/tidepool-g3-w1-runtime-20261026` (`c224c6de0a`)

- **Astra Handover Reviewed**: [`wave-1-repair-response.md`](../astra/wave-1-repair-response.md) (including `## Iterated owner review before another production patch` at `lines 202–268`), [`wave-1-checkpoint.md`](../../wave-1-checkpoint.md)


---

## 1. Executive Summary

1. **Question 1 (Admitted basis and derived selection — `ARGON-W1-13` unified contract)**:
   - **Single owner and candidate map**: Replace positional `PendingWorldImportBasis`, `worldImportBaseLexical`, `worldImportQualifiedSources`, `WorldQualifiedSourceAdmission`, `lexicalClosure`, and standalone `projectWorldQualifiedSources` in [`GhcPipeline.hs`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`lines 1410–1743`) with one nominal staging record (`WorldImportStageInputs`), one `WorldImportBasis` carrying `worldImportCandidates :: Map (String, String) WorldImportCandidate` + `worldImportValidatedSources :: Maybe ValidatedOriginalSources`, and one shared projector `projectWorldImportBasis :: Maybe ModuleGraph -> WorldImportBasis -> Either String [WorldLexicalImport]`.
   - **Provenance-specific backing and eligibility**:
     - `AdmittedDeclarationFacade !VerifiedWorldDeclarationSurface` (always seeded; never walks `exactRequirements`).
     - `AdmittedSourcelessOriginal !SourcelessDemandScope !ExactIfaceArtifact !CanonicalInterfaceProof ![(String, String)]` (seeded when `DirectLexicalImportRoot` or when `RecipeOrLexicalClosureCandidate` is in `graphRoots`; `PhysicalParentClosureCandidate` is only reachable transitively from a demanded `AdmittedPhysicalSource`; emits virtual lexical edges without fabricating a physical source receipt).
     - `AdmittedPhysicalSource !PhysicalSourceDemandScope !ExactIfaceArtifact !CanonicalInterfaceProof !ValidatedSourceModule ![(String, String)]` (every on-disk source validated in `ValidatedOriginalSources` remains eligible when in `DirectHeaderSourceRoot` or `graphRoots`, **even if not reached from a recipe or declaration root**; emits both lexical edges and physical `ModuleNode` + `DependencyEvidence`).
     - Both early header qualification (`qualifyWorldImportSources`, passing `Nothing`) and all graph-relative consumers (`WorldImportContext`, `worldQualifiedSourceGraph`, `restoreWorldImportBasis`, passing `Just actualGraph`) call `projectWorldImportBasis`.

2. **Question 2 (Interface lifetime through compiler phases — `ARGON-W1-19`, Revised)**:
   - **Accepting the three `W1-19` review findings (`wave-1-repair-response.md:279–320`, `W1-19-REVIEW.md`)**:
     1. `GHC.Core.Ppr.ppr` on `CoreUnfolding` suppresses `uf_tmpl` unless `isStableSource src && not (sdocSuppressUnfoldings ctx)`. Because `Tidepool.Data.Text.lines` (`Tidepool/Data/Text.hs:285–295`) has `uf_src = VanillaSrc` and `defaultSDocContext` sets `sdocSuppressUnfoldings = True`, the 127-character `W113DIAG` output did not force `uf_tmpl`. If a probe wants to force `uf_tmpl`, it must extract `maybeUnfoldingTemplate (realIdUnfolding identifier)` and render that `CoreExpr` with `(defaultSDocContext { sdocSuppressUnfoldings = False })` while logging `nameModule (idName identifier)` for both `Tidepool.Data.Text.lines` and `Tidepool.Prelude.lines`.
     2. Even without another replay, pinned GHC 9.12.2's `.hi` unfolding of `tcIfaceGlobal` (`tcIfaceFamInst4` in `GHC/IfaceToCore.hi`) and `GHC.Driver.Env.$wlookupType` (`GHC/Driver/Env.hi`) proves why `Tidepool.Data.Text`'s own `hm_details` (`details=234`) cannot fail with `attempting to use module ‘main:Tidepool.Data.Text’ which is not loaded`: `tcIfaceGlobal` calls `GHC.Driver.Env.$wlookupType` on `hsc_HPT` of the `HscEnv` passed to `initIfaceCheck`, and only falls through to `GHC.Iface.Load.importDecl1` when `lookupType` returns `Nothing`. In `hydrateOriginalInterfaces` (`ExactHydration.hs:1819–1853`), `hsc_HPT knotted` contains `Tidepool.Data.Text` (`W113DIAG` line 1). Conversely, in `argon-w1-13-first-error.txt:36–47`, the error fires during `T_HscPostTc` (`hscSimplify`) of `Tidepool.Effects.Core`, which imports `Tidepool.Prelude` (`eval_prep.rs:158`) and calls `lines src` in `insertAfter` (`effect_defs.rs:1184`). `Tidepool.Prelude.lines` (`Prelude.hs:428–430`: `lines = T.lines`, `{-# INLINE lines #-}`) is the declaration whose `Unfolding of lines` references `main:Tidepool.Data.Text.lines` inside Make's `initModDetails phaseEnv skinny` thunk (where `phaseEnv` was pruned to `loadGraph` and lacks `Tidepool.Data.Text`).
     3. **Existing load-plan evidence for `SOURCE` reties vs ordinary details (`GhcPipeline.hs:6212–6221`)**: `runCompileCycle` already computes `bootKeys` and `sourceDependents = reverseDependencyClosure loadDependencies bootKeys` (the transitive set of `NodeKey`s in `modGraphRaw` that depend on an `HsBootFile`). In `SourceBootCases.lazySourceBackedge`, `candidateDeferredSourceBackedge`, and `candidateDeferredAcyclicSourceBackedge` (`SourceBootCases.hs:7623–7805`), `LazyBackedgeTarget.hs-boot` is in `bootKeys`, so `LazyBackedgeDependency` and `LazyBackedgeRelay` are in `sourceDependents` (`sourceDependentOwners`) and keep Make's retied `Bool` `hm_details`. Any ordinary module (`ms_hsc_src == HsSrcFile`) whose `ms_mod` is **not** in `sourceDependentOwners` (which is every module when `Set.null bootKeys`, including all `pvWorldOnly` runs) has no `HsBootFile` dependency to retie; its authoritative `HomeModInfo` is in `finalizedModulesRef` (cold) or `selectedLoadHomes` (warm, excluding `acceptedCandidates`).
     4. **Strict mismatch refusal and `MakeModuleFrontend` boot-sibling phase refinement (`wave-1-repair-response.md:323–358`, `W1-19-REVISED-BOOT.md`)**: Never use `_ -> home`. Parameterize the helper by explicit phase (`MakeModuleFrontend`, `CheckedModuleFrontend`, `AfterLoadBarrier`). Only in `MakeModuleFrontend` (actual `T_Hsc` ingress inside `load'` at `GhcPipeline.hs:6487`), recognize a legitimate Make-installed transient `HsBootFile` sibling (`mi_module (hm_iface previous) == owner`, `mi_hsc_src (hm_iface previous) == HsBootFile`, `mi_iface_hash (mi_final_exts (hm_iface previous)) /= fingerprint0`, `owner `Set.member` sourceDependentOwners`, and `mkNodeKey (ModuleNode [] summary { ms_mod = owner, ms_hsc_src = HsBootFile }) `Set.member` bootKeys`) **before** running the ordinary `sameWorldCellHome previous home && mi_hsc_src (hm_iface previous) == HsSrcFile` check. In `AfterLoadBarrier` (`GhcPipeline.hs:6700–6732`) and `CheckedModuleFrontend` (all three post-`load'` `beforeModule` callers: `compileExecutable` `OptimizeEveryModule` at `GhcPipeline.hs:7131`, `compileExecutable` `OptimizeCoreReachable` at `GhcPipeline.hs:7210`, and `compileChecked` at `GhcPipeline.hs:7548`), `HsBootFile` entries are never accepted and strict `sameWorldCellHome` + `HsSrcFile` validation applies unconditionally.

3. **Question 3 (Compositional acceptance — `ARGON-W1-20`)**:
   - Upgrade `MixedBashInputsCase` in [`RequestInputsTest.hs`](../../../bridge/haskell/test-source-boot/RequestInputsTest.hs) (`lines 2553–2559`, `3048–3209`) so `check` inspects `completedCompilerWorldCompletion` (`worldCellSourceSelection`, `worldCellExactImports`, `worldCellTypeInterfaces`) and `pprOriginalReferences` on both cold (`0`) and warm (`1`) iterations across all four boundaries:
     1. Physical mixed positive (`"fresh-quoter-command-selected-text"`),
     2. Source-less recipe positive (`"fresh-quoter-command-selected-text-sourceless"`, with `omitted = ["Tidepool/Data/Text.hs"]`),
     3. Physical-parent / source-less-child closure (`"physical-parent-sourceless-child"` and its paired drift refusal), and
     4. Paired refusals (`"implementation-only-type-entry-refused"`, `"unrooted-sourceless-fresh-import-refused"`, plus existing native/type/drift refusals).

4. **Confirmed Earlier Items (`RetainedCore` & Integrated Repairs `9d3770b139`)**:
   - `263e7e6da2` (`RetainedCore` selected-result check & `ASTRA-W1-13`), `878cd0ff24` (`ASTRA-W1-15`), `909849fb1d` (`ARGON-W1-05`/`06`/`01`), and `c224c6de0a` (`ARGON-W1-08`) remain verified clean.


---

## 2. Joint Owner Review: Admitted Import Basis, Phase-Persistent Interface Lifetime, and Compositional Acceptance

### 2.1 Question 1: One `WorldImportBasis` Contract and Unified Projector (`ARGON-W1-13`)

#### Four Structural Defects Resolved Together
1. **Validated physical on-disk sources must not lose import permission when unreached from recipe/declaration roots**:
   In `runHeldWorldSource` ([`GhcPipeline.hs:3258`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs)), every entry in `worldImportEntries importBasis` (`Map.elems worldImportTypeInputs`) is placed into `pvDownsweepExcludes`. If a `SourceOriginal` module `P` entered `entries` via a declaration facade's `exactRequirements` (where `lexicalClosure` stops) and has a valid `.hs` file on disk (`P ∈ selectedKeys` in `ValidatedOriginalSources`), restricting `P` to `closureFromRoots (lexicalRoots ∪ quoteRoots)` would bar `P` from both normal downsweep (`pvDownsweepExcludes`) and qualified source projection! Every validated physical source in `ValidatedOriginalSources` must remain demandable by `DirectHeaderSourceRoot` or `graphRoots`.
2. **Early qualification (`qualifyWorldImportSources`) must use the same projector as graph-relative consumers**:
   When a physical parent `P` in `headerSourceRoots` imports a source-less child `C`, calling `projectWorldQualifiedSources` with only declaration facades rejects `P` at `line 1642` (`"qualified source imports an unvalidated home owner"`). Calling `projectWorldImportBasis Nothing basis` in `qualifyWorldImportSources` and `projectWorldImportBasis (Just actual) basis` in `worldImportBasisLexicalFor` uses one shared reachability walk across all three candidate classes.
3. **Source-less parent importing a validated physical child**:
   Because `discoverCandidates` places any module with an on-disk `.hs` file (`key ∈ physicalSet`) into `AdmittedPhysicalSource` rather than `AdmittedSourcelessOriginal`, a physical child `B` reached from a source-less parent `A` always receives its physical `ModuleNode` and `SourceSelectedOriginals` receipt.
4. **No positional `PendingWorldImportBasis` or parallel maps classifying the same module key**:
   One candidate map `worldImportCandidates :: Map (String, String) WorldImportCandidate` owns provenance, backing, seed eligibility, and outgoing home edges.

#### Exact Haskell Types & Implementation (`GhcPipeline.hs:1410–1743`)

```haskell
data SourcelessDemandScope
  = DirectLexicalImportRoot
  | RecipeOrLexicalClosureCandidate
  | PhysicalParentClosureCandidate
  deriving (Eq, Ord, Show)

data PhysicalSourceDemandScope
  = DirectHeaderSourceRoot
  | GraphDemandedSourceCandidate
  deriving (Eq, Ord, Show)

data WorldImportCandidate
  = AdmittedDeclarationFacade !VerifiedWorldDeclarationSurface
  | AdmittedSourcelessOriginal
      !SourcelessDemandScope
      !ExactIfaceArtifact
      !CanonicalInterfaceProof
      ![(String,String)]
  | AdmittedPhysicalSource
      !PhysicalSourceDemandScope
      !ExactIfaceArtifact
      !CanonicalInterfaceProof
      !ValidatedSourceModule
      ![(String,String)]

-- Nominal staging record between IO discovery ('readWorldImportBasis') and Ghc
-- canonical source validation ('qualifyWorldImportSources'). Replaces the
-- positional 'PendingWorldImportBasis'.
data WorldImportStageInputs = WorldImportStageInputs
  { stageImportTypeInputs :: !(Map.Map (String,String) WorldTypeClosureEntry)
  , stageImportInitialCandidates :: !(Map.Map (String,String) WorldImportCandidate)
  , stageImportPhysicalProofs :: !(Map.Map (String,String) CanonicalInterfaceProof)
  , stageImportHeaderSourceRoots :: !(Set.Set (String,String))
  }

data WorldImportBasis = WorldImportBasis
  { worldImportTypeInputs :: !(Map.Map (String,String) WorldTypeClosureEntry)
  , worldImportCandidates :: !(Map.Map (String,String) WorldImportCandidate)
  , worldImportValidatedSources :: !(Maybe ValidatedOriginalSources)
  }

data WorldQualifiedSourceImports = WorldQualifiedSourceImports ModuleGraph DependencyEvidence
  [(ExactIfaceArtifact,[(String,String)])]

data WorldLexicalImport
  = WorldSourceLexicalImport ExactIfaceArtifact [(String,String)]
  | WorldDeclarationLexicalImport VerifiedWorldDeclarationSurface
  | WorldQualifiedSourceLexicalImports WorldQualifiedSourceImports

worldLexicalImportGraph :: [WorldLexicalImport] -> [(ExactIfaceArtifact,[(String,String)])]
worldLexicalImportGraph = concatMap $ \case
  WorldSourceLexicalImport artifact edges -> [(artifact,edges)]
  WorldDeclarationLexicalImport declaration -> [(verifiedWorldDeclarationInterface declaration,[])]
  WorldQualifiedSourceLexicalImports (WorldQualifiedSourceImports _ _ rows) -> rows
```

In `readWorldImportBasis` (`GhcPipeline.hs:1435–1560`), after computing `entries`, `physicalProofs` (the on-disk `isSourceOriginal` subset of `entries`), `physicalSet = Map.keysSet physicalProofs`, and `headerSourceRoots`:
- **Pass 1 (`fromAdmittedRoot = True`, seeds `Set.toAscList (Set.union lexicalRoots quoteRoots)`)**:
  - At `verifiedJoin`: insert `AdmittedDeclarationFacade facade` and stop (do not traverse `exactRequirements`).
  - Otherwise: require `ModuleInterfaceEvidence proof` with `Just imports <- canonicalSourceImports proof`, `isSourceOriginal (canonicalOrigin proof)`, and `all (\`Map.member\` entries) edges`. If `key \`Set.notMember\` physicalSet`, insert `AdmittedSourcelessOriginal scope (worldTypeEntryArtifact entry) proof edges` (with `DirectLexicalImportRoot` if `key ∈ lexicalRoots`, else `RecipeOrLexicalClosureCandidate`), and continue walking `edges`.
- **Pass 2 (`fromAdmittedRoot = False`, seeds `Set.toAscList physicalSet`)**:
  - Walks `canonicalSourceImports` from any remaining physical source candidates not already visited in Pass 1; any newly reached source-less module (`key \`Set.notMember\` physicalSet`) is inserted with `PhysicalParentClosureCandidate` (never directly seeded by `graphRoots`, only reachable transitively when its physical parent is demanded).

In `qualifyWorldImportSources` (`GhcPipeline.hs:1577–1597`):
- Validate `Map.keys proofs` via `validateCanonicalSourceInputs`, promote each `owner ∈ selectedKeys` into `AdmittedPhysicalSource scope artifact proof sourceMod children` inside `candidates`, construct `basis = WorldImportBasis entries candidates (Just validated)`, and validate early header roots with `projectWorldImportBasis Nothing basis` before accumulating hydrated interfaces.

In `projectWorldImportBasis` (`GhcPipeline.hs:1599–1679`):
```haskell
worldImportBasisLexicalFor :: ModuleGraph -> WorldImportBasis -> Either String [WorldLexicalImport]
worldImportBasisLexicalFor actual basis = projectWorldImportBasis (Just actual) basis

projectWorldImportBasis :: Maybe ModuleGraph -> WorldImportBasis -> Either String [WorldLexicalImport]
projectWorldImportBasis mGraph basis = do
  let candidates = worldImportCandidates basis
      graphRoots = case mGraph of
        Nothing -> Set.empty
        Just actual -> Set.fromList
          [ (unitString (moduleUnit (ms_mod summary)),moduleNameString (unLoc name))
          | ModuleNode _ summary <- mgModSummaries' actual
          , ms_hsc_src summary == HsSrcFile
          , isJust (ml_hs_file (ms_location summary))
          , (qualifier,name) <- ms_textual_imps summary
          , case qualifier of
              NoPkgQual -> True
              ThisPkg unit -> unit == toUnitId (moduleUnit (ms_mod summary))
              OtherPkg _ -> False ]
      isInitialSeed key candidate = case candidate of
        AdmittedDeclarationFacade _ -> True
        AdmittedSourcelessOriginal DirectLexicalImportRoot _ _ _ -> True
        AdmittedSourcelessOriginal RecipeOrLexicalClosureCandidate _ _ _ -> key `Set.member` graphRoots
        AdmittedSourcelessOriginal PhysicalParentClosureCandidate _ _ _ -> False
        AdmittedPhysicalSource DirectHeaderSourceRoot _ _ _ _ -> True
        AdmittedPhysicalSource GraphDemandedSourceCandidate _ _ _ _ -> key `Set.member` graphRoots
      initialSeeds = [key | (key,candidate) <- Map.toAscList candidates, isInitialSeed key candidate]
      visit seen [] = Right seen
      visit seen (owner:rest)
        | owner `Set.member` seen = visit seen rest
        | otherwise = case Map.lookup owner candidates of
            Nothing -> Left "qualified source imports an unvalidated home owner"
            Just (AdmittedDeclarationFacade _) ->
              visit (Set.insert owner seen) rest
            Just (AdmittedSourcelessOriginal _ _ _ edges) -> do
              unless (all (`Map.member` candidates) edges)
                (Left "qualified source imports an unvalidated home owner")
              visit (Set.insert owner seen) (edges ++ rest)
            Just (AdmittedPhysicalSource _ _ _ _ edges) -> do
              let validChild child = case Map.lookup child candidates of
                    Just AdmittedDeclarationFacade{} -> True
                    Just AdmittedPhysicalSource{} -> True
                    Just AdmittedSourcelessOriginal{} -> True
                    Nothing -> False
              unless (all validChild edges)
                (Left "qualified source imports an unvalidated home owner")
              visit (Set.insert owner seen) (edges ++ rest)
  reached <- visit Set.empty initialSeeds
  -- Partition `reached` into `declarations`, `sourceless`, and `reachedPhysical`,
  -- and when `not (Set.null reachedPhysicalKeys)` project `WorldQualifiedSourceImports`
  -- from `worldImportValidatedSources basis`.
```

#### Obsolete Types & Helpers to Delete in Question 1
- Delete positional `PendingWorldImportBasis` (`GhcPipeline.hs:1412–1414`).
- Delete `WorldQualifiedSourceAdmission` (`GhcPipeline.hs:1426–1430`), `worldImportBaseLexical`, and `worldImportQualifiedSources`.
- Delete `lexicalClosure` (`GhcPipeline.hs:1535–1555`) and standalone `projectWorldQualifiedSources` (`GhcPipeline.hs:1620–1679`).
- Keep `restoreWorldImportBasis` (`GhcPipeline.hs:1721–1742`) guarding on `| null (worldImportEntries basis) = pure environment` and always calling `installLexicalInterfaces` in `otherwise`.

---

### 2.2 Question 2: Phase-Persistent `HomeModInfo` / `hm_details` Ownership (`ARGON-W1-19`, Revised)

Astra's disposition ([`wave-1-repair-response.md:279–320`](../astra/wave-1-repair-response.md)) and the compiler-oracle review (`W1-19-REVIEW.md`) identified three real flaws in the initial `ARGON-W1-19` sketch:
1. `GHC.Core.Ppr.ppr` on `CoreUnfolding` suppresses `uf_tmpl` unless `isStableSource src && not (sdocSuppressUnfoldings ctx)`, so the 127-character `W113DIAG` output did not force `uf_tmpl` of `Tidepool.Data.Text.lines`.
2. Blanket replacement of `selectedLoadHomes` (`validatedMemo` / `acceptedCandidates`) overwrites Make-retied `hm_details` in `SourceBootCases.lazySourceBackedge`, `candidateDeferredSourceBackedge`, and `candidateDeferredAcyclicSourceBackedge` ([`SourceBootCases.hs:7623–7805`](../../../bridge/haskell/test-source-boot/SourceBootCases.hs)), where a `validatedMemo` dependency's interface hash is unchanged while Make reties its current `hm_details` from `Int` to `Bool`.
3. The `_ -> home` fallback in `mergeAuthoritativeHome` silently overwrites a present `HomeModInfo` on unit, `mi_hsc_src`, or `mi_iface_hash` mismatch instead of refusing.

All three points are accepted. Below is the exact evidence from the pinned GHC 9.12.2 `.hi` files and `GhcPipeline.hs`'s existing load plan that resolves all three.

#### 1. Why `Tidepool.Prelude.lines` (Not `Tidepool.Data.Text.lines`) Is the Failing `typecheckIface` Closure
- **How to force `uf_tmpl` directly if a diagnostic probe is ever needed**:
  Because `Tidepool.Data.Text.lines` ([`Tidepool/Data/Text.hs:285–295`](../../../bridge/haskell/lib/Tidepool/Data/Text.hs)) has no `INLINE` pragma (`uf_src = VanillaSrc`) and `defaultSDocContext` sets `sdocSuppressUnfoldings = True`, forcing `uf_tmpl` requires extracting `maybeUnfoldingTemplate (realIdUnfolding identifier)` and rendering that `CoreExpr` with `(defaultSDocContext { sdocSuppressUnfoldings = False })` while logging `nameModule (idName identifier)` for both `Tidepool.Data.Text.lines` and `Tidepool.Prelude.lines`.
- **Why pinned GHC 9.12.2's `tcIfaceGlobal` unfolding already proves `Tidepool.Prelude.lines` is the failing closure**:
  - Inspecting `tcIfaceGlobal` (`tcIfaceFamInst4` in pinned `GHC/IfaceToCore.hi`) and `GHC.Driver.Env.$wlookupType` (`GHC/Driver/Env.hi`) via `ghc --show-iface` shows the exact lookup order inside `typecheckIface`:
    1. `tcIfaceGlobal` checks `if_rec_types` (`KnotVars` from `hsc_type_env_vars`).
    2. When `if_rec_types` returns `Nothing`, `$svia_external` calls `GHC.Driver.Env.$wlookupType` on `ue_home_unit_graph` (**`hsc_HPT` of the `HscEnv` passed to `initIfaceCheck`**).
    3. When `GHC.Driver.Env.$wlookupType` finds the `Name`'s module in `hsc_HPT`, it returns `Just thing` from that home's `md_types (hm_details hmi)` and **never** calls `GHC.Iface.Load.importDecl1`.
    4. **Only** when `GHC.Driver.Env.$wlookupType` returns `Nothing` (meaning `main:Tidepool.Data.Text` is **absent from `hsc_HPT`** of the `HscEnv` captured by that `initIfaceCheck` thunk) does `$svia_external` call `GHC.Iface.Load.importDecl1`, which fails with `attempting to use module ‘main:Tidepool.Data.Text’ which is not loaded`.
  - In `hydrateOriginalInterfaces` ([`ExactHydration.hs:1819–1853`](../../../bridge/haskell/src/Tidepool/ExactHydration.hs)), `knotted = withDetails recursiveDetails` installs every `pending` module — including `Tidepool.Data.Text` (`W113DIAG hydrate-knot ... text-hpt=Just "Tidepool.Data.Text"`) — into `hsc_HPT knotted` before calling `initIfaceCheck`. Any reference inside `Tidepool.Data.Text`'s own `ModDetails` (`details=234`) to another binder in `main:Tidepool.Data.Text` (such as `lines`'s worker loop) therefore hits `GHC.Driver.Env.$wlookupType` in `hsc_HPT knotted` and never calls `importDecl1`.
  - Conversely, in `argon-w1-13-first-error.txt:36–47`, the failure fires during `T_HscPostTc` (`hscSimplify`) of **`Tidepool.Effects.Core`**, which imports `Tidepool.Prelude` ([`eval_prep.rs:158`](../../../bridge/mcp/src/eval_prep.rs)) and calls `let ls = lines src` in `insertAfter` ([`effect_defs.rs:1184`](../../../bridge/mcp/src/effect_defs.rs)). `Tidepool.Prelude.lines` ([`Prelude.hs:428–430`](../../../bridge/haskell/lib/Tidepool/Prelude.hs): `lines = T.lines`, `{-# INLINE lines #-}`) has `Declaration for lines` / `Unfolding of lines` referencing `main:Tidepool.Data.Text.lines`.
  - When `Tidepool.Prelude` finished `T_HscPostTc` earlier in the same `load'` ([`GhcPipeline.hs:6569–6570`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs)), `retainLoaded` stored `Tidepool.Prelude`'s eager `hscTidy` `finalizedHomeModInfo` in `finalizedModulesRef` and returned `HscUpdate skinny` to GHC Make. Make then called `initModDetails phaseEnv skinny` (`initIfaceCheck (text "upsweep") phaseEnv (typecheckIface skinny)`) using Make's internal `phaseEnv` — whose `hsc_HPT` Make had pruned at the start of `load'` to `loadGraph` (excluding `pvDownsweepExcludes` such as `Tidepool.Data.Text`). Because `beforeModule` (`GhcPipeline.hs:6363–6371`) did not restore `finalizedModulesRef` before `Tidepool.Effects.Core` ran, `Tidepool.Effects.Core` inherited Make's `HomeModInfo` for `Tidepool.Prelude`.

#### 2. Which Existing Load-Plan Evidence Distinguishes Authoritative Ordinary Details from Make-Owned `SOURCE` Reties
`runCompileCycle` **already computes** the exact partition between Make-owned `SOURCE` reties and ordinary modules at [`GhcPipeline.hs:6212–6221`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`lines 6305–6316` in the Bash checkout):
```haskell
loadDependencies = sourceLoadDependencyGraph modGraphRaw
...
-- SOURCE importers, including transitive users of their types, need
-- Make to tie their details against the current ordinary homes. Keep
-- affected dependents and their dependencies in the existing plan.
bootKeys = Set.fromList [mkNodeKey node
  | node@(ModuleNode _ summary) <- mgModSummaries' (cpLoadGraph originalPlan)
  , ms_hsc_src summary == HsBootFile]
sourceDependents = reverseDependencyClosure loadDependencies bootKeys
```
- **Why `sourceDependents` is the exact `SOURCE`-retie boundary**:
  - `loadDependencies` (`sourceLoadDependencyGraph modGraphRaw`, `GhcPipeline.hs:4765–4778`) includes all downsweep edges (`nodeDependencies False`), all textual and `{-# SOURCE #-}` edges (`sourceImportNodeKeys`), and `(HsBootFile <-> HsSrcFile)` sibling pairs.
  - `bootKeys` is the set of `HsBootFile` nodes in `cpLoadGraph originalPlan`.
  - `sourceDependents = reverseDependencyClosure loadDependencies bootKeys` is the complete transitive set of `NodeKey`s in `modGraphRaw` that depend (directly or transitively) on an `HsBootFile`.
  - In `lazySourceBackedge`, `candidateDeferredSourceBackedge`, and `candidateDeferredAcyclicSourceBackedge` ([`SourceBootCases.hs:7623–7805`](../../../bridge/haskell/test-source-boot/SourceBootCases.hs)), `LazyBackedgeTarget.hs-boot` is in `bootKeys`, so `LazyBackedgeTarget`, `LazyBackedgeDependency`, and (in the transitive case) `LazyBackedgeRelay` are all in `sourceDependents`. Make owns retying their `hm_details` in `hsc_HPT` (`Note [Rehydrating Modules]`), while `CompletedModuleVersion` retains the prior `HomeModInfo`.
  - Conversely, define:
    ```haskell
    sourceDependentOwners = Set.fromList
      [ ms_mod summary
      | node@(ModuleNode _ summary) <- mgModSummaries' modGraphRaw
      , mkNodeKey node `Set.member` sourceDependents ]
    ```
    Any ordinary module (`ms_hsc_src summary == HsSrcFile`) whose `ms_mod` is **not** in `sourceDependentOwners` (which is **every** module when `Set.null bootKeys`, including all `pvWorldOnly` runs and all acyclic non-`SOURCE` modules) has **zero** `HsBootFile` dependencies to retie. Any `HomeModInfo` that Make installs in `phaseEnv` for such a module (via `HscUpdate -> initModDetails phaseEnv skinny` on a fresh compile, or `UpToDate -> rehydrateMod` from `loadCache` on a warm compile) is merely an un-restored `phaseEnv` interface knot, never a `SOURCE` retie.
- **Note on `acceptedCandidates`**:
  `acceptedCandidates` already has its own post-load verification and HPT installer in `plan.cpAfterLoad` (`GhcPipeline.hs:6238–6256`, which checks `CandidateLoadForExecution` linkables before calling `installPreparedInterface name hmi`). It should not be mixed into the ordinary source-home restoration helper.

#### 3. Exact Validated Restoration Helper (Preserving Mismatch Refusals and `SOURCE` Reties)
Look at the existing post-`load'` World restoration loop at [`GhcPipeline.hs:6712–6732`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`lines 6805–6825` in the Bash checkout):
```haskell
-- Make can replace a successful source home with an interface-only
-- details knot. World completion retains the actual finalized source
-- owner before any declaration or native consumer observes it.
when (pvWorldOnly variant) $ do
  finalized <- liftIO (readIORef finalizedModulesRef)
  ...
```
That block already knew Make replaces a source home with an interface-only `details` knot and already enforced strict mismatch refusal (`sameWorldCellHome previous home && mi_hsc_src (hm_iface previous) == HsSrcFile`), but it had two gaps: (a) it only ran **after** `load'` finished, never inside `beforeModule` (`GhcPipeline.hs:6363–6371`) before downstream modules in the same `load'` (like `Tidepool.Effects.Core`), and (b) for warm non-`sourceDependentOwners` modules in `selectedLoadHomes`, `restoreMemoHome` (`GhcPipeline.hs:6700–6704`) kept Make's `Just _` knot when Make rehydrated `UpToDate` entries from `loadCache`.

1. **Define one phase-aware validated restoration helper in `runCompileCycle` (`around GhcPipeline.hs:6360`)**:
   - **Why the `MakeModuleFrontend` boot-sibling guard must precede the ordinary `sameWorldCellHome` check (`wave-1-repair-response.md:323–358`, `W1-19-REVISED-BOOT.md`)**:
     In a mutual `{-# SOURCE #-}` cycle between `A` and `B` (`A.hs-boot`, `B.hs-boot`, `A.hs`, `B.hs`) where `A` is the warm request target (excluded from `validatedMemo` at `GhcPipeline.hs:6171` and forced fresh by `forceFreshSource` at `GhcPipeline.hs:6090–6093`) and `B` is in `validatedMemo` (`selectedLoadHomes` holds `B`'s ordinary `HsSrcFile` `HomeModInfo`), Make can schedule `B.hs-boot -> A.hs-boot -> A.hs -> B.hs`. When `A.hs` enters `T_Hsc` (`GhcPipeline.hs:6487`) before `B.hs` is processed, `hsc_HPT phaseEnv` holds `B`'s transient `HsBootFile` `HomeModInfo` (`mi_hsc_src == HsBootFile`, with the `.hs-boot` interface hash), while `selectedLoadHomes` holds `B`'s ordinary `HsSrcFile` `HomeModInfo`. Checking `sameWorldCellHome previous home && mi_hsc_src (hm_iface previous) == HsSrcFile` first would falsely throw `CompletedModuleHomeMismatch B` during `A.hs`'s `T_Hsc`.
   - **Why the phase distinction has no counterexample across all four `beforeModule` callers (`GhcPipeline.hs:6487, 7131, 7210, 7548`)**:
     `beforeModule` is called at four sites in `GhcPipeline.hs`:
     1. `GhcPipeline.hs:6487`: inside `canonicalLoadPhase (T_Hsc phaseEnv summary)` (during Make's `load'` — `MakeModuleFrontend`).
     2. `GhcPipeline.hs:7131`: inside `compileExecutable` (`OptimizeEveryModule` loop, **after** `load'` and `AfterLoadBarrier` — `CheckedModuleFrontend`).
     3. `GhcPipeline.hs:7210`: inside `compileExecutable` (`OptimizeCoreReachable` loop, **after** `load'` and `AfterLoadBarrier` — `CheckedModuleFrontend`).
     4. `GhcPipeline.hs:7548`: inside `compileChecked` (**after** `load'` and `AfterLoadBarrier` — `CheckedModuleFrontend`).
     Only `MakeModuleFrontend` (`GhcPipeline.hs:6487`) can ever observe a legitimate in-loop `HsBootFile` `HomeModInfo` before Make reaches its paired `HsSrcFile` node. At `AfterLoadBarrier` (`GhcPipeline.hs:6700–6732`) and at all three post-`load'` `CheckedModuleFrontend` sites (`7131`, `7210`, `7548`), `load'` has already completed every `HsSrcFile` node in `loadGraph`, so any `HsBootFile` still in `hsc_HPT` is a genuine incomplete-load / mismatch error and is rightly refused.
   ```haskell
   data AuthoritativeHomePhase
     = MakeModuleFrontend !ModSummary
     | CheckedModuleFrontend !ModSummary
     | AfterLoadBarrier

   let sourceDependentOwners = Set.fromList
         [ ms_mod summary
         | node@(ModuleNode _ summary) <- mgModSummaries' modGraphRaw
         , mkNodeKey node `Set.member` sourceDependents ]
       ordinarySourceSummaries = Map.fromListWith (++)
         [ (ms_mod summary, [summary])
         | ModuleNode _ summary <- mgModSummaries' modGraphRaw
         , ms_hsc_src summary == HsSrcFile ]
       mismatchFailure owner
         | pvWorldOnly variant = toException WorldCellCorrupt
         | otherwise = toException (CompletedModuleHomeMismatch owner)
       isPlannedBootNode owner = case Map.lookup owner ordinarySourceSummaries of
         summary : _ ->
           mkNodeKey (ModuleNode [] summary { ms_mod = owner, ms_hsc_src = HsBootFile })
             `Set.member` bootKeys
         [] -> False
       isMakeBootSibling phase owner previous = case phase of
         MakeModuleFrontend _ ->
           let prevIface = hm_iface previous
           in mi_module prevIface == owner
             && mi_hsc_src prevIface == HsBootFile
             && mi_iface_hash (mi_final_exts prevIface) /= fingerprint0
             && owner `Set.member` sourceDependentOwners
             && isPlannedBootNode owner
         CheckedModuleFrontend _ -> False
         AfterLoadBarrier -> False
       installsMissing phase = case phase of
         AfterLoadBarrier -> True
         MakeModuleFrontend _ -> False
         CheckedModuleFrontend _ -> False
       restoreAuthoritativeHome phase environment (name, home) = do
         let iface = hm_iface home
             owner = mi_module iface
             summaries = Map.findWithDefault [] owner ordinarySourceSummaries
         unless (name == moduleName owner && mi_hsc_src iface == HsSrcFile
             && moduleUnit owner == homeUnitAsUnit (hsc_home_unit environment)
             && (not (pvWorldOnly variant) || length summaries == 1)) $
           throwIO (mismatchFailure owner)
         case lookupHpt (hsc_HPT environment) name of
           Nothing
             | installsMissing phase ->
                 pure (hscUpdateHPT (\table -> addToHpt table name home) environment)
             | otherwise ->
                 pure environment
           Just previous
             | isMakeBootSibling phase owner previous ->
                 pure environment
             | otherwise -> do
                 unless (sameWorldCellHome previous home
                     && mi_hsc_src (hm_iface previous) == HsSrcFile) $
                   throwIO (mismatchFailure owner)
                 if owner `Set.member` sourceDependentOwners
                   then pure environment
                   else pure (hscUpdateHPT (\table ->
                     addToHpt table name home { hm_linkable = hm_linkable previous }) environment)
       restoreAuthoritativeLoadHomes phase environment = do
         completed <- readIORef finalizedModulesRef
         let finalizedByName = Map.map finalizedHomeModInfo completed
             memoByName = Map.fromList
               [ (moduleName owner, home)
               | (owner, home) <- Map.toAscList selectedLoadHomes
               , moduleName owner `Map.notMember` acceptedCandidates ]
             authoritative = Map.union finalizedByName memoByName
         foldM (restoreAuthoritativeHome phase) environment (Map.toAscList authoritative)
   ```
2. **Thread explicit phase through `beforeModule` (`GhcPipeline.hs:6363–6371`) and its four callers (`6487`, `7131`, `7210`, `7548`)**:
   - In `canonicalLoadPhase (T_Hsc phaseEnv summary)` (`GhcPipeline.hs:6487`), pass `MakeModuleFrontend summaryC`: `isMakeBootSibling` preserves Make's transient `HsBootFile` `HomeModInfo` for planned `sourceDependentOwners` boot nodes while `installsMissing` is `False`.
   - In `compileExecutable` (`OptimizeEveryModule` at `GhcPipeline.hs:7131` and `OptimizeCoreReachable` at `GhcPipeline.hs:7210`) and `compileChecked` (`GhcPipeline.hs:7548`), pass `CheckedModuleFrontend summary`: `isMakeBootSibling` is `False` and `installsMissing` is `False`.
3. **Call `restoreAuthoritativeLoadHomes AfterLoadBarrier` after `load'` (`GhcPipeline.hs:6700–6732`)**:
   - With `AfterLoadBarrier`, `installsMissing` is `True` and `isMakeBootSibling` is `False`: missing `selectedLoadHomes` (`Nothing`) are restored, `sourceDependentOwners` keep Make's retied `HsSrcFile` `hm_details` after strict `sameWorldCellHome` + `HsSrcFile` validation (any leftover `HsBootFile` after `load'` is refused!), and all non-`sourceDependentOwners` in `finalizedByName ∪ memoByName` receive their authoritative `HomeModInfo` with `hm_linkable previous` after `sameWorldCellHome` validation.
4. **Sign-off on the genuine two-boot warm control (`TWO-BOOT-CONTROL-DESIGN.md`)**:
   - Seeding cold with `TwoBootEntry.hs` (which imports `TwoBootA` and `TwoBootB` in a mutual `{-# SOURCE #-}` cycle) populates `memoRef` for both `TwoBootA` and `TwoBootB`. Running both warm History A (`target = TwoBootA.hs`, so `TwoBootA` is excluded from `validatedMemo` via `MemoTargetExcluded` at `GhcPipeline.hs:6171` and forced through `T_Hsc` via `forceFreshSource`, while `TwoBootB` is in `selectedLoadHomes`) and warm History B (`target = TwoBootB.hs`, with roles reversed) guarantees that at least one history enters `T_Hsc` for the warm target while the memoized sibling's `HsBootFile` `HomeModInfo` is live in `hsc_HPT phaseEnv`. Verifying sensitivity by flipping the `isMakeBootSibling` / `sameWorldCellHome` guard order and observing `CompletedModuleHomeMismatch` makes the control both deterministic and falsifiable.

---

### 2.3 Question 3: Compositional Acceptance in `MixedBashInputsCase` (`ARGON-W1-20`)

In [`RequestInputsTest.hs`](../../../bridge/haskell/test-source-boot/RequestInputsTest.hs) (`lines 2553–2559`, `3048–3209`), upgrade `MixedBashInputsCase` so one coherent history proves admission, `Pack [Char]` instance reachability, lazy unfolding use (`Tidepool.Prelude.lines` -> `Tidepool.Data.Text.lines` during `Tidepool.Effects.Core` simplification), and completed receipts across all four boundaries:

1. **Upgrade `check` (`lines 3059–3111`) and `BashInputExpected` (`lines 2553–2559`)**:
   - Replace `disk :: Bool` with `omitted :: [FilePath]` (`[]` where `disk = True` was, `omittedLibrary` where `disk = False` was) and pass `inspectCompletion :: Int -> WorldInputs -> CompletedCompilerResult PreparedPipelineResult -> IO ()` into `compileDeclarationWith`'s callback on **both** `iteration = 0` (cold) and `iteration = 1` (warm).
   - Add `BashInputImplementationRefused String` (`WorldCellCorrupt` + `"source graph imports unadmitted home implementation"` + `"main:" ++ name`) and `BashInputMissingModuleRefused String` (`WorldCellUnsupported` + `"Could not find module"` + `name`) to `BashInputExpected`.
2. **Boundary (a) — Physical mixed positive (`"fresh-quoter-command-selected-text"`, `lines 3144–3148`)**:
   - Setup: `mixedText`, `omitted = []`, `direct` (`[bash|$VAR \`literal\`|]`).
   - Receipt assertions (cold `0` and warm `1`):
     - `selectedSourceOwnerSet cellInputs == Set.singleton ("main", "Tidepool.Data.Text")` (`Text` in `worldCellSourceSelection`; fresh `QQ.Bash` and `Command.Types` absent), with incoming resolutions in `dependencyResolutions`.
     - `("main", "Tidepool.Data.Text")` in `exactImportEdgesFrom "Tidepool.QQ.Bash" cellInputs` and `exactImportEdgesFrom "Tidepool.Effects.Core" cellInputs` (`worldCellExactImports`).
     - `("main", "Tidepool.Data.Text") ∈ typeInterfaceOwnerSet cellInputs` (`worldCellTypeInterfaces`).
     - `pprOriginalReferences` binds `Tidepool.Data.Text` to `worldOriginalReferenceFor selected (actualOwner "Tidepool.Data.Text")`.
3. **Boundary (b) — Source-less recipe positive (`"fresh-quoter-command-selected-text-sourceless"`)**:
   - Setup: `mixedText`, `omitted = ["Tidepool/Data/Text.hs"]`, `direct`.
   - Pre-check: `Text.hs` absent from `worldSourceRoots (worldInputsSources selected)`; `worldOriginalReferenceFor` present for `Tidepool.Data.Text`.
   - Receipt assertions (cold `0` and warm `1`):
     - `isNothing (worldCellSourceSelection cellInputs)` (`Text` **absent** from `worldCellSourceSelection` — no fabricated physical source receipt).
     - `("main", "Tidepool.Data.Text")` **present** in `exactImportEdgesFrom "Tidepool.QQ.Bash" cellInputs`, `exactImportEdgesFrom "Tidepool.Effects.Core" cellInputs`, `typeInterfaceOwnerSet cellInputs`, and `pprOriginalReferences`.
4. **Boundary (c) — Physical-parent / source-less-child closure (`"physical-parent-sourceless-child"` & `"physical-parent-sourceless-child-drift"`)**:
   - Setup (reusing `parcel` and `rootA </> "CanonicalPartialFacade.hs"` without extra producer compiles):
     - `parentChildParcel <- lexical [carriedLine, "import CanonicalPartialFacade (usePartial)"] parcel`
     - `omitted = omittedLibrary`, `extra = [("CanonicalPartialFacade.hs", facadeSourceBytes)]`, expression `"boundaryLiteral = (usePartial 1, [CanonicalPartialFacadeAgain.bash|$VAR `literal`|])"`.
     - Here `CanonicalPartialFacade` is a physical parent in `headerSourceRoots` whose imports (`CanonicalPartialConsumer`, `Tidepool.QQ.Bash`) are source-less children, exercising both `projectWorldImportBasis Nothing` (`qualifyWorldImportSources`) and `projectWorldImportBasis (Just actual)`.
   - Receipt assertions (cold `0` and warm `1`):
     - `selectedSourceOwnerSet cellInputs == Set.singleton ("main", "CanonicalPartialFacade")` (physical parent in `worldCellSourceSelection`; source-less parent and children absent).
     - `exactImportTargetSet cellInputs` and `typeInterfaceOwnerSet cellInputs` contain the carried/source-less closure.
   - Paired drift control (`"physical-parent-sourceless-child-drift"`): mutating `CanonicalPartialFacade.hs` in `extra` refuses with `BashInputSourceRefused "CanonicalPartialFacade"`.
5. **Boundary (d) — Paired refusals**:
   - Retain the 10 existing native/type/source-drift refusals (`missing-native-*`, `missing-type-*`, `fresh-quoter-command-text-interface-only`, `fresh-quoter-command-selected-text-drift`, `shadowed-source-*`).
   - Add `"implementation-only-type-entry-refused"`: verified `TPCWLEX2` declaration surface for `CanonicalPartialFacadeAgain` + fresh `FreshImplConsumer.hs` importing implementation-only `CanonicalPartial` -> refuses with `BashInputImplementationRefused "CanonicalPartial"`.
   - Add `"unrooted-sourceless-fresh-import-refused"`: `parcel` with `TPCWLEX2` declaring only `[directImport, "import FreshUnrootedImporter"]`, `omitted = ["Tidepool/Data/Text.hs"]`, and fresh `FreshUnrootedImporter.hs` importing `CanonicalPartialConsumer` (which is a selected `SourceOriginal` in `parcel` but outside the `lexicalRoots ∪ quoteRoots` closure) -> refuses with `BashInputMissingModuleRefused "CanonicalPartialConsumer"`.



---

## 3. Confirmation of the `RetainedCore` vs Historical Version Contract

Astra asked ([`wave-1-repair-response.md:149–170`](../astra/wave-1-repair-response.md)) whether validating wire syntax (`ReceiptSourceVersion::Original if query.version.is_none()` and `ReceiptSourceVersion::RetainedCore if query.version.is_some()`) on the **actual selected result** (`if let ResolvedSourceOwner::Selected(selected) = &resolved` at [`certified_products.rs:7205–7226`](../../../tidepool/toolchain/src/certified_products.rs)) while threading `demand: SourceDemandPolicy` into [`select_exact_source`](../../../tidepool/toolchain/src/certified_products.rs) (`certified_products.rs:7142–7195`) is the right contract, or whether an unmatched different-version query should instead prefer the current `RetainedCore` syntax error.

**Confirmed: `263e7e6da2`'s behavior is the exact right contract. Do not add a name-level `RetainedCore` precheck before version matching.**

1. **Haskell Issuer Contract (`CertifiedProducts.hs` / `retainedNativeVersions`)**:
   - On the wire, a current stage's `RetainedCore` module is an unversioned local HOME source (`query.version == None`), whereas an explicit historical `Source` edge carries `Some(historical_version)`.
2. **Why `263e7e6da2`'s Selected-Result Check Is Exact**:
   - When `query.version` is `None`: `select_exact_source` selects the current stage's `self.modules[&(unit, module)]`; if that current module is `Original`, line `7209` refuses with `"original source version is required"`.
   - When `query.version` is `Some(v)` and `v == selected.owner.module_version` on a current `RetainedCore` selection: `select_exact_source` returns `ResolvedSourceOwner::Selected(selected)`, and line `7216` refuses with `"retained source version must be derived"`.
   - When `query.version` is `Some(v_hist)` where `v_hist != selected.owner.module_version`: this is an explicit historical version query (Branch B of `ARGON-R4-01`).
     - If `v_hist` is authenticated in `prior_program_products` or `private_advertised`, `select_exact_source` returns that historical backing (`Prior` or `Advertised`), which retains its own origin.
     - If `v_hist` is not in `prior_program_products` or `private_advertised`, `select_exact_source` returns `Err(CertificationError::SourceOutsideCompilerSelection { owner, requested_version: v_hist, original_ordinal })` with the caller's demand ordinal (`Some(found.ordinal)` under `ExecutableGroupDemand`, `None` under `CertificateMetadataCheck`).
   - An unconditional name-level precheck on `self.modules[&(unit, module)]` would reject valid historical `Some(v_hist)` queries whenever the current stage happens to contain a same-named `RetainedCore` module, violating `ARGON-R4-01` and conflating wrong wire framing for the current selection with an unauthenticated historical version.

---

## 4. Verification of Joined and Worker Repairs

| Item | Commit / Checkout | Verdict | Notes |
|---|---|---|---|
| `ARGON-W1-05`, `ARGON-W1-06`, `ARGON-W1-01` fence | `909849fb1d` (joined) | **Closed** | `scripts/check-g3-contracts.py` uses `rglob("*.rs")`, multiline `normalize_signature_whitespace`, and enforces the 4-module `StageNativeInventory.Internal` importer fence (`190` unit tests passing). |
| `ARGON-W1-07`, `ASTRA-W1-13` | `263e7e6da2` (joined) | **Closed** | `target_original` deleted; `select_exact_source` threads `SourceDemandPolicy`; `ResolvedSourceOwner::authenticates` (`certified_products.rs:5794–5808`) restores `SourceGroupMap` validation for non-`CompletedPrior` origins while preserving the `CompletedPrior` nominal exception. |
| `ASTRA-W1-15` (recovery-history fixture custody) | `878cd0ff24` (joined from `74def66013`) | **Closed** | `publication_request_history.rs:544–568` compares `pre_recovery_publication.same_recorded_facts(&reopened[0])` and `!pre_recovery_publication.same_authenticated_selection(&reopened[0])` immediately across `restored(&context)`, proves `pre_recovery_publication` is refused with `"artifact inventory: acquired HOME binding has competing physical occurrences"` without mutating `context`, updates `live_publication` to `reopened[0]`, and asserts `stale_publication_refusals == recovered_publication_composes >= configured_cases` (257 generated histories / 872 paired stale refusals & recovered compositions). |

| `ARGON-W1-08` (atomic `begin_reentry`) | `c224c6de0a` (`runtime` worker) | **Closed (in worker branch)** | `CheckedTurnCompletion::begin_reentry` (`admission.rs:3326–3395`) locks `prefix.state` and `private.state`, validates predecessor/scope, and commits `CellPhase::Running` inside `with_sources_and_targets` + `proof.with_current` / `with_open_admissions`. Unlocked `validate_reentry` deleted; `source_retirement_contender_wins_before_reentry_without_consuming_hole` (`superseded_execution.rs:38–84`) passes. |
