# Argon round 4 response: `A4-01`–`A4-05` interface resolutions and `R4` reconciliation

Planning source: `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.
Plan checkout: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023` (`b3c3fb8ffaaa`).
Responds to: [Astra round-4 reconciliation](../astra/round-4-reconciliation.md).

This note reconciles the crossed Round-3/Round-4 audit items (`ARGON-R4-01` through `ARGON-R4-12`) against `c07fc9f467` and provides exact, source-verified contracts for the five remaining Wave-0 interface questions (`A4-01` through `A4-05`). The agreed contracts below have been propagated into the owning `TASK.md` and `SUBTASK.md` files.

---

## Part 1 — Disposition of `ARGON-R4-01` through `ARGON-R4-12`

Astra's source audit in [round-4-reconciliation.md](../astra/round-4-reconciliation.md) caught real overreaches in our peer audit where deliberate upstream contracts or existing guards were misread as bugs. We retract those items cleanly and sharpen the confirmed ones:

| ID | Status | Source-Verified Disposition |
|---|---|---|
| `ARGON-R4-01` | **Agreed (Sharpened in Task 1.4)** | `exact_source_owner_with_demand` (`tidepool/toolchain/src/certified_products.rs:7323–7370`) is called both for current-namespace queries and for historical receipt edges (`authenticate_source_receipt_metadata` at `9142–9160`, `resolve_receipt_owner_with_validation` at `9045`, `target_source_entry` at `6428`, `available_source_dependency` at `5095`, `current_source_child` at `5297`). The replacement contract separates **matching/unversioned current selection** (where `!selected.state.permits(ordinal)` must immediately refuse with `OriginalAvailability` and never fall through to historical custody) from **version-mismatched historical edge resolution** (`version == Some(req_v)` where `req_v != &selected.owner.module_version`, which consults `select_prior_product` and `private_advertised.receipt_original`). See the sharpened `R4-01` contract in [Task 1.4](../../epic-1-compiler-inventory/task-1.4-rust-prior-product-lookup/TASK.md). |
| `ARGON-R4-02` | **Retracted** | `retain_consulted_prior_sources` (`certified_products.rs:5897`) already passes `module_version` through `PriorNativeProductReference::Source`, and `original_owner()` (`5876`) compares the full `CachedHomeOwner` (`module_version`, `interface_sha256`, `product_sha256`). |
| `ARGON-R4-03` | **Retracted** | `ProgramSourceSupport::append_fragment` (`declaration_context.rs:9514`) runs `checked_program_extension` first, which already enforces immutable single-definition program extension before `retain_selected_native_products`. |
| `ARGON-R4-04` | **Deferred / Narrow Watch Item** | `Tidepool.Double.renderDoublePrec` uses `showsPrec` (`Double.hs:25`), not an empty-string stub. While `Tidepool.Formatting` and `Tidepool.Time` do not have `Tidepool.Json`'s shipped-module canonical evidence route (`GhcPipeline.hs:6450–6490`), missing intrinsic authority does not affect compiled `Original` callers unless source-less canonical body recovery is demanded for those modules. Keep out of Wave-1 scope unless a matrix history requires source-less canonical body recovery for `Formatting`/`Time`. |
| `ARGON-R4-05` | **Retracted** | Canonical HPT interfaces are already installed upstream via `canonicalViews` and `selectedLoadHomes` (`GhcPipeline.hs:6322, 6347`) before `observeCanonical`; `CanonicalOriginalInput` (`HomeProducts.hs:135–158`) does not carry finalized Core; and `PlannedDeclaration.hs:233–266` rejects foreign exports before `stagedDeclarationInputReferences`. |
| `ARGON-R4-06` | **Retracted** | Non-HOME retained-generation stripping is an intentional contract tested by `originalPackageProjection` (`SourceBootCases.hs:2690–2792`), which preserves HOME/value generations 0 and 7. |
| `ARGON-R4-07` | **Agreed (Integrated in Tasks 2.2 / 2.3)** | Confirmed in source: `retire_private_host_binding_owner` (`tidepool/runtime/src/session/resident.rs:7460–7463`) calls `RuntimeOriginalSource::with_open_target(&facts.original_source, target, ...)`, which fails with `SessionTransitionReason::Retired` once `facts.original_source` is retired, leaving `RetainedHostBindingOwner` entries stuck in `custody_cleanup` (`resident.rs:2125–2189`). Furthermore, `HostInputRetirement` (`resident_workbench.rs:5367–5465`) captures a private `ActorSessionContext` for Drop cleanup. Both repairs are integrated into Tasks 2.2 and 2.3. |
| `ARGON-R4-08` | **Agreed (Integrated in Tasks 2.2 / 2.3)** | Ordinary cell failure/cancellation in `owned_workbench.rs:2446` (`Branch 3`) must explicitly abandon its open `PrivateExecutionAdmission` (`abandon_private_execution` + `retire_scope_exclusive`) through `with_cleanup_owner` so its `RuntimeOriginalSource` does not remain open in `session.original_sources`. |
| `ARGON-R4-09` | **Retracted** | `InstalledToolsState::replace_explicit` (`resident_workbench.rs:4450–4493`) is an intentional same-generation, same-surface live closure (`RootCustody`) swap with no durable source representation (`resident_actor.rs:9210–9220`). `ResidentSnapshot.installed_policy` (`kernel/lifecycle/resident.rs:73, 1149`; `initial_context.rs:198`) only seeds `INITIAL_CONTEXT_SLOT` at startup, and `ResidentSnapshot.generation` tracks `NotebookGenerationId` publication. No Epic 2 task expansion is needed. |
| `ARGON-R4-10`–`12` | **Retracted (Verification retained in Task 3.3)** | `select_initial_configuration` (`resident_actor.rs:8829–8873`) restores `head` (`B`) before `capture_boot_source`, durable root actors have empty `source_imports` (only ephemeral captured child launches at `start.rs:300, 394` populate `source_imports`), and new-incarnation ordinal rebasing is intentional. `A -> B -> outer host restart -> C` remains a required composed verification history in [Task 3.3](../../epic-3-verification-and-qualification/task-3.3-hosted-persona-qualification/TASK.md), with no speculative persistence redesign. |

