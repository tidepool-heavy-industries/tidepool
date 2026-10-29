# Subtask 2.3.2 — Own checkout settlement, cleanup scheduling and shutdown

Status: owned-checkout, common source-action, bounded actor-registry
consolidation and close-realm reconciliation are released for implementation
after the `1a95f9761c`, `96a53dfc47`, `362b0748f6` and `0a26ab1ee4` reviews.
The latest review checks integration `405428318c` against `0a26ab1ee4`.
New scheduler, stage/packet ownership, placement retirement and dedicated-session
removal retain the gates below. Release is not executed acceptance.
Parent: [task contract](../TASK.md). Coordinate shared mechanisms with 2.2/2.3.1.
The [current stage/shutdown review](../../../reviews/astra/runtime-stage-shutdown-review-0a26.md)
separates accepted directions, source findings and implementation release.

## Systems to replace

Cleanup currently depends on reconstructed access-wrapper maps, a replaceable
notifier, several one-shot Drop tasks, a machine/receipt split across control
flow, and normal shutdown walking resource-bearing behavior fields across awaits.
Repairing each missed branch leaves those ownership dependencies intact.

| Current system | Replacement owner | Old route removed when its consumer migrates |
|---|---|---|
| ResidentMachineAccess::new allocates child_sessions and pending_child_teardown; sharing() must remember to copy them | ActorMachineRegistry owns the generic machine store and existing child state; exact-incarnation debt remains later work | Per-wrapper cleanup maps, allocations and map-copy discipline |
| Replaceable custody notifier plus separate Drop/teardown tasks | One per-incarnation wake/drain driver over existing runtime queues and actor obligations | Competing notifier installation, one-shot log-and-discard cleanup, independent child retry loop |
| Checkout::into_parts followed by manual machine/receipt branches | One owned detached checkout through dispatch, operation, drain, inspection and settlement | Naked tuple choreography and operation-only panic coverage |
| Separate source/gate collection and settlement in lease claims and compiler transactions | One runtime-issued action owning exact source/target and issuer membership | Duplicate admission/settlement loops; no new mirrored pair of aggregate counters |
| shutdown_components consumes predecessor/staged fields across awaits; loss drops them through another path | One armed owned packet traveling with the existing Box<B> and its extracted custody | mem::take-and-forget retained-handler loop, boot=None loss and discarded placement receipts in the migrated consumer |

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

## Released actor-registry consolidation

The [bounded release review](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-362-release.md)
releases one actor-owned ActorMachineRegistry object containing the private
generic SessionRegistry and the existing child membership/pending-teardown state.
Use it through the current provisioning, child retirement, startup discard and
post-turn cleanup consumers. Delete ResidentMachineAccess's child_sessions and
pending_child_teardown fields, new() allocations and sharing() map copies.
Preserve sharing's source, capabilities, handler support, child factory,
bootstrap, image registry and diagnostic behavior.

Expose only forwarding/access needed by actual callers. No public Deref, raw
runtime-Arc conversion or rewrapping may create multiple actor coordination owners
for one machine store. Keep actor state out of runtime SessionRegistryInner.
Preserve the existing child-state lock order and destructor behavior; no new
incarnation map, ticket API, scheduler, worker, notifier wiring, retained-debt
service or removal predicate is released by this parcel.

Migrate provision_child_session, retire_child_session, owns_pending_child_teardown,
finish_child_session_teardown, startup discard and with_host_machine's pending
observation/finish together. The existing worker remains the driver. Construct
and pass the actor owner through the existing forest/runner/workbench boundary;
do not leave access-wrapper compatibility fields authoritative.

This changes visibility and scheduling: independently reconstructed access can
now see already-admitted pending child teardown and perform its existing post-turn
transition sooner. It does not newly enroll teardown from HOST or parked-hole
callbacks, change dedicated-child eligibility, or bypass a nonzero counted lease.
The existing outstanding_custody predicate does not account for all source actions
or uncertain source custody. Its final-removal limitation remains unqualified,
including when canonical visibility exposes that policy earlier. Do not preserve
two meanings by allowing only an old wrapper to retire, or claim that cross-wrapper
tests qualify source-aware removal.

Implement against the independently reviewed F1 candidate or after F1 joins,
coordinating the few with_host_machine accesses and nearby HOST constructor edits.
Preserve F1's owned checkout, whole-turn panic boundary and result lifetime.
Runtime registry files are outside this actor parcel.

