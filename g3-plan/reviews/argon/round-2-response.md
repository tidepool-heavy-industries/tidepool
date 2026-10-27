# Argon round-2 review and contract resolutions

Status: design review and contract resolution against `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec` (working plan tree `b3c3fb8ffaaa5700d0460da673ca0a9579fd4d51`) and paused worker checkouts.
Owning tasks updated directly in `epic-1-compiler-inventory/`, `epic-2-private-execution-lifecycle/`, and `epic-3-verification-and-qualification/`.

---

## Part 1 — Resolution of `R2-01` through `R2-09`

### `R2-01` — Neutral fact vs. payload split in `Tidepool.StageNativeInventory` (`Epic 1`, `Task 1.1`, `Task 1.2`)

- **Status**: **Agreed with two mandatory invariants added to Tasks 1.1 and 1.2.**
- **Source trace**:
  - `bridge/haskell/src/Tidepool/ExecutionProjection.hs:338-363` defines `PreparedModuleProducts`; `OriginalProductRoots.hs:145-245` sits below `ExecutionProjection` and performs demand closure (`requiredOriginalExternalDemandForSeeds`).
  - Paused WIP (`tidepool-g2-marker-census-20261026`, `GhcPipeline.hs:7068, 7718` and `ExecutionProjection.hs:255-340`): omitted `CurrentHomeGroup` and `RecoveredHomeGroup` from `StageNativeInventory`, left `requiredOriginalExternalDemandForSeeds` taking 4 separate payload maps (`originalProducts`, `candidates`, `exactOriginals`, `retainedGenerations`) to classify binder standing, pre-classified `sourceOrder` modules as `RecoverableHomeModule` vs. `CurrentHomeModule` before lowering/recovery ran, and computed `availableNativeInventory` twice.
- **Owner-level resolution**:
  1. **Demand-complete neutral group facts**: Every `AdmittedNativeGroup` in `StageNativeInventory` carries its own `groupKey :: NativeGroupKey` (`groupUnit`, `groupModule`, `groupVersion`, `groupOrdinal`), `groupOrigin :: NativeGroupOrigin` (`CurrentHomeGroup | RecoveredHomeGroup | AcceptedCandidateGroup | ExactScopeOriginalGroup | PriorStageOriginalGroup`), `groupBinders :: Set SymbolIdentity`, `groupExternalDemand :: Set SymbolIdentity`, and `groupPackageDemand :: Map SymbolIdentity String`. Consequently, `resolveStageNativeDemand` in `StageNativeInventory` (replacing the 4-map classifier in `OriginalProductRoots.hs:145-245` / `ExecutionProjection.hs:255-340`) computes external World and package demand purely from `StageNativeInventory` without inspecting `PreparedModuleProducts` payloads.
  2. **Payload-to-inventory bijection**: `PreparedModuleProducts` maps in `ExecutionProjection` / `CompilerProducts` are payload stores for CBOR/artifact emission only. `sealStageNativeInventory` enforces a 1-to-1 bijection between admitted HOME groups and payload entries, and is called once after `recoverStageOriginalProducts` and `admitCurrentOriginalProducts` complete.

### `R2-02` — Actual deletion names at `c07fc9f467` (`Task 1.2`, `Task 2.1`)

- **Status**: **Agreed.**
- **Source trace**: `CompilerProducts.hs:707-719` (`CurrentOriginalInventory` and its `currentOriginal*` fields), `GhcPipeline.hs:427-437` (`completionExternalOriginals`, `completionExternalOriginalBindings`), `tidepool/runtime/src/session/admission.rs:2945-2950` (`RuntimeCheckedReturnOwner.hole: String`).
- **Resolution**: Tasks 1.2 and 2.1 retain the exact `c07fc9f467` symbol names in primary deletion gates while also banning branch-local aliases (`OriginalBindingSelection`, `pmciExternal*`, `prior_nominal_product`).

### `R2-03` — Exact-session cleanup authority vs. `public_scope` restoration (`Epic 2`, `Task 2.2`, `Task 2.3`)

