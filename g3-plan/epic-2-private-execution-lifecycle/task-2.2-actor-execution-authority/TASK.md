# Task 2.2 — Settled cells and minimal execution closure

Status: fused-start WIP, actor cancellation evidence and bounded notebook-only
execution closure are released. Joint source audit established the initial
ownership graph; first-interface/root review is required before broad migration.
Acceptance remains unproven. Lifecycle worker base: 6150ff83c6. Parent: [Epic 2](../EPIC.md).
Exact accepted evidence stays in the [checkpoint](../../wave-1-checkpoint.md).

## Released fused checked-item start

Fuse begin_prepared_cell_item reservation and selected declaration adoption or
sealed value decode/native start into one with_compiler_machine source transaction.
There is no off-checkout compilation between them. Preserve forward authority,
initial source admission and the existing settlement callback; repeated source
admission extends the same action. Preserve empty/prologue declaration semantics.
Delete second/third checkout and cross-checkout reservation transport; add no
separate issued-declaration cleanup service.

The exact runtime failure owner begins when CellPhase::Reserved is installed,
before complete_native_transition can fail or unwind and before admission returns
to the actor. Cover later adoption, decode/rejection and native-start handoff.
Fail only the exact still-Reserved ticket/snapshot and its authored Active prefix;
run fallback outside owning locks. Preserve running/capture guards and last-prefix
fallback. A declaration can advance the library/prefix before durable completion
returns Err: preserve that progress and uncertainty, never roll it back or fail a
newer reservation. Outer checkout fault still retires the unsafe machine.

Tests retain another real prefix alias across pre-return failure, post-reservation
refusal/unwind and post-commit error. Pair them with declaration/value success,
suspension/resumption, ordinary source settlement and published callback controls.
Fusion removes the inter-checkout race, not every post-issuance refusal.

## Released cancellation cause and actor evidence

Use workbench_failure_from_active_unit to preserve current operations, effect
output and recovered bindings exactly once. Output-only cancellation needs a real
Stopped receipt rather than empty NotRun. Preserve the actual issued
WorkbenchCancellationCause in InvocationCancelled(Cause). Unknown is an existing
variant for unavailable attribution; it must not replace a known issued cause.
Do not invent another enum or prescribe an optional None carrier. Preserve
unrelated errors instead of mapping them to cancellation. The candidate carrier
migration remains pending acceptance; this is not a claim that it is joined.
Cooperative RequestCancelled acknowledgment is not the abandonment terminal.

A settled ordinary failure/cancellation must permit the next cell. It must not
run trailing items, allocate after_tool or erase already committed/uncertain
operations. Test output-only and mixed-effect cancellation and a successful next
cell through the production consumer, with a matched old-path failure.

Runtime ticket.settle error-output transport is a distinct small follow-up: its
actual typed carrier and actor receiver must be reviewed before implementation.
Actor receipt repair cannot recover output already dropped in runtime. Preserve
the true cause, native disposition and partial evidence; never forge success.

## Released failure-facts consolidation

One owning failure-facts implementation must serve the full runtime/actor consumer
sweep. Keep the primary operation cause separate from aggregate cleanup failure,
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
The runtime ticket.settle output-loss carrier remains an open obligation in that
consumer sweep; actor cancellation output repair alone does not settle it.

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

This release is notebook-only. Review the first concrete diff and real consumer
with the coordinator before broad migration. The review must verify actual issuer,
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

### Interactive activation issuer: permit contract under review

Issue-and-enroll must also account for the real interactive activation issuer.
Its existing RetainedActorExit claim boundary is distinct from notebook
InvocationWork. Specify the actual permit, enrollment and refusal transfer before
calling this issuer covered. claim_before_shutdown only orders a synchronous
control claim against retirement; its callback may not run native work under the
shutdown lock. Native issuance begins after that lock is released and therefore
needs an explicit permit/settlement contract, not a long critical section or a
fresh lookup after issuance. This contract remains under review; notebook progress
is not acceptance of the second issuer and no new general framework is authorized.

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
