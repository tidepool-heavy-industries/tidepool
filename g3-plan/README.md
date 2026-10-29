# Reliable interactive Exomonad core

Status: implementation continues on a narrowed, approved scope. The bounded
notebook lifecycle includes its actual interactive-activation issuer; interface
review and execution acceptance remain required before broader migration. The [live checkpoint](wave-1-checkpoint.md) owns exact candidate,
executed and joined evidence; this file owns product scope. The owning tasks
release individual parcels. Historical reviews and dispatch files do not expand
that scope or override a current hold.

## Intended outcome

Deliver a small reliable interactive Exomonad/Persona core on the shared-machine
production default. A settled ordinary error or cancellation permits the next
cell. Helpers and typed requests can start, return and finish. Source reload and
equal-surface AgentSpec ReplaceSpec remain supported within their bounded existing
contracts. Displays and captured callbacks keep their actual backing through
publication and later suffix failure.

If the native machine becomes unsafe, stop using it and explicitly restart the
same durable run. Preserve committed evidence and uncertain outcomes; never replay
an uncertain effect to make recovery appear successful. This is explicit restart,
not transparent recovery of a live notebook.

## Approved simplification

Delete seamless stateful actor replacement: replaceActor / R.replace, its
predecessor/successor state handoff and paused record-handler repair. Handler
failure retires the affected actor. Delete obsolete routes and their authored
surface instead of leaving refusing compatibility wrappers. Keep bounded source
reload and equal-surface AgentSpec ReplaceSpec; the shared word “replace” is not a
reason to delete those separate consumers. The [cleanup task](epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/TASK.md)
owns the deletion and retained-custody boundaries.

Shared-machine mode remains the production default. A dedicated-mode capability
comparison is deferred; neither dedicated mode nor shared-machine support may be
removed as part of this scope decision.

## Work owners and release boundaries

| Owner | Current responsibility |
|---|---|
| [Epic 1](epic-1-compiler-inventory/EPIC.md) | Preserve joined compiler authority and evidence; broader inventory/performance work is deferred unless a reachable core defect requires a bounded repair |
| [Epic 2](epic-2-private-execution-lifecycle/EPIC.md) | Fused starts, terminal evidence, replacement deletion and bounded notebook execution closure |
| [Epic 3](epic-3-verification-and-qualification/EPIC.md) | Same-SHA core histories, scoped adversarial joined audit, existing frozen qualifier and a real bounded live Persona run |

Fused start, root-helper deletion, typed normal shutdown and realm reconciliation
have bounded joined evidence in the checkpoint. Physical-abort/cause, failure-facts,
stateful replacement deletion and lifecycle candidates remain pending their actual
execution/acceptance gates. The bootstrap Original-selection carrier under
[Task 1.1](epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md) is a
source-reviewed repair for the current real host qualification blocker; its
component and host evidence remain separate in the checkpoint.
Source review, compilation, executed controls and joined acceptance are separate.

## Bounded notebook execution closure

Extend the existing InvocationWork owner and original PublicationDecision. The
latter remains the sole publication/commit arbitration authority. A task owns an
affine zero-hole closure obligation; shared resource references do not decide when
that task is abandoned. Private enrollment happens inside the owning checkout,
and closure precedes retirement of the exact pending HOST obligations. Preserve
source, callback, compiler and machine backing according to their distinct owners.

[Task 2.2](epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md)
owns the bounded slot/enrollment/closure contract and its actual activation issuer.
The checkpoint records current WIP and remaining acceptance gates. Root review of its first actual interface and consumer is
required before broad migration; release is not execution acceptance. Do not expand
it into a second lifecycle registry or a generic retry service.

Eager completed-value/per-write reclamation, generalized fault-retry/orphan
scheduling and transparent live notebook recovery are deferred. Deferral does
not permit silently dropping unresolved custody or claiming cleanup from absence.
The bounded core must still have a truthful native-fault/restart outcome.

## Core acceptance

On one integrated source SHA, exercise actual startup/refresh, multiple cells,
file effects, helper/typed request completion, bounded reload and refusal, settled
cancellation with no trailing work or after_tool, zero-hole loss and late
enrollment, pending HOST closure, post-publication loss, a published callback
surviving failed suffix, exact parked refusal and native restart without replay.
Observe cleanup before any getter or unrelated checkout can perform it. A normal
settled error/cancel must be followed by a successful next cell; unsafe native
state must refuse continuation and use explicit same-run restart instead.

[Task 3.2](epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
owns that matrix. Use the existing frozen qualification owner and a real bounded
live Persona run under [Task 3.3](epic-3-verification-and-qualification/task-3.3-hosted-persona-qualification/TASK.md),
plus a scoped independent joined audit. No new qualification runner is planned.
Full historical G3 compiler/lifecycle matrices, inventory completion and performance
programs are later work unless a specific reachable core defect makes them relevant.

## Evidence and coordination

Record exact source/artifacts, compile results, nonzero executed counts, cleanup,
negative controls and untested boundaries. Candidate review, joined execution and
frozen/live qualification are separate facts. The coordinator reviews production
issuers and consumers and the cumulative diff; a passing count or worker report
alone is not acceptance. Test authority through production constructors, with
independent failure or mutation controls where they distinguish the repair.

The pre-narrowing plan/WIP is retained in the
[scope-change snapshot](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/core-scope-before/manifest.json),
prior commits and [review history](reviews/README.md). Only the current task scopes
and checkpoint dispatch authorize new work. Keep one writer per mechanism and
separate checkouts for implementation. No commit of this reconciliation occurs
until the coordinator reviews the concrete document diff.