- **Status**: **Resolved in favor of Astra's `CleanupOnly` contract; exact runtime/actor mechanism specified in Task 2.2.**
- **Source trace**:
  - `exomonad/actor/src/resident_workbench.rs:9189-9200` (`ResidentMachineAccess::with_machine`) unconditionally calls `session.set_actor_execution(context.run_context(), ...)` (`tidepool/runtime/src/session/resident.rs:5692-5699` -> `set_run_context` at `4178-4191`), which both requires `scope_tree().is_live(context.lexical_scope)` (failing with `DeadScope(private_scope)` after retirement) and installs active execution authority.
  - Restoring `public_scope` onto `ActorSessionContext` (`ActorSessionContext::restore_lexical_scope` at `resident_workbench.rs:5363`) was a workaround for `with_machine`'s unconditional `set_actor_execution` call, and leaves any surviving context clone able to pass `with_machine`.
- **Owner-level replacement**:
  1. **Runtime (`tidepool/runtime/src/session/mod.rs:634-648`, `admission.rs`, `resident.rs`)**: Expose the existing `OwnerStamp` (`owner: Arc<RuntimeAdmissionOwner>, epoch: u64`) via `RuntimeLexicalScopeLease::owner_stamp(&self) -> OwnerStamp` and `PrivateExecutionAdmission::owner_stamp(&self) -> OwnerStamp`. Add `ResidentSession::with_cleanup_owner(session_id, &OwnerStamp, f)` yielding `ResidentSessionCleanup<'_, H, O>`, which validates `has_lib()`, `session_id`, and `stamp.matches(self.state.admission_owner())` **without** calling `set_actor_execution` / `set_run_context`, and invokes `self.settle_dropped_custody()` before and after `f` (and at the end of `ResidentSession::abort` at `resident.rs:10090`).
  2. **Restricted `ResidentSessionCleanup` surface**: Exposes **only** `abort_continuation`, `retire_private_host_binding_lease`, `settle_superseded_private_execution`, `retire_scope`, and `reap_dropped_custody`. It cannot compile, mount values, set actor execution, or run code.
  3. **Actor (`exomonad/actor/src/resident_workbench.rs`)**:
     - `with_active_execution` (and the task-local gate inside `with_machine_wait_mode` when an owned cell lifecycle is bound) checks `ExecutionLifecycle` inside the checkout closure before `set_actor_execution`: requires `PrivateExecutionAuthority::Active(active)`, `owner_stamp.matches(...)`, and when `active.private` exists, requires `context.placement.lexical_scope == active.private.private_scope` (or active `callback_scope`), rejecting any stale/cloned `public_scope` or post-`Active` context.
     - `with_execution_cleanup` takes `&Arc<ExecutionLifecycle>` (in `CleanupOnly`), never takes `&ActorSessionContext`, never calls `set_actor_execution`, and enters `session.with_cleanup_owner(...)`.
     - Delete `ActorSessionContext::restore_lexical_scope` (`resident_workbench.rs:5363`) outright.

### `R2-04` — Atomic retirement proof publication, lock hierarchy, and `CheckedItemBorrow` for `ScopeRun`/`Green` (`Task 2.1`)

- **Status**: **Resolved; exact 3-lock hierarchy and `HoleCheckedAuthority::BorrowedChild` added to Task 2.1.**
- **Source trace**:
  - In `tidepool/runtime/src/session/`, the established lock hierarchy is:
    1. `RuntimeCheckedPrefix.state` (`Mutex<CheckedPrefixState>`)
    2. `PrivateExecutionAdmission.state` (`Mutex<PrivateExecutionState>`)
    3. `RuntimeAdmissionOwner.source_issuance`
    4. `RuntimeAdmissionOwner.lexical_leases`
    5. `RuntimeSourceAdmission.0.state` (`Mutex<SourceAdmissionState>` — leaf lock; verified across `source_admission.rs:424-953` and `admission.rs:1469-1474, 3076-3089, 5212`).
  - Paused WIP (`tidepool-g3-compiler-access-20261024`, `source_admission.rs:888-899` and `admission.rs:1412-1436`) broke atomicity by calling `self.settle(...)` (committing `SourceAdmissionPhase::Retired` and dropping Lock 5) *before* checking if `selected` was alive/unsealed, and in `capture_checked_return_owner` dropped `self.state.lock()` before locking `prefix.state` and checked `state.running()` instead of `CellPhase::Parked(running)`.
