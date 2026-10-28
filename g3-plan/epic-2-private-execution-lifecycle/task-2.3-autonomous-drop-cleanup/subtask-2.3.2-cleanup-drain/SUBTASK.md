# Subtask 2.3.2 — Own checkout settlement, cleanup scheduling and shutdown

Status: replacement architecture under review at `fe31f3cd6f`; new scheduler,
ordinary-disposal integration and dedicated-session removal remain held.
Parent: [task contract](../TASK.md). Coordinate shared mechanisms with 2.2/2.3.1.
The [current replacement review](../../../reviews/astra/runtime-replacement-contract-c2.md)
separates accepted directions, source findings and implementation release.

## Systems to replace

Cleanup currently depends on reconstructed access-wrapper maps, a replaceable
notifier, several one-shot Drop tasks, a machine/receipt split across control
flow, and normal shutdown walking resource-bearing behavior fields across awaits.
Repairing each missed branch leaves those ownership dependencies intact.

| Current system | Replacement owner | Old route removed when its consumer migrates |
|---|---|---|
| ResidentMachineAccess::new allocates child_sessions and pending_child_teardown; sharing() must remember to copy them | Canonical actor machine registry services, authenticated to the registry incarnation and runtime issuer | Per-wrapper cleanup maps, special sharing discipline, session-id-only cleanup ownership |
| Replaceable custody notifier plus separate Drop/teardown tasks | One per-incarnation wake/drain driver over existing runtime queues and actor obligations | Competing notifier installation, one-shot log-and-discard cleanup, independent child retry loop |
| Checkout::into_parts followed by manual machine/receipt branches | One owned detached checkout through dispatch, operation, drain, inspection and settlement | Naked tuple choreography and operation-only panic coverage |
| Separate source/gate collection and settlement in lease claims and compiler transactions | One runtime-issued action owning exact source/target and issuer membership | Duplicate admission/settlement loops; no new mirrored pair of aggregate counters |
| shutdown_components consumes fields across awaits; abnormal retirement follows another path | One resident shutdown payload and settlement operation | mem::take-and-forget retained-handler loop, boot=None loss, synthetic placement success and separate abnormal resource-consumption algorithm |

These are concrete replacement targets, not permission for a generic cleanup
framework. Runtime queues remain the resource inventories. Actor coordination
schedules work and retains actor-owned claims; it must not copy the runtime's
resources or uncertainty into another authoritative map.

## Released independent registry repair

Joined `1d0dbb1683` moves stale-machine destruction out of slots.lock while
preserving restoration, epochs and wakes. All 45 joined controls passed; baseline
probes expose removed/replaced destructor lock retention. See the
[joined receipt](/srv/swarm/evidence/inanna/g3-registry-stale-drop-20261028/joined/acceptance-index.json).
This parcel is complete and does not qualify the replacement scheduler or removal.

## First foundation: owned detached checkout

Start with with_host_machine's actual production consumer. The new owner must
acquire machine plus exact receipt immediately on detachment and survive blocking
dispatch, async waiter loss and every normal/fault return. Cover operation,
post-operation custody draining and hole inspection in the same settlement
boundary. Destroy the machine outside registry/source locks. A fault settles the
exact entry once and retains uncertain obligations; registry removal is not a
physical-cleanup receipt. Ordinary refusal must preserve the usable machine.

Before releasing this foundation, specify the constructor-to-dispatch failure
path, which owner settles after a post-operation panic, and how callbacks receive
the exact result without taking the machine/receipt apart again. Compile one real
consumer and delete its old manual branch choreography. This foundation may be
reviewed separately from new disposal authority and final session removal.

## Canonical coordination and source action ownership

The actor registry is the shared allocation across reconstructed workbench,
runner and cleanup access wrappers. A generic queued-checkout ticket may expose
entry identity, but must authenticate its issuing registry/availability as well
as SessionId and epoch: two registries can have equal ids and epoch numbers.
Capture that identity when responsibility is enrolled, before delayed work runs.
Do not allow generic insertion/removal through an adapter to bypass enrollment
or retained-debt transfer.

Migrate existing PendingChildTeardown and its one notifier into this owner as the
first scheduling consumer. Keep dedicated-child eligibility, live actors and
checkpoint custody separate from drain progress. Distinguish waiting for checkout
from waiting for an obligation holder. Enqueue before wake; retain dirty work
through Running and check-in; coalesce one driver; park on unchanged blocked debt.
An old-epoch refusal cannot consume its successor's wake or authority. Removed,
Unknown and faulted are retained outcomes, never capability discharge. Specify
who retains exact debt after actor metadata/entry loss and what prevents that
owner from being forgotten before transfer.

Source action accounting is a runtime ownership migration. Direct source lease
claims and compiler transactions already acquire canonical issuer read locks,
but duplicate gate/source/target collection and settlement. A gate can be shared
by distinct runtime issuers; gate deduplication cannot supply machine membership.
The proposed common action must derive exact participating issuers from the
validated source/target dependency graph, admit additional targets through the
same constructor, and own partial-refusal, ordinary and uncertain settlement.
Retain canonical uncertainty before releasing the active action. Portable source
facts do not identify a future installation's recipient machine.

