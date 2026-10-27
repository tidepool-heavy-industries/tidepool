# Argon round 5 cross-check: `A5-01`–`A5-04` verification and Wave-0 sign-off

Planning source: `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.
Plan checkout: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023` (`b3c3fb8ffaaa`).
Responds to: [Astra round-5 handover](../astra/round-5-handover.md).

This note completes the bounded peer cross-check requested in [round-5-handover.md](../astra/round-5-handover.md) across `A5-01` through `A5-04`. All four source corrections and the two requested cross-checks (`A5-03` and `A5-04`) are verified against `c07fc9f467`. **Wave-0 design contracts are accepted.** (Implementation and qualification remain paused separately until the coordinator lifts the pause.)

---

## 1. Summary Disposition of `A5-01` through `A5-04`

| ID | Owning Task(s) | Verification against `c07fc9f467` | Status |
|---|---|---|---|
| `A5-01` | [Task 1.1](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md), [Task 1.2](../../epic-1-compiler-inventory/task-1.2-pipeline-and-certification/TASK.md) | Verified at `bridge/haskell/src/Tidepool/OriginalProductRoots.hs:57–66, 83–90`: `projectedOriginalGlobalDemand` and `candidateOriginalGlobalDemand` define the demand outline bit as `isNothing (globalRequiredGeneration global)` (`False` for `RetainedGenerationInput`, `True` for HOME, World Original, and external package inputs after projection-purpose normalization), independent of `recordedInputGuaranteedEvaluated`. Unevaluated dictionaries/CAFs still require their executable closure, while retained generations act as a closure boundary. | **Accepted** |
| `A5-02` | [Task 1.1](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md), [Task 1.3](../../epic-1-compiler-inventory/task-1.3-bash-quasiquote-closure/TASK.md), [Task 1.4](../../epic-1-compiler-inventory/task-1.4-rust-prior-product-lookup/TASK.md) | Verified at `CertifiedProducts.hs:633–649` (`PackageOwner T.Text T.Text T.Text` is a constructor of `WitnessOwnerFor reference`, not a standalone type), `GhcPipeline.hs:5090–5094` (`ModuleObservation` has constructors `CachedObservation`, `LoadedObservation`, `CanonicalObservation`, `HydratedObservation`), and `BashQuote.hs:76–78` (`("Tidepool.QQ.Bash", "bash", shippedBashSource)`, `("Tidepool.Command.Types", "bashCommand", shippedCommandSource)`, `("Tidepool.Data.Text", "pack", shippedTextSource)`). In `Task 1.4`, required exact source lookup returns a typed refusal when no authenticated owner exists (never `Ok(None)`), and unversioned absent current selection preserves its existing branch. | **Accepted** |
| `A5-03` | [Task 2.1](../../epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/TASK.md) ([2.1.2](../../epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/subtask-2.1.2-child-borrow-transport/SUBTASK.md)) | Verified at `tidepool/runtime/src/session/admission.rs:2548–2552, 2620–2630, 2987–2989, 3021–3034` and `exomonad/actor/src/resident_actor/green.rs:229–236, 574, 595–619`. Cross-check of non-affine `Arc<RunningCheckedItem>` + `Weak<RuntimeCheckedPrefix>` and nested `ChildBorrowKind` rules detailed in Section 2 below. | **Accepted** |
| `A5-04` | [Task 2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md) ([2.2.1](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/subtask-2.2.1-cleanup-access-authority/SUBTASK.md)), [Task 2.3](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/TASK.md) ([2.3.2](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md)) | Verified at `exomonad/actor/src/lineage.rs:397–528`, `exomonad/actor/src/resident_workbench.rs:13673–13700`, `tidepool/runtime/src/session/admission.rs:994–1000`, and `tidepool/runtime/src/session/resident.rs:5087–5108, 10296–10323, 10392–10410`. Cross-check of retry-safe `&mut RuntimeScopeDisposal` and post-reap `private_mount_owner()` inspection detailed in Section 3 below. | **Accepted** |

---

## 2. Peer Cross-Check of `A5-03` — Non-Affine `Arc<RunningCheckedItem>` Identity and Nested `ChildBorrowKind`

### 2.1 Why `running: Arc<RunningCheckedItem>` + `prefix: Weak<RuntimeCheckedPrefix>` is required and non-affine

