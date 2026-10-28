# Bounded runtime contract review at 4f17abf252

Source: `4f17abf2529736fdeac5af15807f4f031c93a8f4` (production `35079040ef`).
Reviewed [Argon's three-lane revision](/home/inanna/.gemini/antigravity-cli/brain/9bc29193-195c-4f0d-9905-dc913b8a6eb4/argon_review_4f17abf252.md)
with three Astra-high peers and direct coordinator source checks:
[disposal](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-4f17-disposal.md),
[scheduler](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-4f17-scheduler.md),
[shutdown](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-4f17-shutdown.md).
This advances the [previous adjudication](runtime-release-adjudication-fcefec.md).
The [current replacement contract](runtime-replacement-contract-c2.md) supersedes
its open design directions. This is source review, not lifecycle execution evidence.

## Accepted directions and one released repair

Accept the direction of borrowed disposal in a take-and-restore claim, distinct
checkout/resource waiting states with explicit wakes, and separating retained-
handler root release from placement retirement. Their surrounding ownership and
receipt contracts are not yet complete.

Release one independent source repair: `SessionRegistry::restore_suspended`
(`registry.rs:601–620`) drops a stale machine while holding `slots.lock()`.
Move that destructor outside the lock, preserving its API, epoch checks and wakes.
Root and the scheduler peer verified the source. The completed parcel changed
only `session/registry.rs` and its unit controls.
The [2.3.2 parcel contract](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md#released-independent-registry-repair)
requires baseline exposure, removed/replaced/normal controls, independent review
and joined validation. It joined at `1d0dbb1683`; all 45 registry controls passed.

Shared lifecycle, scheduler, shutdown-owner migration and dedicated removal
remain held. C1 is separately joined and accepted at `bdc05191fc`.

## Lane 1: preserve authority as well as heap custody

Table 1A rows 1/2/7/8 prescribe RetireSourceAdmission during ordinary disposal,
including uncertain work and retained callbacks. The actual operation
(`admission.rs:5436–5472`) removes the canonical lexical record and clears uncertain
targets/originals. A surviving heap frame cannot supply callback compiler admission.
Use the reviewed held-source contract; callback custody and compiler uncertainty
may coexist. Keep display commitment in existing ActorDisplays, without a new
actor-display-specific witness authorizing runtime cleanup.

Cancellation/unknown END also cannot bypass the checked-prefix abortion predicate:
Running/Parked/Capturing work requires its actual owner settlement. Mutable
frozen-intent storage is a candidate for terminal extraction only; preserve the
same frozen selection on eligible retry and account for other Arc aliases. Taking
one stored Arc does not establish lease release. Bind extraction to actual private
state and PublicationDecision, not an invented `mark_private_execution_published`.

The borrowed claim must retain debt and partial-effect evidence on unwind.
`with_host_machine` retires the native machine on panic; row 9 cannot automatically
retry mutation there. Progress flags do not prove interrupted native effects.
Keep one affine guard through actual task/completion envelopes; Table 1B's separate
step/finalization guards do not prove coverage between those futures.

## Lane 2: canonical ownership and non-reentrant removal

ResidentMachineAccess::new constructs fresh maps for the same machine registry
(`resident_workbench.rs:5254–5271`). Its sharing method only preserves descendants
of that wrapper. A new per-wrapper scheduler map is not the canonical anchor.
Preserve entry epoch plus runtime issuer identity; Unknown/replaced/retired cannot
discharge a capability.

Table 2C holds source_issuance.write across a reentrant path:

```text
outstanding_custody -> settle_dropped_custody -> reap_admission_leases
  -> release_lexical_scope_resources -> with_source_transition -> write()
```

A lexical release queued between first drain and issuer acquisition reaches it.
seal_session also acquires that lock. Define the final check/drain/fence in a
non-reentrant owning operation, retaining the no-new-issuer proof. C1's work
carriers do not qualify renderer or removal. Dropping the machine before notifying
teardown establishes destruction order, not confirmation of detached native work.
After Checkout::into_parts, the blocking receipt owner handles panic and return;
Checkout::drop cannot settle the detached machine.

## Lane 3: receipts across every delivery cut

Release RetainedHandler's real roots before awaiting placement retirement, while
a surviving owner retains the pending placement and tail. Pop only on confirmed
settlement, not Err/timeout/uncertain return. A queue inside lost behavior alone
does not establish the surviving owner.

Workspace rollback is not an established repair: host transfer commits the
binding-owner transition and takes its old lease (`host/src/actor_host.rs:357–395`).
`replacement.rs:169–181` deliberately preserves custody when an error may follow
committed ingress closure. Retain that receipt; reordering/rollback needs a separate
transactional proof.

Two missing handoffs need explicit ownership:

- Receiver observes Empty, sender succeeds, receiver is destroyed. Settle producer
  admission before draining; one try_recv does not own a later accepted payload.
- Completion send succeeds, then mailbox destruction drops the accepted envelope
  before application. SendErr recovery and an is_closing check are insufficient.
  Carry the claim through envelope destruction with the existing abnormal owner.

Keep shutdown claims from pointing back through workspace to the same exit, while
preserving RetainedActorExit's compiler registrations and unconfirmed process
custody. Terminal identity precedes workspace projection; host retirement delivery
must also work for Unconfirmed cleanup. The proposed generic coordinator/registry
and several cited behavior fields are not current owners. Label new APIs as
proposals and map actual payloads before choosing abstractions.

## Next bounded evidence

1. Disposal: amend unsafe source-retirement rows; provide current-owner frozen-
   retry/cancellation and HOST-backed callback histories with mixed uncertainty.
   Define terminal custody extraction and fault retention without another guard
   or display-specific runtime authority.
2. Scheduler: name the canonical shared allocation and one non-reentrant final-cut
   interface. Retain capabilities after entry loss. The isolated destructor repair
   is not scheduler qualification.
3. Shutdown: specify the surviving pending-placement owner and accepted-envelope
   Drop handoff. Cover receiver Empty/send races and receipt/refusal outcomes
   without inventing workspace rollback.

These conditions are in the owning tasks and 3.2 acceptance histories. Release
each first consumer after its concrete authority and failure paths pass review;
no whole-system state table or confidence estimate substitutes for that evidence.
