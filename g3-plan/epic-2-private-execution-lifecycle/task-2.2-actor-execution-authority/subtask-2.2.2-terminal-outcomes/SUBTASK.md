# Subtask 2.2.2 — Preserve terminal evidence and commit authority

Status: bounded return accounting joined; cancellation cause/output parcel
released under [Task 2.2](../TASK.md). Bounded notebook closure is released with first-interface review there.

Use the original Arc<PublicationDecision> for commit/cancellation arbitration.
Do not replace it with a lifecycle phase or a second commit lock. A published
result, continuing cell, suffix failure, unrun tail and cleanup status are separate
facts. Preserve committed and Unknown operation receipts through post-publication
loss; an empty receipt or returned Ok is not physical cleanup.

The existing failure consumer owns current-unit operations, output, bindings and
actual issued WorkbenchCancellationCause via InvocationCancelled(Cause), with the
existing Unknown only for unavailable attribution. It must issue a Stopped receipt
for output-only cancellation and
skip trailing work/after_tool. Ordinary settled failure permits a next cell. If the
native machine is unsafe, report the explicit same-durable-run restart requirement
without uncertain effect replay.

The affine task responsibility travels with the actual task/finalization/completion
envelope, not a shared resource allocation. It must not release published callback
or display backing on a later suffix failure. Its real closure and receiver follow the parent's notebook-only leaf-slot and
existing cleanup contract; first-interface review precedes broad migration. No
None/Active/CleanupOnly/Settled mirror or speculative stage fault queue is authorized.

Test actual output-only and mixed-effect cancellation, post-publication loss,
callback-after-failed-suffix, successful next cell and unsafe-native refusal. Keep
proof-authenticated supersession separate. Runtime settlement-error output needs
its own typed carrier review rather than an invented successful terminal result.

The released failure-facts lane belongs to the parent task: one implementation and
a full runtime/actor consumer migration. Preserve primary cause versus aggregate
cleanup failure, machine disposition and fallback authority. Remove parallel
classifiers/adapters; neither a cleanup failure nor an error string authorizes a
fallback. Runtime settlement-error output remains explicitly open until its typed
carrier reaches the actual terminal consumer.
