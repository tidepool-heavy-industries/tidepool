# Reliable interactive Exomonad core

Status: the approved runtime repairs are integrated through `f5ad57ab42`, with
joined test and fixture follow-ups through `d0f1456004`. Source-backed Persona
checking and fresh startup pass. The latest live run completed 21 Bash calls with
zero automatic notebook bindings; malformed outer tool input on call 22 terminated
the actor. Normal stop completed. The coding/helper/reload workflow, 100-command
soak and complete local core qualification remain open.
This file owns scope; [delivery gates](execution-waves.md) own work order; the
[live checkpoint](wave-1-checkpoint.md) owns exact source and execution evidence.
Owning tasks preserve mechanism contracts. Historical reviews do not release
additional work or override these gates.

## Intended outcome

Deliver a small reliable interactive Exomonad/Persona core on this local server,
using the shared-machine production default. The primary workload is coding with
the existing Persona, DeepSeek Flash and high effort. Preserve durable memory,
shell/file effects, typed helpers, reload and same-run restart. A settled ordinary
error or cancellation permits the next cell. Helpers and typed requests can start, return and finish. Source reload and
equal-surface AgentSpec ReplaceSpec remain supported within their bounded existing
contracts. Displays and captured callbacks keep their actual backing through
publication and later suffix failure.

If the native machine becomes unsafe, stop using it and explicitly restart the
same durable run. Preserve committed evidence and uncertain outcomes; never replay
an uncertain effect to make recovery appear successful. This is explicit restart,
not transparent recovery of a live notebook.

## Approved simplification

Prepared catalog and prepared workspace deployment are removed, including their
launch requirements and fallback routes. Fresh runs capture selected sources and
compile automatically. Reopening the same durable run strictly verifies its
retained inputs; it must not silently recapture current workspace/configuration or
replay uncertain work. Keep runtime Originals, exact compiler facts and identity
checks: runtime compilation products are not the deleted deployment feature.

Issue the retained compiler-service declaration only after final run/bin copying.
Retain the full run-owned asset/tool dependencies and Nix closure independently of
compiler-service epoch roots. [Task 3.3](epic-3-verification-and-qualification/task-3.3-hosted-persona-qualification/TASK.md)
owns that source-only run contract and its failure/refusal controls. Portable
frozen bundles are deferred; neither preparation nor bundle freezing is a local
startup or acceptance prerequisite. Source-only startup is integrated and exercised
through the production runtime at `f5ad57ab42`; complete workflow qualification
remains open.

Ordinary commands return job IDs without automatic notebook bindings. Explicit
typed lookup and ordinary Haskell binding remain supported. After-tool pruning
uses canonical result references instead of hidden Text bindings: the provider
sees a selection while the result store preserves original output and receipts.
Direct operator calls receive original output without a fictional durable lookup.
These approved deletions are integrated. The latest live run observed zero
automatic notebook bindings; this short history does not establish bounded growth.

Cross-service proxy migration is unsupported. After restart, use the existing
operator interface with the current actor identity; retain stale proxy records
and uncertain outcomes rather than deleting state or replaying work.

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
| [Epic 3](epic-3-verification-and-qualification/EPIC.md) | Same-SHA local source-only startup/reopen, core histories, scoped joined audit and a real bounded live Persona coding run |

Abort/cancellation, failure classification, atomic lifecycle enrollment and
stateful replacement deletion are integrated. The completed typed-startup and
paired-program-facts refactors are also integrated; their remaining joined checks
are closeout work, not new cleanup lanes. Component passes do not establish a
working host. Earlier fast-dev hosted controls aborted during startup before their
scenario assertions; they remain unqualified. The current production CLI reaches
Persona readiness. Its latest actor failure was malformed outer tool input; it does
not qualify the earlier failed controls.

The bootstrap Original-selection carrier under
[Task 1.1](epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md)
remains unjoined with unresolved original host failures. Preserve exact compiler
identity; do not prescribe merging this candidate before its evidence supports
that decision. The next milestone is sustained command/notebook execution without
repeated dependency materialization, followed by helper completion, the supported
core histories and local live acceptance. Production startup does not qualify
those earlier compiler or test-stack failures.

## Bounded notebook execution closure

Extend the existing InvocationWork owner and original PublicationDecision. The
latter remains the sole publication/commit arbitration authority. A task owns an
affine zero-hole closure obligation; shared resource references do not decide when
that task is abandoned. Private enrollment happens inside the owning checkout,
and closure precedes retirement of the exact pending HOST obligations. Preserve
source, callback, compiler and machine backing according to their distinct owners.

[Task 2.2](epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md)
owns the bounded slot/enrollment/closure contract and its actual activation issuer.
The checkpoint records integrated source and remaining acceptance gates. Reopen
the mechanism only for a concrete core failure. Any broader migration requires
review of its actual issuer and consumer; do not expand it into a second lifecycle
registry or a generic retry service.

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
owns that matrix. Use the existing counted native tests, actual local CLI startup
and a real bounded live Persona coding run under [Task 3.3](epic-3-verification-and-qualification/task-3.3-hosted-persona-qualification/TASK.md),
plus a scoped independent joined audit. Map surviving tests to the local source-only
contract; delete prepared-deployment prerequisites instead of retaining an alternate
launch path or building a second qualification framework.
Full historical G3 compiler/lifecycle matrices, inventory completion and performance
programs are later work unless a specific reachable core defect makes them relevant.

## Evidence and coordination

Record exact source/artifacts, compile results, nonzero executed counts, cleanup,
negative controls and untested boundaries. Candidate review, joined execution and
local live qualification are separate facts. Portable frozen delivery is deferred.
The coordinator reviews production issuers and consumers and the cumulative diff; a passing count or worker report
alone is not acceptance. Test authority through production constructors, with
independent failure or mutation controls where they distinguish the repair.

Every new implementation parcel must name the failing core behavior it unblocks,
its owning boundary, and the test or real run that will distinguish the repair.
An unobserved path is not automatically unsupported. Bring a genuine capability,
cost or isolation tradeoff to the user before changing supported behavior.

The pre-narrowing plan/WIP is retained in the
[scope-change snapshot](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/core-scope-before/manifest.json),
prior commits and [review history](reviews/README.md). Keep one writer per mechanism
and separate checkouts for implementation. Preserve existing WIP and exact failed
artifacts while reconciling the plan.
