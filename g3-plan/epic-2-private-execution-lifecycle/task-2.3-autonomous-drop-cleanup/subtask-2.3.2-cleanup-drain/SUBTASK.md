# Subtask 2.3.2 — Own checkout settlement, cleanup scheduling and shutdown

Status: owned-checkout foundation and bounded common source-action consolidation
released after the `1a95f9761c` / `96a53dfc47` reviews (production `fe31f3cd6f`).
New scheduler, ordinary-disposal integration, shutdown ownership and dedicated-
session removal retain the gates below.
Parent: [task contract](../TASK.md). Coordinate shared mechanisms with 2.2/2.3.1.
The [current interface review](../../../reviews/astra/runtime-interface-review-96a53.md)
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

## Released foundation: owned detached checkout

The bounded parcel replaces the split receipt through its sole production
consumer, ResidentMachineAccess::with_host_machine. The
[exact caller and acceptance review](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-1a95-checkout.md)
records the source census. This is implementation release, not test acceptance.

- Put registry storage behind private Arc<SessionRegistryInner<M,H>>. A consuming
  zero-argument Checkout::detach issues non-Clone OwnedCheckout<M,H>, retaining
  the issuing registry, exact entry identity and boxed machine together. Expose
  borrowed machine access and consuming restore/retire; no extraction API.
- Capture id, epoch and availability from the issuer. Keep ticket construction
  internal; public ticket lookup/admission APIs wait for their scheduling consumer.
  Preserve borrowed Checkout's pre-detachment Drop/restore semantics and existing
  FIFO, replacement, tombstone and administrative removal contracts.
- Detach before mutable setup, and carry that owner into the blocking closure.
  Submission unwind or an unstarted closure's destruction drops an armed owner;
  cancelling the async waiter does not release started blocking work's owner.
  Catch the entire mutable turn: image setup, retirement admission, operation,
  fault inspection, existing child drain and hole capture. Ordinary refusal
  restores a healthy machine; panic/fault retires the exact entry. Keep returned
  values alive through settlement.
- Keep the owner armed until its registry mutation commits. Convert fallible or
  user-defined inputs such as reason.into() before taking its only machine and
  before locking slots. Move displaced slots/entries out of the lock, including
  generic hole payloads, then destroy them. Stale restore/retire/Drop destroys only
  the carried old machine and cannot change its successor.
- Detached Drop retires the matching entry. Notify registry waiters outside the
  lock even if the machine destructor panics: wake before destruction or use an
  unwind-safe notification owner. That wake observes the registry transition;
  physical teardown can be reported only after destruction completes.

Delete CheckoutReceipt and its export, Checkout::into_parts, all receipt-consuming
SessionRegistry::settle_* methods including settle_wedged, and the otherwise-dead
mark_wedged/Slot::Wedged/SlotKind::Wedged/CheckoutError::Terminal route if the full
caller census confirms no additional production issuer. Migrate property models
and fixtures, including HeldReceipt and ActivationPublicationPhaseFixture, to the
same owner. Do not preserve a test-only receipt or machine extraction API.

No generic on_settled/claim framework is released here. If a current consumer
needs a transition result, its registry owner must issue the actual observation:
calling restore on a stale entry destroys the old machine, so the caller cannot
infer Restored. Placement receipts and surviving partial-effect claims belong to
the later shutdown consumer. Preserve current child eligibility/removal policy
mechanically; it remains unqualified by this foundation.

Acceptance requires runtime unit/property, actor and host test compilation plus
the runtime session integration consumer. Execute real restore, detached Drop,
explicit retire, stale/removed/replaced-entry and destructor reentrancy histories;
preserve the large-machine stack control. Cover panicking destruction with a
queued waiter, pre-dispatch owner loss, operation and post-operation panic, ordinary
refusal and async waiter cancellation through with_host_machine. The next real
checkout must restore or refuse, never remain stranded Running. Verify exact
candidate and joined results; linking or zero selected tests do not pass this gate.

## Released source-action consolidation

Replace the duplicate claims/sources/leases inventories and admission/uncertainty
loops in RuntimeSourceLeaseClaim and SourceCompilerHolds with one private affine
action. Both direct claims and RuntimeSourceCompilerTransaction consume it;
for_publication transfers the same owner into RuntimeSourcePublicationPrerequisite.
Delete SourceCompilerHolds as a competing inventory, retaining transaction-specific
origin, closed and once-only hook semantics in synchronized transaction state.
Do not add an action registry, owner counters, notifier wiring, closed queue or
removal API in this parcel. Those need the later teardown consumer.

Keep exact sources and targets independently of gate deduplication. Extension
stages only new claims/facts, commits once after all admission succeeds, and drops
only that delta on refusal/unwind. Preserve the original action and publication
transfer. The common payload's ordinary release and uncertain settlement must
replace both implementations, with actual canonical uncertainty retained before
its claims are released. Preserve the existing issuer lock order and hook timing.

This first parcel deliberately preserves lazy gate acquisition and the current
context.settle-before-close_sink ordering. Eager gate admission would change the
existing fencing_source_refuses_late_binding_without_retiring_custody and
fenced_original_refuses_before_claiming_open_target refusal contracts. Holding
claims through an arbitrary close sink is also an admission/settlement contract
change, not needed to delete the duplicate owners. Neither eager admission nor
complete setup-to-close quiescence is qualified by this consolidation.

Compile runtime unit and affected actor/host consumers. Execute direct claim,
compiler transaction, publication prerequisite, origin/refusal, once-only hook,
repeated target, multi-source/shared-gate, partial-extension refusal and uncertain
settlement controls. Include both named fencing controls and relevant pure-
continuation actor coverage. Verify a failed extension leaves the previously
admitted action usable and no delta claim live. Review exact production deletions;
do not equate a renamed SourceCompilerHolds wrapper with consolidation.

