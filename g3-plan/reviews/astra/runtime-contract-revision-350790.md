# Runtime contract revision for paired review

Review base: integration `35079040ef` (documentation base `d7c67a4f61`).
The owning Epic/Task/Subtask files are the proposed contract for the next Argon
review. This note records decisions and remaining questions; the
[live checkpoint](../../wave-1-checkpoint.md) remains the implementation/evidence ledger.
No lifecycle or scheduler implementation is released by approval of prose alone.
The [fcefec3b60 release adjudication](runtime-release-adjudication-fcefec.md)
records the response to Argon's four answers and the remaining bounded gates.

## Disposition

| Boundary | Decision | Owning contract |
|---|---|---|
| Finite cell compiler work (C1) | Joined and independently accepted at `bdc05191fc`; see live checkpoint for executed evidence | [2.2.1](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/subtask-2.2.1-cleanup-access-authority/SUBTASK.md#released-c1-repair-finite-work-retained-facts) |
| Activation preview/renderer (original C2) | Separate finite-carrier follow-up; not replaced by removal accounting | [2.2.1 follow-ups](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/subtask-2.2.1-cleanup-access-authority/SUBTASK.md#separate-follow-ups) |
| Private abandonment | Direction agreed, capability and settlement algorithm held | [2.2 release gate](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md#release-gate-for-the-shared-lifecycle) |
| Affine task-loss trigger | Required; exact transfer stays outside shared resource Arcs | [2.3.1](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.1-guard-and-registrations/SUBTASK.md) |
| Canonical wake/drain and behavior loss | Requirements agreed; worker/retained-debt contract held | [2.3.2 scheduler](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md#required-scheduler-contract-before-implementation) |
| Dedicated-session removal | Separate count, release-order and final-zero proof required | [2.3.2 removal](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md#dedicated-session-removal-gate) |

The C1 implementation uses `ResidentSessionResidency`, `ResidentSessionWork<T>`,
`PrivatePreparationWork` and `CellAdmissionWork`. Pending Prepared/Settled work
owns residency through END and installation; the started prefix retains factual
source/cancellation and existing value custody. It does not introduce
`SessionResidencyToken`, `SettledCellPrefix` or `completed_prefixes`. The exact
worker diff and evidence are retained under
[/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/host-operation-residency/](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/host-operation-residency/).

## Source corrections that constrain the next design

These were checked directly at the review base, including the revised Argon
proposal. Treat new APIs as proposals rather than citations to existing source.

- `PublicationPhase` is Running, CancellationRequested,
  CommitClaimed with cancellation_pending, Published, or Terminated.
  There is no publication Open phase or PublicationClaim Drop/ReleaseOnDrop
  reset. `terminate()` returns false for an already-Terminated decision too.
  Claim loss retains an unresolved outcome; it does not authorize retirement.
- `RuntimeScopeDisposal` validates the current stamp under the source-transition
  lock. The lexical reaper matches the release event's stored epoch and requires
  the lexical lease to be gone, preserving held source admission. A cross-epoch
  abandonment right with live holders needs its own issuer/settlement proof.
- `settle_dropped_custody` requeues refused private HOST writes. Therefore,
  pending_hosts after draining is not a count of live external holders. The
  retained write can still own the admission. The proposed weak abandonment
  handle plus unconditional Deferred-on-pending does not resolve that case.
- `source_admission.is_idle()`, private Published/Abandoned phases and
  `checked.mark_aborted()` are not existing APIs at this base. Define actual
  source/native work cutoff and settlement rather than assuming such a predicate.
- OwnedExecution is constructed before private admission. Its affine guard can
  exist from birth and enroll the later issued private obligation in checkout.
  Moving that guard into shared ExecutionResourceOwners during finalization
  would reintroduce a last-Arc trigger.
- `with_host_machine` already moves machine and receipt into the blocking task
  and settles there when the async waiter is cancelled. Preserve that owner when
  adding drain/recheck work. Current registry methods are
  `machines.settle_suspended` / `machines.settle_retire`; added drain/inspection
  panics need coverage without a second receipt or faulted-machine mutation.
- The proposed lost-behavior field inventory does not match this source.
  `provider_attachment` and `pending_requests` are not fields on the current
  ResidentKernelBehavior. Trace actual shutdown hook, accepted settlement,
  suspended cast, retained replacements, startup/placement and source custody.
  A generic cleanup hook is not accepted until those affine claims are accounted for.
- `ResidentSession::outstanding_custody` currently drains once and omits uncertain
  source originals/targets. Removal proceeds through the owning workbench's
  deferred teardown and registry settlement; there is no
  `remove_dedicated_after_cleanup` at this base.

## Astra-high paired review amendments

Three independent Astra-high peers reviewed the frozen 19-document draft and
actual source. Their reports are retained under
[plan-pair-review](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/):
[abandonment](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/abandonment.md),
[scheduling](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/scheduler.md),
and [delivery](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/delivery.md).
The amended owning tasks incorporate these source-backed distinctions:

- Display publication is per operation. ActorDisplays and CallbackExecution
  already retain confirmed or uncertain callbacks before terminal cell publication.
  A later cell failure cannot roll that commitment back. The existing direct
  expansion fixture proves lexical lifetime, not the full registry publication
  handoff; the latter remains an acceptance history.
- Existing InvocationWork compiler registration encloses private installation and
  issuance. Reuse its close/admission fence and enroll cleanup before transaction
  settlement; do not add a pending-operation registry or confuse machine residency
  with actor terminal enrollment.
- CustodyCleanup's single notifier and PendingChildTeardown's worker must migrate
  together into canonical coordination. Both admission-release Drop producers
  need the actual wake route. The current abnormal-retirement hook is the first
  extension point; later-installed affine claims and cancellation after taking a
  shutdown claim require explicit retained ownership.
- Active task headers now distinguish joined mechanisms from remaining migrations.
  The existing checker, workflow registration and qualification cleanup/roster
  machinery are preservation/verification obligations, not new implementation
  assignments. No checker rule or qualification criterion changes in this round.

## Questions for review of this tree

1. Does Task 2.2's capability gate distinguish real queued HOST debt from live
   holders and transferred callback custody, while preserving source uncertainty?
   Provide one concrete issuer-to-receipt design if proposing release.
2. Does 2.3.1 retain the affine trigger across the actual task/finalization/mailbox
   structures, including enrollment after task creation and loss after publication?
3. Can 2.3.2's complete worker protocol cover enqueue/recheck/settlement, blocked
   holders and entry replacement while retaining terminal debt outside a removed
   entry? Unknown plus a log cannot replace custody. Identify the retained owner.
4. Does the proposed lost-behavior handoff reuse actual shutdown owners without
   duplicate release or a new strong cycle? Identify each exclusive claim.

Review the [3.2 acceptance additions](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md#current-ownership-boundary-acceptance-additions)
alongside those answers. The retained display callback, stale-epoch HOST debt,
zero-hole task loss, uncertain END, commit-in-flight, post-publication loss and
cancelled async waiter are discriminating histories, not optional robustness tests.
Full matrices, deletion checks and frozen hosted qualification remain separate.
