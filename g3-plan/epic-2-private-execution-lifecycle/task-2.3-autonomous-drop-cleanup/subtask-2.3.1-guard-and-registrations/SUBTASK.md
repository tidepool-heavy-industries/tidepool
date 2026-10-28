# Subtask 2.3.1 — Transfer one affine cell cleanup obligation

Status: shared stage/carrier implementation held pending Task 2.2/2.3 review.
Only the bounded HostInputCustody representation parcel below is released.
Parent: [task contract](../TASK.md).
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

The shared lifecycle is not implemented at `35079040ef`. Review its runtime
abandonment capability, this affine handoff and 2.3.2's canonical drain as one
contract. Older Round-4 signatures are design context, not existing APIs.

Own `exomonad/actor/src/resident_actor/owned_workbench.rs` task/completion ownership; resident_workbench.rs guard/registration sites 5506–5664,9508–9531,10013–10030,12799–12857; local_actor.rs completion mailbox ownership.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Released HostInputCustody representation parcel

**Released independently of stage disposal and the affine lifecycle migration.**
Own HostInputRetirement::new, with_write, keep_binding, retire_for_publication and
Drop, the sole production constructor in mount_prepared_host_input, and directly
affected tests in resident_workbench.rs. Preserve common MountedHostInput and
BindingLease fields. Encode public/private choice in the constructor's typed
argument, replacing parallel Options and dummy callbacks:

- Public retains its optional PendingHostValueWrite and real background_retire
  callback.
- Private retains actual PrivateHostInputCustody and its existing fallible
  retire_private callback. Its PrivateHostBindingLease owns the exact pending write.

Both private mount branches currently supply private custody with write=None;
the public branch supplies write=Some with no private custody. There is no duplicate
private write to discard. Enforce that issuer invariant in the variant constructors;
preserve any additional discovered caller's real custody until its invariant is
proved. A consumed/disarmed state may remain explicit. Keep shared-lease aliasing
needed by the current retirement callback without introducing a self-cycle.

Current keep_binding already calls fallible lease.accept before clearing custody.
Preserve acceptance refusal, retirement refusal, successful disarm and exactly-once
Drop behavior. Existing public background retirement and private lease queueing stay
unchanged; this parcel introduces no lifecycle owner, scheduler or autonomous-cleanup
guarantee. CustodyLease accounting cannot replace BindingLease or a retirement
operation. There is no current accept callback field or acceptance-order defect.

Compile the changed actor test target and directly affected hosted consumers under
the crate guide. Run the declared resource-owning controls:

```sh
swarm-build just test-native //exomonad/actor:actor_private_host_custody_test
swarm-build just test-native //exomonad/actor:actor_host_mount_controls
```

These select three rooted private-custody cases and two mount cases respectively;
require actual nonzero execution. Preserve the request_tests controls
private_input_retirement_refusal_retains_original_cleanup_owner and
retired_source_private_inputs_retire_through_cleanup_checkout. The relevant
publication controls abandoned_visible_host_mount_repairs_private_world_and_allows_publication,
hidden_private_input_retires_then_allows_publication and
host_only_private_execution_publishes_its_exact_retained_text are registered in
actor_n2_publication_tests; use their supported resource-owning runner.
Add or identify real public-constructor accepted/Drop coverage and keep_binding
acceptance-refusal coverage; retirement refusal alone does not test either branch.
Migrate field-inspecting tests to the variants without compatibility fields or
production test escape hatches. Independent candidate review must trace constructor,
with_write, acceptance, explicit retirement and Drop before integration.

## Held lifecycle replacement and deletion gate

Migrate continuation-resource deduplication with the combined custody/token slot.
The later private branch uses the same lifecycle obligation; that migration is not
part of the released sum. Keep checkpoint disposal tokens in retained obligation
slots through refusal/unwind, using the existing release/confirm registry owner
rather than another record.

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
completion envelope, fenced application and finalization. Current run_owned_step
moves OwnedExecution into its future and captures the whole owner in the returned
OwnedWorkbenchCompletion closure. Carry the guard through that path; do not invent
a StepOutcome protocol to describe existing source. Current private ownership is
`Option<Arc<ExecutionPrivateScope>>`, workbench is `Option<ResidentActorWorkbench>`,
and resource enrollment is retain_private. Make workbench nonoptional together
with deleting consuming with_private_execution and its duplicate private view.

The carrier retains the original InvocationWork and publication decision and
accepts the stage obligation inside the registered actor issuing operation. The
runtime begin_private_execution_with_world helper exists; the actor enrollment
fence belongs in begin_private_execution's with_compiler_world/on_installed path.
Preserve current invocation/model cancellation and real checkpoint/hole obligations.
Separate step/finalization guards preserve the handoff gap; a guard inside shared
resource Arcs preserves the wrong lifetime. Remove the old cell guard and duplicate
private-owner routes as this carrier reaches its first production consumer.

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

Fallible retirement borrows the capability through its claim. Recoverable refusal
restores the exact payload under irreversible cleanup-only authority. Unwind or
native fault retains the taken stage, HOST debt and partial-effect evidence through
the outer checkout settlement or a confirmed transfer to a retained recipient.
A Faulted summary or source-custody retention alone cannot replace that owner;
never retry mutation on the faulted machine. The retained attempt requires one
concrete typed slot and issuer on the canonical incarnation owner before dispatch,
with the same unresolved payload retained after actor loss or registry replacement.
An actor-future-local claim or an unnamed registry/lifecycle slot is insufficient.
Disarm only after settlement or an accepted transfer, including obligations surviving
publication. Keep the existing notification delivery owner rather than another journal.

Task 2.2 owns the runtime completion distinction: CleanupOnly rejects new work but
must settle the exact already-issued checked owner. Native write retirement retains
pending identity until success and exact claimed-write/progress custody across
recoverable refusal. Completed-value retirement is not pending-mount settlement.
The carrier transfers these real obligations rather than reconstructing them from
counts, missing queue entries or a Faulted summary.

The [interface review](../../../reviews/astra/runtime-interface-review-96a53.md)
records source evidence and release boundaries. This stage/carrier consumer remains
held independently of both the owned-checkout foundation and the HostInputCustody
representation parcel. Its first vertical consumer includes ordinary failing-cell
finalization, not a fixture-only guard.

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

