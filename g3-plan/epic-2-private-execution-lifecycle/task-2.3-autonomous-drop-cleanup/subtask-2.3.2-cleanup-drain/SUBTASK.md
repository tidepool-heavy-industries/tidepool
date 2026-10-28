# Subtask 2.3.2 — Drain, retire and reap without another checkout

Status: design review; scheduler and dedicated-session removal not released.
One independent registry destructor-order repair is released below.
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

## Released independent registry repair

At `4f17abf252`, `SessionRegistry::restore_suspended` drops a stale checkout's
machine while holding `slots.lock()`. Move only that destructor outside the lock,
preserving the method signature, exact epoch comparison, matching restoration
and wake behavior. This parcel owns `session/registry.rs` and its unit controls;
it does not implement scheduler state, removal policy or a new return protocol.

Checkout: `/srv/swarm/checkouts/tidepool-g3-registry-stale-drop-20261028`, based on
`4f17abf2529736fdeac5af15807f4f031c93a8f4`. Prove the baseline with a generic
machine destructor observing lock availability. Cover stale removed/replaced
entries, exactly-once destruction, successor preservation and normal restoration.
Compile and execute affected registry tests, obtain independent exact-candidate
review and run joined controls before acceptance. Evidence belongs under
`/srv/swarm/evidence/inanna/g3-registry-stale-drop-20261028/`.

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

### Required corrections to the proposed nine-row scheduler

The [fcefec3b60 adjudication](../../../reviews/astra/runtime-release-adjudication-fcefec.md)
does not release EntryCleanupCoordinator. Complete these specific transitions:

- `BlockedOnHolder + request_drain` must claim exactly one driver or preserve a
  wake for its existing driver. Linearize Busy observation and parking against
  actual registry settlement, including a check-in between those steps. The base
  has no CheckInGuard; name the real `settle_suspended`/restoration owner.
- Distinguish checkout contention from retained-resource debt. For each blocked
  reason name the real unblock event, notifier and retained claim. Dirty updates
  must not cause a no-progress loop, and a removed/replaced epoch cannot consume
  its successor's wake or cleanup authority.
- Name and implement the retained capability owner before using it in the
  protocol. WorkbenchExecutions currently stores invocation/replay records;
  RetainedActorExit stores terminal/cleanup evidence and compiler registrations;
  PendingChildTeardown belongs to ResidentMachineAccess, not ActorAdmissionRegistry.
  Extending these is a migration, not an existing custody guarantee. Cover
  AgentForget, which removes actor metadata, and terminal registry removal: either
  refuse while exact debt is retained or transfer it to a surviving owner first.
- Generic `SessionRegistry::settle_retire(receipt, reason)` removes/tombstones an
  entry. It does not receive the checked-out machine or physically settle scopes,
  native resources or actor obligations. Keep actual disposal receipts and
  uncertainty with their owner across that removal. Never interpret a successful
  registry removal as a cleanup receipt.

The revised waiting-state distinction (checkout contention versus live obligation
holder) and explicit blocked-holder wake are accepted design requirements. They
do not make ResidentMachineAccess canonical: `new` still constructs fresh maps
for the same machine registry. Choose storage shared through the actual canonical
anchor, preserving entry epoch and runtime owner identity without a second
per-wrapper scheduler inventory. Replaced/Unknown is an observation, not discharge
of a capability. After `Checkout::into_parts`, the surviving blocking receipt
owner must handle panic/return; borrowed Checkout::drop cannot do it.

### Shutdown claims must preserve actual owners

Map the real ResidentKernelBehavior fields and owning operations before defining
shared claims. Preserve the complete RetainedHandler payload (standing, committed
state, sources and shutdown hook as well as placement), prepared successor and
failed-send restoration. Workspace ownership transfer and replacement-channel
delivery have distinct commit points; do not mark all custody transferred at
function entry. Preserve AcceptedRequestSettlement's actual publication and
cancellation states rather than replacing it with an unqualified Option::take.

The proposed retained-exit anchor must account for the existing strong edge
`WorkspaceCustodyOwner -> RetainedActorExit`. Storing that workspace owner in
claims retained by the same exit would create a cycle. Also preserve publication
of terminal identity before `WorkspaceCustodyOwner::observe_terminal`; cleanup
confirmation may follow later. Unknown is not permission to mark a lost affine
claim Settled. Normal shutdown cancellation, serial behavior loss and rejected
completion delivery must arbitrate the same claim and retain uncertain outcomes.

The retained-handler two-phase split is accepted in principle: release actual
root-bearing payloads synchronously, then retain pending placement obligations
until confirmed settlement. The pending owner must survive loss of behavior;
do not pop on Err, timeout or an uncertain return. A single try_recv on staged
successor custody is insufficient: a sender can succeed after Empty and before
receiver destruction. Close or otherwise settle producer admission before draining
the accepted payload, with exact sender/receiver ownership on both sides.

Workspace transfer already commits in the host binding owner before later ingress
steps. A later refused/uncertain response does not authorize rollback or arbitrary
reordering. Preserve the actual transfer receipt and terminal observer. Keeping
shutdown claims from pointing back through workspace to the same retained exit
is required, but preserve RetainedActorExit's existing compiler registrations and
unconfirmed process custody. Host retirement delivery must remain available for
Unconfirmed cleanup too, not only successful teardown.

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

A proposed Retiring registry state is not an existing gate or a proof by itself.
Prefer the existing exclusive checkout where it supplies the needed exclusion;
if a new state is necessary, specify refusal/retry restoration and waiter epochs.
Retained source aliases can enqueue uncertainty under the source-issuance lock
without another registry checkout. Prove that every such producer is covered by
finite counted work or a synchronized cutoff before accepting the final-zero cut.

Do not hold `source_issuance.write()` while calling ordinary
`outstanding_custody`, release draining or `seal_session`: the drain can reach
`release_lexical_scope_resources -> with_source_transition`, and sealing also
acquires that write lock. A late lexical drop makes the proposed nesting reachable.
Specify a non-reentrant owner operation and its check/drain/fence order instead.
Dropping Box<ResidentSession> before a teardown notification orders destruction;
it does not by itself confirm detached native/compiler cleanup or erase retained
uncertainty. See the [bounded adjudication](../../../reviews/astra/runtime-bounded-adjudication-4f17.md).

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
- Accept a completion into the mailbox and then destroy that envelope before
  application. Close staged-successor custody intake at Empty while its sender
  attempts transfer. Preserve payloads/claims under both race orders.
- Queue a final lexical release between the first drain and issuer fencing;
  verify the final-zero operation neither re-enters its lock nor loses uncertainty.
