# Subtask 2.3.1 — Transfer one affine cell cleanup obligation

Status: Draft; implementation paused. Parent: [task contract](../TASK.md).
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

2.2 lifecycle contract implemented; 2.3.2 cleanup operation interface (`A4-05`, `ARGON-R4-07`) specified together in [Argon round 4](../../../reviews/argon/round-4-response.md).

Own `exomonad/actor/src/resident_actor/owned_workbench.rs` task/completion ownership; resident_workbench.rs guard/registration sites 5506–5664,9508–9531,10013–10030,12799–12857; local_actor.rs completion mailbox ownership.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

A5-04 + ARGON-R6-03: migrate continuation-resource deduplication along with the combined custody/token slot, and register `HostInputCustody::Private { lease, lifecycle }` on `HostInputRetirement` without dummy callbacks. Preserve MountedHostInput/BindingLease and call the actual fallible lease acceptance before disarming; failure or lost lifecycle access retains exact cleanup custody. Keep checkpoint disposal tokens in retained obligation slots through refusal/unwind, sharing the existing release/confirm registry owner rather than adding another retirement record. See [Astra round 5](../../../reviews/astra/round-5-handover.md), [Argon round 6](../../../reviews/argon/round-6-type-hygiene-and-anti-jank.md), and the parent contract.

Create ExecutionLifecycleGuard at OwnedExecution construction with actor checkpoint boundary. Transfer it exclusively through task and completion. Only confirmed normal finalization disarms it. Drop initiates cleanup with zero or many holes, without waiting for last Arc. Registrations use the same lifecycle allocation.

Delete cell-terminal ParkedHoleAbortGuard/state. Enumerate non-cell sub-operation and cross-turn handoff callers; retain only narrow hole custody there, with no duplicate owner or normal-return cell cleanup. Do not add another global job registry or last-Arc trigger.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

## Acceptance and handoff

Task loss before first park, with N holes, after last resume, and completion-mailbox loss; normal completion schedules no extra cleanup. Production task transfer is the oracle, not a manually toggled cancellation flag.

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_execution_drop_cleanup_without_observer_checkout --expected-count 1
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. No tests are run during this planning pause.

