# Argon Buttressing Audit Notes (`90d1e84d41`, `ARGON-BA-01`–`ARGON-BA-05`, `ARGON-BA-I01`–`ARGON-BA-I07`, `ARGON-BA-H01`)

- **Target Checkout**: `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026` at `90d1e84d41` (production commit `e74d4769df`, test commit `5f3cca4863`)
- **Integration Plan Checkout**: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023` at `1bacd9e53f`
- **Scope**: Bounded audit notes separating **Confirmed Defects** (`§1`), **Verified Intentional / Guarded Behavior & Hygiene** (`§2`), and **Unresolved Hypotheses** (`§3`), updated per [Astra's Revision 6 review](../astra/wave-1-phase-environment-revision-6-review.md#buttressing-audit-disposition). Not a prerequisite for Task 1.3; full implementation plans wait for verified findings.

---

## 1. Confirmed Defects (Reachable Producer -> Consumer Trace & Concrete Counterexample)

### `ARGON-BA-01` — Uncaught `WorldInputsFailure` Escaping `runHeldWorldSource` / `withHeldWorldSourceRefusal` (`GhcPipeline.hs:1631–1644, 1784–1799, 3190–3215, 5568, 10459–10520`; `CompilerRequest.hs:1238–1244`)

- **Revision**: `90d1e84d41`
- **Producer -> Consumer Trace**:
  1. `runHeldWorldSource` (`bridge/haskell/src/Tidepool/GhcPipeline.hs:3190–3196`) defines `importFailure :: WorldInputsFailure -> IO value` to translate `WorldInputsFailure WorldInputsUnavailable` -> `WorldCellUnavailable` and `WorldInputsFailure WorldInputsCorrupt` -> `WorldCellCorrupt`.
  2. Downstream callers of `runHeldWorldSource` catch `WorldCellRefusal`, `WorldQueryFailure`, `WorldModulePolicyFailure`, and `IOException`, **not** `WorldInputsFailure`:
     - `handleWorldObservationFailure` (`GhcPipeline.hs:2737–2744`) catches `WorldQueryFailure`, `WorldCellRefusal`, `WorldModulePolicyFailure`, and `IOException`.
     - `prepareWorldCell` (`bridge/haskell/src/Tidepool/CompilerRequest.hs:1238–1244`) catches `WorldCellRefusal` and `WorldModulePolicyFailure` and rethrows all other exceptions (`Nothing -> throwIO failure` at `1244`).
  3. Inside `runHeldWorldSource`, `` `catch` importFailure `` only wraps `readWorldImportBasis` (`3201`) and `hydrateWorldImportBasis` (`3212`). It does **not** wrap:
     - `worldCellPrefixLexicalOwners current prefix` (`GhcPipeline.hs:3204` -> `3600` -> `mergeWorldLexicalOwners` at `1406`), which throws `WorldInputsFailure WorldInputsCorrupt "World lexical import has conflicting exact units"`;
     - `qualifyWorldImportSources accumulated pendingImports` (`GhcPipeline.hs:3208` -> `1631, 1638, 1644`), which throws `WorldInputsFailure WorldInputsCorrupt` when selected owners, validated source, or canonical home adjacency (`actualEdges /= edges`) disagree;
     - `runCompileCycle` (`GhcPipeline.hs:5568`, `restoreWorldImportBasis` at `1784, 1792, 1799`, and `captureHeldWorldSourceSelection` at `10498, 10520` via `mergeWorldLexicalOwners`), where `withHeldWorldSourceRefusal` (`10459–10473`) only catches `ExecutionSourceFailure` and `IOException`.
- **Counterexample**:
  - In `WorldCellPrepare` or `WorldScopedQuery`, a physical world import candidate's validated source imports have different home-unit adjacency than its canonical `edges` (`GhcPipeline.hs:1644`: `actualEdges /= edges`), or a carried interface collides with a current source summary (`1792`). `qualifyWorldImportSources` / `restoreWorldImportBasis` throws `WorldInputsFailure WorldInputsCorrupt`. Because `WorldInputsFailure` is uncaught, the worker aborts with `ExtractOutcome::WorkerFailure` instead of emitting a structured `TPCWPREP6` / `TPWQ0002` `"rejected"` (`WorldCellCorrupt` / `WorldQueryCorrupt`) envelope.
- **Owning Repair**:
  - Fold into Task 1.3's outer typed refusal boundary ([`wave-1-phase-environment-response.md` `§3.2`](wave-1-phase-environment-response.md)): translate `WorldInputsFailure` to `WorldCellRefusal` across the entire `runHeldWorldSource` / `withHeldWorldSourceRefusal` scope in `Tidepool.GhcPipeline` (after `emitWorldAcquisitionRejection`), mapping `WorldInputsUnavailable -> WorldCellUnavailable` and `WorldInputsCorrupt -> WorldCellCorrupt`.
- **Discriminating Test**:
  - Exercise `WorldCellPrepare` / `WorldScopedQuery` with a physical world import whose validated source adjacency disagrees with its canonical `edges` (`GhcPipeline.hs:1644`) and assert that the worker returns a structured `"rejected"` receipt with tag `2` (`WorldCellCorrupt` / `WorldQueryCorrupt`) rather than `WorkerFailure`.

### `ARGON-BA-02` — `captureHeldWorldSourceSelection` Misclassifies `readWorldSourceInputs` Corruption as `WorldCellUnsupported` (`GhcPipeline.hs:10501–10506`)

- **Revision**: `90d1e84d41`
- **Producer -> Consumer Trace**:
  1. At `GhcPipeline.hs:10488–10490`, `demanded` is filtered by `worldHasSelectedSource facts (ownerKey (ms_mod summary))`.
  2. At `GhcPipeline.hs:10501–10506`, `captureHeldWorldSourceSelection` calls `readWorldSourceInputs owner initial facts (Set.toAscList demanded)` and maps `Left reason` to `throwIO WorldCellUnsupported`.
  3. Because every root in `demanded` already satisfies `worldHasSelectedSource facts`, the first guard in `readWorldSourceInputs` (`ExactScope.hs:2735`) is unreachable from `10501`; `readWorldSourceInputs` returns `Left` only when `readWorldTypeInputs` fails (missing dependency row, seal mismatch, or corrupt interface) or when a selected source root lacks its `SourceOriginal` canonical proof (`"demanded Context source lost its canonical proof"` at `2742`).
  4. By contrast, `readWorldImportBasis` (`GhcPipeline.hs:1517–1518`) maps `Left` from `readWorldTypeInputs` to `WorldInputsFailure WorldInputsCorrupt` -> `WorldCellCorrupt`.
- **Counterexample**:
  - A demanded source root in `captureHeldWorldSourceSelection` has a corrupted `TYPE` closure or non-`SourceOriginal` evidence; `captureHeldWorldSourceSelection` throws `WorldCellUnsupported` (`0`) instead of `WorldCellCorrupt` (`2`).
- **Owning Repair**:
  - In Task 1.3 ([`wave-1-phase-environment-response.md` `§3.3`](wave-1-phase-environment-response.md)), `readWorldSourceInputs` is deleted and `captureHeldWorldSourceSelection` derives `typeEntries` and `proofs` directly from `completedBasis` (where `readWorldTypeInputs` failures already settle to `WorldCellCorrupt`).
- **Discriminating Test**:
  - Verify that a corrupt `TYPE` closure on a graph-demanded physical source candidate settles to `WorldCellCorrupt` (`2`), not `WorldCellUnsupported` (`0`).

### `ARGON-BA-04` — `PersistentSession::next_lib_module` Collapses Recovery-Store Fence / Allocation-Ceiling `SessionError` into `Option::None` (`tidepool/runtime/src/session/persistent.rs:1693–1695`, `resident.rs:5212–5214`, `mod.rs:1295–1335`, `exomonad/actor/src/resident_workbench.rs:17137–17141`)

- **Revision**: `90d1e84d41`
- **Producer -> Consumer Trace**:
  1. `SessionLib::next_module(&self) -> Result<SessionModule, SessionError>` (`tidepool/runtime/src/session/mod.rs:1295–1301`) calls `self.durable_allocation_ceiling()?` (`1324–1335`) -> `self.held_recovery_store()?` (`1305–1320`), which validates the recovery store's writer lease (`validate_owner()?`), reads the SQLite durable allocation ceiling, and checks `generation_lease::requested_end(self.log.generation(), 1)?` (`SessionError::GenerationExhausted`).
  2. `PersistentSession::next_lib_module` (`persistent.rs:1694`) calls `self.lib.as_ref().and_then(|lib| lib.next_module().ok())`, collapsing `Err(SessionError)` into `None`.
  3. Its sole production consumer via `ResidentSession::next_declaration_module` (`resident.rs:5212–5214`) is `prepare_cell_program_snapshot` (`exomonad/actor/src/resident_workbench.rs:17137–17141`), which maps `None` to `ResidentActorWorkbenchError::CompileInfrastructure("resident cell session has no declaration plane")` instead of `ResidentActorWorkbenchError::Resident(ResidentError::Session(err))`.
- **Counterexample**:
  - When a resident session has `self.lib = Some(lib)` whose `RunRecoveryStore` writer lease has been fenced by a competing incarnation (so `validate_owner()` returns `Err(SessionError::RecoveryStore(...))`), `prepare_cell_program_snapshot` misreports `"resident cell session has no declaration plane"` instead of the fenced recovery-store error.
- **Owning Repair**:
  - Migrate the owning API directly: change `PersistentSession::next_lib_module` (`persistent.rs:1693`) and `ResidentSession::next_declaration_module` (`resident.rs:5212`) to return `Result<Option<SessionModule>, SessionError>` (`self.lib.as_ref().map(SessionLib::next_module).transpose()`), and propagate `Err(err)` in `resident_workbench.rs:17137`. Do not retain an error-erasing fallback wrapper.
- **Discriminating Test**:
  - Fence the `RunRecoveryStore` writer lease (or exhaust the generation counter) on a session with an active `SessionLib` and verify that `next_lib_module` / `next_declaration_module` returns `Err(SessionError::...)` rather than `Ok(None)`.

### `ARGON-BA-05` — `PersistentSession::public_visibility_snapshot_in` Collapses `BindingPromotionError` into `Option::None`, Triggering Spurious `Rebase` / `RestageMetadata` or `StaleStagedDeclaration` (`tidepool/runtime/src/session/persistent.rs:3084–3097, 4338–4368`, `admission.rs:641–643`, `tidepool/codegen/src/binding_table.rs:1507–1528, 2642–2696`)

- **Revision**: `90d1e84d41`
- **Producer -> Consumer Trace**:
  1. In `public_visibility_snapshot_in` (`persistent.rs:3093–3097`), after confirming `self.scopes.is_live(scope)` and `self.lib.is_some()`, line `3097` runs `let source_selection = self.bindings.scope_snapshot(&self.scopes, scope).ok()?;`.
  2. `BindingTable::scope_snapshot` (`binding_table.rs:1507–1528`) calls `validate_source_domain_selection_in` (`2642–2696`), which returns `Err(BindingPromotionError::MissingOrForeignSourceInstance)` or `Err(BindingPromotionError::ConflictingSourceOrigin)` when `scope`'s `source_selection` references a missing/foreign `SourceLeaseKey` or conflicting `NativeDomainSelection`.
  3. Because `.ok()?` erases `Err(BindingPromotionError)` into `None`:
     - `attempt_public_manifest_commit` (`persistent.rs:4352–4368`) sees `self.public_visibility_snapshot_in(ticket.public_scope).as_ref() != Some(&ticket.semantic.expected_public)` and returns `Ok(PublicationAttempt::Rebase(intent.clone()))` or `Ok(PublicationAttempt::RestageMetadata(ticket.certified))` instead of refusing with `Err(SessionError::InvalidPublicBindingPromotion(err))`;
     - `reserve_binding_interface` (`admission.rs:641–643`, after already verifying `scope` is live and `self.lib` is `Some`) maps that `None` to `Err(SessionError::StaleStagedDeclaration)` instead of `Err(SessionError::InvalidPublicBindingPromotion(err))`.
- **Counterexample**:
  - If `ticket.public_scope` contains a `source_selection` entry whose `SourceLeaseKey` is absent from `self.bindings.source_instances`, `attempt_public_manifest_commit` (`persistent.rs:4353`) returns `Ok(PublicationAttempt::Rebase(...))` / `Ok(PublicationAttempt::RestageMetadata(...))` instead of `Err(SessionError::InvalidPublicBindingPromotion(BindingPromotionError::MissingOrForeignSourceInstance))`.
- **Owning Repair**:
  - Migrate the owning API directly rather than adding a parallel `try_*` helper alongside an error-erasing fallback: change `PersistentSession::public_visibility_snapshot_in(&self, scope: ScopeId) -> Result<Option<PublicVisibilitySnapshot>, BindingPromotionError>` and `PersistentSession::public_visibility_snapshot(&self) -> Result<Option<PublicVisibilitySnapshot>, BindingPromotionError>` (`persistent.rs:3084–3097`, returning `Ok(None)` only when `!self.scopes.is_live(scope)` or `self.lib.is_none()`), and update all callers (`attempt_public_manifest_commit` at `persistent.rs:4338, 4353`, `reserve_binding_interface` at `admission.rs:642`, and `persistent.rs:1699, 2551, 3151, 3260, 4214`).
- **Discriminating Test**:
  - Construct a `PersistentSession` state where `scope_snapshot` on `public_scope` returns `Err(BindingPromotionError::MissingOrForeignSourceInstance)` and verify that `reserve_binding_interface` and `attempt_public_manifest_commit` fail with `SessionError::InvalidPublicBindingPromotion(BindingPromotionError::MissingOrForeignSourceInstance)` rather than `StaleStagedDeclaration` or `PublicationAttempt::Rebase`.

---

## 2. Verified Intentional or Guarded Behavior & Hygiene (Do Not Prescribe Behavioral Changes)

| ID | Location (`90d1e84d41`) | Verification Trace & Disposition |
|---|---|---|
| `ARGON-BA-I01` | `OriginalExecutionContext::display_owner` (`tidepool/runtime/src/session/resident.rs:609–626`; `tidepool/toolchain/src/declaration_context/execution_evidence.rs:82–125, 231–248`) | **Intentional Behavior (Astra's Correction Verified)**: `self.evidence.completed()` performs zero I/O; it inspects the immutable `OriginalInstanceCensus` (`Complete` vs. `MissingOwners`) frozen on `OriginalExecutionEvidence`. Caching `display: None` locally in `self.displays` while omitting it from the shared cross-context `self.display_owners` table is intentional (`resident.rs:615–616`). |
| `ARGON-BA-I02` | Hex conversions (`digitToInt` / `showHex` / `hexBytes` at `ExtractRequest.hs:1478–1479`, `GhcPipeline.hs:1210–1215, 2688–2693`, `PackageWitness.hs:743–751`, `CompilerRequest.hs:1580–1582`, `ExactHydration.hs:2091–2092`, `ExactScope.hs:4152–4153, 4478`, `CertifiedProducts.hs:601, 1893`, etc.) | **Guarded by Admission Invariant (Astra's Correction Verified)**: All 5 `digitToInt` decoder sites are guarded inline or by upstream wire admission (`validWorldIdentity`, `validWorldRealizationReference`, `shaHex`), and all `showHex` encoders format `Word8` bytes (`0..255`). Consolidating them into a shared `Tidepool.Hex` module is pure code hygiene, not a crash defect. |
| `ARGON-BA-I03` | `validateCandidateCanonicalInterfaceProof` (`bridge/haskell/src/Tidepool/ExactScope.hs:1833–1856, 1923`) | **Dead Code / Guarded**: `reader` and `expectedSeal` (`1833–1845`) are passed to `_readInput` (`1923`), which is unused because `validateCanonicalInterfacesUsing` exclusively calls `verifiedInput` and `readCertificate` with explicit expected SHA-256 digests (and even if called with `""`, `capturedRequestInputToken` at `RequestInputs.hs:275` fails closed because a 64-hex SHA-256 never equals `""`). Deleting `reader`, `expectedSeal`, and `_readInput` is dead-code hygiene. |
| `ARGON-BA-I04` | `IOException` catchers in `GhcPipeline.hs:2643, 2744, 10325, 10469` vs. `isUserError` in `ExactScope.hs:2459, 2821, 3100` | **Intentional Boundary Distinction**: `ExactScope.hs` uses `fail` (`userError`) for CBOR/seal validation inside `IO`, whereas `validateCanonicalSourceInputsWithViews` (`GhcPipeline.hs:10642–10816`) throws typed `ExecutionSourceFailure` for validation failures and reserves `IOException` for genuine filesystem I/O errors (`Unavailable`). |
| `ARGON-BA-I05` | `Map.!` lookups at `ExactScope.hs:632` and `GhcPipeline.hs:6868` | **Guarded by Upstream Invariant**: `scopeProducts` is populated exclusively via `selectedCensusProducts` (`ExactScope.hs:757–766, 1552`), guaranteeing membership in `census`; at `GhcPipeline.hs:6868`, `validatedMemo` is drawn from `sourceOrder` $\subseteq$ `mgModSummaries' modGraphRaw` (and `loadedFinalized . (\entry -> payloadLoaded ...)` can be simplified to `payloadFinalized . gmePayload` as hygiene). |
| `ARGON-BA-I06` | Substring freshness checks (`isInfixOf`) at `Binders.hs:656, 999, 1005, 1022` and `GhcPipeline.hs:2791` | **Intentional Conservative Freshness Check**: `not (candidate `isInfixOf` source)` is a sound over-approximation of token non-membership for choosing synthetic internal identifiers, and `Binders.hs:1022` is only invoked on `name`s already allocated by `allocateWorldExpressionNames` (`GhcPipeline.hs:2782–2794`) and verified by `validateHeldWorldCell` (`2833`) against `worldCellTemplate recipe ++ worldCellSource recipe`. |
| `ARGON-BA-I07` | `CompilerWorld::private_binding_changes` (`compiler_world.rs:2548–2590`), `current_module_interface` (`certified_products.rs:7713–7738, 14651–14662`), `PackageInterfaceCatalog` (`artifacts.rs:3230–3294`), `module_candidates.rs` best-effort cache, `certified_products.rs:13802`, and `resident_interactive.rs:306` | **Intentional / Guarded**: `private_binding_changes` filters by exact `(SessionVarId, defining_scope)` identity (`fact.session_var == id && fact.defining_scope == defining_scope`); `current_module_interface` is preceded by `CertificationError::Mismatch("selected candidate")` at `14661` (making `.or_else(...)` at `7732` dead code); `PackageInterfaceCatalog` `current` and `interfaces` are key-disjoint or identical-witness subsets; `module_candidates` is an opportunistic cache with `host_work::checkpoint()?` cancellation checks; `certified_products.rs:13802` requires `count == 1` (`13806`); `resident_interactive.rs:306` intentionally allows builtin `status` inspection before custom tools are installed. |

