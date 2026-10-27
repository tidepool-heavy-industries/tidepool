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

2. **Question 2 (Interface lifetime through compiler phases — `ARGON-W1-19`)**:
   - **Root cause of the `Declaration for lines` failure in `c1127d5215`**:
     In the diagnostic replay (`/srv/swarm/evidence/inanna/g3-wave1-20261026/bash/argon-w1-13-diagnostic-replay.log:9408–9415`), forcing `realIdUnfolding` of `Tidepool.Data.Text.lines` directly from `lookupHpt (hsc_HPT typedEnv) (mkModuleName "Tidepool.Data.Text")` (`details=234`) **succeeded** (`chars=127`), and immediately afterward `hscSimplify` of `Tidepool.Effects.Core` failed with:
     ```text
     typecheckIface
     Declaration for lines
     Unfolding of lines:
       lines ErrorWithoutFlag
               attempting to use module ‘main:Tidepool.Data.Text’ which is not loaded
     ```
     Why? Because `Tidepool.Effects.Core` (`Tidepool/Effects/Core.hs:962`: `let ls = lines src`) calls **`Tidepool.Prelude.lines`** ([`Prelude.hs:428–430`](../../../bridge/haskell/lib/Tidepool/Prelude.hs): `lines = T.lines`, `{-# INLINE lines #-}`), not `Tidepool.Data.Text.lines` directly!
     `Tidepool.Prelude` was compiled in `load'` right before `Tidepool.Effects.Core` (`line 9400`). When `Tidepool.Prelude` finished `T_HscPostTc` ([`GhcPipeline.hs:6640–6663`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs)), it saved `finalized` (carrying the eager `hscTidy` `ModDetails` in `finalizedHomeModInfo`) into `finalizedModulesRef` (`line 6470`) and returned `HscUpdate skinny` to GHC Make.
     Inside GHC Make (`hscIncrementalCompile`), `HscUpdate skinny` (and on warm runs, `UpToDate` in `loadCache`) calls `initModDetails phaseEnv skinny` (`initIfaceCheck (text "upsweep") phaseEnv (typecheckIface skinny)`) against **Make's internal upsweep `phaseEnv`** — whose `hsc_HPT` was pruned by Make to `loadGraph` and lacks `pvDownsweepExcludes` modules (`Tidepool.Data.Text`) because `beforeModule` only mutated the local `Session` `IORef` inside `T_Hsc`.
     When `Tidepool.Effects.Core` ran `beforeModule` (`GhcPipeline.hs:6456–6464`), `cpBeforeModule` restored `Tidepool.Data.Text` into `Tidepool.Effects.Core`'s `HscEnv`, **but `beforeModule` never restored `finalizedHomeModInfo` from `finalizedModulesRef` (or `selectedLoadHomes` on warm runs) into `hsc_HPT`**! Notice that `GhcPipeline.hs:6802–6825` already had a post-`load'` loop commented `-- Make can replace a successful source home with an interface-only details knot`, but only ran it *after* `load'` finished and skipped `selectedLoadHomes` (`restoreMemoHome` at `line 6793` kept `Just _ -> homes`).
   - **Owner repair**: One helper `restoreAuthoritativeLoadHomes` in `runCompileCycle` (`GhcPipeline.hs:6440–6465`, `6790–6825`) restores authoritative `HomeModInfo`s (`selectedLoadHomes`, `acceptedCandidates`, and `finalizedModulesRef`, preserving only Make's non-empty `hm_linkable`) in **both** `beforeModule` (before `selected` and `cpBeforeModule`) and at the post-`load'` barrier.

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
                    Just AdmittedPhysicalSource{} -> True
                    Just AdmittedSourcelessOriginal{} -> True
                    _ -> False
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

### 2.2 Question 2: Phase-Persistent `HomeModInfo` / `hm_details` Ownership (`ARGON-W1-19`)

#### Why `Tidepool.Effects.Core` Failed on `Declaration for lines` After `Tidepool.Data.Text.lines` Forced Cleanly
1. **`Tidepool.Data.Text`'s own `HomeModInfo` (`details=234`) is healthy**:
   `hydrateOriginalInterfaces` ([`ExactHydration.hs:1819–1853`](../../../bridge/haskell/src/Tidepool/ExactHydration.hs)) ties `knotted` with `withDetails` (which inserts all `pending` modules, including `Tidepool.Data.Text`, into `hsc_HPT knotted`). In the diagnostic replay (`argon-w1-13-diagnostic-replay.log:9408–9410`), `Tidepool.Effects.Core`'s `typedEnv` held `details=234` for `Tidepool.Data.Text`, and forcing `realIdUnfolding` of `Tidepool.Data.Text.lines` succeeded (`chars=127`).
2. **The failing `Declaration for lines` is `Tidepool.Prelude.lines`, whose `HomeModInfo` in `hsc_HPT` was replaced by GHC Make**:
   - `Tidepool.Prelude` ([`Prelude.hs:428–430`](../../../bridge/haskell/lib/Tidepool/Prelude.hs)) defines `lines = T.lines` with `{-# INLINE lines #-}`.
   - `Tidepool.Effects.Core` (`Tidepool/Effects/Core.hs:962`) imports `Tidepool.Prelude` and calls `lines src`.
   - During `load'` ([`GhcPipeline.hs:6762`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs)), `Tidepool.Prelude` compiles right before `Tidepool.Effects.Core`. In `T_HscPostTc` (`GhcPipeline.hs:6640–6663`), `hscTidy` produces an eager `ModDetails` (`pendingDetails pending`), `retainLoaded` stores `finalized` (with that eager `ModDetails` in `finalizedHomeModInfo`) into `finalizedModulesRef` (`line 6470`), and `T_HscPostTc` returns `HscUpdate skinny` to GHC Make.
   - Inside GHC Make (`hscIncrementalCompile`), receiving `HscUpdate skinny` (or on a warm run, seeing `UpToDate` in `loadCache` at `line 6739`) triggers `initModDetails phaseEnv skinny` (`initIfaceCheck (text "upsweep") phaseEnv (typecheckIface skinny)`). Make's `phaseEnv` is Make's internal upsweep environment: Make pruned its `hsc_HPT` to `loadGraph` (excluding `pvDownsweepExcludes` such as `Tidepool.Data.Text`), and `beforeModule` in `T_Hsc` (`line 6578`) only mutated a local `Session` `IORef`, never Make's `phaseEnv`.
   - When `Tidepool.Effects.Core` enters `T_Hsc` (`line 6564`), Make passes `phaseEnv` containing Make's interface-only `HomeModInfo` for `Tidepool.Prelude` (whose `hm_details` is closed over Make's un-restored `phaseEnv` lacking `Tidepool.Data.Text`).
   - `beforeModule` (`GhcPipeline.hs:6456–6464`) runs `cpBeforeModule` (`restoreWorldImportBasis`), which puts `Tidepool.Data.Text` into `Tidepool.Effects.Core`'s `HscEnv`, **but never replaces Make's interface-only `HomeModInfo` for `Tidepool.Prelude` in `hsc_HPT` with the authoritative `finalizedHomeModInfo` from `finalizedModulesRef` (or `selectedLoadHomes`)!**
   - Consequently, when `hscSimplify` on `Tidepool.Effects.Core` (`line 6638`) inlines `Tidepool.Prelude.lines`, forcing `Tidepool.Prelude`'s `hm_details` runs Make's `typecheckIface` thunk in Make's un-restored `phaseEnv`, where `main:Tidepool.Data.Text` is not loaded.

#### Why Existing Post-`load'` Restoration (`GhcPipeline.hs:6790–6825`) Missed This
- Lines `6802–6825` already noted `-- Make can replace a successful source home with an interface-only details knot`, but:
  1. It only ran **after** `load'` completed (`line 6805`), never inside `beforeModule` (`lines 6456–6464`) between modules in `load'`.
  2. At `lines 6793–6799`, `restoreMemoHome` did `case lookupHpt homes name of Just _ -> homes`, which **kept Make's poisoned `UpToDate -> initModDetails` knot** for every warm `validatedMemo` / `canonicalHomes` module in `loadGraph` instead of restoring `selectedLoadHomes`!
  3. Lines `6805–6825` were gated on `when (pvWorldOnly variant)`, even though non-World `ExactScope` / session runs also use `pvDownsweepExcludes`.

#### Exact Owner-Level Repair (`GhcPipeline.hs:6440–6465`, `6790–6825`)

In `runCompileCycle`, GHC Make (`load'`) may contribute `hm_linkable` when a backend phase runs, but must never replace the authoritative `hm_iface` / `hm_details` owned by `selectedLoadHomes` (`validatedMemo` + `canonicalHomes`), `acceptedCandidates` (in `certifiedEnv`), or `finalizedModulesRef`:

1. **Define one authoritative HPT restoration helper in `runCompileCycle` (`around GhcPipeline.hs:6450`)**:
   ```haskell
   let candidateHomes = Map.fromList
         [ (mi_module (hm_iface hmi), hmi)
         | name <- Map.keys acceptedCandidates
         , Just hmi <- [lookupHpt (hsc_HPT certifiedEnv) name] ]
       mergeAuthoritativeHome home homes =
         let name = moduleName (mi_module (hm_iface home))
             selected = case lookupHpt homes name of
               Just previous
                 | mi_module (hm_iface previous) == mi_module (hm_iface home)
                 , mi_hsc_src (hm_iface previous) == mi_hsc_src (hm_iface home)
                 , mi_iface_hash (mi_final_exts (hm_iface previous))
                     == mi_iface_hash (mi_final_exts (hm_iface home))
                 , let linkable = hm_linkable previous
                 , isJust (homeMod_bytecode linkable) || isJust (homeMod_object linkable) ->
                     home { hm_linkable = linkable }
               _ -> home
         in addToHpt homes name selected
       restoreAuthoritativeLoadHomes environment = do
         completed <- readIORef finalizedModulesRef
         let finalizedHomes = Map.fromList
               [ (mi_module (hm_iface home), home)
               | product' <- Map.elems completed
               , let home = finalizedHomeModInfo product' ]
             authoritative = Map.unions [finalizedHomes, selectedLoadHomes, candidateHomes]
         pure (hscUpdateHPT (\homes -> foldr mergeAuthoritativeHome homes (Map.elems authoritative)) environment)
   ```
2. **Call `restoreAuthoritativeLoadHomes` at the start of `beforeModule` (`GhcPipeline.hs:6456–6464`)**:
   ```haskell
   beforeModule summary = do
     completed <- liftIO (readIORef finalizedModulesRef)
     currentPhase <- getSession >>= liftIO . restoreAuthoritativeLoadHomes
     setSession currentPhase
     let selected owner = do
           product' <- Map.lookup (moduleName owner) completed <|> Map.lookup (moduleName owner) memoPhaseProducts
           home <- lookupHpt (hsc_HPT currentPhase) (moduleName owner)
           guard (mi_module (hm_iface home) == owner)
           pure (product',home)
     cpBeforeModule plan (ModulePhaseInputs selected selectedCanonicalInterfaces) summary
   ```
3. **Call `restoreAuthoritativeLoadHomes` at the post-`load'` barrier (`GhcPipeline.hs:6790–6825`)**:
   - Replace the buggy `restoreMemoHome` (`Just _ -> homes` at `lines 6793–6799`) with `restoreAuthoritativeLoadHomes`, while keeping the `when (pvWorldOnly variant)` invariant check on `finalizedModulesRef` (`lines 6805–6825`).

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
