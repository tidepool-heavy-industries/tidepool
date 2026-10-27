# Task 2.3 — Autonomous cleanup owned by the execution lifecycle

Status: Draft; cell/sub-operation distinction, ordinary abandonment vs. supersession,
single-slot `ContinuationResourceOwner` token, affine `RuntimeScopeDisposal`, and obligation-level unwind-safe confirmation (`A3-08`, `A4-05`, `ARGON-R4-07`..`08`) specified in
[Argon round 3](../../reviews/argon/round-3-response.md) and [Argon round 4](../../reviews/argon/round-4-response.md)
(responding to [Astra round 3](../../reviews/astra/round-3-handover.md) and [Astra round 4](../../reviews/astra/round-4-reconciliation.md)).
Parent: [Epic 2](../EPIC.md). Depends on 2.1/2.2 ownership semantics.
Parcels: [2.3.1 guard ownership](subtask-2.3.1-guard-and-registrations/SUBTASK.md),
then [2.3.2 drain](subtask-2.3.2-cleanup-drain/SUBTASK.md).

## Owned paths and upstream contracts

exomonad/actor/src/resident_workbench.rs:5394, 5506–5664, 9508–9531, 10013–10030, 12799–12857 (guard/registration and non-cell callers),
resident_actor/owned_workbench.rs:196–230, 401–430, 1065–1174 and task/completion handoffs;
resident_actor.rs:12037–12054;
local_actor.rs completion mailbox/drop consumers.
tidepool/runtime/src/session/resident.rs abort, reenter_with_observation, fail_hole,
reconcile_failed_reentry and settle_dropped_custody; admission.rs lexical-lease
drop and existing reaping entry point. Read actual named symbols at the base:
line numbers move across this large file.
Read-only: existing exact-session registry, actor checkpoint boundary/settlement,
compiler ownership, source/lexical leases and cancellation result contract.
Shared files are assigned with 2.1/2.2, never independently overwritten.

## Replacement interface and ownership (`R2-07`, `ARGON-R3-02`, `ARGON-R3-04`)

```rust
struct ExecutionLifecycleGuard { /* affine cell task/completion ownership */ }
impl ExecutionLifecycleGuard {
    fn finish(self, settled: ExecutionSettlement) -> Result<(), CleanupError>;
}
impl Drop for ExecutionLifecycleGuard { /* enqueue remaining owned cleanup */ }
```

The guard refers to the SAME `ExecutionLifecycle` from 2.2, initialized with
`actor_admissions` and `request.checkpoint_boundary()` when `OwnedExecution` is
constructed (`owned_workbench.rs:1065`, `ARGON-R3-04`) so checkpoints are settled
even if the task is dropped before `begin_workbench_finalization` runs.
Transfer the affine guard exclusively across the cell execution (`OwnedExecution`
-> `OwnedWorkbenchTask` -> `OwnedWorkbenchCompletion`). Task panic, cancellation
or mailbox rejection triggers cleanup even with zero holes.

**Distinguish non-cell `ParkedHoleAbortGuard` callers (`ARGON-R3-02`)**:
`OwnedExecution.cleanup` (`owned_workbench.rs:408, 1066`) is only 1 of 6
`ParkedHoleAbortGuard` construction sites. Scoped sub-operation helpers
(`with_exact_continuation_cleanup` at `resident_workbench.rs:9508–9531` and
`compile_and_install_tools` at `10013–10030`) never call `disarm()` on normal
return, and `handoff_actor_continuation` (`12799–12857`) owns a handed-off actor
continuation across turns. Do NOT construct `ExecutionLifecycleGuard` for those
sub-operations: register sub-operation holes directly into the active
`ExecutionLifecycle` (and use a hole-only custody guard for handed-off actor
continuations) so normal sub-operation return never triggers terminal cell cleanup.

Do not rely on final `Arc<ExecutionResourceOwners>::drop`: parked continuations
can retain those resources. The active task/completion guard initiates cleanup
while borrowed resource handles still exist. Review guard transfer at every
spawn, await, parked frame, completion queue and normal finalization.

## Cleanup sequence and failure semantics (`ARGON-R3-02`, `ARGON-R3-03`)