---

## 3. Unresolved Hypotheses (Require Targeted Investigation Before Any Change)

### `ARGON-BA-H01` — `CertifiedSourceSelection` Continuation Fallback When `self.modules.get(...)` Is `None` (`tidepool/toolchain/src/certified_products.rs:7134–7144` -> `compiler_projection.rs:5124–5142`)

- **Revision**: `90d1e84d41`
- **Observation**:
  - In `CertifiedSourceSelection::select_native_inputs_with_validation` (`certified_products.rs:7134–7144`), when `self.modules.get(&(owner.unit, owner.module))` is `None` for a non-`NewProduct` dependency under `CertifiedInputOrigin::Continuation(source)`, `canonical` falls back to `source.projection().snapshot_roles().get(&identity).map(|role| role.interface())`.
  - When `role.original()` is `Some(selected_original)`, `checked_native_input_decision` (`compiler_projection.rs:5157–5160`) verifies `selected_original == original && entry.descriptor.id == original && role.interface() == canonical && admitted.interface().1.descriptor.id == canonical`.
  - However, when `role.original()` is `None` (`CompilerInputRole::InterfaceOnly`), `checked_native_input_decision` (`5137–5142`) returns `Ok(InputNativeDecision::UnissuedPolicy)` without checking whether `canonical` is still present in `self.modules`.