- **Owner-level replacement**:
  1. **`PrivateExecutionAdmission::capture_checked_return_owner`**: Clone `prefix: Arc<RuntimeCheckedPrefix>` from `PrivateAuthoredProgram::Active` under `self.state.lock()`, drop `self.state`, then acquire `prefix_guard = prefix.state.lock()` (Lock 1) followed by `private_guard = self.state.lock()` (Lock 2). Re-verify under both locks that `private_guard.phase == PrivateExecutionPhase::Open`, `final_intent.get().is_none()`, `PrivateAuthoredProgram::Active` still points to `prefix`, and `prefix_guard.phase` is `CellPhase::Parked(running)` with `running.retirement.get().is_none()`.
  2. **`RuntimeSourceFence::retire_with_checked_return`**: When `Some(selected)` is supplied, upgrade `prefix`, `execution`, and `running`, acquire `prefix_guard = prefix.state.lock()` (Lock 1), then `private_guard = execution.state.lock()` (Lock 2), validate `Open`, `Active`, `CellPhase::Parked(active_running)` (`Arc::ptr_eq`), and `running.retirement.get().is_none()`, and **while holding Locks 1 and 2**, acquire `gate_guard = self.owner.0.state.lock()` (Lock 5), validate `SourceAdmissionPhase::Fenced { attempt: self.attempt }`, `unconfirmed == 0`, `claims == 0`, transition `gate_guard.phase = SourceAdmissionPhase::Retired { successor }`, and call `running.retirement.set(proof.clone())` inside the **same critical section** before releasing Locks 5, 2, 1. If any validation fails, return `Err((self, err))` with neither `gate_guard.phase` nor `running.retirement` mutated.
  3. **Child frame reentry (`ScopeRun` / `Green`)**: Replace `HoleSeed.checked: Option<Arc<CheckedTurnCompletion>>` (`resident.rs:2755`) with `enum HoleCheckedAuthority { None, Root(Arc<CheckedTurnCompletion>), BorrowedChild(CheckedItemBorrow) }`. When `finish_rooted_prepared` (`resident.rs:9916-9955`) suspends a child frame (`checked == None`) under `EvalScope::Private { execution, .. }`, attach `HoleCheckedAuthority::BorrowedChild(execution.active_parked_item_borrow()?)`. On `reenter_with_observation` (`resident.rs:10171-10197`), `BorrowedChild(borrow)` validates `borrow.validate_reentry(&self.state, scope)` (requiring the root item to be in `CellPhase::Parked(active)` with matching retirement proof or open sources) **before** `reenter_frame` consumes the child hole, without duplicating the affine `CheckedTurnCompletion`.

### `R2-05` — Producer-to-selected-World handoff for literal `[bash|...|]` (`Task 1.3`)

- **Status**: **Resolved; complete 3-stage trace (Producer -> Rust Scope Selection -> Consumer) added to Task 1.3.**
- **Source trace**:
  1. **Producer (`OptimizeCoreReachable` in `GhcPipeline.hs:7238-7290`)**: Currently `moduleFactReferences` only scans Core binders (`freeIdsOfBinds`) and omits `mi_exports` home re-exports (`CanonicalPartialFacade -> Tidepool.QQ.Bash`) and audited quoter dependencies (`Tidepool.QQ.Bash -> Tidepool.Command.Types, Tidepool.Data.Text`). When `retainedCommand` is deleted from `CanonicalPartialFacade.hs`, `rootA` prunes `Tidepool.Command.Types` and `Tidepool.Data.Text` and never emits their `Original` recovery products.
  2. **Rust Scope Selection (Production `planned.rs:23-42` vs. Test Packet Adapter `fixture_packets.rs:218-383`)**:
     - In **production** (`authored_support_context` in `tidepool/toolchain/src/declaration_join/planned.rs:29-35`, `RetainedValueSourceSurface` in `declaration_context.rs:783-867`, `world_stage_fragment` in `artifact_inventory/compiler_projection.rs:5797-5824`), Rust **already** closes `original_owners` over `source_imports` (`CanonicalPartialFacade -> Tidepool.QQ.Bash -> Tidepool.Command.Types, Tidepool.Data.Text`) before calling `support.source_support(&owners)`, which retains `CompilerInputRole::ReusableOriginal` (`WorldOriginal` in `worldInputsPrimary`) for `Tidepool.Command.Types` and `Tidepool.Data.Text` whenever the producer emits their `Original` recovery products.
     - In **test packet construction** (`writeGenuineExecutionScopeWithContext` in `RequestInputsTest.hs:2612` -> `admit_fixture_scope` in `tidepool/toolchain/src/module_candidates/fixture_packets.rs:244-322`), `lexical_roots` closes over `fixture_source_imports(certified)` (admitting `Tidepool.QQ.Bash`, `Tidepool.Command.Types`, and `Tidepool.Data.Text` as `InterfaceOnly`), whereas `native_owners` (`lines 272-322`) does **not** close `native_owners` over `fixture_source_imports(certified)` before calling `support.source_support(&requested)` (`line 313`), which demotes every module not in `requested` to `InterfaceOnly` (`compiler_projection.rs:6565-6571`). That is why removing `bashOwners` from `RequestInputsTest.hs:2612` demoted `Tidepool.Command.Types` and `Tidepool.Data.Text` to `InterfaceOnly` in the fixture packet!
  3. **Consumer (`readWorldImportBasis` in `GhcPipeline.hs:1442-1474`)**: `worldOriginalDependencyClosure` only walks STG `worldOriginalDependencies` (`CanonicalPartialFacadeAgain -> CanonicalPartialFacade`), which does not traverse the `WorldSource` quoter module `Tidepool.QQ.Bash` re-exported by `CanonicalPartialFacade`.
