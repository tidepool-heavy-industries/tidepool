# Subtask 2.3.1 — Transfer one affine cell cleanup obligation

Status: shared stage/carrier implementation held pending Task 2.2/2.3 review.
The bounded HostInputCustody parcel is joined and independently accepted below.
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

Joined at `1b386ecb5e` plus `c71355651c`, independently of stage disposal and the
affine lifecycle migration. Candidate controls passed 14/14 and public replay
passed. The joined two-case gate passed 2/2; see the
[live evidence](../../../wave-1-checkpoint.md). This does not release stage disposal.

HostInputMount selects the actual public/private constructor path. HostInputCustody
replaces parallel options and dummy callbacks with Public, Private and Disarmed;
MountedHostInput and BindingLease remain common. Public retains its pending write
and real background-retirement action. Private retains PrivateHostInputCustody,
its fallible retirement action and the exact write owned by PrivateHostBindingLease.
Keep failed acceptance/retirement custody and acceptance-before-disarm ordering.
The existing public Drop action and private lease queue remain the cleanup owners;
this parcel adds no stage lifecycle, scheduler or autonomous-cleanup guarantee.

Preserve the resource-owning actor_private_host_custody_test and
actor_host_mount_controls controls, accepted/abandoned private publication cases,
and the real public-constructor replay/Drop and acceptance-refusal coverage. Further
stage migration must use those production constructors without restoring duplicate
fields, dummy callbacks or test-only authority paths.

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

Fallible retirement borrows the capability through one externally retained claim.
That claim owns exact unsettled HOST writes once, outside the admission-owned stage:
PrivateHostMount.execution strongly retains the admission, so storing its pending
write back inside that stage would form a self-cycle. Preserve pending id/kind
until successful retirement and preserve committed progress on later refusal.
Restore cleanup-only stage state and the claim's custody coherently; do not mirror
whole writes in a second inventory or substitute Weak for their actual backing.

Enroll one retained slot bound to the original incarnation before private issuance
escapes its registered operation. The selected terminal owner and exact-incarnation
retention share the slot; they do not mirror its claim. While idle/faulted it owns
the full external claim. Dispatch moves the claim once into a blocking guard and
releases the slot mutex before dispatch/native work; the operation borrows that
guard's claim. Refusal returns the complete claim with cleanup-only stage state.
Dispatch failure, unwind and outer checkout retirement return or transfer the same
payload to the surviving slot. Neither an InFlight marker nor a Faulted summary
may replace the owner. Keep the stage box in exactly one place throughout.

RetainedActorExit currently owns compiler registrations/outcomes, not stage debt;
implement its retained field and the exact-incarnation removal handoff explicitly.
The resulting slot must survive actor/behavior loss and registry replacement, and
retain partial progress through destruction of a faulted session. This replaces
the proposed session-local fault queue; it does not require a complete future
scheduler. Disarm only after actual retirement and outer checkout settlement, or
accepted transfer of the remaining obligations, including those surviving publication.
Never retry the faulted machine.

Task 2.2 owns recorded cleanup authentication of the distinct private lexical
original and compiler-basis World original, each DAG node's actual owner/recorded
epoch under ordered issuer locks, and full inspection revalidation. Its narrow
issued-reservation terminal operation borrows the exact reservation/stage claim
through cleanup checkout. The second declaration with_compiler_machine requests
Active inside checkout, after set_actor_execution; either can refuse before
adoption. Ordinary with_machine repeats the context gate, so it is not this terminal
route. Add no generic cleanup compiler mode or fresh ticket, and preserve existing
failure/drop fallbacks without claiming refusal necessarily strands Active.

The shared value/declaration terminal consumer moves current-unit operations,
effect output and recovered bindings into a non-Committed receipt with the actual
cancellation/failure cause. Prior receipts alone cannot preserve them; do not erase
an executed unit as NotRun, invent a Cancelled operation variant, or project every
cleanup as RequestCancelled. Skip after_tool, trailing work and publication.
Ordinary cleanup cannot manufacture a source-supersession proof. Completed-value
retirement remains distinct from pending-mount settlement. Transfer exact obligations,
not counts, missing queue entries or summaries.

The [stage/shutdown review](../../../reviews/astra/runtime-stage-shutdown-review-0a26.md)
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

Exercise task loss before private issuance/cleanup dispatch, with zero or many
holes, after last resume and after successful completion-mailbox send. On native
fault after partial write retirement, destroy the actor/behavior and session;
the retained recipient must still own exact unresolved payload and progress.
On recoverable refusal, retry without repeating a retired write or losing pending
identity. Drop the remaining real owners and check that no admission/stage cycle
survives. Normal completion schedules no extra cleanup. Production task transfer
is the oracle, not a manually toggled cancellation flag.

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_execution_drop_cleanup_without_observer_checkout --expected-count 1
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. Review the concrete issuing and receiving
owners for success, refusal, unwind and mailbox loss before implementation release.