Acceptance uses a real provisioned child and real external custody: runner A
provisions, independently constructed runner B over the same actor registry
retires, and repeated A/B calls share the existing pending owner/worker. Held
custody prevents removal; its release permits observed worker completion.
Exercise actual reconstructed HOST and parked-hole cleanup paths with an existing
pending teardown, and verify neither can enroll teardown itself. Include the
shared/no-member path, distinct registries with equal session numbers, final
binding release, terminal checkout/panic and stale pending-owner controls.
Compile affected actor/host consumers and independently review the joined result.
Pointer equality alone is insufficient; future stage/placement matrices are not
prerequisites for this deliberately bounded ownership migration.

## Released close-realm reconciliation

Repair the existing ResidentSession::close_realm production consumer. It closes
native frames before reconciling parked metadata; a Retired observer panic inside
Vec::retain currently leaves current/unvisited dead-frame metadata discoverable.
Replace that inline callback-bearing retain with one local reconciliation owner:
partition by surviving native ids, install all surviving metadata, then process
removed records in their original order. Notify Retired for each record before
dropping that same record, preserving successful callback/Drop order. Keep names
with their records rather than parallel inventories.

On unwind, the local owner releases the current/unprocessed retired metadata;
sibling metadata remains coherent with the machine. Return the existing counts
only after notifications and destruction finish normally. Do not catch a panic
and report successful cleanup. F1 remains the actor path's outer panic and exact
checkout-settlement owner; a direct runtime catch obtains coherent metadata, not
a physical/source cleanup certificate. Keep the existing public signature,
custody drain and native root deregistration. No public extraction API, new source
writer, placement predicate, scheduler or session-removal authority is released.
A later guarded placement consumer still needs its own surviving partial outcome.

First reproduce the failure through actual close_realm: two frames in the closed
realm plus a sibling, with the first Retired observer panicking. Compare raw
resident parked metadata ids against native parked ids; a filtered public lookup
can hide the defect. Verify dead owners release once, the sibling remains usable,
the prior observer is restored and no success tuple returns. A normal control
checks per-record notify-before-Drop order and unchanged counts. Exercise a real
attached host owner whose Drop takes the issuing source lock; do not add a fake
production writer solely for this control. Preserve ROOT/already-empty and sibling
semantics through the existing prepared_residency realm controls, plus the
observer-panic/resuspension control. Compile runtime unit/integration tests and
affected actor/host consumers; execute the focused nonzero selections. This
release does not qualify the later source-writer leaf or placement/removal policy.

## Later canonical scheduling and source accounting

The consolidated actor registry supplies the shared allocation. A later generic
queued-checkout ticket may expose
entry identity, but must authenticate its issuing registry/availability as well
as SessionId and epoch: two registries can have equal ids and epoch numbers.
Capture that identity when responsibility is enrolled, before delayed work runs.
Do not allow generic insertion/removal through an adapter to bypass enrollment
or retained-debt transfer.

Replace the existing PendingChildTeardown driver/notifier only through its real
child-retirement consumer when the scheduling protocol is released. Keep
dedicated-child eligibility, live actors and checkpoint custody separate from
drain progress. Distinguish waiting for checkout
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

## Bounded predecessor and staged shutdown ownership

This consumer remains held pending its concrete retained recipient and typed
ownership-transfer outcome. A foundation may transfer Retained(full exact obligation)
without implementing placement disposal, provided normal and loss paths use that
same owner and delete duplicate consumption. Such transfer is not Confirmed cleanup
or autonomous shutdown; the physical placement operation stays separately held.
Prefer one armed owned packet on ResidentKernelBehavior over a new
Arc<Mutex> state, generic serial-turn guard or KernelBehavior issuance hook.
Box<B> already moves intact from actor state through the serial worker and
Rejoined envelope back to state. Serial panic, failed delivery and stale-envelope
destruction drop that box; ordinary completion and invocation Err can keep it
live. A stale outcome owns only its own B, never the current actor's custody.
Completion panic occurs after B is restored: retain custody with its actual owner
until state retirement, rather than starting cleanup while live B still uses it.
Preserve existing Park/Complete and invocation-abandonment semantics.

The packet owns complete existing objects: retained_replacements with each
RetainedHandler's roots and placement; ResidentBoot including the complete
PreparedSuccessor/StagedHandler; accepted ReplacementCustody's source connections,
worktree and retained handlers; ReplacementTransfer's successor and sender; and
child_session_startup/child_placement_custody already moved out of staging.
Do not reduce these objects to realm IDs or add a second authoritative accepted-
custody inventory. Current actor/cast retirement is outside this first parcel:
standing, committed state, sources, shutdown_hook, pending_program, accepted
settlement and full SuspendedCast retain their existing owners and obligations.

