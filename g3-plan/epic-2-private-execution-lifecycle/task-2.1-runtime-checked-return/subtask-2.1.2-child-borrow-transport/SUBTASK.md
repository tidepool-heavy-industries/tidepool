# Subtask 2.1.2 — Carry parent-item authority through child frames

Status: bounded runtime repairs/controls joined; remaining migration and full
acceptance require current-source dispatch under the [parent contract](../TASK.md).
No blanket planning pause applies.
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

2.1.1 selected-item grant; `A3-06` and `A4-04` (`ChildBorrowKind::SynchronousScope` vs `ChildBorrowKind::GreenThread` borrow lifetime across `spawn -> await`, `spawn -> parent return before child finish`, and `child reload after parent advancement`) specified in [Argon round 4](../../../reviews/argon/round-4-response.md).

Own `tidepool/runtime/src/session/resident.rs:9916–10197`, admission ordinary reentry/capture, and scoped/Green actor entry callers including `exomonad/actor/src/resident_workbench.rs:14710`. Assign those functions explicitly before 2.2 actor edits.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

A5-03 supersedes weak running-item ownership: hold Arc<RunningCheckedItem> plus Weak prefix only on Scope/Green callback payloads, never affine CheckedTurnCompletion. AsyncSpawn promotes effective ancestry to Green; ScopeRun inherits it. Cover both nesting orders and the parent-completed drive window, while reload capture still requires Active + exact Parked root. See [Astra round 5](../../../reviews/astra/round-5-handover.md) and the parent contract.

Issue CheckedItemBorrow at the parent-to-child boundary. Transport it through actual rooted entry, child suspension, parked frame and reentry. Root owns affine completion; child only validates borrowed identity. Ordinary resume checks open sources or exact sealed retirement proof before consuming the hole.

Delete leaf-hole capture scan and resume_superseded_classified; migrate actor resume_superseded_value callers with 2.2. No EvalScope::Private exists at the base; no ambient active-item discovery, copied root completion, or child park/capture_ticket transition.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

## Acceptance and handoff

Direct/ScopeRun/Green, a suffix that suspends again, stale child borrow and retired sibling refusal. A borrower cannot settle the root or grant a fresh unit. Run 3.2's production-entry controls after actor migration.

```sh
swarm-build just test-lib tidepool-runtime --exact session::resident::activation_input_tests::superseded_execution::retired_checked_return_refuses_sibling_and_unknown_holes_without_consuming --expected-count 1
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. See the live ledger for exact joined evidence and remaining controls.

