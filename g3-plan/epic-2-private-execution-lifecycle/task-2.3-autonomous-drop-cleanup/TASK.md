# Task 2.3 — Autonomous cleanup owned by the execution lifecycle

Status: owned-checkout, actor registry ownership and bounded realm reconciliation
released under 2.3.2; common source-action and HOST custody are joined. Shared lifecycle, ordinary
abandonment and scheduler retain their separate
first-consumer gates at production `fe31f3cd6f`. Bounded abort/reap,
registry and compiler-work repairs are joined; they do not establish autonomous
whole-cell cleanup. See the [stage/shutdown review](../../reviews/astra/runtime-stage-shutdown-review-0a26.md)
and the [earlier bounded releases](../../reviews/astra/runtime-interface-review-96a53.md).
Parent: [Epic 2](../EPIC.md). Depends on 2.1/2.2 ownership semantics.
Parcels: [2.3.1 guard ownership](subtask-2.3.1-guard-and-registrations/SUBTASK.md)
and [2.3.2 drain](subtask-2.3.2-cleanup-drain/SUBTASK.md) share the release gate with
Task 2.2. Review issuance, transfer and drain together before splitting code work.

## Owned paths and upstream contracts

exomonad/actor/src/resident_workbench.rs:5394, 5506–5664, 9508–9531, 10013–10030, 12799–12857 (guard/registration and non-cell callers),
resident_actor/owned_workbench.rs:196–230, 401–430, 1065–1174 and task/completion handoffs;
resident_actor.rs:12037–12054;
local_actor.rs completion mailbox/drop consumers.
tidepool/runtime/src/session/resident.rs abort, reenter_with_observation, fail_hole,
reconcile_failed_reentry and settle_dropped_custody; admission.rs lexical-lease
drop and existing reaping entry point. Read actual named symbols at the base:
line numbers move across this large file.
Preserve existing exact-session identity, actor checkpoint boundary/settlement,
compiler ownership, source/lexical leases and cancellation result contracts.
Any registry/notifier interface change is assigned jointly through 2.3.2's review
gate; it is not an independent actor or generic-registry rewrite.
Shared files are assigned with 2.1/2.2, never independently overwritten.

## Replacement objective

Replace the current hole-driven cell lifetime, per-wrapper cleanup coordination
and consumption-by-await-order shutdown with explicit owning transfers. The guard
below is one carrier of the existing lifecycle, not an added cleanup mechanism.
Subtask 2.3.1 deletes the cell's competing terminal trigger and private views;
2.3.2 replaces split machine/receipt settlement, wrapper maps/notifiers and normal
versus abnormal resource consumption. Runtime queues, source authority and
InvocationWork remain the underlying owners.

A parcel must name removed fields/APIs/fallbacks and migrate one real consumer
through issuance, transfer and settlement. Report coexistence as incomplete;
never keep old cleanup as a compatibility or test-only escape. Preserve separate
callback, checkpoint, native-work and session lifetimes. Exact deletion targets
and remaining contracts live in the subtasks rather than another global registry.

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

## Cleanup contract and unresolved release conditions