1. **Expiration of `Weak<RunningCheckedItem>` in the completed-parent Green window**:
   In `GreenInvocation::drive` (`exomonad/actor/src/resident_actor/green.rs:229–236`), `green.pending` is drained before `run_owned_scope_callback` (`ScopeStart`) runs. When parent thread `0` finishes the root item without awaiting a spawned child (`_ <- async body; pure 42`), `CheckedCaptureTicket::settle` (`admission.rs:3022–3034`) calls `state.commit(snapshot, program)` (`2620–2630`), which replaces `CellPhase::Capturing(running)` with `CellPhase::Ready(snapshot)` or `CellPhase::Complete(snapshot)`. As soon as `settle` returns, both the local `CheckedTurnCompletion` (`3027`) and `CheckedCaptureTicket` (`3005`) drop. No other runtime structure holds an `Arc<RunningCheckedItem>` once `CellPhase` is `Ready`/`Complete`, so a `Weak<RunningCheckedItem>` in `CheckedItemBorrow` would immediately expire (`upgrade() == None`) before the queued child `ScopeStart` ran on the next step of `drive()`.
2. **Non-affinity and cycle freedom of `Arc<RunningCheckedItem>`**:
   `RunningCheckedItem` (`admission.rs:2548–2552`) contains only:
   - `reservation: Arc<CheckedItemReservation>` (immutable snapshot, `ExactCheckedItem`, `Generation`, `observation_name`, and `digest`),
   - `retirement: OnceLock<RuntimeSourceRetirementProof>`, and
   - `execution: Arc<ExactCompiledItem>`.
   Neither `RunningCheckedItem` nor `CheckedItemReservation` implements `Drop`, and neither holds a reference back to `RuntimeCheckedPrefix` or `CheckedTurnCompletion`. The affine completion obligation lives solely in `CheckedTurnCompletion` / `RunningCheckedTicket` / `CheckedCaptureTicket`. Holding `running: Arc<RunningCheckedItem>` alongside `prefix: Weak<RuntimeCheckedPrefix>` in `CheckedItemBorrow` (attached only to `ScopeRunWith` and `AsyncSpawnWith` callback handles, never general display/tool handles) preserves `Arc::ptr_eq` and `running.retirement.get()` identity across the `drive()` turn without duplicating the root completion or extending prefix lifetime.

### 2.2 Verification across the two nesting histories

The proposed kind propagation rule—`Root -> ScopeRun = SynchronousScope`, `any -> AsyncSpawn = GreenThread`, and `BorrowedChild(k) -> ScopeRun = k`—is verified across both mixed nesting orders:

1. **`Green-under-Scope` (`Root -> ScopeRun S1 -> AsyncSpawn G1`)**:
   - Root parks on `ScopeRunWith` (`CellPhase::Parked(running)`). `S1` receives `ChildBorrowKind::SynchronousScope`.
   - `S1` invokes `AsyncSpawnWith` to spawn `G1`. `prepare_green_operation` (`green.rs:595–619`) queues `S1`'s `resume_value` into `green.pending` before `G1`'s `ScopeStart`, and `G1` is promoted to `ChildBorrowKind::GreenThread`.
   - If `S1` awaits `G1` (`asyncJoinAny`), `S1` parks on `asyncJoinAny` while Root stays `CellPhase::Parked(running)`. If `G1` triggers `reload`, `capture_checked_return_owner` seals `running`, `G1` completes, `S1` finishes `ScopeDone`, and Root resumes and finishes under the sealed proof.
   - If `S1` returns from `ScopeDone` without awaiting `G1` and Root finishes the item inside `drive()` (`CellPhase::Ready(snap) | CellPhase::Complete(snap)` with `next_item() == item_index + 1`), `G1` (promoted to `GreenThread`) can still validate its open-source entry during that `drive()` turn prior to fragment settlement, and deterministically refuses if `G1` attempts `reload` (since Root is no longer `Parked(running)`).
2. **`Scope-under-Green` (`Root -> AsyncSpawn G1 -> ScopeRun S1`)**:
   - Root spawns `G1` (`ChildBorrowKind::GreenThread`).
   - When `G1` enters a synchronous `ScopeRunWith` child `S1`, `S1` inherits `G1`'s kind (`ChildBorrowKind::GreenThread`) rather than demoting to `SynchronousScope`.
   - Why inheritance (no demotion) is required: if Root finished `item_index` without awaiting `G1` inside `drive()` (`CellPhase::Complete(snap)` buffered in `green.pending[0]`), and `G1` starts in the same `drive()` turn and synchronously enters `ScopeRunWith` (`S1`), `prefix.state.lock().phase` is already `CellPhase::Complete(snap)` while `S1` runs. Inheriting `GreenThread` allows `S1`'s open-source entry/completion to validate against the root item's `Ready`/`Complete` window (`next_item() == item_index + 1` and `running.retirement.get().is_none()`), while immediate parent custody (`G1` parked on `ScopeRunWith`) is enforced separately by the scope runner (`green.rs:574`), and any reload attempt inside `S1` refuses because Root is not `Parked(running)`.

