# Epic 2 — Reliable cells and minimal execution closure

Status: bounded foundations joined; core implementation resumed. Notebook-only
closure is released after joint source audit, with first-interface review required
before broad migration and acceptance still unproven. Parent: [core scope](../README.md).
Exact source and evidence: [live checkpoint](../wave-1-checkpoint.md).

## Active owners

| Task | Responsibility and gate |
|---|---|
| [2.1 Runtime authority](task-2.1-runtime-checked-return/TASK.md) | Preserve exact checked return, source and child/callback ownership used by the core; repair reachable failures through their real issuers |
| [2.2 Actor execution](task-2.2-actor-execution-authority/TASK.md) | Released fused start, cancellation evidence and bounded notebook closure on existing InvocationWork and PublicationDecision |
| [2.3 Cleanup and deletion](task-2.3-autonomous-drop-cleanup/TASK.md) | Released stateful replacement deletion, unused root helpers and typed normal shutdown; exact pending HOST/parked closure only after the lifecycle graph is reviewed |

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

The remaining closure direction is deliberately small: InvocationWork owns enrolled
work; an affine task obligation covers zero-hole loss; runtime private enrollment
occurs inside checkout; close before retiring exact pending HOST custody. The
original PublicationDecision remains the only commit arbiter. Publication does
not discharge unrelated cleanup, and failed suffix cleanup must preserve published
callback/display backing.

No new generic lifecycle state machine, orphan queue or retry scheduler is released.
The [Task 2.2 first-interface gate](task-2.2-actor-execution-authority/TASK.md) remains mandatory before broad migration.
Eager completed-value/per-write reclamation and transparent notebook recovery are
deferred. Existing source/callback/compiler/machine lifetime distinctions remain.

## Acceptance

Use [the core matrix](../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
through the actual production owners on one SHA, including next-cell progress
after settled failure, task loss, late enrollment, exact parked refusal and
native-fault restart. Accepted component evidence does not accept this epic.
The checkpoint retains prior compiler/runtime acceptance without making the entire
historical G3 program a prerequisite for the core.
