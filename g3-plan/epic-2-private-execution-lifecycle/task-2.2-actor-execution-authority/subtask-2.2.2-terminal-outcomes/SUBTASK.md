# Subtask 2.2.2 — Preserve terminal evidence and commit authority

Status: return accounting, fused start, physical abort/cause, failure facts and
bounded lifecycle enrollment are integrated under [Task 2.2](../TASK.md).
Source-specific component passes remain distinct from hosted core acceptance.

Use the original Arc<PublicationDecision> for commit/cancellation arbitration.
Do not replace it with a lifecycle phase or a second commit lock. A published
result, continuing cell, suffix failure, unrun tail and cleanup status are separate
facts. Preserve committed and Unknown operation receipts through post-publication
loss; an empty receipt or returned Ok is not physical cleanup.

The existing failure consumer owns current-unit operations, output, completed
private-binding receipts and
actual issued WorkbenchCancellationCause via InvocationCancelled(Cause), with the
existing Unknown only for unavailable attribution. It must issue a Stopped receipt
for output-only cancellation and
skip trailing work/after_tool. Failed cells keep new bindings and declarations
unpublished while preserving prior public state and output/effect receipts.
A completed private-binding receipt is execution evidence, not public publication.
Ordinary settled failure permits a next cell. If the
native machine is unsafe, report the explicit same-durable-run restart requirement
without uncertain effect replay.

The affine task responsibility travels with the actual task/finalization/completion
envelope, not a shared resource allocation. It must not release published callback
or display backing whose separate publication already committed, including before
a later item fails in the same cell. This is distinct from publishing that cell's
new bindings or declarations. Its real closure and receiver follow the parent's notebook-only leaf-slot and
existing cleanup contract; first-interface review precedes broad migration. No
None/Active/CleanupOnly/Settled mirror or speculative stage fault queue is authorized.

Test actual output-only and mixed-effect cancellation, post-publication loss,
callback-after-failed-suffix, successful next cell and unsafe-native refusal. Keep
proof-authenticated supersession separate. The integrated facts owner carries
typed compiler/source-admission/session causes and runtime capture failure facts;
its final same-candidate pipeline must preserve primary versus aggregate cleanup
failure, machine disposition, delivery and actual fallback veto.

Named standing Tools retain a separate output-loss defect at generic Kernel failure
reporting. Fix that response transport without changing the independent machine
fence. Neither earlier runtime capture controls nor actor-matrix passes establish
that all output paths are fixed. Exact state/evidence belongs to the checkpoint.
