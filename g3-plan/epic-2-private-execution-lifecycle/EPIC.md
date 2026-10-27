# Epic 2 — Private execution lifecycle and terminal cleanup

Status: implementation Draft/paused; Wave-0 design accepted by Astra and
[Argon round 5](../reviews/argon/round-5-crosscheck.md). Proposed owner: Astra high;
task implementers: Sol high.
Parent: [overall plan](../README.md).
Accepted directions: cleanup-only access, item borrow, affine cell guard,
host-lease-before-private retirement and expression-observation filtering.
See [smaller parcel waves](../execution-waves.md),
[Astra round 5](../reviews/astra/round-5-handover.md), and
[Argon round 6](../reviews/argon/round-6-type-hygiene-and-anti-jank.md) (`ARGON-R6-03`). Guard release and terminal
row-transfer ordering are specified in 2.1. The corrected Green identity lifetime
(A5-03) and retry-preserving cleanup/post-drain protocol (A5-04) passed the
bounded Round-5 cross-check. Round 6 (`ARGON-R6-03`) replaces interior checkpoint
token splitting (`CheckpointToken` / `CheckpointId`), ambiguous `(ScopeId, Arc<RuntimeLexicalScopeLease>)`
and `(SessionId, ScopeId)` tuples (`CapturedCheckpointScope`, `CheckpointScopeObligation`),
the alternative retirement paths on `HostInputRetirement`
(`HostInputCustody::{Private, Public}`), bare boolean mode flags
(`ScopeSourceRetirement`, `CheckpointSettlement`, `PrivateHostMountWindow`), and
the redundant workbench/control optionality after removing the consuming duplicate
private view. Host acceptance still precedes disarming cleanup. The source-retired
host cleanup repair remains in 2.2/2.3;
R4-09 and speculative restart repairs stay out. Implementation remains paused.

The Round-6 refinements are corrected by [Astra's source review](../reviews/astra/round-6-type-contract-review.md).
The current tasks preserve actual payload/transition semantics and bound the
migration; [Argon round-6 cross-check](../reviews/argon/round-6-crosscheck.md)
accepts them. The [correctness enforcement extension](../reviews/astra/round-7-correctness-enforcement.md)
adds per-operation commitment/refusal laws and identity-level obligation checks
at intermediate handoffs, implemented in the existing owners and Task 3.2.1.
Broad tuple/conversion bans and invented source types are not gates.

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
guard state. PrivateExecutionAuthority has None (not privately admitted), Active,
CleanupOnly and Settled cases. These are ownership states, not four booleans.

- Active contains the admitted private scope and exact execution identity.
  The selected active item can hold a sealed return grant while source A is
  retired; this does not reopen any source admission.
- CleanupOnly contains exact session/epoch and remaining owned obligations.
  It cannot run authored code, compile, mount values or invoke after_tool.
- Settled contains the terminal cleanup outcome, including unconfirmed failure
  where applicable; absence of a handle is never proof of successful cleanup.

Active -> CleanupOnly occurs before physical private retirement. Drained
continuations and retired scopes are recorded so late cancellation retries only
pending obligations. CleanupOnly -> Settled happens only when the terminal result
and cleanup outcome have been recorded by the owning finalizer. Registry/session
loss remains explicit and unconfirmed.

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