---

## 3. Peer Cross-Check of `A5-04` — Retry-Safe `&mut RuntimeScopeDisposal` and Post-Reap Observation

### 3.1 Borrowing `&mut RuntimeScopeDisposal` across refusal and unwind

1. **Preserving retry ownership across `release_checkpoint` and `settle_checkpoints` (`lineage.rs:397–528`)**:
   - `ActorAdmissionRegistry::release_checkpoint` (`lineage.rs:397–455`) and `confirm_checkpoint_release` (`457–480`) already implement two-phase pending release (`CheckpointRetirement::Pending(scope)` -> `Confirmed(scope)`), whereas `settle_checkpoints` (`497–528`) previously dropped `retained_scope` and returned raw `(SessionId, ScopeId)` pairs.
   - Minting the non-`Clone` `RuntimeScopeDisposal` alongside the detached snapshot in `capture_retained_context_scope` (`resident_workbench.rs:13673–13700`, called by `resident_actor.rs:7333–7368`) and storing it in the private registry obligation (never in cloneable `CheckpointLease` previews) unifies both paths under one retryable owner.
2. **Why `retire_checkpoint_scope(&mut self, disposal: &mut RuntimeScopeDisposal)` must borrow mutably**:
   - If `retire_checkpoint_scope` took `RuntimeScopeDisposal` by value, any validation error (`WrongSession`, stale `OwnerStamp`, or lock/transition failure) or unwind inside `retire_checkpoint_scope` would drop `disposal` before returning, destroying the capability so `UnfinishedCleanupBomb` / `ActorAdmissionRegistry` could never retry retirement.
   - By taking `&mut RuntimeScopeDisposal`, the capability remains in the retained obligation slot on `Err` or unwind. It is marked retired / removed only after `retire_scope_exclusive` succeeds and records its retirement receipt. If a panic unwinds after partial mutation without recording that receipt, the state remains `CleanupDisposition::Unconfirmed` (never treating a merely missing scope on a later pass as proof of clean retirement).

### 3.2 Post-reap observation of `custody_cleanup.private_host_bindings` by `private_mount_owner()`

1. **Exact queue and per-execution attribution (`admission.rs:994–1000`, `resident.rs:10296–10323`)**:
   - In `ResidentSession::settle_dropped_custody` (`resident.rs:10298–10323`), refused host-binding retirements are re-queued into `self.custody_cleanup.private_host_bindings`.
   - Each queued `RetainedHostBindingOwner` carries `retained.write: PendingHostValueWrite`, whose `private_mount_owner()` (`admission.rs:994–1000`) returns `Option<(&Arc<PrivateExecutionAdmission>, &BoundBinder)>`.
   - Because multiple private executions in generation `A` share generation `A`'s `RuntimeOriginalSource`, attributing unresolved entries by `facts.original_source` would cross-contaminate concurrent or sequential executions in the same generation. Comparing `Weak<PrivateExecutionAdmission>` (downgraded before Step 5 drops the strong `Arc<ExecutionPrivateScope>`) against `retained.write.private_mount_owner()` via `Weak::ptr_eq(&weak_execution, &Arc::downgrade(execution))` isolates exact per-execution ownership without extending the `PrivateExecutionAdmission` strong reference count.
2. **Ordering of final reap and observation inside `with_cleanup_owner`**:
   - On normal return of the cleanup closure `f` (after Step 5 has dropped `Arc<ExecutionPrivateScope>` inside `f`), `with_cleanup_owner` runs `self.settle_dropped_custody()` and then inspects `self.custody_cleanup.private_host_bindings.lock()` for any entry matching `weak_execution` **while still holding the `ResidentSession` checkout**, returning that observation alongside the closure result.
   - `SettleDroppedCustodyOnExit` remains as the unwind-only safety net if `f` panics (after all `Lock 1..4` guards in `f` have unwound), while `UnfinishedCleanupBomb` ensures any unwind or remaining obligation records `CleanupDisposition::Unconfirmed`.
