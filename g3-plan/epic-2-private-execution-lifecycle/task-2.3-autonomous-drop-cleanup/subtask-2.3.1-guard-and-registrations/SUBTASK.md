# Subtask 2.3.1 — Transfer one affine cell cleanup obligation

Status: design review; implementation held pending the shared Task 2.2/2.3
release gate. Parent: [task contract](../TASK.md).
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

The shared lifecycle is not implemented at `35079040ef`. Review its runtime
abandonment capability, this affine handoff and 2.3.2's canonical drain as one
contract. Older Round-4 signatures are design context, not existing APIs.

Own `exomonad/actor/src/resident_actor/owned_workbench.rs` task/completion ownership; resident_workbench.rs guard/registration sites 5506–5664,9508–9531,10013–10030,12799–12857; local_actor.rs completion mailbox ownership.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

A5-04 + ARGON-R6-03: migrate continuation-resource deduplication along with the combined custody/token slot, and register `HostInputCustody::Private { lease, lifecycle }` on `HostInputRetirement` without dummy callbacks. Preserve MountedHostInput/BindingLease and call the actual fallible lease acceptance before disarming; failure or lost lifecycle access retains exact cleanup custody. Keep checkpoint disposal tokens in retained obligation slots through refusal/unwind, sharing the existing release/confirm registry owner rather than adding another retirement record. See [Astra round 5](../../../reviews/astra/round-5-handover.md), [Argon round 6](../../../reviews/argon/round-6-type-hygiene-and-anti-jank.md), and the parent contract.

Create the affine guard at OwnedExecution birth with its checkpoint boundary.
At the current source, dispatch constructs OwnedExecution with `private: None`
before the task obtains private admission. Enroll the later runtime-issued private
disposal obligation inside that issuing checkout, before returning it across a
handoff. Use the existing InvocationWork compiler registration and Task 2.2's
issuance/close fence so an in-flight native issuer cannot appear after cleanup
confirms. Move the guard through task, finalization and completion envelopes,
including notification publishing and complete finalization. Do not store it in shared
ExecutionResourceOwners or ExecutionPrivateScope. Those may retain facts and
resource custody after task loss. A non-Clone field in an Arc still has a
last-reference lifetime. The receiving terminal owner acquires the obligation
before the sender disarms; failed mailbox/queue handoff retains it.

Only actual retirement receipts or confirmed transfers disarm outstanding
obligations. Successful publication alone cannot disarm. Drop initiates cleanup
with zero or many holes, closing actual work admission and preserving uncertainty.
Registrations refer to the same lifecycle and exact PublicationDecision allocation.
Before choosing guard fields, trace the real task/finalization/completion structs;
proposed control or cleanup types must be identified as new, not cited as source.

The fcefec3b60 review's eleven-step table identifies useful handoff cuts, but is
not yet an approved carrier migration. Tie each row to its actual containing
struct and completion owner. In particular, close is synchronous; wait through
InvocationWork's retained cleanup/registration path. Publication must transfer
any unfinished private retirement before its disposal slot is disarmed. Preserve
the existing detached `publish_request_notifications` owner and retained notices
instead of adding a competing `ExecutionNotifications` journal. On a rejected
completion message, dropping recovered task custody and invoking abnormal cleanup
must share one claim with the LocalActorState drop path, which can run first.

Any fallible/unwinding retirement borrows the affine capability from its claim.
An Err carrying a consumed capability covers refusal only; it cannot restore
that capability after unwinding. Define receipt/partial-effect retention before
moving the capability through a consuming call. See the
[release adjudication](../../../reviews/astra/runtime-release-adjudication-fcefec.md).

The later Table 1B does not replace the affine task-envelope contract: current
OwnedExecution travels through task/completion closures, not as a stored value
in WorkbenchExecutions. Separate armed-step and armed-finalization guards leave
handoff gaps unless they transfer the same obligation. Include successful send
into a subsequently destroyed mailbox, not only SendErr: the envelope must retain
its cleanup responsibility until application or destruction. Preserve the exact
once-claim shared with LocalActorState's existing abnormal callback. See the
[bounded adjudication](../../../reviews/astra/runtime-bounded-adjudication-4f17.md).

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
other legacy decision-makers remain. The next review must include the concrete transfer table for every success,
refusal, unwind and failed-send path before implementation is released.

