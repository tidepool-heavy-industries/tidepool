# Argon round-3 response: resolutions of `A3-01`–`A3-09` and cross-stack whack-a-mole audit

Status: design review and contract updates against `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec` (working plan checkout `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`).
Responds to [Astra round-3 handover](../astra/round-3-handover.md) and [execution waves](../../execution-waves.md).

---

## Part 1 — Source-Verified Resolutions of `A3-01` through `A3-09`

### `A3-01` & `A3-02` — Lossless `RecordedNativeInput` rows and origin-specific `AdmittedGroupBacking` (`Task 1.1`, `Task 1.2`, `Subtasks 1.2.1–1.2.3`)

- **Status**: **Agreed and specified.**
- **Source trace**:
  - `CertifiedProducts.hs:53–59, 313–336, 367–436, 542–558, 633–649, 1260–1279, 1533–1551` (`WitnessOwnerFor`, `CertifiedGroupFor`, `validateOriginalUseClosure`, `certifiedOriginalRootClosure`, `originalInputClosure`, `retainedInputClosureFromWitnesses`, `witnessPackageClosure`).
  - `OriginalProductRoots.hs:108–127` (`mergePriorHomeGroups`, which checks `previous == identities` as an ordered list `[SymbolIdentity]`) and `CompilerProducts.hs:654, 678–684` (`insertHomeRoot`).
  - `CertifiedProducts.hs:915–1196` (`admitCurrentOriginalProducts`, `admittedCandidateOriginal`, `unrecoveredExactProducts`, `encodeImportedGroupWitnesses`).
- **Concrete lossless schema (`A3-01`)**:
  ```haskell
  type NativeGroupKey = (Text, Text, Maybe Text, Word)

  data RecordedNativeInputOwner
    = HomeGroupInput !NativeGroupKey
    | WorldOriginalInput !WorldOriginalReference
    | RetainedGenerationInput !Word64
    | ExternalPackageInput !(Maybe (Text, Text, Text))
    deriving (Eq, Ord, Show)

  data RecordedNativeInput = RecordedNativeInput
    { recordedInputSymbol :: !SymbolIdentity
    , recordedInputRep :: !RuntimeRep
    , recordedInputSignature :: !(Maybe Signature)
    , recordedInputGuaranteedEvaluated :: !Bool
    , recordedInputRequired :: !Bool
    , recordedInputOwner :: !RecordedNativeInputOwner
    }
    deriving (Eq, Show)
  ```
  Each `AdmittedNativeGroup` retains:
  1. `admittedGroupKey :: !NativeGroupKey`,
  2. `admittedGroupOrigin :: !NativeGroupOrigin`,
  3. Ordered `admittedGroupBinders :: ![SymbolIdentity]` (plus derived `Set SymbolIdentity`),
  4. Ordered `admittedGroupInputs :: ![RecordedNativeInput]` (preserving exact `GlobalWitness` / `[NativeOriginalGlobalInput]` order),
  5. Ordered `admittedDirectPackageIdentities :: ![SymbolIdentity]` (`[recordedInputSymbol i | i <- admittedGroupInputs, ExternalPackageInput _ <- [recordedInputOwner i], recordedInputRequired i]`, preserving `mergePriorHomeGroups` equality),
  6. `admittedGroupBacking :: !AdmittedGroupBacking`.
- **Origin-specific backing (`A3-02`)**:
  ```haskell
  data AdmittedGroupBacking
    = EmittedHomeBacking
        { emittedBackingModule :: !Module
        , emittedBackingGroupId :: !Word32
        }
    | AcceptedCandidateBacking
        { candidateBackingInterfaceSha256 :: !Text
        }
    | ExactScopeOriginalBacking
        { exactBackingInterfaceSha256 :: !Text
        }
    | PriorStageOriginalBacking
        { priorBackingInterfaceSha256 :: !Text
        }
    deriving (Eq, Show)
  ```
  Product admission validates an **origin-matched bijection**: emitted `CurrentHomeGroup` / `RecoveredHomeGroup` rows map 1-to-1 to local `PreparedModuleProducts` groups, whereas borrowed `AcceptedCandidateGroup` / `ExactScopeOriginalGroup` / `PriorStageOriginalGroup` rows validate against their authenticated census (`CandidateNativeOriginalCensus` / `NativeOriginalModuleObservation`) or prior `TargetCertificationContext` without fabricating local `PreparedModuleProducts`.

### `A3-03` — Pure `ModIface` producer recipe dependencies at `GhcPipeline.hs:7238` and Rust World / Published scope selection (`Task 1.3`)