- **Owner-level replacement**:
  1. **Producer (`GhcPipeline.hs:7238-7290`)**: Include admitted home re-export owners from `mi_exports` in `moduleFactReferences`, and when `Tidepool.QQ.Bash` is authenticated via `resolveBashQuoteAuthority`, include `bashQuoteRequiredOwners` (`Tidepool.Command.Types`, `Tidepool.Data.Text`) in `referencesByMod` so `rootA` emits their `Original` recovery products without `retainedCommand`.
  2. **Fixture / Scope Selection (`tidepool/toolchain/src/module_candidates/fixture_packets.rs:272-322` and `RequestInputsTest.hs:2612`)**: Align `admit_fixture_scope`'s `native_owners` closure with production `authored_support_context` (`planned.rs:29-35`) by closing `native_owners` over `fixture_source_imports(certified)` for modules with compiled `recovery_products` (while keeping explicit `InterfaceOnly` test overrides for modules in `lexical_roots \ native_owners` when testing refusal), and delete `bashOwners` from `RequestInputsTest.hs:2612`.
  3. **Consumer (`GhcPipeline.hs:1442-1474`)**: When `moduleDemandHasBashQuotes parsed` is `True` and no local source file shadows a required owner, require `worldOriginalReferenceFor facts dep == Just ref` for each `dep` in `bashQuoteRequiredOwners` (refusing if `Nothing` / `InterfaceOnly`) and include those owners in `requiredOriginalOwners` (`basisOriginalInputs`) and `roots` for `readWorldTypeInputs`.

### `R2-06` — Coupled Rust prior-product lookup (`Task 1.4`)

- **Status**: **Agreed, with `ARGON-R3-01` (`ResolvedSourceOwner<'a>`) added to close the remaining double-lookup in `exact_source_owner_with_demand`.**
- **Details**: See `ARGON-R3-01` below.

### `R2-07` — Affine `ExecutionLifecycleGuard` and cleanup sequence (`Task 2.3`)

- **Status**: **Agreed, with `ARGON-R3-02`, `ARGON-R3-03`, and `ARGON-R3-04` added to Task 2.3 so cleanup ordering and lease reaping succeed on the first checkout.**
- **Details**: See `ARGON-R3-02`..`ARGON-R3-04` below.

### `R2-08` — Existing failure transition and publication emptiness (`Task 2.1`, `Task 2.2`)

- **Status**: **Agreed, with `ARGON-R3-05` added to filter `CheckedItemKind::Expression` out of `completed_values` in `settle_superseded_private_execution` and delete `publication_empty`.**
- **Details**: See `ARGON-R3-05` below.

### `R2-09` — Test boundary and two-stage Haskell + Rust verification (`Task 3.1`)

- **Status**: **Agreed.** Task 3.1 pairs the in-process Haskell `G3 compiler history` Tasty group with the Rust certified-product linker tests in `tidepool-toolchain`.

---

## Part 2 — New Source-Backed Findings (`ARGON-R3-01` through `ARGON-R3-07`)

### `ARGON-R3-01` — `exact_source_owner_with_demand` discards `SelectedPriorProduct` and forces a second lookup (`Task 1.4`)