This section specifies required behavior, not an approved implementation of
`PrivateExecutionAbandonment` or a new scheduler. Task 2.2's
[release gate](../task-2.2-actor-execution-authority/TASK.md#release-gate-for-the-shared-lifecycle)
owns the runtime capability decision. Subtask 2.3.2 owns the wake/drain protocol.

The terminal owner must close actual execution/InvocationWork admission using
the same lifecycle and publication decision, then retain or settle outstanding
compiler and external work. Await external InvocationWork cleanup outside the
machine checkout. Publication cancellation by itself is not a compiler END or
native cleanup receipt. Preserve any unresolved claim or source custody.

Inside exact-session cleanup, authenticate each remaining obligation; abort owned
continuations, resolve pending HOST custody and checkpoint disposal, then perform
authorized private settlement. Authenticated supersession still requires its real
retirement proof. Ordinary task abandonment must not fabricate that proof or use
a public scope as execution authority. Drop local custody inside the checkout
before the final reap and exact per-execution inspection. Confirm only after the
wrapper's post-closure releases have run. Preserve receipt-backed transfers to
callbacks, external custody and admitted children. Accepted private HOST writes
still belong to private publication progress and can be reported as discarded.

Confirmed requires a successful receipt or accepted transfer for every registered
hole, HOST, checkpoint and private-settlement obligation, plus exact per-execution
pending-debt inspection after the final reap. Do not require unrelated executions'
queues to be empty. Keep the same-source/different-execution isolation control:
one execution's unresolved HOST debt cannot confirm or block the other's result
by source identity alone. Progress and reaper invocation are not receipts.

Three concrete issues remain before choosing the abandonment implementation:

1. **Queued HOST debt is not a live-holder count.** A dropped private host lease
   whose exact retirement refuses is requeued; its pending write still holds the
   admission. Draining hosts first therefore does not make every `pending_hosts`
   entry an external live lease. Returning Deferred merely because that set is
   nonempty can strand the same debt forever. Distinguish queued disposal debt
   from live/transferred ownership by the actual receipt and admission identity.
   Preserve the stale-epoch host control; do not weaken host custody or refresh
   stamps to break the dependency.
2. **Source uncertainty survives abandonment.** A proposed old-epoch private
   disposal right is stronger than existing current-stamp checkpoint disposal.
   Specify its issuer, record authentication, synchronous lock and source-work
   cutoff. `PreserveHeldSourceAdmission` is the direction to investigate, not
   proof that a private frame can be discarded while native work or callbacks
   still use it. There is no source-admission `is_idle()` predicate at this base.
   Trace real transaction/claim ownership and notify on its actual settlement;
   shared/inherited source gates cannot be fenced as if execution-local.
3. **Task and finalization ownership remain affine.** Keep the guard in the actual
   task/finalization/completion envelope, not in shared `ExecutionResourceOwners`.
   It must initiate cleanup with zero holes and while borrowed facts survive.
   Disarm only against exact disposal receipts or confirmed transfer of remaining
   responsibility. An absent scope, failed Weak upgrade or Published decision is
   not such a receipt.

## Canonical cleanup scheduling and panic handling

Runtime queues remain the inventories of their obligations. A per-session,
entry-epoch scheduler may coordinate wake/drain; it must not copy resource lists
into a competing registry. Fresh `ResidentMachineAccess` wrappers are not a
canonical storage anchor. Review the actual `SessionRegistry` entry and runtime
notifier interfaces before choosing a generic wake-state API.

Signals raised during Running must persist across final drain and checkout
settlement. Use separate cleanup notification from FIFO checkout availability;
fence the entry epoch because availability can survive entry replacement. Review
the complete driver claim, clear/recheck, settlement and idle protocol, including
at most one driver and drops on either side of the final recheck. Drain runnable
work to no progress; blocked debt awaits a real holder/owner transition instead
of spinning. Every promised notification needs a production issuer and consumer.
A progress count alone is not proof of discharge or absence of concurrent work.

Transfer exact continuation custody and its authenticated owner before the last
armed guard disappears. A bag of hole strings plus a wake is insufficient for
restricted cleanup. Avoid recursive draining: the public abort path itself enters
and reaps runtime custody, so the drain cannot call it recursively without a
reviewed single-drainer or settled inner operation. Late observer registration must join that same abandoned
owner. Do not nest the single `ContinuationResourceOwner` slot or drop its actual
resource custody when attaching the proposed token.

On ordinary operation return, runtime release draining remains inside the
checkout's panic boundary before settlement. Keep operation, drain, hole capture,
receipt settlement and final wake in the surviving blocking owner: the async
waiter may be cancelled at any time. Operation panic or engine fault
uses existing fault-retirement handling; do not continue mutating a faulted
machine. A drain panic also settles the checkout receipt exactly once. Ordinary
Result::Err may be a refusal, not an engine fault. Retain outstanding cleanup
responsibility on refusal, panic or registry retirement; recording Unknown and
then dropping the only capability is not retention.

`ResidentSessionCleanup::Drop` already provides its restricted post-closure drain
at this source. It is not a generic panic-safe wrapper for every native reentry.
Extend the owning checkout only after reviewing its current catch and settlement
paths; do not add a second speculative unwind finalizer.

External task-loss cleanup must survive a missing serial behavior and failed
completion-message delivery. Retain the existing InvocationWork journal and the
cleanup dependencies needed after behavior loss before dispatch. Reuse normal
shutdown's owning operations with explicit transfer/claim rules, not a copied
shutdown algorithm or blanket Arc-wrapping of actor state. The generic `KernelBehavior::abnormal_retirement` hook already exists and is
retained before serial dispatch. Review extending that owning path before adding
a new hook. It must observe actual live claim slots, including resources installed
after startup. Taking an affine shutdown hook/cast/placement before an await must
transfer it to cancellation-safe custody, not merely leave its shared Option empty. Missing behavior/registry/executor
leaves an observable unconfirmed outcome, not permission to lose obligations.

## Obligation conservation through handoff

Each issued settlement obligation has one accountable terminal owner until a
confirmed transfer or release. This is not a one-Arc rule: borrowed/shared custody
can coexist, and receipt-confirmed transfer to a public/external owner or a
published checkpoint can legitimately outlive the cell. An accepted private HOST
write remains private publication progress until its owning publication or
retirement settles. Unconfirmed work remains owned through the existing retry path.

At task -> completion -> mailbox -> cleanup handoffs, the receiving owner acquires
the affine guard/obligation before the sender disarms. Failed transfer must retain
it or queue it with the existing owner. Record only successfully discharged
obligations as done; retries attempt the remainder. Do not copy those inventories
into a shadow registry or lifecycle. Canonical coordination replaces existing
wrapper-owned scheduling; it does not become another resource authority.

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