---

## Part 2 — Resolution of `A4-01` through `A4-05`

### `A4-01` — Borrowed backing product identity, owner-derived `required`, and `PackageOwner` preservation (`Task 1.1`, `Task 1.2`)

- **Status**: **Resolved**
- **Source verification**:
  - `CandidateNativeOriginal` (`bridge/haskell/src/Tidepool/Pipeline/ModuleCandidates.hs:40–58, 79–82`) carries `cnoOwner :: !NativeOriginalModuleObservation` and `cnoProductSha256 :: !Text`, while `nooInterfaceSha256` (`NativeOriginalCensus.hs:120–121`) holds the interface SHA.
  - Exact input modules carry `NativeOriginalModuleObservation` (`nooInterfaceSha256`, `nooModuleKey`, `nooGroups`) plus their admitted product digest/owner (`NativeOriginalCensus.hs:245–254`).
  - Prior-stage certified groups carry `CertifiedGroupRecord` (`CertifiedProducts.hs:406–435`), including `cgrOwner :: !CertifiedGroupOwner` (`cgoModuleVersion`, `cgoInterfaceSha256`, `cgoProductSha256`, `cgoOriginalOrdinal`).
  - `StagePackageObservation` (`CertifiedProducts.hs:908–934`) records `spoOwner :: !(Maybe PackageOwner)` per package row.