- **Source**: `tidepool/toolchain/src/certified_products.rs:5093-5104, 6428-6490, 7315-7385, 9045-9072, 9153-9168`.
- **Defect**: All four callers of `select_prior_product` (`available_source_dependency`, `target_source_group`, `resolve_receipt_owner_with_validation`, `authenticate_source_receipt_metadata`) first call `nominal_source_owner` / `receipt_source_nominal_member` / `receipt_source_owner_with_demand` -> `exact_source_owner_with_demand` (`7315-7385`). At line `7341`, `exact_source_owner_with_demand` calls `self.select_prior_product(...)`, verifies `Some(_)`, and **discards the `SelectedPriorProduct` to return a bare `&CachedHomeOwner`**—forcing the caller to call `select_prior_product` a second time on the next line.
- **Required repair in Task 1.4**: Have `exact_source_owner_with_demand`, `receipt_source_owner_with_demand`, `receipt_source_nominal_member`, and `nominal_source_owner` return `ResolvedSourceOwner<'a> { owner: &'a CachedHomeOwner, prior: Option<SelectedPriorProduct<'a>> }` (and expose `SelectedPriorProduct::index(&self) -> usize` for `HomeMembership::PriorProgram { product_index }` at `certified_products.rs:505`), eliminating the second lookup across all four callers.

### `ARGON-R3-02` — Distinguish cell-level `ExecutionLifecycleGuard` from non-cell `ParkedHoleAbortGuard` callers and retire host binding leases before `settle_superseded_private_execution` (`Task 2.3`)

- **Source**: `exomonad/actor/src/resident_workbench.rs:5394, 9508-9531, 10013-10030, 12799-12857`; `tidepool/runtime/src/session/admission.rs:5191-5268`.
- **Defects**:
  1. `OwnedExecution.cleanup` (`owned_workbench.rs:408, 1066`) is only 1 of 6 `ParkedHoleAbortGuard` construction sites. Two scoped sub-operation helpers (`with_exact_continuation_cleanup` at `9508-9531` and `compile_and_install_tools` at `10013-10030`) never call `disarm()` on normal return because dropping an empty `ParkedHoleAbortGuard` was a no-op; and `handoff_actor_continuation` (`12799-12857`) owns a handed-off actor continuation across turns. If those sites construct `ExecutionLifecycleGuard`, normal sub-operation return triggers terminal cell cleanup.
  2. `settle_superseded_private_execution` (`admission.rs:5206, 5244`) refuses if `CellPhase` is still `Parked` (`!checked.can_abort_after_source_retirement()`) or if `!state.pending_hosts.is_empty()`.
- **Required repair in Task 2.3**:
  1. `ExecutionLifecycleGuard` is constructed **exclusively** for the cell execution (`OwnedExecution` -> `OwnedWorkbenchTask` -> `OwnedWorkbenchCompletion`). Scoped sub-operations register holes directly into the active `ExecutionLifecycle` (or use a hole-only `ActorContinuationCustodyGuard` for `handoff_actor_continuation`).
  2. In `ExecutionLifecycle`'s cleanup sequence, abort parked continuations (Step 2) **and** retire any unaccepted `PrivateHostBindingLease` (`HostInputRetirement` at `resident_workbench.rs:5394`) via `cleanup_session.retire_private_host_binding_lease(&mut lease)` (Step 2b) **before** calling `settle_superseded_private_execution` (Step 4).

### `ARGON-R3-03` — Duplicate `Arc<RuntimeLexicalScopeLease>` clones in `callback_scope` and `workbench.private_execution` prevent `reap_admission_leases` from reaping (`Task 2.2`, `Task 2.3`)

- **Source**: `exomonad/actor/src/resident_actor/owned_workbench.rs:1165, 1173`; `tidepool/runtime/src/session/admission.rs:5114-5116`.
- **Defect**: `reap_admission_leases` (`admission.rs:5114-5116`) only reaps a lexical lease when `Weak::upgrade(&record.lease).is_none()`. Today, `owned.state.effects.callback_scope` (`owned_workbench.rs:1165`) holds a direct `Arc<RuntimeLexicalScopeLease>` clone, and `owned.workbench.private_execution` (`1173`) holds a second `Arc<ExecutionPrivateScope>` clone. If either survives while the cleanup checkout runs, `settle_dropped_custody()` leaves the private lexical scope unreaped.
- **Required repair in Tasks 2.2 and 2.3**: Eliminate the duplicate `Arc<RuntimeLexicalScopeLease>` / `Arc<ExecutionPrivateScope>` fields on `effects.callback_scope` and `workbench.private_execution` (reading the scope from `ExecutionLifecycle` while `Active`), and in Step 4/5 `Option::take` and drop the `Arc<ExecutionPrivateScope>` **inside** the cleanup checkout closure before `with_cleanup_owner` runs its post-closure `self.settle_dropped_custody()`.

