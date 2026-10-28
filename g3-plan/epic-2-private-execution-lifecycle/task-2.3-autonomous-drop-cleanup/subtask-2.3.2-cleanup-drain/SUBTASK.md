# Subtask 2.3.2 — Drain, retire and reap without another checkout

Status: design review; scheduler and dedicated-session removal not released.
Parent: [task contract](../TASK.md). Current review base: `35079040ef`.
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Use named symbols at the current review base; old line anchors are historical.

## Dependency and owned boundary

2.3.1 affine trigger, 2.2.1 restricted resource authority, `A3-08` and `A4-05` ordinary/unwind and obligation-level confirmation protocol specified in [Argon round 4](../../../reviews/argon/round-4-response.md).

Own `tidepool/runtime/src/session/resident.rs` abort/reconcile/reap and restricted
cleanup; actor lifecycle cleanup and checkpoint/private-host retirement. Assign
any `session/registry.rs` entry/notifier interface changes jointly with its actual
consumer after this release gate is satisfied. Serialize overlapping mechanisms
with 2.1/2.2; no independent changes to their grant protocol.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

A5-04: final reap and exact obligation inspection run after the cleanup closure, inside the same checkout. Match queued private_host_bindings by private_mount_owner admission identity via a weak execution reference, not shared source. Confirmed is projected only after that observation; retry tokens survive Err/unwind. See [Astra round 5](../../../reviews/astra/round-5-handover.md) and the parent contract.

Claim remaining obligations once; abort owned holes, retire unaccepted host leases, settle checkpoints, then ordinary private abandonment or proof-validated supersession. Drop retained resource/capture/private owners inside checkout before final reap. Retain failures and pending obligations through the existing cleanup owner.

Preserve the joined pre-entry and post-reconcile release guarantees. Remove a
redundant drain only when the replacement proves both ownership cuts. Never call superseded settlement without its proof; no fabricated retirement on ordinary drop. No success from missing state or queued job. Specify unwind-safe teardown or retained Unconfirmed for panic; Result::Err handling alone does not cover unwind.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

## Required scheduler contract before implementation

Supply a concrete ownership/transition table over the existing registry entry,
checkout receipt, runtime queues and actor work journal. Names below describe
requirements, not already implemented APIs.

| Boundary | Required invariant and next review evidence |
|---|---|
| Storage anchor | One cleanup wake owner for the exact `(SessionId, entry epoch)` across reconstructed access wrappers. Keep generic registry coordination separate from actor policy. Show the callback/worker ownership graph has no strong cycle. |
| Existing notifier/worker | Migrate the single replaceable CustodyCleanup notifier and PendingChildTeardown drain path into that coordination. Preserve child removal policy as its own consumer; no competing notifier may steal wakes or launch an independent drain. |
| Enqueue and Running | Queue custody before signaling; retain dirty state through Running. Show every real drop/settlement producer, including compiler and prefix transitions that unblock debt. |
| Driver claim and no progress | At most one driver; atomically clear/recheck pending state and account for concurrent enqueue. Distinguish newly runnable work from unchanged blocked debt. No infinite retry or reliance on an unimplemented holder notifier. |
| Checkout return | Drain, inspect holes, settle the linear receipt and perform the final wake in the blocking owner, which survives async waiter cancellation. Do not move settlement back across await. |
| Panic | Existing operation panic/fault retirement remains; cover added drain/inspection work in its panic boundary. Ordinary refusal preserves a usable machine. Every path settles or explicitly retains the one receipt exactly once. |
| Continuation custody | Owner-authenticated batch/slot, late observer handoff and refusal/unwind retention. Avoid re-entering the public abort's custody drain recursively. |
| Terminal uncertainty | Unknown is an outcome, not storage. Removing an item from the runnable queue requires transfer of the exact capability, claim/receipt and recovery custody to a retained owner that survives actor or registry loss. |
| Actor behavior loss | Trace actual affine shutdown fields and exclusive claims before serial dispatch. Normal shutdown, Lost, failed completion send and actor destruction share owning operations without duplicate retirement. Do not create a second shutdown implementation. |