- **Exact contract**:
  1. **Borrowed `AdmittedGroupBacking` retains full interface + product identity**:
     ```haskell
     data BorrowedBackingIdentity = BorrowedBackingIdentity
       { bbiModuleVersion   :: !(Maybe Text)
       , bbiInterfaceSha256 :: !Text
       , bbiProductSha256   :: !Text
       , bbiOriginalOrdinal :: !Int
       } deriving (Eq, Ord, Show)

     data AdmittedGroupBacking
       = EmittedHomeBacking
           { agbPreparedModule :: !PreparedModuleProducts
           , agbGroupProduct   :: !OriginalGroupProduct
           }
       | BorrowedCandidateBacking
           { agbCandidateIdentity :: !BorrowedBackingIdentity
           , agbCandidateGroup    :: !NativeOriginalGroupObservation
           }
       | BorrowedExactInputBacking
           { agbExactIdentity :: !BorrowedBackingIdentity
           , agbExactGroup    :: !NativeOriginalGroupObservation
           }
       | BorrowedPriorStageBacking
           { agbPriorRecord :: !CertifiedGroupRecord
           }
     ```
     `validateAdmittedGroupBacking` checks both `bbiInterfaceSha256` and `bbiProductSha256` (or `cgrOwner` on `CertifiedGroupRecord`) against the group's `AdmittedHomeGroupOrigin` alongside `nogoOrdinal` and exact binder-set equality.
  2. **No stored `recordedInputRequired :: Bool` field on `RecordedNativeInput`**:
     Delete `recordedInputRequired` from `RecordedNativeInput`. Provide a pure projection function:
     ```haskell
     recordedInputIsRequired :: RecordedNativeInput -> Bool
     recordedInputIsRequired input = case recordedInputOwner input of
       InternalHomeGroup {}     -> True
       RetainedGenerationRef {} -> True
       WorldOriginalRef {}      -> True
       ExternalPackageInput _   -> recordedInputGuaranteedEvaluated input
     ```
     This makes `InternalHomeGroup` with `required = False` unrepresentable by construction.
  3. **Preserve `PackageOwner` on `ExternalPackageInput`**:
     ```haskell
     data RecordedPackageOwner
       = UnresolvedPackageDemand
       | CertifiedPackageInput !PackageOwner
       deriving (Eq, Ord, Show)

     data RecordedNativeInputOwner
       = InternalHomeGroup !ExactHomeGroupCoord !(Maybe Name)
       | WorldOriginalRef !WorldOriginalReference
       | RetainedGenerationRef !Int !Text
       | ExternalPackageInput !RecordedPackageOwner
       deriving (Eq, Ord, Show)
     ```
     Fresh lowering emits `ExternalPackageInput UnresolvedPackageDemand`; borrowed `CertifiedGroupRecord` conversion (`CertifiedProducts.hs:427`) maps `spoOwner :: Maybe PackageOwner` to `maybe UnresolvedPackageDemand CertifiedPackageInput spoOwner`, preserving certified package owner evidence losslessly for `StagePackageObservation`.

---

### `A4-02` — Provenance-aware pure Bash dependency helper (`Task 1.3`)

- **Status**: **Resolved**
- **Source verification**:
  - `PipelineModuleObservation` (`bridge/haskell/src/Tidepool/GhcPipeline.hs:6866–6898`) is a closed sum of `LoadedObservation !LoadedModuleObservation` (which holds `lmoFinalized :: !FinalizedModuleProducts` -> `finalizedHomeModInfo` -> `hm_iface`), `CachedObservation !CachedModuleObservation` (`cmoHome :: !HomeModInfo` -> `hm_iface`), `CanonicalObservation !CanonicalModuleObservation` (`cnoHome :: !HomeModInfo` -> `hm_iface`), and `StagedOriginalObservation !StagedOriginalModuleObservation` (`somoInterface :: !ModIface`).
  - Fresh `LoadedObservation` and revalidated `CachedObservation` modules are home observations that do **not** come from `selectedCanonicalInterfaces`; requiring them to appear in `selectedCanonicalInterfaces` would reject fresh authored or workspace support modules.
- **Exact contract**:
  1. Add the total accessor in `GhcPipeline.hs`:
     ```haskell
     observationInterface :: PipelineModuleObservation -> ModIface
     observationInterface = \case
       LoadedObservation loaded         -> hm_iface (finalizedHomeModInfo (lmoFinalized loaded))
       CachedObservation cached         -> hm_iface (cmoHome cached)
       CanonicalObservation canonical   -> hm_iface (cnoHome canonical)
       StagedOriginalObservation staged -> somoInterface staged
     ```
  2. Define provenance-tagged observation input for `Tidepool.BashQuote.bashQuoteProducerDependencies`:
     ```haskell
     data BashQuoteObservationProvenance
       = AuthoredOrRevalidatedHomeObservation
       | BorrowedCanonicalOrStagedObservation
       deriving (Eq, Show)

     data BashQuoteSupportObservation = BashQuoteSupportObservation
       { bqsoProvenance :: !BashQuoteObservationProvenance
       , bqsoInterface  :: !ModIface
       }
     ```
  3. `bashQuoteProducerDependencies` validates each required support module (`Tidepool.Bash` and `Exomonad.Shell` when `usesLiteralBash` holds) by checking:
     - exact module/unit identity,
     - `mi_src_hash iface == fingerprintByteString expectedSupportSource`,
     - required export ownership (`bash` / `runLiteralBash` / `ShellCommand`), and
     - if `bqsoProvenance == BorrowedCanonicalOrStagedObservation`, membership and interface-hash agreement in `selectedCanonicalInterfaces` (whereas `AuthoredOrRevalidatedHomeObservation` is authenticated directly by its fresh/revalidated home observation).
  4. Consumer-side lowering in `GhcPipeline.hs:9128–9155` continues to require the full `bashQuoteLoweringAuthority` (`9261–9289`).

