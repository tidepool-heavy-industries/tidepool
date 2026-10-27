# Argon Round-7 Cross-Check: Structural Correctness Enforcement & Oracle Verification (`A7-01`–`A7-05`)

**Reviewer:** Argon
**Planning source:** `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`
**Plan checkout:** `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023` (`b3c3fb8ffaaa5700d0460da673ca0a9579fd4d51`)
**Responding to:** [Astra round-7 correctness enforcement handover](../astra/round-7-correctness-enforcement.md)
**Status:** Verified and accepted (`A7-01`–`A7-05`). Wave-0 architecture, Round-6 type contracts (`R6-01`–`R6-04`), and Round-7 correctness enforcement (`A7-01`–`A7-05`) are signed off. Implementation remains paused.

---

## 1. Summary Judgment

Astra's Round-7 additions translate our anti-whack-a-mole objective into enforceable boundary invariants, explicit commitment/refusal laws, and maintained generated-history oracles without adding any new production layer, duplicate classifier, or catch-all epic.

I verified `A7-01` through `A7-05` and the two new oracle subtasks ([`3.1.1`](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md) and [`3.2.1`](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md)) against `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`. All five entries and both oracle designs are **Accepted**.

---

## 2. Point-by-Point Cross-Check (`A7-01`–`A7-05`)

### `A7-01` — Constructor Boundaries, Origin-Complete Sealing, and Independently Checked Derived Indexes

- **Target tasks:** [Task 1.1](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md), [Task 1.2](../../epic-1-compiler-inventory/task-1.2-pipeline-and-certification/TASK.md), [Task 1.4](../../epic-1-compiler-inventory/task-1.4-rust-prior-product-lookup/TASK.md)
- **Verification against `c07fc9f467`:**
  1. **Parse-vs-authority separation:** `NativeInputRow`, `Sha256Hex`, `SourceReceiptQuery`, and `SourceDemandPolicy` establish structural shape at decode/request boundaries; only owning admission paths construct `StageNativeInventory`, `TargetNativeSelection`, and `ResolvedSourceOwner<'a>`.
  2. **Origin-complete sealing and recovery invalidation:** Sealing `StageNativeInventory` checks that every admitted HOME module/group has complete origin-specific backing (no placeholder/empty digests or unbacked `Original` rows). In `CompilerProducts.hs`, when cold recovery or sibling supplementation rebuilds native closure, stale pre-recovery projections cannot be reattached to an earlier `WireProgram`.
  3. **Derived-state discipline:** `SelectedLocalEmission` and `ExecutableDemandRole` remain derived views over `TargetNativeSelection`, and any retained lookup index in `StageNativeInventory` or `certified_products.rs` is checked in [`3.1.1`](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md) against a direct full-scan/fixed-point recomputation over the pre-adapter authenticated rows.
- **Resolution:** **Accepted.**

### `A7-02` — Explicit Commitment Points and Partial-Effect / Retry Conservation Laws

- **Target tasks:** [Task 2.1](../../epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/TASK.md), [Task 2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md), [Task 2.3](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/TASK.md)
- **Verification of commitment vs rollback semantics:**
  Astra rightly rejected a naive "errors restore all prior state" rule. In an effectful runtime with monotonic fences and external receipts, post-commitment failure must preserve committed state rather than rolling back:
  1. **`retire_with_checked_return` (`session/kernel.rs` / `session/registry.rs`):** Validation refusal before commitment preserves the existing state (`Open` stays `Open`; an already-`Fenced` source stays `Fenced` with no grant). Once committed inside the critical section, caller cancellation or reply loss preserves the fence and the single item grant.
  2. **Ordinary reentry (`resume_checked`):** Pre-consumption validation refusal returns `Rejected` and preserves the parked continuation frame and retry ownership; post-consumption failure returns `Consumed`, fails the item, and preserves committed operations without recreating a hole.
  3. **`HostInputRetirement::keep_binding` (`handlers/host.rs`):** `lease.lock().accept()?` is the commitment point. If `accept()` succeeds, mount ownership transfers into accepted host progress and private retirement is disarmed; if `accept()` refuses, the `HostInputCustody` lease remains armed for retirement.
  4. **Checkpoint release vs physical disposal (`session/workbench.rs`):** Registry revocation (`Pending -> Revoked`) is irreversible and never reopens admission. Physical scope disposal is retryable via `&mut RuntimeScopeDisposal`: if disposal fails, the token remains `Revoked` and retains the disposal obligation without losing it. Cell-boundary failures revoke only `Pending` tokens; an already-delivered (`Published`) checkpoint is owned by its recipient and untouched by subsequent cell failure.
  5. **`Active -> CleanupOnly` and task-loss handoffs (`actor_Execution_authority` / `autonomous-drop-cleanup`):** `CleanupOnly` is monotone and never reopens `Active` or erases committed reload receipts. Across running task, completion packet, mailbox, and drop-cleanup queue, exactly one owner holds the settlement obligation until confirmed release or retained terminal uncertainty.
- **Resolution:** **Accepted.**

