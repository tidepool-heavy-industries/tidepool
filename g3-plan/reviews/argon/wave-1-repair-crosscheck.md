# Argon Wave-1 Repair Cross-Check & `ASTRA-W1-14` / `RetainedCore` Resolution

- **Integration Checkpoint Reviewed**: `9d3770b139` (`9d3770b139fb48b3c8151ff97bfe09745b07e5f4`, integrating `878cd0ff24`, `263e7e6da2`, and `909849fb1d` from dispatch base `331c7ad23745662803a35000eacf1f0753d9cbdd`)
- **Worker Checkouts Inspected**:
  - `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026` (`23ea5c1e3b`)
  - `/srv/swarm/checkouts/tidepool-g3-w1-rust-lookup-20261026` (`74def66013`, joined as `878cd0ff24`)
  - `/srv/swarm/checkouts/tidepool-g3-w1-runtime-20261026` (`c224c6de0a`)
- **Astra Handover Reviewed**: [`wave-1-repair-response.md`](../astra/wave-1-repair-response.md), [`wave-1-checkpoint.md`](../../wave-1-checkpoint.md)


---

## 1. Executive Summary

1. **Question 1 (`ASTRA-W1-14` — Fresh source module importing a selected `WorldOriginal` excluded from downsweep by `importBasis`)**:
   - **Owning admission/projection boundary**: [`projectWorldQualifiedSources`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`GhcPipeline.hs:1583–1642`) producing [`WorldQualifiedSourceImports`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`GhcPipeline.hs:1421–1427`) on [`WorldImportBasis`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`GhcPipeline.hs:1416–1417`), consumed by both [`worldQualifiedSourceGraph`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`GhcPipeline.hs:1644–1664`, `5851`) and [`restoreWorldImportBasis`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`GhcPipeline.hs:1680–1700`, `3273`, `3296`, `3310`).
   - **Why `fresh-quoter-command-selected-text` failed**:
     In [`readWorldImportBasis`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`GhcPipeline.hs:1515–1520`), `currentRoots` is computed **before** `depanalSourceModules` (`GhcPipeline.hs:5453`) from `moduleImportRequests parsed` (only the target cell's own direct header imports). In [`qualifyWorldImportSources`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`GhcPipeline.hs:1565–1581`), `validateCanonicalSourceInputs` (`line 1576`) already validates `sources = [("main", "Tidepool.Data.Text")]` against its `CanonicalInterfaceProof` (`isSourceOriginal (canonicalOrigin proof)`), producing `(validated, selectedKeys)` with `("main", "Tidepool.Data.Text") ∈ selectedKeys`. However, line `1579` immediately calls `projectWorldQualifiedSources entries lexical currentRoots validated selectedKeys` with `currentRoots = Set.empty` and discards `(validated, selectedKeys)`.
     Because `Tidepool.Data.Text` is in `worldImportEntries importBasis`, it is in `pvDownsweepExcludes` (`GhcPipeline.hs:3217`), so `depanalSourceModules` excludes `Tidepool.Data.Text` from `modGraphRaw`. When the downswept fresh source modules in `modGraphRaw` (`Tidepool.QQ.Bash`, `Tidepool.Command.Types`, `Tidepool.Data.Time`, `Tidepool.Aeson.Value`) import `Tidepool.Data.Text` in their `ms_textual_imps`, `WorldQualifiedSourceLexicalImports` is `Nothing`, leaving `Tidepool.Data.Text` out of **both**:
     1. `worldLexicalImportGraph` in `restoreWorldImportBasis` (`GhcPipeline.hs:1685`), so `installLexicalInterfaces` / `projectExactLexicalGraph` never creates the virtual `ModuleNode` (`ExactHydration.hs:2045`) or attaches the `sourceNodes` edges (`ExactHydration.hs:2024–2043`) needed by `exactHomeInstancesFor` (`CheckedCell.hs:280`, `ExactHydration.hs:1858–1879`), **and**
     2. `worldQualifiedSourceGraph` (`GhcPipeline.hs:1644`, `5851`), so `captureHeldWorldSourceSelection` (`GhcPipeline.hs:5852`, `10331`) never sees `Tidepool.Data.Text` in `demanded` and omits it from `SourceSelectedOriginals`.
   - **Smallest owner-level repair**: Section 2 below gives the exact 4-step repair in `GhcPipeline.hs` (`lines 1416–1700`).

2. **Question 2 (`RetainedCore` syntax check on the selected result vs an unmatched historical version query)**:
   - **Confirmed**: Validating `ReceiptSourceVersion::Original if query.version.is_none()` and `ReceiptSourceVersion::RetainedCore if query.version.is_some()` on the **selected result** (`if let ResolvedSourceOwner::Selected(selected) = &resolved` in [`receipt_source_owner_with_demand`](../../../tidepool/toolchain/src/certified_products.rs) at `certified_products.rs:7205–7226`) while threading `demand: SourceDemandPolicy` into [`select_exact_source`](../../../tidepool/toolchain/src/certified_products.rs) (`certified_products.rs:7142–7195`) is the **exact right contract**. Do **not** add an unconditional name-level precheck before version matching; see Section 3.

3. **Verification of Integrated and Worker Repairs (`9d3770b139`)**:
   - **Joined Rust Lookup (`263e7e6da2`) & `ASTRA-W1-13`**: Verified clean.
   - **Joined Rust Recovery-History Custody (`878cd0ff24`, from `74def66013`, `ASTRA-W1-15`)**: Verified clean (257 generated histories, 872 paired stale refusals and recovered compositions).
   - **Joined Checker (`909849fb1d`)**: Verified clean (`ARGON-W1-05`, `ARGON-W1-06`, and `ARGON-W1-01` fence closed; 27 checker cases / 190 unit assertions).
   - **Runtime Atomic Reentry (`c224c6de0a`)**: Verified clean (`ARGON-W1-08` closed); stays unmerged until Task 2.1 (`RunningCheckedItem` child-frame authority) and Task 2.3 (`RuntimeScopeDisposal`) join cleanly.


---

## 2. Resolution of `ASTRA-W1-14`: Fresh-Module Lexical Adjacency & Qualified Source Projection

### 2.1 Exact Source Trace

In [`GhcPipeline.hs`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs), World imports that enter [`readWorldImportBasis`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`lines 1437–1560`) via `roots = Set.union lexicalRoots quoteRoots` (`line 1488`) are placed in `entries` (`worldImportEntries importBasis`, `line 1562`) and excluded from GHC's fresh source downsweep via `pvDownsweepExcludes` (`line 3217`):

```haskell
, pvDownsweepExcludes=maybe [] (pure . mkModuleName . exactModule . worldCellOperandInterface) operand
    ++ [mkModuleName (exactModule (worldTypeEntryArtifact entry)) | entry <- worldImportEntries importBasis]
```

When an entry in `entries` is a `SourceOriginal` that also has an on-disk `.hs` file under `sourceEnvironment`:
1. [`readWorldImportBasis`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`lines 1493–1514`) checks `findImportedModule sourceEnvironment` and `ModuleInterfaceEvidence proof | isSourceOriginal (canonicalOrigin proof)` (`line 1499`) and records the module key in `sources`.
2. [`qualifyWorldImportSources`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`lines 1565–1581`) validates `sources` against their retained `CanonicalInterfaceProof`s and `PackageImportEvidence` via [`validateCanonicalSourceInputs`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`line 1576`), producing:
   - `validated :: ValidatedOriginalSources` (containing `validatedOriginalGraph`, `validatedOriginalEvidence`, `validatedOriginalSourceModules`, and `validatedOriginalInputs`), and
   - `selectedKeys :: Set.Set (String, String)`.
3. However, because `readWorldImportBasis` and `qualifyWorldImportSources` run at `lines 3098–3106` — **before** `depanalSourceModules (pvDownsweepExcludes variant)` (`line 5453`) has discovered the fresh source modules in `modGraphRaw` — `currentRoots` (`lines 1515–1519`) only inspects `moduleImportRequests parsed` (the target cell's own header imports):
   ```haskell
   let currentRoots = Set.fromList [(unitString (homeUnitId (hsc_home_unit environment)),moduleNameString name)
         | (name,raw,NotBoot) <- moduleImportRequests parsed
         , let qualifier = renameRawPkgQual (hsc_unit_env environment) name raw
         , qualifier == NoPkgQual || qualifier == ThisPkg (homeUnitId (hsc_home_unit environment))]
         `Set.intersection` Set.fromList sources
   ```
4. In `fresh-quoter-command-selected-text`:
   - The target cell's header only imports `Tidepool.QQ.Bash` (which is fresh on disk, not in `sources`), so `currentRoots = Set.empty`.
   - `qualifyWorldImportSources` (`line 1579`) calls `projectWorldQualifiedSources entries lexical currentRoots validated selectedKeys` with `requested = Set.empty`, which returns `Right Nothing` and discards `(validated, selectedKeys)`.
   - Later, in `runCompileCycle`, `depanalSourceModules` (`line 5453`) downsweeps `Tidepool.QQ.Bash` and its fresh source dependencies (`Tidepool.Command.Types`, `Tidepool.Data.Time`, `Tidepool.Aeson.Value`) into `modGraphRaw`. Those fresh modules have `import Tidepool.Data.Text` in their `ms_textual_imps`, and downsweep stops at `Tidepool.Data.Text` because `Tidepool.Data.Text` is in `pvDownsweepExcludes`.
   - Because `WorldQualifiedSourceLexicalImports` is `Nothing`:
     - **Consumer 1 (`restoreWorldImportBasis`, `GhcPipeline.hs:1680–1700`, called at `lines 3273, 3296, 3310`)**: `worldLexicalImportGraph lexical` is empty. Even after `1f2a6859d9` restored `hsc_HPT` when `null lexical`, `installLexicalInterfaces` / `projectExactLexicalGraph` (`ExactHydration.hs:1938–2046`) never ran with a `(artifact_Text, [])` row, so `hsc_mod_graph` has neither the virtual `ModuleNode` for `Tidepool.Data.Text` (`ExactHydration.hs:2045`) nor the `sourceNodes` edges (`ExactHydration.hs:2024–2043`) from `Tidepool.Data.Time` and `Tidepool.Aeson.Value` to `Tidepool.Data.Text`. When `typecheckNativeModuleWithDiagnostics` (`CheckedCell.hs:280`) calls `exactHomeInstancesFor` (`ExactHydration.hs:1858–1879`), `hptSomeThingsBelowUs` cannot reach `Tidepool.Data.Text`'s `instance Pack [Char]`.
     - **Consumer 2 (`worldQualifiedSourceGraph` -> `captureHeldWorldSourceSelection`, `GhcPipeline.hs:1644–1664`, `5851–5852`, `10317–10405`)**: `worldQualifiedSourceGraph imports modGraphRaw` (`line 5851`) does not append `Tidepool.Data.Text`'s `ModuleNode` from `validatedOriginalGraph` to `sourceGraph`. Consequently, `captureHeldWorldSourceSelection` (`line 10331`) sees `demanded = Set.empty` and omits `Tidepool.Data.Text` from `SourceSelectedOriginals` in the completed cell receipt (`WorldCellInputs` at `line 3366`).

### 2.2 Why `1f2a6859d9`'s `| null lexical` Shortcut in `restoreWorldImportBasis` Should Also Be Removed

In `1f2a6859d9`, `restoreWorldImportBasis` (`GhcPipeline.hs:1682–1684`) was changed to:
```haskell
restoreWorldImportBasis views observation previous checkedValues basis@(WorldImportBasis _ lexical) environment
  | null lexical = hydratedExactEnvironment <$> restoreHydratedInterfaceEnvironment previous environment
```
When `basis` has `entries` (`not (null (worldImportEntries basis))`) and `lexical` is empty, returning `hydratedExactEnvironment <$> restoreHydratedInterfaceEnvironment previous environment` directly **skips `installLexicalInterfaces` (`requireSourceObservation` and `projectExactLexicalGraph`'s `unadmittedHomeEdges` check at `ExactHydration.hs:1994–2019`)**.
If a fresh source module in `modGraphRaw` textually imported an unadmitted `TYPE`-only HPT entry while `lexical` happened to be empty, skipping `installLexicalInterfaces` would bypass `unadmittedHomeEdges`.
Instead, `restoreWorldImportBasis` should guard on `| null (worldImportEntries basis) = pure environment` and **always** run `installLexicalInterfaces` in the `otherwise` branch (even when `worldLexicalImportGraph` is `[]`).

### 2.3 Concrete Owner-Level Repair (`ARGON-W1-13`)

Every consumer of `WorldImportBasis`'s lexical/qualified-source projection already receives `modGraphRaw`:
- [`worldQualifiedSourceGraph`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`GhcPipeline.hs:1644`, called at `line 5851`) receives `actual :: ModuleGraph` (`modGraphRaw`).
- [`restoreWorldImportBasis`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`GhcPipeline.hs:1680`, called at `lines 3273, 3296, 3310`) receives `observation :: SourceGraphObservation` (`SourceGraphObservation modGraphRaw _`).

The repair stays entirely inside the existing `WorldImportBasis` / `projectWorldQualifiedSources` owner in [`GhcPipeline.hs`](../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) (`lines 1416–1700`):

1. **Retain the validated source qualification on `WorldImportBasis` (`GhcPipeline.hs:1416–1428`, `1565–1581`)**:
   - In `qualifyWorldImportSources`, `validateCanonicalSourceInputs` (`line 1576`) already validates `sources` against their `ModuleInterfaceEvidence proof` (`isSourceOriginal (canonicalOrigin proof)`), producing `(validated :: ValidatedOriginalSources, selectedKeys :: Set.Set (String, String))`.
   - Keep the early check `projectWorldQualifiedSources entries lexical roots validated selectedKeys` on `roots` (`currentRoots`), and retain `Maybe (Set.Set (String, String), ValidatedOriginalSources, Set.Set (String, String))` (`Just (roots, validated, selectedKeys)`) on `WorldImportBasis`.
2. **Project qualified sources for a concrete `ModuleGraph` (`worldImportBasisLexicalFor`)**:
   - Define a single helper on `WorldImportBasis`:
     ```haskell
     worldImportBasisLexicalFor :: ModuleGraph -> WorldImportBasis -> Either String [WorldLexicalImport]
     ```
     When `WorldImportBasis` holds `Just (roots, validated, selectedKeys)`, compute the local home textual imports of the regular source summaries in `actualGraph`:
     ```haskell
     let graphRoots = Set.fromList
           [ (unitString (moduleUnit (ms_mod summary)), moduleNameString (unLoc name))
           | ModuleNode _ summary <- mgModSummaries' actualGraph
           , ms_hsc_src summary == HsSrcFile
           , isJust (ml_hs_file (ms_location summary))
           , (qualifier, name) <- ms_textual_imps summary
           , case qualifier of
               NoPkgQual -> True
               ThisPkg unit -> unit == toUnitId (moduleUnit (ms_mod summary))
               OtherPkg _ -> False
           ]
     ```
     and call `projectWorldQualifiedSources entries baseLexical (roots `Set.union` graphRoots) validated selectedKeys` to append `maybe [] (pure . WorldQualifiedSourceLexicalImports) qualified` to `baseLexical`.
3. **Consume `worldImportBasisLexicalFor` in `worldQualifiedSourceGraph` (`GhcPipeline.hs:1644–1664`)**:
   - In `worldQualifiedSourceGraph basis actual`, obtain `lexical <- either (throwIO . WorldInputsFailure WorldInputsCorrupt) pure (worldImportBasisLexicalFor actual basis)`.
   - Now `worldQualifiedSourceGraph imports modGraphRaw` (`line 5851`) revalidates `evidence` and appends `Tidepool.Data.Text`'s `ModuleNode` to `sourceGraph`, so `captureHeldWorldSourceSelection` (`line 5852`) sees `("main", "Tidepool.Data.Text")` in `demanded`, validates its incoming import resolutions from `modGraphRaw` (`lines 10365–10376`), and records `Tidepool.Data.Text` in `SourceSelectedOriginals`.
4. **Consume `worldImportBasisLexicalFor` and always run `installLexicalInterfaces` in `restoreWorldImportBasis` (`GhcPipeline.hs:1680–1700`)**:
   - Guard with `| null (worldImportEntries basis) = pure environment`.
   - In the `| otherwise` branch, extract `SourceGraphObservation observedGraph _ = observation`, compute `lexical <- either (throwIO . WorldInputsFailure WorldInputsCorrupt) pure (worldImportBasisLexicalFor observedGraph basis)`, and **always** call `installLexicalInterfaces` with `graph = worldLexicalImportGraph lexical` (removing `1f2a6859d9`'s `| null lexical` bypass).

### 2.4 Why This Preserves All Three Required Invariants

- **Fresh source modules (`Time`, `Aeson.Value`, `Command.Types`, `Bash`) see `Tidepool.Data.Text` instances**:
  Their `ms_textual_imps` place `("main", "Tidepool.Data.Text")` in `graphRoots ∩ selectedKeys`, so `projectWorldQualifiedSources` emits `(artifact_Text, [])` into `worldLexicalImportGraph`, and `installLexicalInterfaces` / `projectExactLexicalGraph` attaches the virtual `ModuleNode` and `sourceNodes` edges before `exactHomeInstancesFor` runs.
- **Unrelated `TYPE` closure entries never leak instances**:
  An entry in `entries` (even if in `selectedKeys`) that is not textually imported by any module in `modGraphRaw` (nor reachable in `visit` from an imported root) is not in `(roots ∪ graphRoots) ∩ selectedKeys`, so `projectWorldQualifiedSources` never visits it and `worldLexicalImportGraph` never includes it. If a fresh module attempts to textually import a source-less or non-`SourceOriginal` `TYPE` entry in `hsc_HPT`, `installLexicalInterfaces` -> `projectExactLexicalGraph` -> `unadmittedHomeEdges` (`ExactHydration.hs:1994–2019`) refuses with `"source graph imports unadmitted home implementation"`.
- **Missing/crossed `Original` proofs or changed sources still fail closed**:
  `quoteRoots` (`GhcPipeline.hs:1480`) still refuses missing `worldOriginalReferenceFor` with `WorldCellUnsupported`; `projectWorldQualifiedSources` (`lines 1600–1602`) still requires `ModuleInterfaceEvidence proof | isSourceOriginal (canonicalOrigin proof)`; and `validateCanonicalSourceInputs` (`line 1576` and `line 10357`) still refuses drifted on-disk sources with `OriginalSourceBytesChanged` -> `WorldCellUnavailable`.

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