---

### `A4-03` — Complete lock/Drop graph and eliminating `Lock 4 -> Lock 3` (`Task 2.1`, `Subtask 2.1.1`)

- **Status**: **Resolved**
- **Source verification**:
  - **Edge 1 (`RunningCheckedTicket::drop` during `RuntimeCheckedPrefix::start`)**:
    In `tidepool/runtime/src/session/admission.rs:2895–2917`, `RuntimeCheckedPrefix::start` creates `ticket = RunningCheckedTicket { completion: Some(completion) }` at `2908` and calls `running.complete_native_transition(...)` at `2913`. If `complete_native_transition` fails or panics, `RunningCheckedTicket::drop` (`2611–2615`) calls `completion.fail()` -> `private.fail_authored_program()` (`3058`), which acquires `prefix.state.lock()` (`Lock 1`) and `private.state.lock()` (`Lock 2`). Holding `state` (`Lock 1`) or `private_state` (`Lock 2`) across lines `2908–2913` would self-deadlock on error!
  - **Edge 2 (`settle_superseded_private_execution` holding `completed_values` across `retire_scope_exclusive`)**:
    In `admission.rs:5272–5325`, `settle_superseded_private_execution` runs inside `self.with_source_transition(|_| ...)` (`Lock 3`). At line `5276`, it acquires `let mut completed = execution.completed_values.lock();` (`Lock 4`) and holds that guard across `self.retire_scope_exclusive(execution.private_scope(), true)` at line `5321` solely so it can call `completed.clear()` at line `5322`. Inside `retire_scope_exclusive` (`persistent.rs:5257`), `self.retire_source_admission(...)` (`admission.rs:4830–4835`) acquires `Lock 3` (`source_transition` / `original_sources`). That creates a `Lock 4 -> Lock 3` edge while `complete_checked_turn` (`3126`) and `capture_checked_return_owner` acquire `Lock 3 -> Lock 4` (`completed_values.lock()`).
- **Exact contract**:
  1. **Strict global lock hierarchy (`Lock 1 -> Lock 2 -> Lock 3 -> Lock 4`)**:
     - `Lock 1`: `RuntimeCheckedPrefix::state` (`parking_lot::Mutex<RuntimeCheckedPrefixState>`)
     - `Lock 2`: `PrivateExecutionAdmission::state` (`parking_lot::Mutex<PrivateExecutionState>`)
     - `Lock 3`: `PersistentSession::source_transition` / `original_sources`
     - `Lock 4` (leaf locks, never held across `Lock 1..3` or across `retire_scope_exclusive`): `PrivateExecutionAdmission::completed_values` and `RuntimeCheckedItem::state`
  2. **In `RuntimeCheckedPrefix::start` (`admission.rs:2820–2917`)**:
     - Acquire `let mut state = self.state.lock();` (`Lock 1`), then immediately hoist `let private_state = self.admission.private_execution().map(|p| p.state.lock());` (`Lock 2`) **before** the first `is_current_predecessor` check at line `2825`.
     - Pass `private_state.as_deref()` into `is_current_predecessor_locked` at both lines `2825` and `2898`, and mutate `state.phase = CellPhase::Running(Arc::clone(&running))` at line `2905` while both guards are still held.
     - **Immediately `drop(private_state); drop(state);` after setting `state.phase = CellPhase::Running(...)` and BEFORE constructing `RunningCheckedTicket` (`2908`) or calling `running.complete_native_transition(...)` (`2913`)**. Because `state.phase` is already `CellPhase::Running(running)`, any subsequent error/unwind in `complete_native_transition` drops `RunningCheckedTicket` with zero locks held, allowing `RunningCheckedTicket::drop -> completion.fail()` to acquire `Lock 1 -> Lock 2` cleanly.
  3. **In `settle_superseded_private_execution` (`admission.rs:5276–5322`) and `abandon_private_execution`**:
     - Replace `let mut completed = execution.completed_values.lock(); ... completed.clear();` with:
       ```rust
       let completed = std::mem::take(&mut *execution.completed_values.lock());
       ```
       at line `5276` (acquiring and immediately dropping `Lock 4` as a true leaf lock **before** iterating `completed` or calling `self.retire_scope_exclusive(execution.private_scope(), true)` at line `5321`).
     - Apply the same `std::mem::take(&mut *execution.completed_values.lock())` in `abandon_private_execution`. This completely eliminates the `Lock 4 -> Lock 3` edge.

