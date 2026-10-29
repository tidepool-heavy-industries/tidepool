# Epic 2 — Reliable cells and minimal execution closure

Status: fused start, failure facts, abort/cancellation, bounded notebook closure
and replacement deletion are integrated. Their bounded checks do not establish
hosted core acceptance. Reopen implementation only for a concrete delivery
failure under the [delivery gates](../execution-waves.md). Parent: [core scope](../README.md).
Exact source and evidence: [live checkpoint](../wave-1-checkpoint.md).

## Active owners

| Task | Responsibility and gate |
|---|---|
| [2.1 Runtime authority](task-2.1-runtime-checked-return/TASK.md) | Preserve exact checked return, source and child/callback ownership used by the core; repair reachable failures through their real issuers |
| [2.2 Actor execution](task-2.2-actor-execution-authority/TASK.md) | Preserve joined fused start, failure facts/cause and bounded closure; qualify actual hosted consumers and the remaining standing-tool reporting path |
| [2.3 Cleanup and deletion](task-2.3-autonomous-drop-cleanup/TASK.md) | Preserve integrated deletion, normal reporting and physical abort; prove surviving helper, reload, callback and cleanup behavior |

The production default remains shared-machine mode. Dedicated capability comparison
is deferred and no mode removal is authorized. Handler failure retires the affected
actor; ordinary settled notebook errors/cancellation permit another cell. Native
integrity failure forbids further use of that machine and requires explicit restart
of the same durable run without uncertain effect replay.

## Structural objective

Delete split checked starts, lossy terminal projections, unused root wrappers,
stateful replacement handoffs and paused record-handler repair. Preserve bounded
source reload, equal-surface AgentSpec ReplaceSpec and the existing helpers/typed
request lifecycle. Do not replace deleted actor replacement with another hidden
handoff/replay path.

The integrated closure contract is deliberately small: InvocationWork owns enrolled
work; an affine task obligation covers zero-hole loss; runtime private enrollment
occurs inside checkout; close before retiring exact pending HOST custody. The
original PublicationDecision remains the only commit arbiter. Publication does
not discharge unrelated cleanup. A failed cell keeps its new bindings unpublished
and preserves prior public state. Independently committed callback/display
publications retain their backing, including before later failure in the same cell;
completed private-binding receipts do not imply cell-binding publication.

No new generic lifecycle state machine, orphan queue or retry scheduler is released.
The [Task 2.2 interface contract](task-2.2-actor-execution-authority/TASK.md) remains mandatory for any broader migration.
Eager completed-value/per-write reclamation and transparent notebook recovery are
deferred. Existing source/callback/compiler/machine lifetime distinctions remain.

## Acceptance

Use [the core matrix](../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
through the actual production owners on one SHA, including next-cell progress
after settled failure, task loss, late enrollment, exact parked refusal and
native-fault restart. Accepted component evidence does not accept this epic.
The checkpoint retains prior compiler/runtime acceptance without making the entire
historical G3 program a prerequisite for the core.
