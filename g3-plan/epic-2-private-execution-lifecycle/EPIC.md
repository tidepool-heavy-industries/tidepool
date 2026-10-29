# Epic 2 — Private execution lifecycle and terminal cleanup

Status: partial implementation joined; HOST custody and common source-action joined;
owned-checkout, actor registry consolidation and bounded realm reconciliation released.
Remaining lifecycle first-consumer contracts stay under review.
Exact source checkpoints and executed evidence are in the
[live checkpoint](../wave-1-checkpoint.md). This epic is not accepted as a whole.
Parent: [overall plan](../README.md).

Checkpoint A/B custody, bounded HOST cleanup, continuation successor custody,
superseded completion accounting and inspection compiler residency have joined.
The remaining work is governed by the [stage/shutdown review](../reviews/astra/runtime-stage-shutdown-review-0a26.md)
and the [earlier bounded releases](../reviews/astra/runtime-interface-review-96a53.md):

| Boundary | Dispatch state | Owner |
|---|---|---|
| Finite cell compiler work versus retained facts | Joined and independently accepted at `bdc05191fc`: five targets compiled; 11 cases, including 25 operation histories, passed | 2.2.1 |
| Activation renderer residency | Separate follow-up; first concrete carrier/consumer review required | 2.2.1 |
| Shared execution lifecycle and affine abandonment | Design hold on issuer, task-loss transfer and source settlement | 2.2 / 2.3.1 |
| One actor registry owner | Bounded consolidation released: remove per-access child maps through existing consumers; source-aware removal remains separate | 2.3.2 |
| Realm metadata reconciliation | Bounded repair released: reconcile removed frames before external callbacks; preserve event/drop order | 2.3.2 |
| Autonomous drain/wakeup | Design hold on canonical epoch owner, no-lost-wake protocol and failure retention | 2.3.2 |
| Dedicated-session removal | Not qualified by compiler pins or checkpoint release; source-action ownership and queue-to-close proof remain | 2.3.2 |

These holds do not pause independent accepted work. Source anchors in older
sections describe the planning revision; use named symbols at the assigned base.

## Architectural replacement objective

Replace systems that infer ownership from control flow, shared references and
parallel state. Each foundation must remove an existing decision route through
one real production consumer. A new guard, counter, queue or wrapper is justified
by the old mechanism it replaces and the invariant its constructor enforces.

| Bug-generating structure | Replacement target | Owning work |
|---|---|---|
| Shared private admission permanently owns mutable staging; phase, frozen slot and write inventory must agree procedurally | Shared identity/validation plus one phase-owned, detachable staging payload and exact terminal settlement | 2.2 |
| Cell cleanup follows holes while private ownership is copied into several task/workbench views | One affine task/completion obligation over the existing execution lifecycle; runtime enrollment before handoff | 2.3.1 with 2.2 |
| Machine and receipt split across blocking control flow; cleanup state allocated by access wrappers | Owned detached checkout, then canonical per-incarnation coordination using existing runtime inventories | 2.3.2 |
| Source lease claims and compiler transactions collect/settle the same graph independently | One admitted-action owner with exact participating issuers; no mirrored active/uncertain counter pair | 2.3.2 source/removal boundary |
| Normal shutdown walks affine fields across awaits; abnormal loss uses separate consumption paths | One armed owned payload traveling with the existing behavior box and its explicit shutdown/replacement transfers | 2.3.2 |

Keep PublicationDecision, BindingTable, source gates, InvocationWork registrations,
ActorDisplays and registry FIFO admission as their current mechanism owners.
Consolidation does not merge callback, checkpoint, compiler or session lifetimes.
Immutable data is not automatically custody-free; trace transitive leases before
moving a value into retained facts.

Sequence the smallest coherent replacements: owned detached checkout with its
actual with_host_machine consumer; ordinary failing-cell staging and affine
handoff; resident shutdown through the same retained cleanup boundary. Canonical
coordination and source-action accounting must be concrete before their consumers
are released. Dedicated-session removal remains a separately qualified consumer.
No foundation is complete while its competing old route remains authoritative.

Every parcel review includes a before/after ownership graph, exact deleted
fields/APIs/fallbacks, retained lifetime distinctions and a production history that
fails under the old ownership. Compile migrated callers without legacy adapters;
independently inspect joined consumers for surviving bypasses. A small bug fix can
land independently, but does not count as completing its architectural replacement.

The [correctness enforcement extension](../reviews/astra/round-7-correctness-enforcement.md)
still requires per-operation commitment/refusal laws and identity-level obligation
checks in Task 3.2.1. No broad syntax ban or new shadow resource registry is implied.

## Contract and source boundary

The private execution owns the selected active item's return capability. The
actor execution owns one lifecycle allocation and its cleanup obligations.
A nested frame borrows item identity; it does not acquire a second completion.
Retirement permits the selected already-prepared return and revokes fresh work.

| Source at c07fc9f467 | Boundary |
|---|---|
| runtime session/admission.rs:2945–2950, 3054–3217, 3410–3452, 5178–5330 | Return owner, affine completion, capture and superseded settlement |
| runtime session/source_admission.rs:881–896 | Source retirement issuer |
| runtime session/resident.rs:9966–10050 and abort/reconcile paths | Hole validation/resume and lease reap |
| actor resident_actor/owned_workbench.rs:196–230, 401–430, 676–715, 1168–1174, 2491–2580 | Shared resources, owned task and finalization |
| actor resident_workbench.rs:5506–5664, 12380–12405, 13273–13330, 13740–13775, 15437–15515 | Parked guard, return presentation and machine access |
| actor resident_actor.rs:11596–11638, 12039–12054 | After-tool and checkpoint finalization |

