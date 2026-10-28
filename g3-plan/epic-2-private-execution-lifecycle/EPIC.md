# Epic 2 — Private execution lifecycle and terminal cleanup

Status: partial implementation joined; remaining lifecycle design under review.
Current source: `35079040ef`; exact joins and executed evidence are in the
[live checkpoint](../wave-1-checkpoint.md). This epic is not accepted as a whole.
Parent: [overall plan](../README.md).

Checkpoint A/B custody, bounded HOST cleanup, continuation successor custody,
superseded completion accounting and inspection compiler residency have joined.
The remaining work is governed by the [current paired review disposition](../reviews/astra/runtime-contract-revision-350790.md):

| Boundary | Dispatch state | Owner |
|---|---|---|
| Finite cell compiler work versus retained facts | Bounded C1 candidate `fd6eafec2e` independently accepted; joined checks pending | 2.2.1 |
| Activation renderer residency | Separate follow-up; first concrete carrier/consumer review required | 2.2.1 |
| Shared execution lifecycle and affine abandonment | Design hold on issuer, task-loss transfer and source settlement | 2.2 / 2.3.1 |
| Autonomous drain/wakeup | Design hold on canonical epoch owner, no-lost-wake protocol and failure retention | 2.3.2 |
| Dedicated-session removal | Not qualified by compiler pins or checkpoint release; uncertainty count and final drain proof remain | 2.3.2 |

These holds do not pause independent accepted work. Source anchors in older
sections describe the planning revision; use named symbols at the assigned base.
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
interval without losing invocation/checkpoint cleanup ownership. None (not
privately admitted), Active, CleanupOnly and Settled describe the intended
ownership distinctions; the exact representation remains under review.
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

ActorSessionContext may retain immutable descriptive public placement. A derived
private context is usable only with current Active authority. No cleanup operation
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