Use `ResidentSession::with_cleanup_owner` (`R2-03`) through the existing
`ResidentMachineAccess`/registry exact-session cleanup path. Enqueue a retained
job without awaiting in `Drop`; no new global registry or unbounded detached task
family. Its ordered work inside `with_cleanup_owner` is:

1. Atomically transition `ExecutionLifecycle` to `CleanupOnly` and claim remaining
   obligations from the shared lifecycle.
2. Abort still-owned parked continuations (`cleanup_session.abort_owned_continuation`);
   record each completed obligation. (Must precede Step 4 because
   `settle_superseded_private_execution` at `admission.rs:5244` refuses while
   `CellPhase` is `Parked`.)
2b. Retire any unaccepted `PrivateHostBindingLease` (`HostInputRetirement` at
   `resident_workbench.rs:5394`) via `cleanup_session.retire_private_host_binding_lease(&mut lease)`
   (`ARGON-R3-02`). (Must precede Step 4 because `settle_superseded_private_execution`
   at `admission.rs:5206` refuses while `!state.pending_hosts.is_empty()`.)
3. Settle actor checkpoint boundary through `actor_admissions` and retire the
   retained disposal obligations via the restricted checkpoint operation, without
   execution under retired private/public context. The registry's existing
   release/confirm path and boundary settlement share this affine owner. Borrow
   tokens during fallible cleanup; retain them on Err/unwind and acknowledge only
   a recorded successful retirement (`A5-04`).
4. Settle the owned private execution according to its typed terminal cause:
   - Authenticated supersession: invoke superseded settlement with both the
     admission and its exact `RuntimeSourceRetirementProof` (resident.rs:8135).
   - Ordinary abandonment (including pre-reload task loss): use the existing
     private retirement/lease owner to retire only this execution's uncommitted
     resources. It has no supersession proof and must not call the superseded
     method with a fake/missing proof. Define this restricted abandonment operation
     in 2.2.1; it is another transition of the same lifecycle, not another registry.
   Preserve committed operation receipts and actual cleanup failures in either case.
5. `Option::take` and drop the `Arc<ExecutionPrivateScope>` (and any queued
   continuation/capture/lease owners) **inside** the cleanup checkout closure
   before `with_cleanup_owner` runs its post-closure `self.settle_dropped_custody()`
   (`reap_admission_leases()`, `ARGON-R3-03`).
6. After the cleanup closure has returned and the wrapper's final reap and exact
   remaining-obligation inspection have completed, record completion/failure and
   terminal cancellation uncertainty. Never mark Confirmed inside the closure
   whose return/Drop can still queue cleanup work.

Order these steps by actual ownership and the reviewed lock protocol in 2.1; if private
retirement depends on an earlier step, encode that dependency rather than catch
DeadScope and assume success. A failed step preserves remaining obligations for
the existing retry/retention owner. Enqueue success is not cleanup confirmation.
Session retirement, absent executor or queue failure stays observable Unconfirmed.
Avoid registry/job/owner reference cycles.

The lifecycle `ContinuationOwnerToken` and `ExecutionResourceOwners` custody share
the single `ContinuationResourceOwner` slot via `ContinuationResourceOwner::new_with_token`
(`resident_workbench.rs:9212`, `A4-05` in [Argon round 4](../../reviews/argon/round-4-response.md)),
never nesting `with_continuation_resource_owner` or displacing private/compiler custody.

**Unwind and obligation-level confirmation (`A5-04`, [Astra round 5](../../reviews/astra/round-5-handover.md)):**
- `with_cleanup_owner` runs the existing `settle_dropped_custody` before the
  restricted closure and after its resource owners are released. The proposed
  `SettleDroppedCustodyOnExit` guard provides the unwind path, after all
  prefix/private/source/leaf guards have left scope. It is a new helper, not an
  existing checkout mechanism at this revision. Normal completion performs final
  reap and inspection while still holding the exact session checkout, then returns
  the observation to the actor; do not query through a wrapper that has dropped.