Runtime paths are under tidepool/runtime/src; actor paths under exomonad/actor/src.
Read-only contracts: source/admission issuer identities, lexical leases, publication
decision, actor/session epoch, existing registry and compiler owner cleanup,
workbench retry journal and committed operation receipts.

## State and authority proposal

One shared ExecutionLifecycle allocation replaces independent private fields and
guard state. The lifecycle and affine guard exist from OwnedExecution birth,
before private admission. The reviewed state representation must express that
interval without losing invocation/checkpoint cleanup ownership. Active,
CleanupOnly and Settled describe whole-cell authority and obligation ownership.
Private enrollment is orthogonal: a cell already owns cleanup before private
admission. Express that relationship once; the exact representation remains under
review rather than adding a competing None/Active classifier.
This shared direction does not yet release its abandonment/disposal interface.
The existing `PublicationDecision` remains the sole commit/cancellation owner;
the lifecycle must refer to that same allocation. Publication state does not
establish compiler END, native cleanup or durability confirmation.

- Active binds exact execution identity; any private scope/stamp comes from the
  later genuine runtime issuance, never from descriptive context.
  The selected active item can hold a sealed return grant while source A is
  retired; this does not reopen any source admission.
- CleanupOnly contains exact session/epoch and remaining owned obligations.
  It cannot run authored code, compile, mount values or invoke after_tool.
- A terminal response and completed cleanup are separate facts. Settled requires
  discharge or receipted transfer of remaining obligations to a retained owner;
  unconfirmed observation alone cannot remove cleanup custody.

Active -> CleanupOnly occurs before physical private retirement. Drained
continuations and retired scopes are recorded so late cancellation retries only
pending obligations. CleanupOnly -> Settled happens only when the terminal result
and cleanup outcome have been recorded by the owning finalizer, with remaining
responsibility discharged or explicitly transferred. Registry/session loss stays
unconfirmed under a retained owner.

ActorSessionContext may retain immutable descriptive public placement. A cell-owned
derived private context is usable only with current Active authority. Independently
transferred registry callbacks retain their existing source/snapshot authority.
No cleanup operation
uses public_scope as replacement execution authority: `ResidentSession::with_cleanup_owner`
authenticates the stored `OwnerStamp` and each owned resource without calling
`set_actor_execution`. A session stamp alone cannot retire another execution's
scope/hole. `restore_lexical_scope` is absent at this base; any WIP public-scope
execution fallback must not be introduced. The cleanup operation distinguishes
ordinary abandonment from proof-validated supersession and accounts for unwind.

## Tasks and shared interface sequence

- [2.1](task-2.1-runtime-checked-return/TASK.md): private active-item capture,
  atomic retirement grant, ordinary resume.
- [2.2](task-2.2-actor-execution-authority/TASK.md): one actor authority,
  orthogonal outcomes and cleanup-only access.
- [2.3](task-2.3-autonomous-drop-cleanup/TASK.md): affine task guard over that SAME
  lifecycle, autonomous cleanup even with zero parked holes.

Agree the lifecycle/guard contract between 2.2 and 2.3 before either writes a
replacement state record. 2.3 is not a second resource registry. Shared runtime
edits require explicit assignment. 3.2 designs the real dispatch/drop matrix
alongside these tasks and reviews their first consumer handoff.
Keep task loss affine at the task/completion handoff, even when admission facts
and execution resources have shared owners. A non-Clone field inside a shared
`Arc` does not implement that trigger. Preserve legitimate published callback,
checkpoint and child custody rather than retiring every resource at cell exit.
Accepted private HOST writes remain private publication progress and may be
reported as discarded writes; acceptance alone is not public ownership transfer.

## Deletion manifest and distinctions

Remove RuntimeCheckedReturnOwner.hole, leaf-hole owner discovery,
accept_retired_return's delayed sealing, resume_superseded_classified and
resume_superseded_value. Remove obsolete settle_superseded_fragment variants.
Replace OwnedExecution.private, independent resource private OnceLock and
independently usable workbench private-execution copies with the shared owner.
Delete ParkedHoleAbortGuard's separate lifecycle machine and the empty-scope
checkpoint workaround. Migrate meaningful tests; no cfg(test) compatibility route.

Preserve CheckedTurnCompletion's affine obligation and existing unconditional
fail()/capture-drop transition. Keep actual discarded writes separate from
unstarted tails, item errors and cleanup. Bare expression observations are not
authored bindings. Reload receipts remain committed even if publication is
rejected, a suffix fails, or cleanup is unconfirmed.

## Acceptance

Pass task-local production tests and [matrix 3.2](../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md).
Check direct/ScopeRun/Green; final return and suffix suspension; cancellation;
fake/cross-execution proof; writes versus unrun tail; checkpoint and after-tool;
drop before/after final resume and mailbox loss. Observe cleanup before an
unrelated checkout can reap leases. Review lock ordering and linearization,
task/guard transfer and shutdown failure in the joined candidate.

Independent review must show no surviving private-access bypass, double drain,
extra completion owner or hidden reopen of A/B execution authority. Component
passes do not authorize a hosted qualification claim.

