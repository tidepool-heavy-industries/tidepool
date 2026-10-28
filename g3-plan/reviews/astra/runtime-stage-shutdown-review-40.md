# Stage and shutdown ownership: review of Argon 40a529aa58

Reviewed plan `40a529aa582d7723d8d961f9ac7fa3371738218b` and
[Argon's specification](/home/inanna/.gemini/antigravity-cli/brain/9bc29193-195c-4f0d-9905-dc913b8a6eb4/argon_review_40a529aa58.md).
Runtime/actor source still matches `fe31f3cd6fe3b53405009120ab18dfd65b4e85bf`;
the subsequent `34b0eb17b3` join changes only DisplayState and its tests.
The [bounded releases](runtime-interface-review-96a53.md) remain active.
This review narrows the remaining interfaces; it does not release a new lifecycle,
placement or removal implementation.

Four Astra peers checked owning source: [stage](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-40-stage.md),
[placement/storage](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-40-scheduler.md),
[shutdown](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-40-shutdown.md),
and [replacement challenge](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-40-release.md).
The coordinator directly read capture settlement, pending-write retirement,
admission/cleanup ownership, serial transport and retained terminal storage.
These are source conclusions; proposed histories are not executed evidence.

## Accepted semantics, smaller owners

CleanupOnly rejects new work while the exact already-issued checked owner may
discard captures or settle failure once. Pending mounts and completed values have
different settlement operations; neither loses its accounting before success.
Confirmed per-write progress survives a later refusal. Callback RootCustody keeps
real native dependencies through installed-program root blocks; actual HOST-backed
display publication, suffix loss, collection and expansion remain the acceptance
history for the proposed retirement.

Ordinary completion invocation errors can leave B live. Stale Rejoined custody
belongs to its own B, never the current actor's shared state. Prefer an armed
owned predecessor/staged payload traveling in the existing Box<B>. That box
already moves through serial work, completion delivery and actor state. A second
Arc<Mutex> plus generic turn guard needs a consumer that the existing ownership
cannot serve. The missing transfers are extraction before shutdown's first await
and ReplacementCustody's local/channel/failed-send handoff. Carry the same armed
payload through those cuts and name a surviving recipient for dispatch refusal.
Separate the armed sender's delivery access from the payload stored by that
recipient: recipient -> payload -> Arc<recipient> would create another cycle.

## Three stage interfaces still required

1. **Issued settlement, including its real prechecks.** settle_captured validates
   current lexical/source issuer authority before its proposed terminal branch.
   Changing ensure_open alone does not permit recorded-owner settlement after
   epoch change. The declaration entry is adopt_checked_declaration, not the
   proposed complete_checked_declaration_with_world name. Preserve immutable
   ticket/reservation/owner checks, and separate terminal discard from forward
   admission throughout both real entrypoints and their consumers. Existing
   ticket Drop already has once-only failure fallbacks; do not claim every
   current refusal strands Active.
2. **One acyclic write claim.** A PendingHostValueWrite owns PrivateHostMount,
   whose execution field strongly owns PrivateExecutionAdmission. Putting the
   whole write inside admission.stage creates admission -> stage -> write ->
   admission. Keep unresolved claimed writes once in the external affine
   attempt/fault payload, or explicitly migrate their exact identity/backing.
   Restore cleanup-only state and claim custody coherently. Pending minus claimed
   ids does not prove a live external holder: an existing drain batch or concurrent
   release can own the write. Cleanup needs recorded-owner authorization under the
   source transition, not the ordinary Open/current-epoch admission helper or a
   read-lock acquisition beneath its writer.
3. **Full payload after fault and actor loss.** RetainedActorExit currently retains
   compiler registrations and cleanup observations, not InvocationWork. A slot
   changed to Settled(Faulted(summary)) does not retain its obligation. Neither does
   a session-local fault queue once the machine and external custody disappear.
   One admitted survivor must own the full stage, unresolved writes and partial
   receipts in every state. It replaces the proposed second fault queue; it must
   not depend on a cycle through CustodyCleanup. Native mutation borrows that
   claim, and terminal handoff accounts for outer checkout settlement before
   disarming it. Do not retry the faulted machine.

These contracts belong in [Task 2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md)
and [2.3.1](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.1-guard-and-registrations/SUBTASK.md).
A payload-only helper retaining the old terminal owners is not a useful release.

## Shutdown and placement corrections

The bounded payload holds complete RetainedHandler and boot/replacement objects,
their startup/placement obligations and the outstanding replacement transfer.
Preserve the actual boot discriminator: every Some(boot), including Workbench,
currently selects whole-placement retirement, as does independent spawn. Taking
boot first must not turn these into realm-only cleanup. Current actor/cast roots
remain outside this bounded ownership migration.

Moving the shutdown recipient off the machine registry can remove the proposed
startup-lease cycle. It does not justify restoring a bare registry alias and
copying child_sessions/pending_child_teardown into another owner. Preserve the
selected canonical coordination direction. Prove the actual retained graph first;
keep the existing startup owner if the chosen recipient has no back edge. Where
needed, narrow disposal to its exact registration while retaining shared admission,
disarm and refusal semantics. A complete future service is not a prerequisite for
an otherwise acyclic bounded payload handoff.

Placement deferral preserves scopes, bindings and source gates. A retained callback
may legitimately acquire fresh source claims later; a shared/inherited gate is not
placement-local authority, and a root fence does not cover independent descendant
gates. Cutoff therefore requires its actual source-owner authority, not merely a
nonzero debt observation.

The eligible transition must also avoid writer reentry: ResidentSession::close_realm
drains custody and can reacquire the source writer through lexical reaping. Use one
owning mutation boundary with the required parked-hole reconciliation. Its receipt
covers the enrolled incarnation's realm and lexical responsibility plus retained
debt; scope counts or absence alone do not prove disposal. Keep unrelated realms,
ROOT/dead scope, repeat settlement, replacement and partial effects distinct.
The existing reaper checks its event scope's canonical lease; it is not already a
whole-subtree eligibility proof.

The owning [2.3.2 contract](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md)
separates the bounded payload handoff from still-held placement/removal semantics.

## Next paired work and release decision

The three endorsed small parcels are already dispatched; OwnedCheckout is also
under exact-candidate review. Finish their required execution and joined checks
while resolving only these remaining questions:

- Show the stage claim's actual issuer, all-state retained field and recipient,
  with exact old-record terminal authorization and no pending-write back edge.
- Challenge the existing-Box shutdown design at pre-await extraction, replacement
  channel transfer and completion-future loss. Identify any real cut requiring
  shared state before adding a generic turn protocol. Cancellation of a borrowed
  completion future does not itself destroy B; establish whether the actual event
  loop drops state or retains B with its still-armed payload.
- Define the smallest placement owner operation/receipt without implicit gate
  revocation, recursive drains or a second child registry.

Once concrete, the external stage claim and owned predecessor/staged payload are
the next candidate implementation parcels. They are not released by concurrence
on names or by the passing cleanup suites. The [runtime matrix](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
owns their discriminating histories and the existing deletion contracts remain.
A bounded payload foundation may issue Retained(full obligation) through its real
recipient before full placement disposal is implemented. That can establish owning
transfer and delete competing takes; it cannot report Confirmed cleanup or replace
the held physical-retirement gate. Do not make the entire future scheduler a
dependency of this smaller, explicitly limited result.