The missing handoffs are extraction from B, not its serial transport:

- Take the armed packet before shutdown_components' first actual await over
  workbench_executions.invocation_work(). Cancellation retains the packet and
  unprocessed tail; InvocationWork remains the external-work owner.
- Preserve pre-extraction boot/staged policy: every Some(boot), including
  Workbench, Prepared, Startup, Entry and Replacement, selects whole-placement
  retirement; independent spawn also selects that path. Only the existing
  non-staged shared-actor case selects realm-only cleanup.
- Normal transfer_replacement sends custody before requesting successor activation.
  Preserve that order. At shutdown/refused intake, close the receiver before
  draining it: buffered accepted custody has a recipient; send-after-close
  restores the same committed custody at the predecessor. Do not introduce an
  early close into normal activation that prevents its producer from sending.
- Keep the channel/extraction owner armed through every fallible source and
  workspace installation step. Receipt of the envelope or taking its fields is
  not successful installation. Refusal/unwind retains the exact remaining payload
  and already-committed transfer facts.
- Dropping an unsent sender retains a pending prepared-successor abort obligation.
  abort_prepared_replacement can refuse active state, time out or return unconfirmed
  cleanup. Pending abort is not evidence for a successful retain_successor
  relationship, completed replacement or rollback. Preserve actual committed
  successor/workspace evidence separately.

Select and construct one actor-layer recipient that synchronously accepts the
exact claim/packet or returns it intact. A typed Retained transfer can be the
first consumer without placement disposal. Returning the exact retained owner
through a typed error/result at the real host shutdown consumer is a promising
alternative to another registry debt ledger. It remains held until the concrete
issuer, receiving host owner, acceptance transfer and cancellation/final-Drop
paths are specified; an error string is not custody transfer. A forest inbox also
needs that surviving recipient when its last owner disappears. AgentForget,
producer loss, dispatch refusal and final forest-owner loss cannot silently
discard the only claim. Do not drop source/startup custody merely to make a final
transfer appear acyclic. No actor payload queue, child map or terminal policy
belongs in generic runtime SessionRegistryInner.

Normalize all nested owners before retained intake, not only the top packet:
accepted ReplacementCustody and buffered PreparedSuccessor/boot receivers can
contain armed sink-bearing envelopes. Close/drain or transfer them under their
actual once-only protocol; remove every producer-sink back edge from the stored
payload before acknowledging acceptance. Keep the one affine claim, not duplicate
Idle/InFlight copies or a mutex borrow across dispatch. Runtime mutation borrows
the runtime claim; an actor guard carries it through the blocking checkout and
restores/retains it according to the actual disposition. RetainedActorExit may
observe or retain the same slot, but is not already a payload driver. Audit the
real successor/workspace-to-exit edges before making an exit own the recipient.
Removing explicit sink/channel edges does not prove the whole graph acyclic:
Arc<dyn WorkspaceCustody>, host owners and closures can retain other owners.
Validate actual production constructors and their captures; type names and an
assumed forest-to-runner hierarchy do not establish a downward-only graph.

ChildSessionStartupLease aliases currently share one last-owner discard action;
admission disarms every alias. Preserve that behavior. A downward exact-incarnation
disposal handle can remove the runner/registry back edge, but Weak upgrade failure
must return or retain the exact TargetUnavailable debt, never silently mark it
disposed. Registry disappearance is not a physical cleanup receipt. Do not copy
canonical child maps into startup custody, revert ActorMachineRegistry to an alias,
or consume startup custody early merely to break a cycle. These recipient and
startup interfaces are not released by the map-owner consolidation above.

Delete overlapping boot/retained-handler consumption in release_session_state and
the local mem::take-and-forget loop as this packet replaces them; preserve its
other root-release work. Keep committed workspace transfer and the existing
successor exit observer. A predecessor alias cannot project another actor's
terminal. Publish terminal identity before workspace observation; host retirement
delivery remains available for Unconfirmed cleanup. Packet completion does not
establish whole-actor shutdown, session removal or bundle qualification.

## Exact placement retirement remains held

Replace ActorRunTarget::retire_placement and retire_root_placement_wait together
with their real predecessor-placement consumer. Current PlacementRetirement and
ScopeRetirement report counts; the wrapper discards them and manufactures Ok.
Authenticate the enrolled resource realm, lexical selection and session
incarnation before mutation. Public ActorPlacement numbers, absent lookup, zero
counts and stale registry state are not an already-disposed receipt.

