# Task 2.2 — Settled cells and minimal execution closure

Status: fused start is accepted and joined at 267193e71a. Physical-abort/cause,
failure-facts and lifecycle candidates remain under their final verification gates;
component compilation or early controls do not accept those lanes. Parent: [Epic 2](../EPIC.md).
Exact evidence stays in the [checkpoint](../../wave-1-checkpoint.md).

## Joined fused checked-item start

Candidate c4cdcf8f2c515c7130eadb6691427c2f2f56db1a is accepted and joined at
267193e71a. Admission and declaration adoption or sealed value start now share one
source transaction; preserve that deletion of the inter-checkout window. Runtime
owns exact Reserved failure before admission returns, preserves post-commit and
Running/Parked progress, and retains the original source/settlement authority.
The two joined discriminating controls pass after runtime/actor compilation;
isolated runtime, actor, notebook and guard-negative evidence remain separately
recorded. This is not complete same-SHA hosted/core qualification.

## Released cancellation cause and actor evidence

Use workbench_failure_from_active_unit to preserve current operations, effect
output and completed private-binding receipts exactly once. Those receipts record
execution; they do not establish public binding publication. Output-only cancellation needs a real
Stopped receipt rather than empty NotRun. Preserve the actual issued
WorkbenchCancellationCause in InvocationCancelled(Cause). Unknown is an existing
variant for unavailable attribution; it must not replace a known issued cause.
Do not invent another enum or prescribe an optional None carrier. Preserve
unrelated errors instead of mapping them to cancellation. The candidate carrier
migration remains pending acceptance; this is not a claim that it is joined.
Cooperative RequestCancelled acknowledgment is not the abandonment terminal.

A failed cell keeps its new bindings and declarations unpublished and preserves
prior public state. A settled ordinary failure/cancellation must permit the next
cell. It must not run trailing items, allocate after_tool or erase completed output
and committed/uncertain effect receipts. Preserve strict runtime publication refusal;
completed private execution is not permission to publish a failed binding prefix.
This cell-binding rule does not revoke independently committed display/callback
publications or their backing, including those emitted before a later item fails
in the same cell; their separate publication authority remains unchanged. Test output-only and mixed-effect cancellation and a successful next
cell through the production consumer, with a matched old-path failure.

Runtime capture-settlement facts/output transport is part of the pending
failure-facts candidate below. Earlier real runtime capture controls are evidence
for that consumer, not acceptance of every output path. Preserve true cause,
native disposition and partial evidence; never forge success.

## Released failure-facts consolidation

Candidate 6f129ca304 (base 84ded634c9) passes runtime 3/3 and actor 16/16; host
production/cfg(test) compile and the typed CellCheckCause positive/negative compile
pair pass. Its named host case executed once with zero passes, stopping at the
native-to-Rejected conversion before next-cell assertions. Baseline source shares
that conversion; no baseline execution or regression attribution is established.
Approved follow-up 84c82a7c9b deletes the conversion, cell-rejection fallback
capability and dead string-advice plumbing: native errors use the existing typed
failed-unit receipt owner regardless of effect boundary; compile/check failures
remain Rejected. The failed cell publishes no new bindings: retained output,
effects and completed private-binding receipts are execution evidence only. This follow-up is verifying and unaccepted. It carries CellCheckCause::{Compiler, SourceAdmission,
Session} and one owning failure-facts implementation across runtime/actor consumers. Keep the primary operation cause separate from aggregate cleanup failure,
physical machine disposition, output/partial effects and fallback authority.
Nested cleanup errors must not overwrite the primary failure or turn a refused
fallback into permission. Derive policy from typed facts at the owning boundary,
not independent recursive matches, rendered strings or a second classifier.

The approved lane migrates every production runtime/actor consumer, not only the
first failing fixture. Remove duplicate fact derivation and obsolete adapters once
callers use the canonical facts. Preserve operation error versus cleanup error,
usable versus unsafe machine, and actual issuer authority for fallback. Test
ordinary failure plus cleanup failure, nested aggregate failure, unavailable
attribution, physical abort failure, and a denied fallback that must stay denied.
Require the final candidate to preserve actual cleanup-fallback veto and typed
delivery through the real consumers. Do not sum earlier controls into a final pass.

Named standing Tools still lose retained output through the generic Kernel failure
path. Keep this as a separate bounded reporting follow-up: carry already-retained
output through its actual response consumer, without changing machine fencing or
unsafe-machine decisions. The facts/capture repair is not a global output-loss fix.

## Bounded notebook closure and first-interface gate