### `ARGON-R3-04` — Register `actor_admissions` and `checkpoint_boundary` at `OwnedExecution` creation (`Task 2.3`)

- **Source**: `exomonad/actor/src/resident_actor.rs:12037-12050`; `owned_workbench.rs:1065`.
- **Defect**: Currently `checkpoint_boundary` (`execution_state.request.checkpoint_boundary()`) is only extracted when `begin_workbench_finalization` runs (`resident_actor.rs:12039`). If a task panics or is dropped during execution before `begin_workbench_finalization`, `ExecutionLifecycle` does not yet hold `checkpoint_boundary` or `actor_admissions`.
- **Required repair in Task 2.3**: Pass `actor_admissions` and `request.checkpoint_boundary()` into `ExecutionLifecycle` when `OwnedExecution` is constructed (`owned_workbench.rs:1065`).

### `ARGON-R3-05` — Filter `CheckedItemKind::Expression` out of `completed_values` in `settle_superseded_private_execution` and delete `publication_empty` (`Task 2.1`, `Task 2.2`)

- **Source**: `tidepool/runtime/src/session/admission.rs:205, 3436-3479, 5277-5293`.
- **Defect**: When an expression observation (Item 0) completes *before* `reload` (Item 1), `CheckedCaptureTicket::settle` (`admission.rs:3458-3479`) inserts `"observation0"` into `execution.completed_values` with `CertifiedPrivateValueProof::Execution(item0)` where `item0.item().kind() == CheckedItemKind::Expression`. In `settle_superseded_private_execution` (`admission.rs:5277, 5287-5293`), `completed_values` is not filtered by `CheckedItemKind::Expression`, so `"observation0"` is falsely reported as a discarded authored binding write (`writes.bindings`), and `PrivateAuthoredProgram::ReturnedAfterRetirement { publication_empty }` (`205, 3436-3448`) conflates `next_item` / `tail_items` with write emptiness.
- **Required repair in Tasks 2.1 and 2.2**: Delete `publication_empty: bool` from `PrivateAuthoredProgram::ReturnedAfterRetirement` and filter out `CertifiedPrivateValueProof::Execution(item)` where `item.item().kind() == CheckedItemKind::Expression` when constructing `writes.bindings` in `settle_superseded_private_execution`, deriving `empty = writes.bindings.is_empty() && !writes.declarations && writes.accepted_host_mounts == 0`.

### `ARGON-R3-06` — Enforce `require_confirmed_cleanup` and `runner_reaped` across owned-resident cohorts in `qualification.py` (`Task 3.3`)

- **Source**: `build/package/qualification.py:213-362, 3153-3192`.
- **Defect**: 13 of 18 cohorts in `qualification.py:213-362` (including `builtin-startup`, `outer-restart`, `persona-startup`, `persona-release-contracts`, and `actor-notebook-contracts`) omit `"require_confirmed_cleanup": True`, and `completed` (`line 3186`) does not check `owner_receipt["runner_reaped"]` or `case_process_cleanup_status == "confirmed"`.
- **Required repair in Task 3.3**: Enable `"require_confirmed_cleanup": True` on all owned-resident cohorts (`builtin-startup`, `outer-restart`, `persona-startup`, `persona-release-contracts`, `actor-notebook-contracts`) and require `owner_receipt.get("runner_reaped") is True` and `case_process_cleanup_status == "confirmed"` in `case_confirmed` / `completed`.

### `ARGON-R3-07` — Register coherent reload acceptance tests, `released_root_startup_already_owns_its_source_generation`, and `A -> B -> C` reload in `qualification.py` (`Task 3.3`)

- **Source**: `build/package/qualification.py:64-88, 250-264`.
- **Defect**: Neither `PERSONA_RELEASE_CONTRACT_TESTS` (`lines 64-67`) nor `PERSONA_STARTUP_TESTS` (`lines 80-88`) currently includes the 5 `coherent_reload_acceptance_tests`, `released_root_startup_already_owns_its_source_generation`, or the new `A -> B -> C` hosted reload history. Running `--cohort persona-startup` or `--cohort persona-release-contracts` would execute 0 of those tests unless registered.
- **Required repair in Task 3.3**: Register the 5 coherent reload acceptance selectors, the new `A -> B -> C` reload selector, and `released_root_startup_already_owns_its_source_generation` in `qualification.py`'s frozen cohort roster, and include `builtin-startup` in the frozen qualification run commands.