Eligibility must preserve actual holders. PreserveHeldSourceAdmission still
retires lexical resources; the automatic reaper checks the event scope's canonical
lease before using it. Placement debt alone does not supply that premise or a
whole-subtree proof. Inspect the exact realm ledger and canonical lexical/source
custody, including the root record after lexical resources are gone. The current
ScopeTree::descendants_deepest_first traversal excludes its root; unrelated realm
work and shared-gate counts cannot substitute for placement-local obligations.
No parked frames and no lexical shares are insufficient: RootCustody can retain
a native handle rehomed into this realm without a lexical lease. Authenticate
actual realm-handle holders or an authorized cutoff before releasing those handles.
A zero-all-handles/frames/leases test is only conservative deferral. Classify the
cleanup packet's own roots separately from external holders, specify which exact
roots cleanup may release, and retain a recipient and wake for the remaining
holder debt. Waiting for zero while retaining cleanup's own roots supplies no
progress. Preserve uncertain targets and original-only source custody separately;
lexical/realm retirement alone does not confirm all compiler/source cleanup.

Deferral leaves source gates intact unless their issuing owner has authorized the
exact cutoff. A placement can inherit a gate, and descendants can own independent
gates. A retained callback may need fresh source admission for later expansion;
observing its lease is not authority to fence that admission. Keep the placement
and its responsibility intact until eligible rather than obtaining zero by
revoking legitimate holders or deleting uncertainty.

Use one non-reentrant runtime operation for observation, mutation and receipt.
Drain outside source_issuance.write; synchronize the exact eligibility observation
and authorized transition so late uncertainty cannot be erased. Do not call
ResidentSession::close_realm under that writer: it drains custody and can reenter
with_source_transition through lexical reaping. Removing that drain is not enough:
the current reconciliation calls the public continuation observer and drops
ParkedContinuation.resource_owners, which can contain arbitrary host owners.
Under the writer, mutate and extract retired entries/events into a local owner;
release the writer before notifying observers or dropping those owners, and finish
that handling before completing the receipt. The current actor Retired observer
only removes a name, but the public observer/holder boundary permits source
reentry and panic. Preserve reconciliation without calling those effects under
the writer. Likewise, issuer-locking validators/fence helpers cannot run beneath
the writer. Observer failure after mutation retains the actual partial outcome.

The runtime outcome must account for both realm and lexical settlement, exact
remaining debt and partial effects. ScopeRetirement alone cannot confirm the
whole placement. Bind the result to its enrolled incarnation and carry the claim
through the outer detached checkout and accepted receipt delivery. Capturing it
only in operation drops it before settlement. The registry owner must witness
restore, legitimate retirement or stale/replaced disposal; the caller cannot
predict the result from its chosen branch. Retain the claim on refusal, dispatch
failure, timeout or unwind; async waiter loss cannot permit a duplicate attempt
while native work runs. Fault-retired machines retain uncertainty without a
mutation retry. Dedicated-session removal retains its separate gate above.

## Acceptance and deletion evidence

Use each released parcel's bounded production-entry controls above; the held
lifecycle matrix is not an extra prerequisite for those parcels. When autonomous
cleanup is released, require completion before observer checkout. Compile affected
cfg(test) and integration consumers. Retain exact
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
- Normal Rejoined success, ordinary invocation Err and Park retain usable B;
  serial panic, SendErr, accepted-mailbox loss and independent stale B transfer
  only their own packet. Cover finish panic/cancellation after B restoration.
- Cancel normal shutdown after pre-await extraction; preserve the full packet
  and tail. Exercise every Some(boot) variant, buffered-before-close delivery,
  send-after-close restoration and uncertain prepared-successor abort.
- Preserve committed workspace transfer through uncertain ingress/delivery and
  fallible installation. Normalize nested armed envelopes before retained intake;
  startup aliases, Weak target absence, dispatch refusal and forest last-owner
  transfer retain exact custody. Pending successor abort is not replacement success.
- Placement refusal/timeout/cancellation through outer settlement; inherited and
  independent descendant gates, callback expansion during deferral, unrelated
  sibling realm, ROOT/dead scope and repeated exact placement. Queue lexical Drop
  before writer-held mutation; move observer/host-owner drops outside the writer.
  Retain a rehomed RootCustody with no lexical share; prove no premature handle
  release, lost uncertainty or false receipt.

For every migrated first consumer, review a before/after owner graph and the exact
removed fields, APIs, workers and fallback routes. New wrappers with the old
routes still authoritative are incomplete checkpoints. Do not weaken assertions
or add test-only legacy authority to make the deletion compile.