Extend existing InvocationWork and preserve the original PublicationDecision as
the sole commit/cancellation arbiter. The approved native owner is one leaf slot
in canonical ActorMachineRegistry: exact admission, original decision, continuation
custody/status. Bind the original PublicationDecision at slot birth, before the
slot or its work can escape; late lookup or a new decision cannot substitute for
that identity. The leaf carries no upward actor/runner/workbench references. Enroll
that same slot atomically with issuance inside the owning checkout, including a
partial-birth guard; do not create a second actor-local native queue after issuance.
The notebook issuer currently orders this through InvocationWork's phase. Refusal
must leave no issued-but-unenrolled payload and preserve the actual failed result.

The task owns an affine zero-hole closure obligation through its actual task,
finalization and completion transfer. Existing InvocationWork phase closes new
work; runtime Closing arbitrates bare HOST acceptance, reservation and freeze.
Close before retirement of exact pending HOST obligations, using their existing
owners. No completed-write extraction or eager per-value retirement is included.
Late blocking completion must reach that same enrolled slot or return its exact
payload under the reviewed refusal contract.

Capture the same actual KernelContext in the existing abnormal hook. Factor the
existing InvocationWork.cleanup under its cleanup_lock for normal and lost-task
paths; the actor record retains that work. Forget refuses unresolved obligations.
Outer OwnedCheckout settlement confirms native results. A native fault retires
the machine; a generic unresolved actor-local slot closes the affected actor and
retains its obligation instead of pretending that summary or absence is success.

This release is bounded to notebook execution and its actual interactive-activation
issuer, not a generic actor-wide lifecycle. Review the corrected interface and real
consumers with the coordinator before acceptance or broader migration. The review must verify actual issuer,
leaf payload, no upward cycles, closure/late-enrollment cuts, surviving recipient,
cleanup progress, refusal and partial-birth/native-fault behavior. In particular,
review terminal frozen-intent extraction and all actual intent aliases: release
only the terminal owner's custody, preserving published source/callback backing
and the original decision's committed/uncertain outcome. Specify what Closing
refuses for already-issued work and how its exact ticket, partial effects, output
and unresolved custody reach their terminal owner. No-new-work closure alone does
not settle issued work; a refusal must not fabricate success or silently lose it.
These are first-interface gates before broad migration, not executed acceptance.
Preserve separate source/callback/compiler/machine lifetimes throughout.
No generic orphan queue, retry service or actor-wide recovery framework is released.

### Current lifecycle WIP and activation handoff

The library compiles and the runtime partial-birth recovery-store fault control
passes; lifecycle tests and acceptance remain pending. The first source review
found a standing marker transfer gap. The WIP is refining a successor-safe opaque
token on existing native resource_owners for the actual handoff; the first transfer
review is not final. Re-review that exact transfer and execute its controls before
acceptance.

The activation guard is affine outside Arc-shared facts. Its short retirement claim
occurs inside the actual final checkout, and native birth begins only after the
claim lock is released. Preserve that sequencing through existing RetainedActorExit
and notebook InvocationWork ownership; do not run native work under
claim_before_shutdown or replace the real permit with a delayed lookup.

Confirmed native closure means new work is closed, exact continuations and pending
HOST obligations are settled, and the exact restored checkout is witnessed. It does
not promise that every lexical root is immediately zero: the last capability can
queue the ordinary reaper. Preserve callback/source backing and test the receipt's
actual contract; eager completed-value reclamation remains deferred.

## Closure and native-fault policy

Ordinary settled errors/cancel allow the next cell. An unsafe native machine must
refuse further use and require explicit restart of the same durable run. Preserve
committed outcomes and uncertainty; do not replay uncertain effects or promise
transparent notebook recovery. Preserve the original PublicationDecision through
post-publication task loss. Publication does not discharge unrelated task cleanup.

Preserve exact source issuer/epoch, private lexical backing versus published World
backing, and actual retained-world revalidation. Closure cannot fence a legitimate
published callback merely because cleanup remains pending. Do not require an
ordinary CleanupOnly-to-Discarded capture path that has no current consumer;
proof-authenticated supersession stays distinct from cancellation.

Eager completed-value/per-write reclamation, generalized fault-retry/orphan
scheduling and speculative full stage extraction/fault queues are deferred.
That does not permit losing exact pending HOST obligations or dropping native
backing under live callbacks. If the minimal closure needs a retained payload,
its real recipient and final disposition must be reviewed at the gate above.

## Subtasks and acceptance

[2.2.1](subtask-2.2.1-cleanup-access-authority/SUBTASK.md) preserves finite work and
exact cleanup access; [2.2.2](subtask-2.2.2-terminal-outcomes/SUBTASK.md) owns terminal
evidence and original commit authority. Coordinate the affine carrier with
[2.3.1](../task-2.3-autonomous-drop-cleanup/subtask-2.3.1-guard-and-registrations/SUBTASK.md).
Use the [core matrix](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
on the joined source. Do not gate this task on the full historical G3 matrices.
