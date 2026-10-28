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

### Replace handoff-by-convention with an owning carrier

One non-Clone field on OwnedExecution travels through the actual worker,
completion envelope, fenced application and finalization. It retains the original
InvocationWork and publication decision and accepts the runtime stage obligation
inside issuance. Adding separate step/finalization guards would preserve the
handoff gap; adding a guard inside shared resource Arcs would preserve the wrong
lifetime. Remove the old cell guard and duplicate private-owner routes as the new
carrier reaches its first production consumer.

Mailbox send acceptance is not application. The envelope retains its obligation
until the fenced recipient owns it; destruction transfers that same obligation to
the retained cleanup owner. During completion.finish().await the application owner
must already hold it. Preserve the current harmless stale-step refusal: disposal
of an obsolete envelope must not consume the live actor's abnormal-retirement
claim. Lost, Owned and Rejoined outcomes have different real payloads; document
the recipient for each rather than treating every completion as a returned B.

Use the existing actor abnormal hook for its terminal/host effects, with one
arbitration point shared by state loss and completion delivery. Late serial-worker
custody must still reach an admitted cleanup consumer after early actor terminal
publication. A once callback plus a retained observation handle does not by itself
provide that consumer.

Fallible retirement borrows the capability through its claim. Refusal/unwind
retains the exact payload and partial-effect receipts. Once the outer machine
owner reports a fault, retain terminal uncertainty without a mutation retry.
Disarm only after settlement or an accepted transfer, including all obligations
that survive publication. Keep the existing notification delivery owner; do not
add a parallel notification journal.

The [replacement review](../../../reviews/astra/runtime-replacement-contract-c2.md)
records source evidence and the remaining release boundaries. Its first vertical
consumer includes ordinary failing-cell finalization, not a fixture-only guard.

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

