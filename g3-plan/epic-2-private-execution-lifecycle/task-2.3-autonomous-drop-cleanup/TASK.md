# Task 2.3 — Delete replacement machinery and close core obligations

Status: replacement deletion, normal reporting, root-helper deletion, physical
abort and bounded lifecycle work are integrated. Remaining work is joined
consumer qualification and repairs justified by actual core failures, under the
[delivery gates](../../execution-waves.md) and [Task 2.2](../task-2.2-actor-execution-authority/TASK.md).
Parent: [Epic 2](../EPIC.md). Evidence: [checkpoint](../../wave-1-checkpoint.md).

## Released stateful actor replacement deletion

The deletion is integrated through dfb2ece9e2. Prior worktree, ReplaceSpec-fence,
ordinary custody and notebook controls have bounded receipts in the checkpoint.
Hosted ReplaceSpec, reload and recipes remain unaccepted. Preserve the original
bootstrap failures separately from changed-worker diagnostic passes; the
[bootstrap carrier](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md)
is held, not an accepted dependency. Source acceptance is not hosted acceptance.

Delete seamless stateful replacement and paused record-handler repair. The owning
surface spans Tidepool.Actor replaceActor/its sited forms, Tidepool.Actor.Record
replace/replaceSited, generated request/site transport, resident Replace handling,
replacement predecessor/successor custody and paused-handler repair routes.
Handler failure retires the affected actor. Ordinary helper/record start, typed
requests, finish and terminal observation must remain functional.

Trace actual consumers and delete the entire unsupported route: authored exports,
extractor/protocol projections, runtime/actor dispatch, pending successor envelopes,
state-transfer machinery, repair-only lifecycle states, prompts/examples and tests
whose sole purpose was seamless replacement. Do not retain a refusing adapter or
introduce a new replacement protocol. Preserve genuine failure, request settlement,
workspace and source-custody controls through actor retirement.

Keep bounded source reload and equal-surface AgentSpec ReplaceSpec. They have
separate issuers/consumers; do not delete them by matching “replace” or “reload”.
Likewise keep original PublicationDecision, shared-machine default, helper start/
finish and callback backing. Delete a custody structure only when its remaining
production consumers and final disposition are accounted for. A resource held by
both replacement and ordinary actor shutdown must be migrated to its surviving
owner, not dropped with the obsolete route.

Acceptance: source-wide caller/protocol/authored-surface census, affected Rust and
Haskell consumer compilation, actual record-handler failure retiring the actor,
request/finish terminal settlement, ordinary helper start/finish, bounded source
reload and equal-surface ReplaceSpec, plus callback/workspace/source lifetime
controls. No old replacement success test remains an acceptance requirement for
the deleted feature. Maintain serialized/durable refusal correctness; old records
must never be interpreted as authority to replay or repair a live handler.

## Released root-helper deletion and normal reporting

Delete unused spawn_resident_root, spawn_resident_root_with_workspace_admission,
spawn_resident_root_in_incarnation and their reexports. Preserve actual
ResidentForest construction/admission used by host and model-free consumers.
Repeat the caller census and compile affected consumers; no replacement wrapper.

At the existing normal host shutdown boundary, preserve ForestRootShutdown
observations in a typed error instead of formatting away them or the original
boxed run/application error. Keep ApplicationRunCleanupError composition,
RetainedInteractiveFleet ownership, clean success, primary cause/exit classification
and host-release acknowledgment. Display renders observations; it does not replace
owning payloads. Test normal success, typed unconfirmed forest outcomes, combined
failures and finished/unfinished applications through the real consumer.

This reporting parcel does not implement a partial-startup/all-exit/cancellation
owner. A common async return label is not a Drop handoff. Keep that broader repair
separate and driven by a reachable core defect and the exact lifetime graph.
The CLI destroys Tokio before main reports: no returned error promises asynchronous
progress afterward, but that fact does not authorize deleting existing production
or library-caller custody.

## Released abort-result migration

[Subtask 2.3.2](subtask-2.3.2-cleanup-drain/SUBTASK.md) owns deletion of the abort
string adapter and migration of every caller to the canonical physical Result.
It preserves genuine refusal/failure rather than inferring success from frame
absence. The migration is integrated; current hosted acceptance remains open.

## Bounded notebook closure boundary

[2.3.1](subtask-2.3.1-guard-and-registrations/SUBTASK.md) owns the bounded affine
zero-hole task obligation and enrollment handoff; [2.3.2](subtask-2.3.2-cleanup-drain/SUBTASK.md)
owns exact checkout/parked/PENDING HOST disposal boundaries and joined foundations.
The current InvocationWork and original PublicationDecision remain their owners.
Close before retiring exact pending HOST obligations, and preserve late completion,
callback/source backing and typed refusal. The joint source audit released the notebook-only graph in Task 2.2: canonical
native leaf slot, in-checkout enrollment, runtime Closing and existing cleanup_lock
normal/lost-task ownership. Those bounded mechanisms are integrated; any broader
migration still requires interface review. Hosted core acceptance remains open.

Ordinary settled failure/cancel permits a new cell. Native integrity failure uses
explicit restart of the same durable run without uncertain effect replay. Remove
the former prescriptions for a generic orphan/fault-retry scheduler and eager
completed-value/per-write reclamation; those capabilities are deferred. A retained
Unconfirmed summary is not custody and a queued obligation is not physical cleanup.

Shared-machine mode remains default. Dedicated capability comparison and final
session-removal policy are deferred; no mode removal is authorized. Keep separate
handler-owned roots, independent callback/HOST holders and remaining placement
responsibility. Release only authorized roots outside locks; retaining the whole
handler while waiting for zero roots can prevent progress, while dropping all
responsibility can lose the obligation. Exact in-run retained disposition remains
part of the reviewed notebook graph and its first-interface check, not a new general service.