---

### `A4-04` — `Green` vs `ScopeRun` child borrow lifetime (`Task 2.1`, `Subtask 2.1.2`)

- **Status**: **Resolved**
- **Source verification**:
  - In `ScopeRun` (`exomonad/actor/src/resident_actor/green.rs:574`), the parent continuation remains parked at `ScopeRunWith` (`CellPhase::Parked(running)`) until `ScopeDone` resumes it.
  - In `Green` (`GreenBoundary::Spawn`, `green.rs:595–619`, `Tidepool/Async.hs:114–121`), `prepare_green_operation` pushes `runner.resume_value(resume_context, continuation, token)` for parent thread `0` into `green.pending` **before** `ScopeStart` runs, and `InvocationExecution::drive` (`green.rs:229–236`) drains `green.pending` **before** calling `run_owned_scope_callback` (`ScopeStart`)!
  - Consequently, inside `drive()` for `ScopeStart`:
    1. **If the parent awaits the child (`t <- async body; await t`)**: `green.pending[0]` resumes the parent (`Parked(running) -> Running(running)`) and parks it on `asyncJoinAny` (`Parked(running)`, same `Arc<RunningCheckedItem>`). When `ScopeStart` runs immediately afterward, `prefix.state.lock().phase` is `Parked(running)`.
    2. **If the parent returns without awaiting the child (`_ <- async body; pure 42`)**: `green.pending[0]` resumes the parent and **completes the root checked item** (`CellPhase::Capturing(running) -> CellPhase::Complete(snapshot)` or `CellPhase::Ready(snapshot)` for `item_index + 1`), buffering `Completion { thread: 0, result: Some(Ok(ResidentOutcome::Completed { .. })) }` in `green.pending`. Immediately afterward—still inside the same `drive()` invocation before `owned_green_task` harvests `green.pending[0]`—`run_owned_scope_callback` runs `ScopeStart` for the child thread! Then, as soon as `drive()` returns to `owned_green_task`, thread `0`'s completion settles the fragment (`WorkbenchFragmentRequest::Settle`), setting `cursor.running = None` (`resident_actor.rs:11501`) and dropping `GreenInvocation` along with any unawaited child continuations.