## Canonical coordination and later source accounting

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

Replacement must atomically retain the predecessor's exact debt before replacing
the current SessionId entry; waiting for an old worker to discover mismatch can
lose debt before that worker starts. Failed insertion leaves no admitted driver
or current incarnation. Preserve ResidentMachineAccess::sharing's non-cleanup
roles (source, capabilities, handler support, child factory, bootstrap and image
registry); delete its cleanup-map sharing responsibility, not those useful roles.

After the common action is consumed by both paths, source accounting can extend
that owner for the actual teardown consumer. A gate can be shared by distinct
runtime issuers; gate deduplication cannot supply machine membership. Derive exact
participating issuers from the validated dependency graph; portable facts do not
identify a future installation's recipient machine. Preserve canonical uncertainty
before releasing active membership.

One owner mutex for active-to-unconfirmed accounting is acceptable when only the
affine action maintains it; an additional action-ID registry is not required for
style. The action still needs exact source/target sets, deduplicated gates and
unique issuer membership, ordered by immutable RuntimeAdmissionOwner::identity().
Stage late-admission deltas failure-atomically so refusal/unwind preserves the
old action. Preserve publication prerequisite transfer, transaction origin/closed
checks and SourceCompilerHolds.hook_admitted semantics when deleting the old holds.
Its synchronized owner-local observation and acyclic retention contract remain held.
Do not obtain zero by dropping uncertainty or imposing unrelated shared-gate work
on every session. Cover initial compiler setup through context settlement and
close-sink unwind, including entrypoints without C1 resident-work carriers.
That stronger settlement owner must exist before compiler setup, default to
Unconfirmed on unwind, close admission before the sink and confirm only after
both the action and sink return with retired physical resources. Creating a guard
only inside the close callback misses setup failure. Review the changed eager-
admission and sink quiescence contracts explicitly before implementing them.
Ordinary action settlement must wake the canonical cleanup driver after releasing
ledger locks. It can make removal eligible while factual source/lease Arcs remain
alive, so last-Drop notifications alone cannot supply progress.

## Dedicated-session removal remains a separate consumer

The final cut needs all of the following at the actual owning runtime boundary:

1. Drain outside source_issuance.write. Under the writer perform pure observations
   and in-place issuer close only. Never call outstanding_custody, reaping,
   public validators, seal_session's locking wrapper or transaction.holds there.
2. Observe exact external work, pending HOST/continuation obligations, uncertain
   originals/targets and previously admitted source actions. Two independent
   counters are not an atomic active-to-uncertain transition. Recheck canonical
   uncertainty under the issuer writer: actual source/lease retention methods
   can append it under a read lock without a new action charge. An earlier drain
   observing empty is insufficient. Alternatively migrate every such producer to
   an enforced action boundary before deleting that final check.
3. Specify the queue-to-close handoff. Admission Drops can enqueue without the
   issuer lock; a second empty-queue snapshot alone does not settle a later drop.
   Choose an authenticated close/queue protocol or prove what immediate sealed
   machine destruction discharges. Neither permits erasing native uncertainty.
   A retired-queue closed bit is valid only if the same queue guard spans the
   empty check and close; reaping preserves the bit. Late no-op events must be
   limited to lexical/original releases actually discharged by immediate machine
   destruction, never unresolved compiler, HOST, publication or actor debt.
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

- Issue the live-custody owner before handing Box<B> to a serial task. The actual
  run(behavior, context) can panic and destroy B before ActorTaskOutcome::Lost or
  any completion envelope exists. An envelope guard cannot recover those fields.
  Normal Rejoined completion must instead retain its usable behavior resources;
  do not extract shutdown custody on every successful turn. Name the surviving
  admitted recipient, normal acceptance point and loss transfer before release.
  Ordinary completion.finish invocation errors can leave B live too; success of
  the authored operation cannot be the guard's sole disarm criterion. Stale
  completion still owns its local B/payload and must dispose that custody without
  extracting another live actor's shared state.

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
  Absent lookup, zero counts and stale entry are not an already-disposed receipt.
  The runtime-issued outcome must refer to the enrolled placement's own remaining
  responsibility; unrelated session debt cannot become its substitute.
  PreserveHeldSourceAdmission still retires lexical resources. Its automatic
  reaper first proves the canonical lease has no live holder; observing placement
  debt is not that proof. Retain the placement untouched until eligible, or issue
  an authenticated cutoff for the exact active holders before resource release.
- Keep the placement attempt with the outer detached checkout/receipt owner.
  Capturing it only in operation drops it before machine settlement. Async timeout
  must not enable a second attempt while native work still owns the first.
- Transfer the live shutdown claim through worker, accepted completion envelope,
  fenced application and state. A stale completion disposes only its own custody;
  it cannot retire a live actor. During completion.finish().await the receiving
  owner already holds the obligation.

The actual first await is cleanup of workbench_executions.invocation_work();
actual retained payloads live in retained_replacements and ReplacementCustody.
release_session_state also consumes normal shutdown resources. Account for that
overlap before claiming whole-shutdown replacement. A queue on RetainedActorExit
without an admitted surviving consumer does not establish progress; its current
retain_cleanup records outcomes/compiler custody, not a shutdown payload driver.
For a bounded predecessor/staged parcel, move complete RetainedHandler,
PreparedSuccessor/ReplacementCustody and their startup/placement owners; do not
claim current actor/cast retirement while its other roots and continuation owners
remain on B. SuspendedCast owns more than its realm id. Check the actual owner
graph: ChildSessionStartupLease's discard closure retains a runner and its machine
registry, so retaining that payload on the same registry through a coordinator
creates a strong cycle unless that edge is explicitly migrated.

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