- **Unresolved Question & Discriminating Check**:
  - Determine whether `CertifiedSourceSelection::from_product_compiler_inputs` (`certified_products.rs:14790`) can ever construct a `CertifiedSourceSelection` where a module has `IssuedAvailability` candidates in `self.issued_native_availability()` (`7101`), is absent from `self.modules` (`7135`), and has `CompilerInputRole::InterfaceOnly` in `source.projection().snapshot_roles()` (`7141`). Do not modify `7138–7144` unless a concrete test case establishes that this state is reachable and should refuse.

### `ARGON-BA-03` (Reclassified from `§1` per Astra's Review) — `SettledIds::from_facts` Single-Program vs. Selected-Owner Validation (`tidepool/runtime/src/session/prepared.rs:1263–1326, 1370, 3067–3145`, `tidepool/runtime/src/session/prepared/closed.rs:993, 1273`)

- **Revision**: `90d1e84d41`
- **Observation & Astra's Correction**:
  - `ProgramFacts::from_definitions` (`prepared.rs:1370`) executes `facts.settled = SettledIds::from_facts([&facts]).ok().flatten();`, whereas `PreparedEngine::install_native_turn` (`tidepool/runtime/src/session/prepared/closed.rs:993, 1273`) computes `let settled = SettledIds::from_facts(self.programs.values().chain(facts.iter()))?;`.
  - As Astra noted ([`wave-1-phase-environment-revision-6-review.md`](../astra/wave-1-phase-environment-revision-6-review.md#buttressing-audit-disposition)), `duplicate_done` (`prepared.rs:5422–5425`) fabricates private `DefinitionFacts` directly and cannot be produced by `PreparedProgram` validation (`validate_constructor_tags_and_families` at `tidepool/repr/src/serial/read.rs:527–554` rejects duplicate constructor names in the same family), and joining `self.programs.values()` globally inside `admit_program_facts` / `plan_batch_evidence` would impose global uniqueness across all retained programs in engine custody even when alternative nominal owners coexist across unrelated turns.
- **Unresolved Question & Discriminating Check**:
  - Before proposing any change to `ProgramFacts::from_definitions` (`prepared.rs:1370`) or `admit_program_facts` (`3067`), construct a **valid** `PreparedProgram` counterexample that passes `PreparedProgram` validation (`read.rs:527–554`) and `admit_program_facts` (`prepared.rs:3067`) while triggering a single-program `ConflictingSettledConstructors` failure (for example, wrong namespace or split units across two valid `DataCon` entries in one `PreparedProgram`), and verify that any cross-program `SettledIds` join is scoped strictly to the selected execution closure rather than all retained programs in `self.programs`.

---

## 4. Write-Disjoint Positional-Argument, Tuple-Indexing, and Parallel-Map Hygiene Parcels (`ARGON-BA-P01`–`ARGON-BA-P04`)

To avoid colliding with the two active writers (`wave2_phase_environment` on `ExactHydration.hs`/`GhcPipeline.hs` and `wave2_child_transport` on `resident.rs`/`admission.rs`/`resident_workbench.rs`), structural positional-argument and tuple-indexing cleanups are partitioned by write-ownership boundary:

### Group A — Write-Disjoint Now (Zero File Overlap with Active `1.3` and `2.1.2` Writers)

1. **`ARGON-BA-P01` — `tidepool-toolchain` Positional Tuple & Parallel-Map Cleanup**:
   - **Owned files**: `tidepool/toolchain/src/checked_cell.rs`, `tidepool/toolchain/src/declaration_context/source_admission.rs`, `tidepool/toolchain/src/declaration_context.rs`.
   - **Concrete replacements**:
     - **`SettledNativeBinding` 4-tuple (`checked_cell.rs:2568–2573, 2628–2634, 3074–3076, 3109–3110`)**: Replace `type SettledNativeBinding = (String, SymbolIdentity, u64, u64)` (where `.0` is unread in `EarlierItemRuntimeInput` and `.2`/`.3` are adjacent `u64`s for `generation` vs. `session_var`) with `struct SettledNativeBinding { binder: String, symbol: SymbolIdentity, generation: u64, session_var: SessionVarId }` (converting `SessionVarId::from_extract` once at construction).
     - **6-tuple `source_import_role_rows` (`(&str, &str, bool, &str, u8, bool)`) and 3-tuple `owner` (`(unit, module, boot)`) (`declaration_context/source_admission.rs:226`, `declaration_context.rs:11077, 12611–12711`)**: Replace `.0`/`.1`/`.2` indexing and the 6-element tuple with named structs `SourceImportRoleRow<'a>` and `SourceModuleNode<'a> { unit, module, is_boot }`.
     - **3-map lockstep in `CertifiedArtifactGroupBindings` (`declaration_context.rs:18724`)**: Unify the 3 parallel `BTreeMap<NativeGroupBinding, ...>` maps into a single `BTreeMap<NativeGroupBinding, CertifiedGroupBindingEntry>`.
2. **`ARGON-BA-P02` — `tidepool-runtime` Leaf Tuple & Lockstep-Map Cleanup**:
   - **Owned files**: `tidepool/runtime/src/session/recovery_store.rs`, `tidepool/runtime/src/session/prepared/closed.rs`.
   - **Concrete replacements**:
     - **`PhysicalFileIdentity` (`recovery_store.rs:1072–1092`)**: Replace `physical_identity(path: &Path) -> Result<(u64, u64), StoreError>` (`(dev, ino)` both `u64`) with `struct PhysicalFileIdentity { dev: u64, ino: u64 }`.
     - **`NativeInstantiation` 4-map lockstep (`prepared/closed.rs:506–516`)**: Unify the 4 parallel `BTreeMap<NativeOccurrence, ...>` maps into a single `BTreeMap<NativeOccurrence, NativeOccurrenceInstantiation>`.

### Group B — Sequence Immediately After `2.1.2` (`wave2_child_transport`) Merges

3. **`ARGON-BA-P03` (Joined with `ARGON-BA-04` & `ARGON-BA-05`) — `tidepool-runtime` / `exomonad-actor` Session & Lifecycle Signature Hygiene**:
   - **Owned files**: `tidepool/runtime/src/session/{prepared,persistent,resident,admission}.rs`, `exomonad/actor/src/resident_workbench.rs`.
   - **Concrete replacements**:
     - Land `ARGON-BA-04` (`next_lib_module` / `next_declaration_module` -> `Result<Option<SessionModule>, SessionError>`) and `ARGON-BA-05` (`public_visibility_snapshot_in` / `public_visibility_snapshot` -> `Result<Option<PublicVisibilitySnapshot>, BindingPromotionError>`).
     - Replace `close_realm(&mut self, realm: RealmId) -> (usize, usize)` (`prepared.rs:4639`, `persistent.rs:1447`, `resident.rs:5733`) with `ClosedRealmCounts { pub frames: usize, pub handles_released: usize }` and `codegen_totals(&self) -> (u64, u64)` (`prepared.rs:4699`, `persistent.rs:1462`, `resident.rs:5802`) with `CodegenTotals { pub compiled_functions: u64, pub compiled_code_bytes: u64 }`.
     - Delete the dead `effectful: bool` parameter on `ResidentSession::run_observation_with_sites` (`resident.rs:9556`) and replace `continuing: bool` (`persistent.rs:10128, 10183`) with `GenerationCommitDisposition`.

### Group C — Sequence Immediately After `1.3` (`wave2_phase_environment`) Merges

4. **`ARGON-BA-P04` — Haskell `tidepool-extract` Positional Record, Anonymous Import-Tuple, and Same-Type Parameter Cleanup**:
   - **Owned files**: `bridge/haskell/src/Tidepool/{GhcPipeline,ExactScope,ExactHydration,CompilerProducts,CompilerRequest,CertifiedProducts,ExecutionProjection,ImportAdmission}.hs`, `ImportAdmission/Internal.hs`.
   - **Concrete replacements**:
     - **Positional `data` constructors -> Named records (strictly preserving per-field strictness `!` vs. lazy thunks)**: Convert multi-field positional handoff records (`WorldSourceSelection`, `WorldCellPrefix`, `WorldCellOperandProjection`, `WorldStagedValue`, `WorldObservationStage`, `WorldPrivateCompletion`, `MatchedImportDriver`, `WorldCellOperandInputs`, `WorldTypeClosureEntry`, `OfferedWorldInputs`, `WorldRestoration`, `BoundCompilerRequest`, `CheckedCompilation`) to named fields without adding `!` to lazy memo/thunk fields (e.g., `RawModuleSemantics` at `ExecutionProjection.hs:371`, `OriginalProjectionEntry` at `403`).
     - **Anonymous import-graph tuples**: Replace `[((String, String, Bool), [(DependencyQualifier, String, Bool, String)])]` (where `unitId` is 1st in the outer 3-tuple `(unitId, moduleName, isBoot)` and 4th in the inner 4-tuple `(qualifier, moduleName, isBoot, unitId)`) and `[(String, String, Bool, String, Int)]` (`ImportAdmission/Internal.hs:105–116`, `ExactScope.hs:1717, 1766`, `GhcPipeline.hs:8476, 8492, 8858, 8878`, `CompilerRequest.hs:1542–1557`) with named domain records.
     - **Value-binding 5-tuples `(SymbolIdentity, Word64, Word64, Word64, BS.ByteString)` (`ExactScope.hs:2240–3943`)**: Replace the raw 5-tuple (3 adjacent `Word64`s for `variable`, `scope`, `generation`) with a named struct (`WorldBindingIdentity`).
     - **Same-type multi-argument functions (`CompilerProducts.hs:1756–1776`)**: Replace the 3-`String` + 3-`ByteString` parameter list on `exactProgramProductVersionFromDigest` with a named input record.

---

## 5. Type-Erasure & `downcast_ref` Purge (`ARGON-BA-P05`)

Triggered by the P02 test investigation (`refused_install_retains_primary_and_uncertain_abort_separately` at `tidepool/runtime/src/session/package_runtime_tests.rs:248–253`), an audit of all `.downcast_ref` / `.downcast` occurrences at `43155cb5f7` separates legitimate external `Any` boundaries (`std::panic::catch_unwind` payloads, `fvm_ipld_hamt::Error::Dynamic`, `ractor::SpawnErr::StartupFailed(Arc<dyn Error>)`, and cross-crate `CheckpointLease::host_attachment`) from self-inflicted internal type erasure where we own both producer and consumer:

1. **Redundant `Error::source()` Downcast on Already-Typed `PreparedRuntimeError` (`tidepool/runtime/src/session/package_runtime_tests.rs:248–253`)**:
   - **Cause**: `uncertain` is already a typed `PreparedRuntimeError` that lines `254–267` immediately match as `PreparedRuntimeError::InstallCleanup { primary, cleanup }`. Lines `248–253` erase `uncertain` via `.source()` and call `.downcast_ref::<PreparedRuntimeError>().unwrap()`, which always panics with `None` because `#[source] primary: Box<PreparedRuntimeError>` (`prepared.rs:317–321`) exposes `Box<PreparedRuntimeError>` as the concrete `dyn Error` type (the same `thiserror` `Box<T>` trap worked around in `declaration_context.rs:32200–32205`).
   - **Owning repair**: Delete the redundant `.source().unwrap().downcast_ref::<PreparedRuntimeError>()` round-trip in `package_runtime_tests.rs:248–253` (the direct `PreparedRuntimeError::InstallCleanup { primary, cleanup }` match at `254–267` already asserts both `primary` and `cleanup` directly), or if `Error::source()` traversal is retained, unbox `primary` in a manual `source()` implementation rather than downcasting `Box<T>`.

2. **Same-Crate Continuation Authority Erasure in `ParkedHoleAbortState` (`exomonad/actor/src/resident_workbench.rs:5515, 5557, 5673–5678, 9203–9213, 9475–9483, 10013–10019, 12828–12833`)**:
   - **Cause**: Inside `exomonad-actor`, `ParkedHoleAbortState` stores `retained_authority: Option<Arc<dyn std::any::Any + Send + Sync>>` and then downcasts it at `5676` and `12831` via `authority.downcast_ref::<crate::resident_actor::ExecutionResourceOwners>()` to call `authorizes_cleanup_context`. Only two concrete types are ever stored in production: `Arc<ExecutionResourceOwners>` (`9482`) and `Arc<RuntimeLexicalScopeLease>` (`10018`).
   - **Owning repair (include in Foundation 3 / `ARGON-BA-P03` `resident_workbench.rs` lane)**: Replace `retained_authority: Option<Arc<dyn Any + Send + Sync>>` on `ParkedHoleAbortState` with a closed enum in `exomonad-actor` (`RetainedContinuationAuthority { ExecutionResources(Arc<ExecutionResourceOwners>), InstallationScope(Arc<RuntimeLexicalScopeLease>) }`), Pattern-match directly in `5673` and `12828`, and coerce to `Arc<dyn Any + Send + Sync>` only at the cross-crate call `session.with_continuation_resource_owner(...)` (`9212`).

3. **Self-Inflicted `Box<dyn Error>` Erasure in `prepare_root` (`exomonad/actor/src/resident_actor.rs:15643–15677`, `exomonad/actor/src/local_actor/run_control/preparation.rs:1063–1068`)**:
   - **Cause**: `resident_actor.rs:15643` boxes a typed `ractor::SpawnErr` into `Box<dyn std::error::Error + Send + Sync>`, then six lines later (`15649`) downcasts it back via `error.downcast_ref::<ractor::SpawnErr>()`, downcasts it again in `preparation.rs:1066`, and downcasts it a third time in `resident_actor.rs:15675`.
   - **Owning repair (include in Foundation 3 actor lifecycle lane)**: Parameterize or type the root preparation error / startup-cleanup carrier directly on `ractor::SpawnErr` (or a typed `RootPreparationError` enum) instead of erasing to `Box<dyn Error>` and downcasting three times across `resident_actor.rs` and `preparation.rs`.

4. **Domain Causes Stuffed Inside `std::io::Error` in `SpawnError` (`tidepool/extract-cmd/src/lib.rs:419–440`, `tidepool/extract-cmd/src/endpoint.rs:3172, 3842`, `tidepool/toolchain/src/compiler_world.rs:5441, 8567, 8584, 8610, 9115, 10181, 10187`)**:
   - **Cause**: `SpawnError` stores `source: std::io::Error` and packs its own domain errors (`daemon::DaemonError`, `CompilerResponseRejection`, `CompilerResponseFailure`) into `std::io::Error::new(..., cause)`, requiring `completion_failure()` (`lib.rs:421`) and `response_rejection()` (`lib.rs:430`)—plus `compiler_world.rs` tests—to recover them via `self.source.get_ref()?.downcast_ref::<...>()` for retry and rejection control flow.
   - **Owning repair (write-disjoint `tidepool-extract-cmd` + `compiler_world.rs` test consumer parcel)**: Store a typed `SpawnErrorCause` enum on `SpawnError` (`Io(std::io::Error)`, `Daemon(daemon::DaemonError)`, `ResponseRejection(CompilerResponseRejection)`, `ResponseFailure(CompilerResponseFailure)`) so `completion_failure()` and `response_rejection()` pattern-match without `Any` downcasting.

5. **Local `Box<dyn Error>` Erasure Used for Control Flow in `exomonad/host` (`exomonad/host/src/exomonad/source/generation.rs:471–480`, `exomonad/host/src/exomonad/source.rs:812–828`, `exomonad/host/src/bin/exomonad.rs:253–265`)**:
   - **Cause**: `generation.rs:471–480` erases errors in its local `restore()` closure to `Box<dyn std::error::Error>` and immediately calls `error.downcast_ref::<std::io::Error>()` to choose between `SourceInspectionError::Unavailable` and `SourceInspectionError::Unreadable`; `bin/exomonad.rs:257` erases `try_main()` to `Box<dyn Error>` and downcasts `HostBootRefusal` to choose the process exit code.
   - **Owning repair (write-disjoint `exomonad/host` parcel)**: Return `SourceInspectionError` (or a local typed enum) directly from `restore()` in `generation.rs:471`, and return a typed top-level CLI error enum (distinguishing `HostBootRefusal` from general CLI errors) from `try_main()` in `bin/exomonad.rs:268`.