- **Status**: **Resolved.**
- **Producer admission order (`GhcPipeline.hs:7205–7242`, `BashQuote.hs`)**:
  - In `compileModules` (`GhcPipeline.hs:7205–7232`), `finalizedObservations` iterates in topological `sourceOrder` from GHC's `depanal`. Because `bridge/haskell/lib/Tidepool/QQ/Bash.hs:8–9` has authored `import`s of `Tidepool.Data.Text` and `Tidepool.Command.Types`, both modules precede `Tidepool.QQ.Bash` in `observations'`, and every observation (`LoadedObservation`, `CachedObservation`, `CanonicalObservation`, `HydratedObservation`) already holds its finalized `ModIface` via `observationInterface` (`GhcPipeline.hs:5066–5070`).
  - Do **not** call consumer `resolveBashQuoteAuthority` (`BashQuote.hs:53–81`) at line `7238` (it queries `lookupType env` on `hsc_HPT`). Instead, add pure `bashQuoteProducerDependencies :: Unit -> Map ModuleName CanonicalInterfaceAdmission -> Map ModuleName ModIface -> ModIface -> Set ModuleName` in `Tidepool.BashQuote` that authenticates `Tidepool.QQ.Bash`, `Tidepool.Command.Types`, and `Tidepool.Data.Text` directly from `interfacesByModName = Map.fromList [(observationModuleName o, observationInterface o) | o <- observations']` and `selectedCanonicalInterfaces` (`mi_src_hash == fingerprintByteString expectedSource`, `isSourceOriginal`, and required export ownership), returning `bashQuoteRequiredOwners`. Combine with `interfaceExportedModules (hsc_home_unit env) iface` (home re-exports in `mi_exports`).
- **Rust World stage and published selection (`compiler_projection.rs:5811–5824, 6933–6942, 7049–7053`, `published_source.rs:164–246, 601–631`)**:
  - In Stage 1 (compiling `CanonicalPartialFacade.hs` which imports `Tidepool.QQ.Bash`), `source.compiler_dependencies().owners()` (`declaration_context/source_admission.rs:88–90, 318–328` -> `consumed_source_home_imports` at `declaration_context.rs:10989–11051`) includes **every non-boot module in `evidence.modules`** (`CanonicalPartialFacade`, `Tidepool.QQ.Bash`, `Tidepool.Command.Types`, `Tidepool.Data.Text`), so `world_stage_roles(&owners)` retains `ReusableOriginal` for all four.
  - In Stage 2 (downstream cell using `[CanonicalPartialFacade.bash|...|]` without source), `world_stage_roles` marks indirect rows `InterfaceOnly` in Stage 2's local fragment, **but** when `advance_program_support` (`declaration_context.rs:5677–5681`) merges that fragment into `ProgramSourceSupport` via `checked_program_extension` (`compiler_projection.rs:4813–4928`), `CompilerInputProjection::choose_role` (`compiler_projection.rs:7049–7053`) returns `CompilerRoleIssuer::Receiving` whenever `(Some(_), None)`—preserving Stage 1's `ReusableOriginal`!
  - Likewise, `published_context_for_root` (`published_source.rs:601–631`, used by `FixtureIntent::Published` at `fixture_packets.rs:566–602`) walks `published_lexical_closure` transitively and retains `ReusableOriginal` for `Tidepool.QQ.Bash`, `Tidepool.Command.Types`, and `Tidepool.Data.Text`.
  - Keep ordinary `admit_fixture_scope` (`fixture_packets.rs:216–322`) unchanged for exact-selection negative controls, and route the positive source-less carried-Bash test in `RequestInputsTest.hs:2594–2612` through `writeGenuinePublishedScopeWithContext` (`FixtureIntent::Published`).

### `A3-04` — Origin-preserving `ResolvedSourceOwner<'a>` and version-aware precedence (`Task 1.4`)

- **Status**: **Agreed, with two critical companion fixes (`ARGON-R4-01`, `ARGON-R4-02`) required in `certified_products.rs` and `declaration_context.rs`.**
- **Origin-preserving resolution**:
  - `exact_source_owner_with_demand`, `receipt_source_owner_with_demand`, `receipt_source_owner`, `receipt_source_nominal_member`, `receipt_source_member`, and `nominal_source_owner` (fixing `PriorNativeProductReference::Target` -> `Source` at `certified_products.rs:5261`) return `ResolvedSourceOwner<'a>` (`Selected(&'a ReceiptNativeSelection) | Prior(SelectedPriorProduct<'a>) | Advertised(&'a NativeTransportAvailability)`).
  - `current_source_child` (`5278–5343`), `available_source_dependency` (`5152–5206`), and `target_source_entry` (`6414–6469`) match directly on `ResolvedSourceOwner<'a>` (preserving `ReceiptNativeState::CompletedPrior` vs `PendingCurrent` / `Input` / `CompletedCurrent`), eliminating the second lookup and deleting `prior_nominal_member` (`5836–5854`).
  - See **`ARGON-R4-01`**, **`ARGON-R4-02`**, and **`ARGON-R4-03`** in Part 2 below for the version-mismatch and stage-ordering bugs that must be fixed in the same parcel.

### `A3-05` — Complete lock hierarchy audit and elimination of all 3 inversions in `admission.rs` (`Task 2.1`, `Subtask 2.1.1`)

- **Status**: **Resolved; all 3 lock-order inversions in `tidepool/runtime/src/session/admission.rs` identified and eliminated.**
- **Global lock order across `tidepool/runtime/src/session/`**:
  1. **Lock 1**: `RuntimeCheckedPrefix.state` (`parking_lot::Mutex<RuntimeCheckedPrefixState>`)
  2. **Lock 2**: `PrivateExecutionAdmission.state` (`parking_lot::Mutex<PrivateExecutionState>`)
  3. **Lock 3**: Source/Issuer locks (`RuntimeAdmissionOwner.source_issuance` `RwLock` -> `RuntimeAdmissionOwner.lexical_leases` `Mutex` -> `RuntimeSourceAdmission.0.state` `Mutex`, acquired by `with_open_sources`, `with_sources_and_targets`, `with_open_admissions`, and `with_source_transition`)
  4. **Lock 4**: `PrivateExecutionAdmission.completed_values` (`parking_lot::Mutex<HashMap<SessionVarId, CertifiedPrivateValueWrite>>`)
- **Exhaustive audit of `Lock 3 -> Lock 2` inversions at `c07fc9f467` (and their exact fixes)**:
  1. **`admission.rs:5025–5042` (`PersistentSession::begin_world_cell_program`, empty-program branch)**: Acquires `execution.state.lock()` (Lock 2) at line `5036` inside `admission.with_open_sources` (Lock 3). **Fix**: Hoist `let mut private_lifecycle = execution.zip(preparation).map(|(exec, prep)| (exec.state.lock(), prep));` immediately before `admission.with_open_sources`.
  2. **`admission.rs:2895–2903` (`RuntimeCheckedPrefix::start`)**: Acquires `self.state.lock()` (Lock 1), enters `self.admission.with_open_sources` (Lock 3), and calls `is_current_predecessor` (`2709`), which locks `private.state.lock()` (Lock 2). **Fix**: Acquire `let private_state = self.admission.private_execution().map(|p| p.state.lock());` after Lock 1 and *before* `with_open_sources` (Lock 3), passing `private_state.as_deref()` into `is_current_predecessor_locked`.
  3. **`admission.rs:4307–4325` (`PersistentSession::reserve_checked_item`)**: Acquires `prefix.state.lock()` (Lock 1), enters `prefix.admission.with_open_sources` (Lock 3), and calls `is_current_predecessor` (`2709`, Lock 2) and `execution.claim_authored_program` (`1555`, Lock 2). **Fix**: Acquire `let mut private_state = prefix.admission.private_execution().map(|p| p.state.lock());` after Lock 1 and *before* `with_open_sources` (Lock 3), passing `private_state.as_deref_mut()` into `is_current_predecessor_locked` and `claim_authored_program_locked`.
- **Single-writer atomic retirement + grant publication**:
  - With those 3 inversions removed, `Lock 1 -> Lock 2 -> Lock 3` is globally inversion-free.
  - Every write to `RunningCheckedItem.retirement: OnceLock<RuntimeSourceRetirementProof>` occurs while holding `prefix.state.lock()` (Lock 1), `execution.state.lock()` (Lock 2), and `RuntimeSourceAdmission.0.state.lock()` (Lock 3) in `RuntimeSourceFence::retire_with_checked_return`, after verifying `running.retirement.get().is_none()` under Lock 1. Thus `OnceLock::set` / `get_or_init` has a single serialized writer and cannot fail after source mutation.

### `A3-06` — Exact zero-ambient-lookup transport of `CheckedItemBorrow` to `ScopeRun` and `Green` child frames (`Task 2.1`, `Subtask 2.1.2`)

- **Status**: **Resolved; exact call chain and signatures specified.**
- **Source trace**:
  - Parent suspension: `ResidentRequest::Green(AsyncSpawnWith)` (`resident_workbench.rs:14103–14107`) and `ResidentRequest::ResourceScopes(ScopeRunWith)` (`14366` -> `capture_scope_boundary` at `16839–16873`) both call `session.live_payload_handle_owned_by(hole.cont_id(), ...)` (`resident.rs:5847`).
  - Child entry: Both `ScopeRun` and `Green` enter through `ResidentActorRunner::run_owned_scope_callback` (`resident_workbench.rs:14710–14732`), which calls `session.run_rooted_entry("scope_callback", callback, 0, realm, None, settlement)` (`resident.rs:9858` -> `run_rooted_entry_prepared` -> `finish_rooted_prepared` at `9916` -> `complete_prepared(..., None)` at `9941`).
- **Exact transport mechanism (zero ambient lookup)**:
  1. `HoleSeed.checked` (`resident.rs:2758`) becomes `HoleCheckedAuthority { None, Root(Arc<CheckedTurnCompletion>), BorrowedChild(CheckedItemBorrow) }`, where `CheckedItemBorrow { prefix: Weak<RuntimeCheckedPrefix>, running: Weak<RunningCheckedItem> }`. `HoleCheckedAuthority::child_borrow(&self) -> Option<CheckedItemBorrow>` downgrades `Root` or clones `BorrowedChild` (supporting nested `Green`-in-`ScopeRun` and `ScopeRun`-in-`Green`).
  2. Add private `child_borrow: Option<CheckedItemBorrow>` to `RootCustody` (`resident.rs:1648`). When `ResidentSession::live_payload_handle` (`5813`) / `live_payload_handle_owned_by` (`5847`) looks up the exact parent parked hole `self.parked.iter().find(|entry| entry.name == hole)`, it attaches `entry.seed.checked.child_borrow()` to the returned `RootCustody`.
  3. Add `ResidentSession::run_scoped_child_entry` (`resident.rs:9858`, called by `run_owned_scope_callback` at `resident_workbench.rs:14722`): extracts `entry.child_borrow`, validates `borrow.validate_reentry(&self.state, self.run_context.lexical_scope)?` *before* `settle_rooted_entry`, and threads `HoleCheckedAuthority::BorrowedChild(borrow)` into `run_rooted_entry_prepared` -> `finish_rooted_prepared` -> `complete_prepared`.
  4. In `complete_prepared` (`9065`), `BorrowedChild(b)` validates `b.ensure_parent_parked()?` without calling `park()` or `capture_ticket()` on the root item, and stores `HoleCheckedAuthority::BorrowedChild(b)` on any child suspension. In `reenter_with_observation` (`10171`), `BorrowedChild(b)` validates `b.validate_reentry(&self.state, seed.lexical_scope)?` *before* `reenter_prepared` removes the child hole from `self.parked`.

### `A3-07` — Stored `owner_epoch` in `OwnerStamp` and handle-authenticated `ResidentSessionCleanup` (`Task 2.2`, `Subtask 2.2.1`)

- **Status**: **Resolved; exact handle-authenticated signatures specified.**
- **Stored epoch**: `RuntimeLexicalScopeLease::owner_stamp(&self)` (`admission.rs:2121`) and `PrivateExecutionAdmission::owner_stamp(&self)` (`1410`) return `OwnerStamp { owner: self.owner.clone(), epoch: self.owner_epoch }` (never `OwnerStamp::capture`).
- **Handle-authenticated `ResidentSessionCleanup<'a, H, O>` API (zero raw `ScopeId` or unauthenticated `&str` methods)**:
  1. `abort_owned_continuation(&mut self, cont_id: &str, owner_token: &Arc<ContinuationOwnerToken>, reason: String) -> Result<bool, ResidentError>`: Each `ExecutionLifecycle` allocates a leaf `Arc<ContinuationOwnerToken>` (containing only a `Uuid`, no session/actor references) and installs it via `session.with_continuation_resource_owner(...)` (`resident_workbench.rs:9212`) into `ParkedContinuation.resource_owners` (`resident.rs:10432`). `abort_owned_continuation` verifies `entry.resource_owners` contains a pointer-identical `ContinuationOwnerToken` before aborting; a foreign hole in the same session refuses with `ResidentError::ForeignCustody`.
  2. `retire_private_host_binding_lease(&mut self, lease: &mut PrivateHostBindingLease) -> Result<(), ResidentError>`: Verifies `Arc::ptr_eq(&lease.cleanup.0, &self.session.custody_cleanup)` and `execution.owner_stamp() == self.stamp`.
  3. `retire_leased_scope(&mut self, lease: &RuntimeLexicalScopeLease) -> Result<ScopeRetirement, SessionError>`: Update `ActorAdmissionRegistry::settle_checkpoints` (`exomonad/actor/src/lineage.rs:497–528`) to return `Vec<AbandonedCheckpointScope>` retaining `retained_scope: Option<Arc<RuntimeLexicalScopeLease>>` instead of dropping the lease at line `526`. `retire_leased_scope` verifies `!lease.scope().is_root()`, `lease.owner_stamp() == self.stamp`, and `self.session.state.validate_lexical_scope_lease(lease.scope(), lease)?`.
  4. `abandon_private_execution(&mut self, execution: &PrivateExecutionAdmission) -> Result<ScopeRetirement, SessionError>` and `settle_superseded_private_execution(&mut self, execution: &PrivateExecutionAdmission, proof: &RuntimeSourceRetirementProof) -> Result<SupersededPrivateExecution, SessionError>`: Both require `&PrivateExecutionAdmission` with `execution.owner_stamp() == self.stamp`.

### `A3-08` — Ordinary private abandonment vs. supersession and unwind-safe reaping (`Task 2.3`, `Subtask 2.3.2`)

- **Status**: **Resolved.**
- **Ordinary abandonment (`PersistentSession::abandon_private_execution`)**:
  - Add `PrivateExecutionPhase::Abandoned` (`admission.rs:188`).
  - `abandon_private_execution(&mut self, execution: &PrivateExecutionAdmission)` validates owner/epoch/session, locks `1 -> 2 -> 3 -> 4`, verifies `pending_hosts.is_empty()` and `can_abort_after_source_retirement()`, transitions `state.phase = PrivateExecutionPhase::Abandoned` and `state.authored = PrivateAuthoredProgram::Failed`, calls `self.retire_scope_exclusive(execution.private_scope(), true)`, and clears `completed_values` / host progress—without requiring a `RuntimeSourceRetirementProof`.
  - Used for both pre-reload task drop (`ExecutionLifecycleGuard::drop` when no supersession proof exists) **and** normal finalization of failed/rejected/cancelled cells (`owned_workbench.rs:2446`, see `ARGON-R4-07` below).
- **Unwind-safe reaping**:
  - In `ResidentSession::with_cleanup_owner`, run `self.settle_dropped_custody()` before `f` **and** wrap `self` in `struct SettleDroppedCustodyOnExit<'a, H, O>(&'a mut ResidentSession<H, O>)` whose `Drop` calls `self.0.settle_dropped_custody()` whether `f` returns `Ok`, returns `Err`, or panics (unwinds).
  - In `with_execution_cleanup` (`resident_workbench.rs`), wrap the cleanup sequence in an RAII `UnfinishedCleanupBomb` that records `CleanupDisposition::Unconfirmed` and preserves remaining obligations in `ExecutionLifecycle` if `f` returns `Err` or unwinds before all steps complete.

### `A3-09` — Qualification cohort counts, aggregate process status, and host selector registration (`Task 3.3`, `Subtasks 3.3.1–3.3.2`)

- **Status**: **Agreed.** Base `cohorts()` (`qualification.py:213–362`) has 22 owned-resident cohorts (5 with `require_confirmed_cleanup: True`, 17 omitting it; `actor-notebook-contracts` is a separate native target). Derive `case_process_cleanup_status` once before final `completed` acceptance (`3186, 3213–3236, 3259`), require `owner_receipt.get("runner_reaped") is True` and `case_process_cleanup_status == "confirmed"` as defense in depth alongside per-case domain checks, and register the 5 coherent reload cases, `released_root_startup_already_owns_its_source_generation`, and the new `A -> B -> C` history in the host cohort roster.

---

## Part 2 — Cross-Stack Whack-a-Mole Findings (`ARGON-R4-01` through `ARGON-R4-13`)

Independent source audits across the four subsystems proved that the following concrete multi-owner / phase bugs will trigger the next wave of failures in `Task 3.1`–`3.3` unless folded into the tasks now:

### Cluster 1 — Rust Toolchain Multi-Version & Stage Coexistence (`Task 1.4` / `Epic 1`)

- **`ARGON-R4-01` (`tidepool/toolchain/src/certified_products.rs:7323–7361` vs `5097–5130, 6423–6452`)**:
  - *Defect*: `exact_source_owner_with_demand` checks `self.modules.get(&(unit, module))` (`7323`) *before* `self.prior_program_products` (`7341`). When `(unit, module)` is in `self.modules` with `V_B` (e.g., recompiled in Stage B) and a receipt asks for `version = Some(V_A)` (which lives in `self.prior_program_products`), line `7328` sees `version != &selected.owner.module_version` and **immediately returns `Err(CertificationError::Mismatch("source module version"))`** without consulting `self.prior_program_products`! Meanwhile, `available_source_dependency:5097` and `target_source_entry:6423` check `prior_program_products` before `self.modules`.
  - *Repair (fold into Task 1.4)*: When `version` is `Some(v)` and `v != &selected.owner.module_version`, do not error before checking `self.select_prior_product(unit, module, Some(v), demand)`; unify lookup precedence across `exact_source_owner_with_demand`, `available_source_dependency`, and `target_source_entry`.
- **`ARGON-R4-02` (`tidepool/toolchain/src/certified_products.rs:5856–5978`)**:
  - *Defects in `retain_consulted_prior_sources`*:
    1. Line `5897` calls `prior_products.prior_product(unit, module, *original_ordinal, demand)` **without passing `module_version`** from `ReceiptImportOwner::Source { module_version, .. }`, fetching the wrong version when multiple stages produced `(unit, module, original_ordinal)` and failing at line `5903` with `Mismatch("prior Source module version")`.
    2. Lines `5916–5926` and `5961–5971` key `retained_by_owner` by unversioned `prior.original_owner()` (`(unit, module, original_ordinal)`), refusing with `Refused("competing prior Source physical issuers")` whenever a stage references globals from two historical versions (`V_A` and `V_B`) of the same module!
    3. It appends into `self.prior_program_products` in receipt `BTreeMap` lexical order rather than chronological stage order.
  - *Repair (fold into Task 1.4)*: Thread `module_version` into `prior_products.select_prior_product(...)`, include `module_version` in `retained_by_owner`'s key for `ReceiptImportOwner::Source`, and preserve chronological stage order from `WorldStageNativeProducts`.
- **`ARGON-R4-03` (`tidepool/toolchain/src/declaration_context.rs:9435–9448, 13761–13770` & `certified_products.rs:503–537, 712–773`)**:
  - *Defects*: `ProgramSourceSupport::retain_imports` (`9435–9448`) refuses with `"program support changed its completed source issuer"` when `!Arc::ptr_eq(previous, incoming)` across stages (and `.or(physical_product)` at `9445` keeps the oldest stage); `ValidatedHomeContracts::issue` (`certified_products.rs:503–537`) keys `memberships` by unversioned `PackageHomeRootKey` (`(target, unit, module, original_ordinal)`), overwriting `InputOriginal` with `PriorProgram` and dropping contracts in `applicable_home_contract` (`755–764`) when `original != binding.binding.artifact()`.
  - *Repair (fold into Task 1.4)*: Update `ProgramSourceSupport::retain_imports` / `WorldStageNativeProducts` and `ValidatedHomeContracts::issue` to preserve versioned/artifact-matched prior custody across stages.

### Cluster 2 — Haskell Pipeline Half-Migrated Assumptions (`Tasks 1.1–1.3` / `Epic 1`)

- **`ARGON-R4-04` (`bridge/haskell/src/Tidepool/PreparedFormatting.hs:54–63`, `PreparedTime.hs:48–61`, `CompilerProducts.hs:185–197`)**:
  - *Defect*: Unlike `PreparedJson.hs:71–92` (`resolveJsonAuthorityWithCanonicalInterfaces`), `resolveFormattingAuthority` (`Tidepool.Double`) and `resolveTimeAuthority` (`Tidepool.Data.Time`) still require `Just source <- ml_hs_file modLocation` on disk and are never passed `canonicalInterfaces` in `CompilerProducts.hs:185–197`. In any source-less `ExactScope` / `World` stage, both return `Nothing` and silently compile the placeholder stub (`renderDoublePrec _ _ = ""`), breaking `Show Double` and `parseISO8601`.
  - *Repair (fold into Subtask 1.2.1)*: Share `resolveShippedHomeModule env canonicalInterfaces` across `PreparedJson`, `PreparedFormatting`, and `PreparedTime` and pass `canonicalInterfaces` in `CompilerProducts.hs:185–197`.
- **`ARGON-R4-05` (`bridge/haskell/src/Tidepool/GhcPipeline.hs:5098–5105, 6973–6978, 7233–7276`)**:
  - *Defects*:
    1. `observationFacts (CanonicalObservation _ input)` (`5105`) delegates to `hydratedModuleFacts` (`5098`), which hardcodes `moduleFactReferences = Set.empty` even though `canonicalOriginalModule` holds `finalizedTidyGuts` (`cg_binds`). In production `OptimizeCoreReachable` (`7233–7276`), any `CanonicalObservation` module truncates `reachableModuleClosure`, demoting its dependencies to `ValidationOnly`.
    2. `observeCanonical` (`6973–6978`) writes to `productInterfacesRef` without calling `installPreparedInterface` into `hsc_HPT` when deferred from `loadGraph`.
  - *Repair (fold into Task 1.3 / Subtask 1.2.1)*: Compute `bindingModuleRefs (cg_binds (finalizedTidyGuts (canonicalOriginalModule input)))` in `observationFacts (CanonicalObservation _ input)` and call `installPreparedInterface` in `observeCanonical`.
- **`ARGON-R4-06` (`bridge/haskell/src/Tidepool/CompilerProducts.hs:1311–1363`, `CompilerRequest.hs:550–554, 760–763`, `ExecutionProjection.hs:3418–3424`)**:
  - *Defects*:
    1. `stagedDeclarationInputReferences` (`CompilerProducts.hs:1311–1363`) walks `mi_exports iface` without filtering `nameModule_maybe name == Just (mi_module iface)`, crashing `certifiedBinderInputClosure` if an authored declaration module re-exports any package symbol or `RetainedGeneration` binding.
    2. `compileWithWorklist` (`CompilerRequest.hs:550–554`) initializes the worklist observer with `json = Nothing`, while `prepareArtifactsWithProjectionIntent` (`760–763`) extracts `JsonAuthority` from `hostBindings` without `foldM admitJsonAuthority`, invalidating every module in `OriginalProductWorklist`.
    3. `OriginalHomeProduct isHome` (`ExecutionProjection.hs:3418–3424`) is overloaded for both HOME modules and package groups and strips `Map.lookup symbol generations` to `Nothing` when `not (isHome owner)`.
  - *Repair (fold into Task 1.1 & Subtask 1.2.2)*: Filter/classify `stagedDeclarationInputReferences` through `StageNativeInventory`, resolve `JsonAuthority` once via `foldM admitJsonAuthority` before `compileWithWorklist`, and separate `OriginalHomeProduct` from `PackageGroupProduct` in `ExecutionProjection.hs`.

### Cluster 3 — Runtime & Actor Lifecycle Traps (`Tasks 2.1–2.3` / `Epic 2`)

- **`ARGON-R4-07` (CRITICAL Catch-22 Deadlock in `tidepool/runtime/src/session/resident.rs:7460–7463, 10302–10318` & `owned_workbench.rs:2538–2548`)**:
  - *Defect*: `settle_superseded_private_execution` (`admission.rs:5206`) refuses with `WorldCellPublicationIncomplete` while `!state.pending_hosts.is_empty()`, so pending host bindings (`dependencies.input` or unaccepted `RetainedHostBinding`) must be retired via `retire_private_host_binding_lease` -> `retire_private_host_binding_owner` (`resident.rs:7437`) *before* `settle_superseded_private_execution` (Task 2.3 Step 2b). **However**, `retire_private_host_binding_owner` (`resident.rs:7460–7463`) calls `facts.original_source.with_open_target(&target, ...)`, which checks `with_open_admissions` on **`facts.original_source` (Generation A's public source gate)**! After `reload` (`A -> B`) retires `facts.original_source`, `retire_private_host_binding_owner` (and `settle_dropped_custody` at `10303–10316`) **unconditionally fails with `SessionError::SourceAdmission(SourceAdmissionError::RetiredSource)`**, leaving `pending_hosts` non-empty and permanently wedging `settle_superseded_private_execution`!
  - *Repair (fold into Subtask 2.2.1 / 2.3.2)*: In `ResidentSession::retire_private_host_binding_owner` (`resident.rs:7460–7463`), replace `facts.original_source.with_open_target(&target, ...)` with `RuntimeOriginalSource::with_sources_and_targets([facts.original_source.clone()], [target.clone()], |_, _| ...)` (matching `settle_superseded_private_execution` at `admission.rs:5267–5268`).
- **`ARGON-R4-08` (`exomonad/actor/src/resident_workbench.rs:5367–5465`, `owned_workbench.rs:1165, 2446–2466`)**:
  - *Defects*:
    1. **`HostInputRetirement` (`resident_workbench.rs:5367–5465`)**: Pre-captures `access.with_machine(context, ...)` closures at cell start for `retire_for_publication` (`called at owned_workbench.rs:2539, 2599`) and spawns a detached `tokio::spawn` in `Drop` with a stripped `ResidentMachineAccess::new`. Once `with_active_execution` rejects checkouts after the cell leaves `Active`, `dependencies.retire_input_for_publication()` will fail unless `HostInputRetirement` is migrated to `ExecutionLifecycle` / `with_cleanup_owner`.
    2. **`callback_scope` retention for committed displays (`owned_workbench.rs:1165`, `display_callback_tests.rs:291–391`)**: Do **not** delete `owned.state.effects.callback_scope` while the cell is `Active` (a committed cell that publishes a selectable/expandable display needs `CallbackExecution.scope` to keep `private_scope` alive across turns, as tested by `retained_display_runs_after_private_admission_settles_and_current_scope_changes`). Instead, `.take()` `owned.state.effects.callback_scope` when transitioning `Active -> CleanupOnly` (and at normal finalization entry), and roll back uncommitted display/source/watch/reply-tool registrations when a cell is not published. ( Also pass `&self.context(kernel.identity())` (`public_scope`) to `self.run_receiver` at `resident_actor.rs:12397`.)
    3. **Normal finalization of failed/rejected/cancelled cells (`owned_workbench.rs:2446–2466`)**: Branch 3 of `begin_owned_finalization` currently calls `settle_owned_execution` without abandoning `private.admission` or retiring `private_scope`. Route Branch 3 through `CleanupOnly` -> `with_execution_cleanup` -> `cleanup_session.abandon_private_execution(&private.admission)`.
- **`ARGON-R4-09` (`exomonad/actor/src/resident_workbench.rs:4450–4493`, `3193–3197`)**:
  - *Defect*: `InstalledToolsState::replace_explicit` (`reload_spec` tool) constructs a new `Arc<ActorGeneration>` in-place without updating `ResidentActorLifecycle.current.generation` (`kernel/lifecycle/resident.rs:744`), breaking `Arc::ptr_eq` in `ActorPublicationGuard::reserve` (`3197`) on a subsequent source reload.
  - *Repair (fold into Subtask 2.2.2)*: Keep `ActorGeneration` identity synchronized with `ResidentActorLifecycle` (or separate explicit live tool overrides from `Arc<ActorGeneration>`).

### Cluster 4 — Reload `A -> B` Followed by Outer Host Restart (`Task 3.3` / Host & Recovery)

- **`ARGON-R4-10` (Split-brain active source between `<run_root>/workspace/active` + `DurableActorApplication::accepted_source` and `ActiveNotebookGeneration` in `recovery.sqlite`)**:
  - *Defect*: `ExomonadSourceReload::stage_generation` (`exomonad/host/src/exomonad/source/generation.rs:519–672`) and `ActorGenerationPublisher::run_publication_execution` (`resident_workbench.rs:3999–4034`) commit `B`'s `PersistedSourceArtifact` (`revisions/<identity_B>` and `helpers/run/revisions/<helper_B>`) into `recovery.sqlite`, without updating `<run_root>/workspace/active`, `<run_root>/.../helpers/run/active`, or `DurableActorApplication::accepted_source` in `actor-lifecycle.v2.jsonl`. On outer restart after `A -> B` reload, `compile_root` (`actor_host.rs:3442–3469, 3658–3663`) feeds `A`'s include path into `SessionLib::with_validation_include` (when certifying `B`'s recovered declarations!), `child_session_factory` (`3519–3559`), and `descriptor.with_source_layer` (`3659–3661`); conversely, if `workspace/active` is updated to `B`, `ObservedStartupRecovery::validate_manifest` (`embedded_recovery.rs:166–170`) and `durable_root_identity` (`actor_host.rs:796–800`) refuse startup because `application.accepted_source != accepted_source`.
- **`ARGON-R4-11` (`NotebookGenerationId` reset to `INITIAL (1)` and leaked `public_owners` on restart after reload)**:
  - *Defect*: `ResidentCommand::Configure` (`exomonad/actor/src/kernel/lifecycle/resident.rs:690–696`) constructs `RecoveryPublicOwner::new(path, incarnation)` with hardcoded `generation: NotebookGenerationId::INITIAL (1)`, and `transfer_owner` (`tidepool/runtime/src/session/recovery_store.rs:607–657`) overwrites `B`'s generation ID from `2` back to `1` (while `owned_workbench.rs:285–297, 338–353` also hardcodes `INITIAL`). Meanwhile, `commit_notebook_generation_with_world` (`persistent.rs:10012–10025`) inserts `{inc: 1, gen: 2}` into `public_owners` without removing `{inc: 1, gen: 1}`, permanently leaking superseded generations into `hydrate_recovery_graph` (`recovery_hydration.rs:435–454`).
- **`ARGON-R4-12` (`InitialActorConfiguration::Restored` re-injects initial launch facades into replacement generation `B`, causing `RecoveryBootstrapConflict`)**:
  - *Defect*: In-process `A -> B` reload (`expected.is_some()` in `prepare_actor_generation_in` at `resident_workbench.rs:4665–4676`) sets `next_context.source_imports = ActorSourceImports::default()` and skips `adopt_initial_actor_facades` (`initial_facades: None`). On outer restart, `InitialActorConfiguration::Restored` (`resident_actor.rs:8872, 8975, 9162`) calls `adopt_final_source_scope` (`resident_workbench.rs:12977`) and `prepare_actor_generation_in(..., expected: None)` (`4678`), calling `adopt_initial_actor_facades` with the launch descriptor's `source_imports` and failing `initialize_durable_public_scope_with_readiness` (`persistent.rs:3539`: `surface.initial_facades != previous.initial_facades`) with `RecoveryBootstrapConflict`.
  - *Question for Astra on `ARGON-R4-10`..`12`*: Should we add a focused subtask `2.2.3` (or `3.3.0`) to fix post-reload outer restart (`ARGON-R4-10`..`12`) before `Task 3.3` runs, or is outer restart after `A -> B` reload explicitly in scope for `Task 3.3`?
