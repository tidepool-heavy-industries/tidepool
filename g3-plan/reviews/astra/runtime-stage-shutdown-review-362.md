# Stage settlement and actor ownership: Argon 362 review

Reviewed plan `362b0748f64f112692e485299acae62576c437f5` and
[Argon's specification](/home/inanna/.gemini/antigravity-cli/brain/9bc29193-195c-4f0d-9905-dc913b8a6eb4/argon_review_362b0748f6.md).
The cited runtime/shutdown source remains `fe31f3cd6f`; the subsequent HOST sum
joins at `1b386ecb5e` and its declared test mode at `c71355651c`.
Four Astra peers checked [stage settlement](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-362-stage.md),
[shutdown transport](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-362-shutdown.md),
[placement and retention](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-362-scheduler.md),
and [the next bounded replacement](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-362-release.md).
The coordinator also read the private issuer, checked-work wrappers, replacement
fence/channel, realm close, child teardown and forest shutdown consumers.
These are source conclusions, not executed acceptance of the proposed owners.

## Accepted ownership changes

Keep claimed PendingHostValueWrite objects and retry progress in one external
affine stage claim. Their PrivateHostMount back-edge makes admission-owned claimed
writes cyclic. Pending-but-unclaimed IDs remain unresolved debt: an external
lease, concurrent enqueue or another drain batch can own them. The surviving
slot retains the full claim through refusal and fault, including partial receipts;
neither a session-local fault queue nor a terminal summary substitutes for it.
Move the claim into an in-flight restore/retain guard rather than holding the
slot mutex across blocking dispatch. Retained references may share that one slot;
they must not create competing claims or a cycle through its payload.

The owned predecessor/staged packet follows the existing Box<B>. It needs no
generic serial-turn guard or shared behavior-state mirror. Deferring placement
retirement leaves scopes, bindings and inherited source gates intact. These
directions are accepted; the consumer corrections below remain implementation gates.

## Stage settlement corrections

1. **Authenticate the right two sources.** begin_private_execution_with_world
   creates a fresh private lexical lease, while compiler_basis.original_source is
   the published World's source. They are not the same allocation. Authenticate
   the private canonical record against stage.scope_lease.original_source; retain
   the compiler basis's separate source/prerequisite proof. Keep the inspection
   association's full key and binding snapshot relationship, not only epoch or
   admission digest. Frozen intent and external aliases still need terminal custody.
2. **Reach the terminal declaration branch.** RuntimeCheckedItemAdmission has a
   real ticket, and Active plus Reserved is valid. But begin_prepared_cell_item
   reserves in one with_compiler_machine checkout and adopts the declaration in
   another. The second wrapper requests fresh Active continuation admission.
   InvocationWork cutoff can refuse before adopt_checked_declaration runs.
   Carry exact already-issued settlement access through this boundary, or settle
   that reservation on admission refusal; cleanup must not authorize fresh work.
3. **Complete the terminal result migration.** ResidentWorkbenchStep currently
   has no Superseded variant. The existing SupersededReturn path can produce a
   Committed step with empty bindings and enter the actor's committed/after_tool
   consumer. Ordinary CleanupOnly discard must end the item/cell without those
   effects or a trailing item, and without manufacturing a source-retirement
   proof. Give value and declaration discard the same explicit consumer contract;
   preserve cancellation/failure and proof-authenticated supersession distinctions.

The owning [Task 2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md)
and [2.3.1](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.1-guard-and-registrations/SUBTASK.md)
retain these gates. Moving structs alone cannot qualify abandonment.

## Packet recipient and physical placement remain separate

ReplacementFence sends custody before activation. Close/drain the receiver at
shutdown extraction/drop, where the race exists; close-before-try_recv solely in
activate_successor is insufficient. Keep the received custody armed through
fallible workspace validation and source adoption. Sources and WorkspaceCustodyOwner
currently live on B, so the channel constructor must transfer those actual fields.
An unsent successor's pending abort is not retain_successor's successful replacement
evidence; retain the abort obligation through refusal without issuing that fact.

Normalize the complete retained payload, including nested accepted
ReplacementCustody and buffered PreparedSuccessor receivers. Removing only the
top sink leaves inbox -> payload -> nested armed envelope -> inbox cycles.
The recipient belongs in the actor layer, not generic SessionRegistryInner.
An actor-run-owned Retained(full payload) inbox is a possible small first consumer,
but its constructor must also name who retains/transfers debt when the last forest
owner shuts down or drops. Weak startup-owner disappearance is unresolved custody,
not successful disposal. Preserve startup aliases' shared admitted/once-only state.
No new startup weakening is needed if the selected graph has no back-edge.

A no-drain close_realm helper is not enough beneath source_issuance.write().
Continuation observers are callbacks, and removing parked entries can drop
arbitrary resource owners. Extract events and retired owners under the mutation
locks, then drop/notify outside them before confirming the receipt. Also inspect
live native realm handles: RootCustody can retain a handle and provenance without
a lexical lease. Zero lexical shares, source claims and parked frames do not prove
that closing the realm can release those handles. Placement therefore remains held.

## Released next: one actor registry owner

Release the bounded consolidation in [2.3.2](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md):
replace ActorMachineRegistry's alias with an actor-owned object containing the
private generic SessionRegistry and existing child membership/pending-teardown
state. Delete ResidentMachineAccess's duplicate fields, fresh allocation and
special map-copy discipline. Preserve sharing's source/factory/bootstrap/image
roles. No Deref or raw-Arc rewrapping may recreate multiple actor owners.

Use the existing provisioning, startup discard, pending worker and checkout-return
consumers. Do not add runtime-inner actor queues, a ticket API, a new scheduler,
source ledger or removal predicate. Compose against the reviewed OwnedCheckout
candidate and the joined HOST sum without restoring split receipts. The actual
fresh-wrapper and reconstructed HOST/parked cleanup histories must fail under the
old map ownership, preserve held custody and show one existing teardown worker.

This changes visibility and scheduling: a fresh wrapper can now see teardown
already admitted by another access. It does not qualify the existing incomplete
source-uncertainty removal predicate. That policy remains a separately held
replacement; do not hide it with old-wrapper-only behavior or claim final removal
safety from this parcel.

## Next Argon questions

- Trace one complete ordinary terminal-discard consumer, including the second
  declaration checkout after InvocationWork closes. Which issued authority reaches
  it, and which result ends the cell without Committed/after_tool or trailing work?
- Specify the normalized actor-owned Retained packet constructor and its last
  run-owner transfer. Include buffered/accepted replacement custody, fallible
  adoption and unsent successor abort. Can that bounded handoff ship independently
  of physical placement retirement?
- Challenge the released registry consolidation's actual cross-wrapper consumer
  and deletion gate. Keep final source-aware removal a separate claim.

The [runtime matrix](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
owns discriminating histories. Current execution and join status remain in the
[checkpoint](../../wave-1-checkpoint.md); no plan percentage predicts delivery.