`RuntimeOriginalSource::drop` and `RuntimeLexicalScopeLease::drop` currently only
queue admission releases. Their future wake route must reach the same canonical
owner; do not assume a root/custody drop always accompanies them. Review actual
compiler/prefix settlement events separately. A queued refused HOST write may
need an authorized debt transition rather than another holder drop.

Use the existing abnormal-retirement hook before adding a generic lost-behavior
API. Share only the actual live shutdown claim slots and existing InvocationWork
journal, including updates after actor startup. Preserve exact ownership of
shutdown hook, accepted settlement, pending program, suspended cast, retained
replacements, boot/transfer state and startup/placement/source custody. A normal
shutdown claim taken before await must survive cancellation or return to its
retained owner. Share the owning teardown operations, not a second algorithm.

The proposed AtomicBool plus post-settlement recheck is a candidate protocol;
source review has not established a lost-wake counterexample to the combination,
but its worker admission, blocked-debt wait and epoch-removal behavior are not yet
specified or tested. Do not promote partial pseudocode to implementation authority.

## Dedicated-session removal gate

At `35079040ef`, `ResidentSession::outstanding_custody` drains once and counts
external leases plus queued private host writes. It does not count the existing
uncertain-source originals/targets. The current deferred teardown path calls it
under exclusive checkout in `ResidentMachineAccess::with_host_machine`, then uses
`SessionRegistry::settle_retire`. There is no `remove_dedicated_after_cleanup`
method at this base.

Preserve dedicated-child eligibility and existing live-actor/published-checkpoint
retention. Zero custody does not authorize removing a shared session, and the
generic cleanup driver does not acquire session-removal authority.

Before accepting removal, add the uncertainty count at its owning runtime
boundary and prove the final-zero protocol: release-producing fields drop before
the final counted lease; after observing external zero with Acquire, drain again
under exclusive checkout, then inspect exact pending and uncertain custody.
Prove no new counted issuer can race zero/removal, including a waiter admitted
before removal and an epoch-replaced entry. Do not treat Weak::strong_count()==0
as physical retirement or erase uncertainty to make the predicate true.

This is separate from finite compiler-work residency and from activation renderer
coverage. Preserve token A disposal versus retained capsule B and adopted child C
lifetimes. Session removal requires all actual counted carriers and cleanup debts,
not merely successful token release. Required histories include late A disposal,
delayed child adoption, final B cancellation, a live sibling, and distinct-session
replacement retaining its predecessor; keep each claimant's receipt and custody.

## Acceptance and handoff

Confirm autonomous completion before any observer checkout; then independently inspect scopes/roots/leases. Inject queue failure, checkout failure, panic during drain, executor loss and repeated settlement. Existing committed receipt must survive uncertain cleanup.

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_execution_cleanup_failure_retains_uncertainty --expected-count 1
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. Release requires the transition table above and independent source review first;
then compile its actual consumers and execute the controlled schedules below.


## Discriminating schedules

- Drop with zero holes while Idle and while a sibling holds checkout; await the
  cleanup owner's witness before any observer checkout.
- Enqueue after the last drain and before settlement, and immediately after the
  final pending recheck. Cancel the async waiter at each cut.
- Block on a real live holder, then release it; blocked debt must neither spin nor
  wait forever. Separately preserve refused queued HOST debt across epoch change.
- Drop only a lexical/original-source lease after the driver parks; cleanup must
  wake without an unrelated root drop or observer checkout. Queue execution
  cleanup and child teardown together; neither notifier may replace the other.
- Replace/remove the registry entry while cleanup is queued; old-epoch work must
  not touch its successor, and its unresolved responsibility must remain inspectable.
- Panic in operation, added drain and hole capture; prove single receipt settlement
  and retention of obligations whose physical outcome is unknown.
- Lose serial behavior or reject its completion message before and after publication;
  prove external InvocationWork and runtime cleanup survive both without duplicate
  shutdown. Also cancel after normal shutdown takes a hook/cast/placement claim
  before its receipt. Preserve transferred callbacks and committed receipts.