### `A7-03` — Maintained Generated-History Subtasks (`3.1.1` & `3.2.1`) and 4-Question Task Acceptance Record

- **Target tasks:** [Subtask 3.1.1](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md), [Subtask 3.2.1](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md), [Task 3.1](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/TASK.md), [Task 3.2](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
- **Answers to Astra's bounded review questions (`round-7-correctness-enforcement.md:123–127`):**
  1. **Oracle independence in [`3.1.1`](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md):** Verified non-circular. The index/closure check computes expected sets by full scan and simple fixed-point reachability over the original pre-adapter authenticated rows (`NativeInputRow` / `EmittedModuleSeals`) and authored `Scenario` graph, never calling `StageNativeInventory` or `TargetNativeSelection` to compute expected answers. The cross-language handoff check validates emitted Haskell packages and `PriorNativeProductReference` tables through independent witness emissions and the Rust certificate reader/linker (`certified_products.rs`). Genuine compiled artifacts are generated once per cohort and reused across generated selection histories with fresh mutable budgets, while bounded fresh GHC `A -> B -> C` histories remain a separate real-compilation check.
  2. **Non-reaping intermediate observations in [`3.2.1`](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md):** Verified. A fresh observer checkout (`checkout_or_create` / `with_execution_context`) calls `settle_dropped_custody`, which would silently perform the very reap that a drop-cleanup test is trying to verify. `3.2.1` explicitly requires intermediate handoff checks to inspect non-mutating owner state (`custody_cleanup.private_host_bindings`, parked continuation records, checkpoint registry entries, and `ActiveExecutionCustody` owner slots) and to await an independent completion witness from the background drain before any subsequent checkout.
  3. **Distinguishing legitimate transfer vs leak and irreversible revocation vs rollback in [`3.2.1`](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md):** Verified. Each issued obligation (`RunningCheckedItem`, private host binding, `Pending` checkpoint scope, parked continuation hole) is tracked in the reference model across four mutually exclusive states (`Held`, `Transferred`, `Confirmed released`, `Retained with explicit uncertainty`). Accepted mounts (`keep_binding` after `accept()`) and delivered checkpoints (`Published`) transition to `Transferred` and are excluded from cell-failure rollback, while failed physical disposal after `Pending -> Revoked` transitions to `Retained with explicit uncertainty` (never reopening `Pending` and never counting as `Confirmed released`).
- **Resolution:** **Accepted.**

### `A7-04` — Narrowing `G3-C03` Wildcard Check to Preserve Whole-Value Binding

- **Target tasks:** [Task 3.4](../../epic-3-verification-and-qualification/task-3.4-migration-contract-checks/TASK.md), [Task 1.4](../../epic-1-compiler-inventory/task-1.4-rust-prior-product-lookup/TASK.md)
- **Verification against `c07fc9f467`:**
  I inspected both production match sites on `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`:
  - `tidepool/toolchain/src/certified_products.rs:13158`:
    ```rust
    source @ ReceiptImportOwner::Source { .. } => {
        resolve_cold_recovery_source(source, witness, product)?
    }
    ```
  - `tidepool/toolchain/src/declaration_context.rs:1813`:
    ```rust
    ReceiptImportOwner::Source { .. } => {
        if let Some(child) = import.current_source_child(entries) {
    ```
  Both sites forward the whole `ReceiptImportOwner::Source` / `import` value without dropping `original_ordinal` or `binder`. Banning `ReceiptImportOwner::Source\s*\{[^}]*\.\.` via regex in `G3-C03` would have rejected valid whole-value bindings while still missing field drops outside that pattern. Removing the wildcard regex clause from `G3-C03` (`task-3.4/TASK.md:33, 41–48`) and keeping `G3-C03` focused on deleting the legacy tuple-keyed lookup helpers—while `Task 1.4` enforces whole-query construction via `SourceReceiptQuery::from_import` and `Task 3.1` runs crossed-version/crossed-ordinal negative tests—is exact.
- **Resolution:** **Accepted.**

### `A7-05` — Resource-Bearing Native Runners for Ignored Rust Linker Tests

- **Target tasks:** [Task 3.1](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/TASK.md), [Subtask 3.1.1](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md)
- **Verification against `c07fc9f467`:**
  I checked `tidepool/toolchain/BUCK:1737–1760` (`toolchain_staged_world_first_demands_test`) and `tidepool/toolchain/BUCK:2215–2245` (`toolchain_package_occurrence_linkage_tests`), as well as `tidepool/toolchain/src/world_value_selection_tests.rs:1177, 1343`. Both tests are marked `#[ignore]` in the libtest binary and require `owned-resident` compiler-service runtime resources provided by their dedicated `rust_test` Buck targets (`-- --ignored --exact ... --nocapture`). Routing them through `just test-native //tidepool/toolchain:toolchain_package_occurrence_linkage_tests` and `just test-native //tidepool/toolchain:toolchain_staged_world_first_demands_test` (and giving `3.1.1`'s real-compiler histories their own resource-bearing `//tidepool/toolchain:g3_native_selection_history_tests` target) ensures they execute with declared compiler resources and non-zero counted assertions.
- **Resolution:** **Accepted.**
