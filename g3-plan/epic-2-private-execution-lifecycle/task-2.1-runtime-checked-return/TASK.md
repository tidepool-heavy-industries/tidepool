# Task 2.1 — Preserve exact runtime authority for the core

Status: bounded runtime/checkpoint/return repairs joined; additional changes need
an observed core defect and exact-source review. Parent: [Epic 2](../EPIC.md).
The [checkpoint](../../wave-1-checkpoint.md) owns accepted evidence.

## Owning contract

Runtime session/admission, resident reentry and source admission own checked-item
identity and actual source-retirement proof. An actor, hole name, live scope or
matching digest cannot mint that authority. Parent completion and child/callback
borrowing remain distinct. Preserve existing proof-authenticated superseded return;
ordinary cancellation must use its failure consumer rather than manufacture proof.

Fused admission/start is owned by [Task 2.2](../task-2.2-actor-execution-authority/TASK.md).
It must fail only the exact still-Reserved ticket and preserve post-commit or
Running/Parked progress. Notebook closure is released there with first-interface review; this task does
not authorize an invented CleanupOnly capture-discard entrypoint.

No new work may be admitted through cleanup authority. A refused exact parked
operation leaves the original obligation accounted for and cannot consume a
same-named frame in a replacement/foreign machine. Source epoch advancement and
machine incarnation are distinct facts; never refresh an old token from the
current machine during cleanup.

## Subtasks and limits

[2.1.1](subtask-2.1.1-atomic-return-issuance/SUBTASK.md) preserves the return issuer;
[2.1.2](subtask-2.1.2-child-borrow-transport/SUBTASK.md) preserves child/callback
transport. They are bounded core contracts, not dispatch for the former full
return/lifecycle redesign. Shared-machine mode stays supported and default.

Use genuine admitted programs and the declared compiler/runtime resources. Test
exact foreign/stale refusal, ordinary return, a helper finishing after its parent
turn, and callback backing after publication plus suffix failure. Inspect native
state before observer cleanup. Broader generated historical matrices and eager
per-value reclamation are deferred unless a reachable core defect requires them.
