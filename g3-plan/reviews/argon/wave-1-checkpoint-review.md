# Argon Wave-1 Joined Checkpoint & Worker Candidate Review (`0c7801373a`)

**Reviewer:** Argon
**Dispatch base:** `331c7ad23745662803a35000eacf1f0753d9cbdd`
**Joined checkpoint inspected:** `0c7801373a99d471afc3cb09630ad4cc9c3a7d49` (`/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`, including production/tooling `8df94d27a2`, checker `02b2a515a6`, lifecycle oracle `d55eaa61e3`, compiler oracle `e74fc92207`, and [Astra's Wave-1 backing review](../astra/wave-1-backing-review.md))
**Settled worker candidates inspected:**
- Compiler `1.1`: `c40c72f567826700ca7292b0493ebc07d3db3db4` (`/srv/swarm/checkouts/tidepool-g3-w1-compiler-20261026`)
- Runtime `2.1.1`: `fc3927659ca1fcbbe9a34dab510d32cf74d4c1e4` (`/srv/swarm/checkouts/tidepool-g3-w1-runtime-20261026`)
- Bash `1.3`: `37a4eb27d0a97670e03d811ddafcd16bd2c0b8e9` (`/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026`)

---

## 1. Summary Table (`ARGON-W1-05` – `ARGON-W1-12`)

| ID | Parcel / Candidate | Classification | Summary |
|---|---|---|---|
| `ARGON-W1-05` | Joined Rust `1.4` (`8df94d27a2`) | **Confirmed Defect (Joined Code)** | `receipt_source_owner_with_demand` (`certified_products.rs:7242`) passes `NominalMetadataOnly` instead of `demand` to `resolve_exact_source`, dropping `original_ordinal` on `SourceOutsideCompilerSelection` (`lines 7216–7217`, breaking `recovered_witness_receipts_validate_package_and_source_owners` at `line 20865`) and bypassing `RetainedCore` version rejection (`line 7252`) when `query.version` differs from `selected.owner.module_version`. |
| `ARGON-W1-06` | Joined Rust `1.4` (`8df94d27a2`) | **Confirmed Defect (Joined Tests) + Dead Helper** | Five existing tests outside the 2-test focused gate still assert `CertificationError::Mismatch("source module version")` on wrong-version `Source` queries instead of `SourceOutsideCompilerSelection { .. }`. Also, `CertifiedSourceSelection::target_original` (`certified_products.rs:6403–6449`) now has zero production callers. |
| `ARGON-W1-07` | Joined Checker `3.4` (`02b2a515a6`) | **Confirmed Defect (Joined Checker)** | `G3-C02` (`scripts/check-g3-contracts.py:41`) omits `OriginalProductRoots`; `HASKELL` (`line 25`) and `RUNTIME` (`line 27`) use single-level `*` globs instead of `**`; `G3-C03` (`line 51`) misses `Option<&PriorNativeProductReference<'_>>`. |
| `ARGON-W1-08` | Joined Checker `3.4` (`02b2a515a6`) | **Open Boundary / Next-Step Requirement** | Expand `G3-C02` for `StageNativeInventory/Internal.hs` across all declared `bridge/haskell/**/*.hs` globs (already staged by `//bridge/haskell:qualification_compiler_inputs` in `scripts/BUCK`) and add a `TIDEPOOL_SCRIPT_TEST_ROOT` snapshot test in `test_g3_contracts.py`. |
| `ARGON-W1-09` | Runtime `2.1.1` (`fc3927659c`) | **Confirmed Defect (Worker Candidate)** | `CheckedTurnCompletion::begin_reentry` (`admission.rs:3269–3282`) calls `validate_reentry` (`3303–3357`), which releases `with_open_sources` (`3343`) and drops `self.prefix.state.lock()` (`3357`) before `begin_reentry` re-locks `self.prefix.state` (`3275`) and sets `CellPhase::Running` (`3280`). Fold `validate_reentry` into `begin_reentry` under one `prefix.state -> private.state -> source` critical section. |
| `ARGON-W1-10` | Runtime `2.1.1` (`fc3927659c`) | **Open Boundary / Next-Step Requirement** | `finish_rooted_prepared` (`resident.rs:9932`) still passes `checked: None` for `ScopeRun`/`Green` callbacks. Subtask `2.1.2` (`CheckedItemBorrow` + `ChildBorrowKind`) and Tasks `2.2`/`2.3` must join before Runtime merges to production. |
| `ARGON-W1-11` | Bash `1.3` (`37a4eb27d0`) | **Confirmed Defect (Worker Candidate)** | In `readWorldImportBasis` (`GhcPipeline.hs:1470–1473`), `quoteRoots` short-circuits to `pure Nothing` whenever `ml_hs_file location` exists on disk. Because `quoteRoots` are implicit expansion dependencies (not in `ms_textual_imps`), disk presence bypasses `worldOriginalReferenceFor facts actual` (`line 1474`) and omits the root from `importBasis`. |
| `ARGON-W1-12` | Compiler `1.1` (`c40c72f567`) & Oracles (`3.1.1`, `3.2.1`) | **Verified Clean + Next-Step Alignment** | Astra's 4 backing refinements (`wave-1-backing-review.md`) are accepted. Supersede `c40c72f567`'s pre-decision `issuer-interface-proposal.md`, export read-only witness/group query accessors from `StageNativeInventory` so `3.1.1` never imports `.Internal`, and enforce Step 2 (`abort_owned_continuation`) before Step 4 (`settle_superseded_private_execution`) in `3.2.1`. |

---

## 2. Detailed Findings on Joined Checkpoint `0c7801373a`

### 2.1 Joined Rust Task 1.4 (`e562b212a7` + `8df94d27a2`)

- **Verified Clean**:
  - **Split-lookup deletion**: `prior_nominal_member`, `prior_program_product`, `prior_nominal_product`, `receipt_source_member`, `target_source_origin`, `target_prior_produced_group`, and `Option<PriorNativeProductReference>` are completely absent from `tidepool/toolchain/src/` (`G3-C03` reports 0 violations).
  - **`ResolvedTargetSource` single-backing invariant (`tidepool/toolchain/src/certified_products.rs:4990–5006, 6453–6493`; `native_availability.rs:148–199`)**: `ResolvedTargetSource` has private fields (`entry`, `ordinal`, `origin`) and is constructed only in `target_source_entry` from a single `resolved = self.receipt_source_owner_with_demand(...)` selection.
  - **No fallback on current-version permission refusal (`certified_products.rs:7186–7199, 5745–5767`)**: When `query.version.is_none_or(|version| version == &selected.owner.module_version)`, `resolve_exact_source` selects `ResolvedSourceOwner::Selected(selected)` and `require_demand` refuses unpermitted ordinals with `Err(CertificationError::OriginalAvailability)` without falling through to `prior_program_products` or `private_advertised`.

- **`ARGON-W1-05` — Confirmed Defect in `receipt_source_owner_with_demand` (`tidepool/toolchain/src/certified_products.rs:7216–7217, 7237–7262`)**:
  - **Source**:
    ```rust
    fn receipt_source_owner_with_demand(
        &self,
        query: SourceReceiptQuery<'_>,
        demand: SourceDemandPolicy,
    ) -> CertResult<ResolvedSourceOwner<'_>> {
        let resolved = self.resolve_exact_source(query, SourceDemandPolicy::NominalMetadataOnly)?;
        if let ResolvedSourceOwner::Selected(selected) = &resolved {
            match selected.version() {
                ReceiptSourceVersion::Original if query.version.is_none() => { ... }
                ReceiptSourceVersion::RetainedCore if query.version.is_some() => {
                    return Err(CertificationError::Mismatch(
                        "retained source version must be derived",
                    ));
                }
                _ => {}
            }
        }
        resolved.require_demand(query, demand)?;
        Ok(resolved)
    }
    ```
  - **Two consequences**:
    1. When `resolve_exact_source` returns `Err(CertificationError::SourceOutsideCompilerSelection { original_ordinal: (demand == SourceDemandPolicy::ExecutableGroupDemand).then_some(query.ordinal), .. })` (`lines 7210–7218`), `demand` inside `resolve_exact_source` is hardcoded to `NominalMetadataOnly` when called from `receipt_source_owner_with_demand` (`line 7242`). As a result, `resolve_receipt_owner_with_validation` (`line 8928`, which passes `SourceDemandPolicy::ExecutableGroupDemand`) now produces `original_ordinal: None` instead of `Some(query.ordinal)`. This breaks `certified_products::tests::recovered_witness_receipts_validate_package_and_source_owners` at `certified_products.rs:20848–20869` (which asserts `original_ordinal: Some(3)`).
    2. When `self.modules` holds a `RetainedCore` selection and `query.version` is `Some(v)` with `v != &selected.owner.module_version`, `resolve_exact_source` (`lines 7190–7194`) filters out `selected`, skips `ResolvedSourceOwner::Selected`, and returns `SourceOutsideCompilerSelection` instead of reaching line `7252` (`Err(CertificationError::Mismatch("retained source version must be derived"))`).
  - **Smallest owner-level repair**:
    Check `ReceiptSourceVersion::Original if query.version.is_none()` and `ReceiptSourceVersion::RetainedCore if query.version.is_some()` on `self.modules.get(&(query.unit.to_owned(), query.module.to_owned())).and_then(ReceiptSourceSelection::native)` at the start of `receipt_source_owner_with_demand`, then call `self.resolve_exact_source(query, demand)` with the caller's actual `demand`.

- **`ARGON-W1-06` — Confirmed Defect in 5 Unmigrated Test Callers + Dead Production Helper (`certified_products.rs`, `compiler_projection_properties.rs`, `checked_cell.rs`)**:
  - Under `ARGON-R4-01`, a versioned `Source` query whose version differs from the current selection's `module_version` and is absent from `prior_program_products` / `private_advertised` returns `Err(CertificationError::SourceOutsideCompilerSelection { .. })`. Commits `e562b212a7` + `8df94d27a2` updated `certified_products.rs:19854` and `stage_type_anchor_tests.rs:332`, but five other tests in `tidepool-toolchain` still assert `CertificationError::Mismatch("source module version")` on the same path:
    1. `tidepool/toolchain/src/certified_products.rs:24801–24810` (`receipt_owner_validation_distinguishes_retained_and_source_closure_failures`)
    2. `tidepool/toolchain/src/certified_products.rs:25285–25296` (`home_source_certificate_keeps_historical_owner_and_refuses_conflicting_metadata`)
    3. `tidepool/toolchain/src/certified_products.rs:34653–34656` (`stale_fresh` in `promoted_fresh_originals_preserve_exact_native_edges_across_interface_only_rewrites`)
    4. `tidepool/toolchain/src/artifact_inventory/compiler_projection_properties.rs:896–902`
    5. `tidepool/toolchain/src/checked_cell.rs:5092–5101` (`mutation == 0`)
  - Additionally, `CertifiedSourceSelection::target_original(&self, owner: &CachedHomeOwner)` (`certified_products.rs:6403–6449`) now has **zero production callers** (only 4 `#[cfg(test)]` callers at `certified_products.rs:28481`, `publication_request_history.rs:471`, `native_availability_tests.rs:3992`, and `stage_type_anchor_tests.rs:280`). Delete it (migrating the 4 test call sites) or gate it `#[cfg(test)]` so no production caller can reintroduce an uncoupled entry lookup.

---

### 2.2 Joined Task 3.4 Migration Contract Checker (`5f9cf399df` + `02b2a515a6`)

- **`ARGON-W1-07` — Confirmed Defects in `scripts/check-g3-contracts.py`**:
  1. **Missing `OriginalProductRoots` in `G3-C02` (`scripts/check-g3-contracts.py:41`, `scripts/tests/test_g3_contracts.py:76`)**:
     `task-3.4/TASK.md:32` and `wave-1-backing-review.md:34` forbid `StageNativeInventory[.Internal]` from importing `Tidepool.OriginalProductRoots`, but line `41` only checks `ExecutionProjection|PreparedRecovery|GhcPipeline|CertifiedProducts|CompilerProducts`. Add `OriginalProductRoots` to the regex and test tuple.
  2. **Single-level `*` globs in `HASKELL` and `RUNTIME` (`scripts/check-g3-contracts.py:25–27`)**:
     `HASKELL = ("bridge/haskell/src/Tidepool/*.hs", ...)` and `RUNTIME = ("tidepool/runtime/src/session/*.rs", ...)` use `*` instead of `**`, skipping nested submodules (`src/Tidepool/**/*.hs` such as `StageNativeInventory/Internal.hs`, `TypedSegment/Source.hs`, `HomeProducts/Internal.hs`, and `session/**/*.rs` such as `session/prepared/closed.rs`, `session/recovery_store/owner.rs`). Change both to `**/*.hs` and `**/*.rs`.
  3. **Borrowed reference inside `Option<...>` in `G3-C03` (`scripts/check-g3-contracts.py:51`)**:
     Allow an optional `&` and lifetime after `Option\s*<\s*` so `Option<&PriorNativeProductReference<'_>>` is also caught.

- **`ARGON-W1-08` — Next-Step Requirement for Expanded `StageNativeInventory.Internal` Fence**:
  - `//scripts:g3_contract_inputs` (`scripts/BUCK:4–13`) and `:script_test_resources` (`scripts/BUCK:84`) already stage `//bridge/haskell:qualification_compiler_inputs` (`bridge/haskell/BUCK:694–697`), which includes `src/**/*.hs`, `execution-schema/**/*.hs`, `app/**/*.hs`, `lib/**/*.hs`, `actors/**/*.hs`, `resume/src/**/*.hs`, and `test*/**/*.hs`.
  - When `StageNativeInventory/Internal.hs` is added in the next compiler checkpoint:
    1. Add `"bridge/haskell/src/Tidepool/StageNativeInventory/Internal.hs"` to `REQUIRED` and `G3-C02`'s upward-import rule.
    2. Enforce across all `bridge/haskell/**/*.hs` globs that only `StageNativeInventory.hs`, `GhcPipeline.hs`, `CompilerProducts.hs`, and `CertifiedProducts.hs` may import `Tidepool.StageNativeInventory.Internal`.
    3. Add a test in `scripts/tests/test_g3_contracts.py` against `TIDEPOOL_SCRIPT_TEST_ROOT` verifying the declared Haskell snapshot coverage and exercising forbidden importers across top-level source, nested source, and test/support paths alongside the 4 allowed issuers.

---

## 3. Detailed Findings on Settled Worker Candidates

### 3.1 Runtime `2.1.1` Candidate (`fc3927659c` in `/srv/swarm/checkouts/tidepool-g3-w1-runtime-20261026`)

- **Verified Clean**:
  - Atomic retirement grant sealing + source retirement under `prefix.state -> execution.state -> canonical source/target issuer locks -> source gate` (`admission.rs:2996–3036`, `source_admission.rs:881–941`).
  - Pre-consume validation and preservation of the unconsumed parked hole's affine `CheckedTurnCompletion` on refused returns (`resident.rs:10121–10151`, `superseded_execution.rs:808–863`).
  - Complete deletion of `accept_retired_return`, `resume_superseded_classified`, `resume_superseded_value`, `CheckedTurnCompletion::capture_return_owner`, and leaf-hole return-owner discovery.

- **`ARGON-W1-09` — Confirmed Defect: Split-lock window between `validate_reentry` and `begin_reentry` (`tidepool/runtime/src/session/admission.rs:3269–3282, 3303–3357`)**:
  - **Source**:
    In `fc3927659c`, `begin_reentry` (`line 3274`) is now the sole caller of `validate_reentry` (`line 3303`). However:
    1. `validate_reentry` locks `let state = self.prefix.state.lock()` (`line 3328`), calls `self.prefix.admission.with_open_sources(|| ())?` (`line 3343`, immediately releasing the source lock), calls `is_current_predecessor(...)` (`line 3345`, acquiring `private.state.lock()` *after* `prefix.state.lock()`), and **drops `state` (`self.prefix.state.lock()`) at line `3357`**.
    2. `begin_reentry` (`line 3275`) then **re-acquires `let mut state = self.prefix.state.lock()`** and mutates `state.phase = CellPhase::Running(Arc::clone(&self.running))` (`line 3280`) *outside* `with_open_sources` and after an unlocked gap between lines `3357` and `3275`.
  - **Consequence**:
    Because `RuntimeSourceFence::retire_with_checked_return` does not require `&mut PersistentSession` (and when retiring source `A` with `None` or a sibling execution `E1`'s return owner, does not lock `E0.prefix.state`), source `A` can retire immediately after `E0`'s `with_open_sources(|| ())` at line `3343` and `E0` still transitions `Parked -> Running` at line `3280`.
  - **Smallest owner-level repair**:
    Fold `validate_reentry` into `begin_reentry` (matching `RuntimeCheckedPrefix::start` at `admission.rs:2830–2942` and `reserve_checked_item` at `4398–4472`): acquire `let mut state = self.prefix.state.lock()` (Lock 1) and `let private_state = self.prefix.admission.private_execution().map(|p| p.state.lock())` (Lock 2) once, validate `is_current_predecessor_locked(..., private_state.as_deref())` and `scoped_inputs.validate_item(...)`, and transition `state.phase = CellPhase::Running(Arc::clone(&self.running))` **inside** the `if let Some(proof) = ... { ... } else { self.prefix.admission.with_open_sources(|| { ... }) }` critical section.

- **`ARGON-W1-10` — Open Boundary Before Runtime Merge**:
  - `finish_rooted_prepared` (`tidepool/runtime/src/session/resident.rs:9932`) still passes `checked: None` for `ScopeRun`/`Green` callbacks, so child continuations do not yet carry `HoleCheckedAuthority::BorrowedChild(CheckedItemBorrow)` (`Subtask 2.1.2`). Keep `fc3927659c` unmerged until `2.1.2` (`CheckedItemBorrow` + `ChildBorrowKind`), expression-proof filtering in `settle_superseded_private_execution` (`admission.rs:5427–5446`), and the actor lifecycle/cleanup slices (`2.2`, `2.3`) are joined.

---

### 3.2 Bash `1.3` Candidate (`37a4eb27d0` in `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026`)

- **Verified Clean**:
  - Single audited `bashQuoteRecipe` (`BashQuote.hs:78–86`), complete transitive `TYPE` closure via `readVerifiedExactIfaceClosureWithCheckedValuesReader` (`BashQuote.hs:129–155`), producer pruning retention (`GhcPipeline.hs:7278–7293`), unsupported-quote refusal before expansion-input authentication (`fcb5c2251e`), genuine `FixtureIntent::Published` issuance with disjoint packet work validation (`GenuineCandidate.hs:148–160`), and separated `tcg_dus` vs post-optimization `bashCommand1` dependency assertions (`c67621e51e`).

- **`ARGON-W1-11` — Confirmed Defect: Disk-source short-circuit on implicit `quoteRoots` in `readWorldImportBasis` (`bridge/haskell/src/Tidepool/GhcPipeline.hs:1470–1473`)**:
  - **Source**:
    ```haskell
    quoteRoots <- if not (moduleDemandHasBashQuotes parsed) then pure Set.empty else
      fmap Set.fromList $ fmap catMaybes $ forM (Set.toAscList bashQuoteRequiredOwners) $ \name -> do
        let actual = mkModule (homeUnitAsUnit (hsc_home_unit environment)) name
            key = (unitString (moduleUnit actual),moduleNameString name)
        found <- findImportedModule sourceEnvironment name NoPkgQual
        case found of
          Found location selected | selected == actual, isJust (ml_hs_file location) -> pure Nothing
          _ -> do
            unless (isJust (worldOriginalReferenceFor facts actual)) $ do
              ...
              throwIO WorldCellUnsupported
            pure (Just key)
    ```
  - **Mechanism & Consequence**:
    For `lexicalRoots` (`GhcPipeline.hs:1454–1462`), returning `Nothing` when `isJust (ml_hs_file location)` is only sound because a lexical import appears in the module's `ms_textual_imps` and is downswept from disk by `depanalSourceModules` (and `lexicalRoots` is also gated on `not authored, worldHasSelectedPrimary facts key`).
    By contrast, `quoteRoots` (`Tidepool.Command.Types`, `Tidepool.Data.Text`) are **implicit** compiler expansion dependencies that do **not** appear in `ms_textual_imps`. When `Tidepool/Command/Types.hs` or `Tidepool/Data/Text.hs` exists on disk in `sourceEnvironment` (for instance, in a workspace where `libraryRoot` is on disk, or in a negative test where `Tidepool.Command.Types` is degraded to `InterfaceOnly` in `facts` while `libraryRoot` remains on disk):
    1. When `Tidepool.Command.Types` is `InterfaceOnly` in `facts` (`worldOriginalReferenceFor facts actual == Nothing`), line `1472` sees `isJust (ml_hs_file location)` and returns `Nothing`, **bypassing** `unless (isJust (worldOriginalReferenceFor facts actual))` at line `1474`.
    2. When `Tidepool.Command.Types` is not transitively in `lexicalRoots` (e.g., `bash` was imported via a facade whose `ModIface` does not list `Tidepool.Command.Types`), returning `Nothing` at line `1472` omits `Tidepool.Command.Types` from `roots` and, because it is not in `ms_textual_imps`, `depanalSourceModules` never loads it from disk either — failing later in `resolveBashQuoteAuthority` (`"literal Bash lacks its loaded selected interface"`).
  - **Smallest owner-level repair**:
    In `quoteRoots` (`GhcPipeline.hs:1466–1481`), when `worldHasSelectedPrimary facts key` holds (or when `Tidepool.QQ.Bash` is resolved from carried `facts` rather than an authored local disk source), do not short-circuit `quoteRoots` to `Nothing` merely because `ml_hs_file location` exists on disk: require `isJust (worldOriginalReferenceFor facts actual)` and include `key` in `quoteRoots` (and if an uncarried local disk source is shadowing a carried recipe module, let `sources` qualification at lines `1487–1495` or `resolveShippedHomeModuleWithEvidence` refuse it).
  - **Remaining Task 1.3 items before merge**:
    - Key `bqaRetainedInterfaces` (`BashQuote.hs:74, 187, 200`) and `observationBashQuoteInterface` (`GhcPipeline.hs:5127`) by `ModuleOwnerKey` (`task-1.3/TASK.md:35–42`).
    - Add the remaining negative/positive controls in `RequestInputsTest.hs` (missing `Command`/`Text` `TYPE` proof, missing `Command`/`Text` native selection with and without `libraryRoot` on disk, shadowed `bash`/`Command`/`Text`, foreign quoter `[Foreign.bash|...|]`, direct `Tidepool.QQ.Bash` import, fresh-source cold/warm world) and run `exact bash metadata`.

---

### 3.3 Compiler `1.1` Preparatory Candidate (`c40c72f567`) & Joined Oracle Designs (`3.1.1` `e74fc92207`, `3.2.1` `d55eaa61e3`)

- **Verified Clean**:
  - Astra's 4 Wave-1 backing corrections in [`reviews/astra/wave-1-backing-review.md`](../astra/wave-1-backing-review.md) (`RecordedNativeInputOwner` on sealed `AdmittedHomeGroup` rows vs `Maybe Generation` on raw `projectedNativeInputRows`; moving `ReconciledOriginalProducts` and its pure reconciliation check below `OriginalProductRoots`; one exhaustive owner query over the sealed partition rather than caller fallback order; expanded `StageNativeInventory.Internal` importer fence across nested and test Haskell paths) are verified and accepted.
  - The preparatory code in `c40c72f567` (`ProjectionCacheOutcome`, `Generation` in `ExecutionSchema`, `projectedNativeInputRows`, and `CertifiedProducts.freshGroup`) cleanly matches Refinement #1.
  - Both joined oracle designs ([`3.1.1` `ORACLE-DESIGN.md`](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/ORACLE-DESIGN.md) and [`3.2.1` `model-design.md`](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/model-design.md)) are source-aligned with the accepted contracts.

- **`ARGON-W1-12` — Next-Step Alignment Notes**:
  1. **Supersede `c40c72f567`'s `issuer-interface-proposal.md` and update `build/native-targets.json`**:
     In `c40c72f567`, `g3-plan/epic-1-compiler-inventory/task-1.1-inventory-and-projection/issuer-interface-proposal.md` predates `0c7801373a` (it still states on line 49 that `CertifiedProducts` cannot import `Internal` and retains the rejected `groupBacking` parameter). Drop or replace that proposal note when continuing from `0c7801373a`, and run `python3 scripts/buck2-first-party.py --write` when integrating the Cabal module addition.
  2. **Public read-only witness/group query on `StageNativeInventory` for `3.1.1`**:
     Because `G3-C02` forbids `bridge/haskell/test*/**/*.hs` from importing `Tidepool.StageNativeInventory.Internal`, `Tidepool.StageNativeInventory` should export read-only query projections (never constructors) for sealed groups, certified witnesses, and the exhaustive owner query so `3.1.1` (`G3 compiler history`) can verify pre-adapter row fidelity and assert that `WorldOriginalInput` leaves are absent from staged HOME binder availability without importing `.Internal`.
  3. **Step 2 before Step 4 precondition in `3.2.1` (`model-design.md:58, 62`)**:
     Because a refused return after source retirement leaves the unconsumed hole in `CellPhase::Parked(running)` and `settle_superseded_private_execution` (`admission.rs:2574–2579, 5395–5402`) refuses while `CellPhase::Parked`, `3.2.1`'s `Terminal cleanup` model transition must require Step 2 (`abort_owned_continuation` -> `checked.fail()`) before Step 4 (`settle_superseded_private_execution`).