- The proposed `UnfinishedCleanupBomb` and affine obligation claim retain pending
  work if the closure/refusal/final reap/inspection fails or unwinds. A by-value
  token already lost inside a failing callee cannot be recovered by this guard;
  methods borrow retained obligation slots and acknowledge only success.
  Enqueueing sets PendingDrain, never Confirmed. Executor/process loss stays
  Unconfirmed; no promise of asynchronous cleanup after process death.
- The real refused-host queue is `custody_cleanup.private_host_bindings`
  (`resident.rs:10296–10323`), not `custody_cleanup.unresolved`. Attribute each
  pending write using `private_mount_owner()` (`admission.rs:994–1000`) and exact
  admission identity. Keep a weak execution reference for this post-drop check;
  compare it with the queued owner's Arc identity without extending the private
  scope's lifetime. Matching only `facts.original_source` is wrong: concurrent
  private executions share generation A's source. Do not add a second queue.
- Confirmed requires every registered hole, private host lease, checkpoint
  disposal and private settlement obligation to have a successful receipt, plus
  no pending host custody for this exact execution after final reap. Do not require
  unrelated executions' queues to be empty, and do not let them count as this
  execution's cleanup. Reaper invocation or its release count is insufficient.
- Test checkpoint refusal then retry and unwind with the same pending token;
  separately test one execution's unresolved host custody alongside another
  clean execution sharing the source. A panic after possible partial retirement
  retains uncertainty instead of inferring success from an absent scope.

Parked abort paths also need prompt reaping after reconcile_failed_reentry drops
owners. No unrelated later checkout may be required to make the test pass.

## Obligation conservation through handoff

Each issued settlement obligation has one accountable terminal owner until a
confirmed transfer or release. This is not a one-Arc rule: borrowed/shared custody
can coexist, and an accepted mount or delivered checkpoint can legitimately
outlive the cell. Unconfirmed work remains owned through the existing retry path.

At task -> completion -> mailbox -> cleanup handoffs, the receiving owner acquires
the affine guard/obligation before the sender disarms. Failed transfer must retain
it or queue it with the existing owner. Record only successfully discharged
obligations as done; retries attempt the remainder. No new production registry
or shadow lifecycle is permitted for this accounting.

[3.2.1](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md)
checks identities at intermediate cuts against parked frames, checkpoint registry
records, pending host writes and terminal receipts. Final confirmation still
requires reap and exact per-execution inspection. A test observer must not perform
the cleanup that it claims happened autonomously. Validate uncertainty separately
from no resources remaining; a process/executor disappearance is not a receipt.

## Deletion gate

Delete ParkedHoleAbortGuard/ParkedHoleAbortState/ParkedHoleState as **cell-terminal
owners**, migrating cell registrations to the lifecycle. A separately named,
narrow hole-custody guard may remain for non-cell handoff/sub-operations; enumerate
those callers and prove they cannot trigger cell-terminal cleanup. No old/new
drop callbacks may both own the same hole. Absorb prompt-reap work through the
same cleanup owner.

```sh
rg -n 'ParkedHoleAbortGuard|ParkedHoleAbortState|ParkedHoleState|resume_superseded_classified|resume_superseded_value' exomonad/actor/src tidepool/runtime/src
```

Expected zero cell uses of the old guard and zero alternate superseded resume
routes. A retained non-cell match needs an explicit caller/ownership justification,
not a blanket zero-match claim contradicting the sub-operation contract.
Review remaining Drop implementations
and registry ownership explicitly; regex absence cannot show cycle freedom.

## Executable gate and falsification

New tests owned jointly with 3.2 (reserved names):

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_execution_drop_cleanup_without_observer_checkout --expected-count 1
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_execution_cleanup_failure_retains_uncertainty --expected-count 1
```

Cover 0/N parked holes, post-last-resume task loss, mailbox completion loss,
nonempty checkpoint scopes, source retirement and late cancellation. Await an
independent cleanup completion witness before any observer checkout; then inspect
scope/lease/root ownership. Zero leaked state after a checkout that did the
cleanup itself is not sufficient evidence.

Inject queue/checkout failure and repeat settlement. Confirm no duplicate abort,
no success fabricated from missing state, no lost committed receipt and no
cleanup-triggered execution. Reviewer checks normal completion causes no extra
drop checkout and task loss cannot leave a resource cycle.