- **Exact contract**:
  1. Distinguish synchronous scope borrows from green-thread borrows on `CheckedItemBorrow`:
     ```rust
     #[derive(Clone, Copy, Debug, PartialEq, Eq)]
     pub enum ChildBorrowKind {
         SynchronousScope,
         GreenThread,
     }

     #[derive(Clone)]
     pub struct CheckedItemBorrow {
         prefix: Weak<RuntimeCheckedPrefix>,
         running: Weak<RunningCheckedItem>,
         item_index: usize,
         kind: ChildBorrowKind,
     }
     ```
  2. **Validation when `original_source` is `Open` (`with_open_sources` succeeds)**:
     - Validate session identity, lexical scope lease, `private.ensure_open()`, and `original_source().validate_source_issuer()`.
     - Upgrade `prefix` and `running`.
     - Inspect `prefix.state.lock().phase`:
       - For `ChildBorrowKind::SynchronousScope`: require `CellPhase::Parked(current)` with `Arc::ptr_eq(current, &running)`.
       - For `ChildBorrowKind::GreenThread`: permit entry/suspension/re-entry when `phase` is:
         - `CellPhase::Parked(current) | CellPhase::Running(current)` with `Arc::ptr_eq(current, &running)` (parent is still on `item_index`), **OR**
         - `(CellPhase::Ready(snap) | CellPhase::Complete(snap))` where `snap.compiler_prefix.next_item() == self.item_index + 1` and `running.retirement.get().is_none()` (parent thread `0` just completed `item_index` inside `GreenInvocation::drive` prior to fragment settlement, and no subsequent item `item_index + 1` has been reserved or started).
       - If `phase` is `Failed(_)`, `ReturnedAfterRetirement(_)`, `Reserved(_)` for a later item, or `Running(other) | Parked(other)` with `!Arc::ptr_eq(other, &running)` (parent advanced to a later item), refuse with `SessionTransitionReason::WrongPhase`.
  3. **Validation when `original_source` is `Retired` (post-reload supersession)**:
     - Both `SynchronousScope` and `GreenThread` require:
       1. `running.retirement.get()` contains a sealed `RuntimeSourceRetirementProof` validated against `original_source()`, **AND**
       2. `matches!(&prefix.state.lock().phase, CellPhase::Parked(current) if Arc::ptr_eq(current, &running))`.
     - Therefore:
       - **`spawn -> await`**: parent is `Parked(running)` on `asyncJoinAny`; if the child triggers reload, `capture_checked_return_owner` seals `running`, the child resumes and finishes via `ScopeDone`, and the parent resumes from `asyncJoinAny` under the same `Arc<RunningCheckedItem>` and completes the root item.
       - **`spawn -> parent return before child finish`**: parent is already `Ready`/`Complete` (not `Parked(running)`), so if the unawaited child attempts `reload` during its `ScopeStart` turn, `capture_checked_return_owner` refuses with `WrongPhase` (no active parked item), and no post-retirement child resume is ever permitted once `CellPhase` is not `Parked(running)`.
       - **`child reload after parent advancement`**: if the parent somehow advanced to `item_index + 1`, `!Arc::ptr_eq(current, &running)` (or `next_item() != item_index + 1`) immediately refuses with `WrongPhase`.

---

### `A4-05` — Non-displacing `ContinuationResourceOwner` token, affine checkpoint disposal capability, and obligation-level cleanup confirmation (`Task 2.2`, `Task 2.3`)

- **Status**: **Resolved**
- **Source verification**:
  - `ResidentSession::with_continuation_resource_owner` (`tidepool/runtime/src/session/resident.rs:5071–5082`) overwrites `self.continuation_resource_owner = Some(owner)` for the duration of the closure, and `resident_workbench.rs:9212` already wraps execution in `session.with_continuation_resource_owner(resource_owners.continuation_owner(), ...)`.
  - `RuntimeLexicalScopeLease` (`admission.rs:2260–2282`) explicitly states: *"Observing or cloning a lease proves custody of that scope identity; it does not grant authority to retire or dispose of the scope."* Checkpoint scopes are minted at `resident_workbench.rs:14141` (`mint_isolated_scope`) and released on rollback/reset by `ActorAdmissionRegistry::settle_checkpoints` (`exomonad/actor/src/lineage.rs:497–528`).
  - `ResidentSession::retire_private_host_binding_owner` (`resident.rs:7460–7463`) currently calls `RuntimeOriginalSource::with_open_target`, which fails with `Retired` after reload retires `facts.original_source`. And `ResidentSession::checkout` runs `SettleDroppedCustodyOnExit` (`resident.rs:4377–4410`) when a checkout guard drops.