Prefer that single action owner over two independently updated active/unconfirmed
AtomicUsizes or a permanent inventory of historical gates. Its exact synchronized
owner-local observation and acyclic retention contract are still held for review.
Do not obtain zero by dropping uncertainty or imposing unrelated shared-gate work
on every session. Cover initial compiler setup through context settlement and
close-sink unwind, including entrypoints without C1 resident-work carriers.

## Dedicated-session removal remains a separate consumer

The final cut needs all of the following at the actual owning runtime boundary:

1. Drain outside source_issuance.write. Under the writer perform pure observations
   and in-place issuer close only. Never call outstanding_custody, reaping,
   public validators, seal_session's locking wrapper or transaction.holds there.
2. Observe exact external work, pending HOST/continuation obligations, uncertain
   originals/targets and previously admitted source actions. Two independent
   counters are not an atomic active-to-uncertain transition.
3. Specify the queue-to-close handoff. Admission Drops can enqueue without the
   issuer lock; a second empty-queue snapshot alone does not settle a later drop.
   Choose an authenticated close/queue protocol or prove what immediate sealed
   machine destruction discharges. Neither permits erasing native uncertainty.
4. Keep the sealed machine, close result and receipt in the detached checkout
   owner until retirement/destruction. A sealed machine cannot return as usable.
   drop(session) completion witnesses local destruction, not compiler END.

Delete outstanding_custody()==0 as the removal decision when this consumer
migrates; diagnostics may retain a pure or clearly documented observation API.
Keep token A disposal, capsule B and admitted child C lifetimes, live siblings and
predecessor sessions. No removal release follows from the C1 or registry tests.

## One owned resident shutdown operation

Group the actual affine shutdown payload and transfer it from live behavior to
one teardown owner. Normal shutdown and serial-task loss use that same operation.
Do not blanket-wrap behavior in Arc/Mutex or create twelve parallel claim states.
RetainedActorExit remains terminal/cleanup evidence and existing compiler custody;
any retained cleanup handle must avoid the workspace-to-exit back edge. Identify
the surviving drain consumer, including late serial completion after actor
metadata has retired. An exit-held queue alone does not establish progress.

The first consumer migrates retained handlers and staged boot intake together
with their behavior-loss handoff and placement receipt consumer:

- Before the first actual await (currently invocation cleanup), transfer complete
  retained handlers and staged boot responsibilities. Preserve original staged
  placement versus realm-only policy even after taking boot.
- Close the oneshot receiver before draining it. Buffered-before-close custody
  has a recipient; send-after-close restores the same committed custody at the
  predecessor. Move startup/placement owners to a survivor, not other fields of
  a behavior that is being destroyed.
- Return an actual typed placement outcome from ActorRunTarget and preserve it
  through retire_root_placement_wait. Current PlacementRetirement and
  ScopeRetirement contain counts only; the wrapper discards them and returns Ok.
  Define remaining debt/uncertainty and idempotence before calling it confirmed.
- Keep the placement attempt with the outer detached checkout/receipt owner.
  Capturing it only in operation drops it before machine settlement. Async timeout
  must not enable a second attempt while native work still owns the first.
- Transfer the live shutdown claim through worker, accepted completion envelope,
  fenced application and state. A stale completion disposes only its own custody;
  it cannot retire a live actor. During completion.finish().await the receiving
  owner already holds the obligation.

Preserve the committed host workspace transfer and its existing successor exit
observer. A predecessor holding an alias cannot rebind that observer or project
another actor's terminal. Publish terminal identity before workspace observation;
host retirement delivery also runs for unconfirmed cleanup. Physical cleanup,
terminal identity and notification delivery retain their distinct contracts.

## Acceptance and deletion evidence

Exercise production entrypoints and require autonomous completion before observer
checkout. Compile affected cfg(test) and integration consumers. Retain exact
base/tip, commands, nonzero counts, artifact identities and independent review.
The [3.2 matrix](../../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
owns these discriminating histories:

- Zero-hole loss while Idle and while another task owns checkout; source-only
  last release; enqueue around drain/check-in and blocked-holder wake.
- Old ticket across entry replacement and another registry with matching id/epoch;
  retained debt across AgentForget and terminal entry loss.
- Compiler setup/close-sink unwind, late target admission, shared gate across
  distinct issuers, partial refusal and uncertain settlement; no false zero.
- Panic after operation but before receipt settlement; waiter cancellation at
  each cut; exact one settlement and retained fault debt.
- HOST-backed published display plus suffix loss, callback expansion and mixed
  compiler uncertainty; no leaked producer staging or revoked callback authority.
- Buffered replacement send before close, failed send after close, staged placement
  policy, accepted-mailbox destruction, harmless stale completion and late B loss.
- Placement refusal/timeout/cancellation through physical settlement; committed
  workspace transfer followed by uncertain ingress or failed channel delivery.

For every migrated first consumer, review a before/after owner graph and the exact
removed fields, APIs, workers and fallback routes. New wrappers with the old
routes still authoritative are incomplete checkpoints. Do not weaken assertions
or add test-only legacy authority to make the deletion compile.
