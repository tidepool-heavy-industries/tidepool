# Subtask 2.3.2 — Drain, retire and reap without another checkout

Status: Draft; implementation paused. Parent: [task contract](../TASK.md).
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

2.3.1 affine trigger, 2.2.1 restricted resource authority, `A3-08` and `A4-05` ordinary/unwind and obligation-level confirmation protocol specified in [Argon round 4](../../../reviews/argon/round-4-response.md).

Own `tidepool/runtime/src/session/resident.rs` abort/reconcile/reap and restricted cleanup; actor lifecycle cleanup operation and checkpoint/private-host retirement. Serialize shared runtime files with 2.1/2.2; no independent edits to their grant protocol.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

A5-04: final reap and exact obligation inspection run after the cleanup closure, inside the same checkout. Match queued private_host_bindings by private_mount_owner admission identity via a weak execution reference, not shared source. Confirmed is projected only after that observation; retry tokens survive Err/unwind. See [Astra round 5](../../../reviews/astra/round-5-handover.md) and the parent contract.

Claim remaining obligations once; abort owned holes, retire unaccepted host leases, settle checkpoints, then ordinary private abandonment or proof-validated supersession. Drop retained resource/capture/private owners inside checkout before final reap. Retain failures and pending obligations through the existing cleanup owner.

Delete pre-reconcile-only reap and duplicate drains. Never call superseded settlement without its proof; no fabricated retirement on ordinary drop. No success from missing state or queued job. Specify unwind-safe teardown or retained Unconfirmed for panic; Result::Err handling alone does not cover unwind.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

## Acceptance and handoff

Confirm autonomous completion before any observer checkout; then independently inspect scopes/roots/leases. Inject queue failure, checkout failure, panic during drain, executor loss and repeated settlement. Existing committed receipt must survive uncertain cleanup.

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_execution_cleanup_failure_retains_uncertainty --expected-count 1
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. No tests are run during this planning pause.