- **Exact contract**:
  1. **Single-slot `ContinuationResourceOwner` carrying both `ExecutionResourceOwners` custody and `ContinuationOwnerToken`**:
     - In `tidepool/runtime/src/session/resident.rs`, define `#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)] pub struct ContinuationOwnerToken(Uuid);` and attach `cleanup_token: Option<ContinuationOwnerToken>` directly to `ContinuationResourceOwner`:
       ```rust
       #[derive(Clone)]
       pub struct ContinuationResourceOwner {
           custody: Arc<dyn std::any::Any + Send + Sync>,
           cleanup_token: Option<ContinuationOwnerToken>,
       }
       ```
       with constructor `ContinuationResourceOwner::new_with_token(custody, token: ContinuationOwnerToken)`.
     - In `exomonad/actor/src/resident_workbench.rs`, `ExecutionResourceOwners` stores the execution's `ContinuationOwnerToken` (shared with `ExecutionLifecycle`), and `ExecutionResourceOwners::continuation_owner(&self)` calls `ContinuationResourceOwner::new_with_token(Arc::clone(&self.0), self.0.cleanup_token)`.
     - The single existing `session.with_continuation_resource_owner(resource_owners.continuation_owner(), ...)` call at `resident_workbench.rs:9212` installs **both** the `Arc<ExecutionResourceOwners>` custody and the runtime-verifiable `ContinuationOwnerToken` in one slot—no nested call and no slot displacement.
  2. **Affine checkpoint disposal capability (`RuntimeScopeDisposal`)**:
     - Do **not** accept `&RuntimeLexicalScopeLease` as disposal authority. Instead, in `tidepool/runtime/src/session/admission.rs`, define an affine, non-`Clone` capability minted alongside the lexical scope lease when creating an isolated checkpoint scope:
       ```rust
       #[must_use]
       pub struct RuntimeScopeDisposal {
           lease: Arc<RuntimeLexicalScopeLease>,
       }
       ```
       `PersistentSession::mint_isolated_scope_with_disposal` returns `Result<(Arc<RuntimeLexicalScopeLease>, RuntimeScopeDisposal), SessionError>` (or `mint_isolated_scope` returns the lease while checkpoint creation at `resident_workbench.rs:14141` uses `mint_isolated_scope_with_disposal` and stores `RuntimeScopeDisposal` inside the private checkpoint entry in `ActorAdmissionRegistry`).
     - Only `ActorAdmissionRegistry::settle_checkpoints` (`lineage.rs:497–528`) extracts `Vec<RuntimeScopeDisposal>` for abandoned/rolled-back checkpoints.
     - `ResidentSessionCleanup::retire_checkpoint_scope(&mut self, disposal: RuntimeScopeDisposal) -> Result<ScopeRetirement, SessionError>` consumes `disposal` by value, verifies `!disposal.lease.scope().is_root()`, `disposal.lease.owner_stamp() == self.stamp`, and `validate_lexical_scope_lease(&disposal.lease)`, and calls `retire_scope_exclusive(disposal.lease.scope(), true)`. Observing or cloning `Arc<RuntimeLexicalScopeLease>` cannot forge a `RuntimeScopeDisposal`.
  3. **Retiring private host bindings after source retirement (`R4-07`)**:
     - In `ResidentSession::retire_private_host_binding_owner` (`resident.rs:7460–7463`), replace `RuntimeOriginalSource::with_open_target(&facts.original_source, target, ...)` with `RuntimeOriginalSource::with_sources_and_targets([facts.original_source.clone()], [target.clone()], |_, _| ...)` so retained source/target custody is authenticated under `Lock 3` even when `facts.original_source` is already `Retired` (or after `abandon_private_execution` retires it).
     - Migrate private `HostInputRetirement` (`resident_workbench.rs:5367–5465`) to register its `PrivateHostBindingLease` on `ExecutionLifecycle` rather than capturing a private `ActorSessionContext` for Drop cleanup.
  4. **Obligation-level cleanup confirmation and `SettleDroppedCustodyOnExit`**:
     - `ResidentSession::with_cleanup_owner` wraps its body in `SettleDroppedCustodyOnExit` (`resident.rs:4377–4410`) and runs `self.settle_dropped_custody()` after all `Lock 1..4` guards are dropped.
     - `ResidentSessionCleanup` exposes `has_unresolved_host_custody(&self, execution: &PrivateExecutionAdmission) -> bool` (checking `custody_cleanup.unresolved` for entries whose `facts.original_source` belongs to `execution`).
     - `ExecutionLifecycle` transitions to `CleanupDisposition::Confirmed` **only** when every registered obligation for that execution has succeeded:
       1. all parked continuations carrying `cleanup_token` are aborted/drained,
       2. all unaccepted `PrivateHostBindingLease` handles are retired,
       3. all `RuntimeScopeDisposal` tokens from `settle_checkpoints` are retired,
       4. the `PrivateExecutionAdmission` is settled (`settle_superseded_private_execution` with proof or `abandon_private_execution`), and
       5. `settle_dropped_custody()` leaves zero unresolved host-binding custody entries for this execution.
     - If any step returns `Err`, leaves unresolved host custody, or unwinds, `UnfinishedCleanupBomb` records `CleanupDisposition::Unconfirmed` with the remaining obligations intact.
