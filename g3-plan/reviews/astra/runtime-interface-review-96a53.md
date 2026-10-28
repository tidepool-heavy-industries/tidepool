# Interface review and three bounded implementation parcels

The bounded releases below remain in effect. The [current stage/shutdown review](runtime-stage-shutdown-review-40.md)
supersedes the remaining interface questions after Argon's next source trace.

Reviewed plan `96a53dfc47e633ce5b9af604bec6de096f008789`, production
`fe31f3cd6fe3b53405009120ab18dfd65b4e85bf`, and
[Argon's three traces](/home/inanna/.gemini/antigravity-cli/brain/9bc29193-195c-4f0d-9905-dc913b8a6eb4/argon_review_96a53dfc47.md).
The [five replacement directions](runtime-replacement-review-1a95.md) stand.
OwnedCheckout is already being implemented and independently reviewed. The
three parcels below can proceed while stage/shutdown lifetime contracts are resolved.

Four Astra-high peers reviewed actual source:
[stage/HOST](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-96-stage.md),
[source action](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-96-source.md),
[shutdown](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-96-shutdown.md),
[independent release challenge](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-96-release.md).
The coordinator directly checked completion admission, pending-write settlement,
scope retirement, serial result handling and startup closure ownership. This is
implementation release, not executed acceptance.

## Released parcels and exact deletions

| Parcel | Owned production boundary | Delete | Evidence required |
|---|---|---|---|
| Common source-action owner | Runtime source_admission.rs: direct lease claim, compiler transaction and publication prerequisite | Duplicate claims/sources/leases inventories and admission/uncertainty loops, including SourceCompilerHolds as a separate owner | Direct/transaction/publication, fencing, origin/hook, shared-gate/late-target, partial-refusal and uncertain settlement controls; affected runtime/actor/host compilation |
| HOST custody sum | Actor resident_workbench.rs: HostInputRetirement plus mount_prepared_host_input's actual construction | Contradictory optional fields/constructor arguments and no-op callbacks | Public acceptance/drop, private acceptance refusal, retired-source/retirement refusal, hidden/visible HOST publication; actor/host compilation and required production cohort |
| Display preview state | Inspection/Tree.hs and DisplayTreeTest.hs | Duplicate four-tuple preview protocol and positional unpack/repack | Owning display_tree_test suite plus initial and selected-subtree undefined WHNF controls, with mutation sensitivity |

All use isolated checkouts at the committed plan base, function-level ownership,
independent candidate review and joined verification. Do not edit active F1 registry
or with_host_machine functions. Preserve existing source/evidence and reuse idle
configured outputs where verified safe. Admit compilation using measured memory
and scratch headroom; no broad cache deletion.

### Source action: preserve admission and close timing

The owning [2.3.2 contract](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md#released-source-action-consolidation)
releases one private affine payload, shared failure-atomic extension and common
ordinary/uncertain settlement across the existing consumers. Exact source/target
custody stays distinct from deduplicated gates; transaction origin, closed state
and hook coordination remain synchronized. Publication transfers the same action.

The first parcel preserves lazy gate admission and context.settle-before-close_sink.
Eager admission changes the existing fenced-source refusal path before its action
can return the rejected value. Extending claims across an arbitrary close sink
also changes when gate quiescence becomes observable. Neither change is required
to replace duplicate ownership. Do not introduce unused counters, closed queues,
notifiers or removal APIs. Those belong with their actual teardown consumer.

Argon's failure-atomic delta, immutable issuer ordering, final uncertainty recheck,
action-completion wake and atomic predecessor retention are accepted requirements
for the later accounting/removal work. A stronger compiler guard must exist before
setup, close further admission and default to Unconfirmed on unwind through the
sink; a guard constructed only inside the close callback misses setup failure.

### HOST sum: enforce the constructor's existing distinction

[Subtask 2.3.1](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.1-guard-and-registrations/SUBTASK.md)
releases this representation change separately from the lifecycle. The actual
mount constructor gives private branches a private lease and no separate write;
the public branch gets a write and no private lease. Encode that distinction in
the constructor and stored sum. Keep MountedHostInput and BindingLease, exact
private write custody and the existing public/private retirement operations.
Current keep_binding already accepts before clearing custody; preserve it.
This does not qualify autonomous cleanup or replace the future execution owner.

### Display state: preserve the lazy outer constructor

The [current scout contract](/srv/swarm/evidence/inanna/g3-cleanup-scouts-20261028/02-haskell.md)
is source-verified at the reviewed base. Give the existing abstract DisplayState
private lazy named fields and make preview produce that shape. Preserve lazy outer
wrappers in newDisplayState and expansion: directly returning preview would force
an undefined tree earlier. Do not also rewrite renderTree's distinct suffix
representation, keys, budget rules, callback behavior or public exports. Require
tests of outer WHNF separately from demanding text, plus existing lazy-tail/key
controls through the declared Haskell target. No serialization/IR change is intended.

## Remaining stage and shutdown corrections

The stage now preserves real proof payloads and irreversible cutoff, but cutoff
must still permit exact already-issued completion/failure settlement. Actual
settle_captured calls ensure_open; simply changing the phase to CleanupOnly can
strand the return the proposal waits for. Keep new-work refusal separate from
settlement under the original issued proof.

PendingHostValueWrite and completed CertifiedPrivateValueWrite need different
settlement operations. Removing a pending id before settle_retired_scope makes
its final settle_pending_host refuse. Record each completed retirement across
recoverable refusal so retry does not demand a binding already removed. Keep
claimed writes with the attempt until its receipt or restoration. DisplaySlot
holds CallbackExecution and RootCustody, not an asserted standalone BindingLease;
prove HOST backing through actual published callback capture and expansion.
The fault attempt still needs a concrete surviving slot/issuer/recipient, not an
alternative named registry/lifecycle location that has not been constructed.

Pre-serial custody issuance is accepted. Its acceptance criterion must include
ordinary completion invocation errors that leave B live. A stale completion must
dispose its own payload without extracting the current actor's shared resources.
A bounded staged/predecessor owner must hold whole existing custody objects;
it cannot also retire current actor/cast placement while their other roots and
continuation owners remain on B. Scope preservation is distinct from source
preservation: release_lexical_scope_resources still drains lexical resources;
the real reaper first proves no live canonical lease. Debt presence does not
authorize that release.

Finally, a coordinator on ActorMachineRegistry is not automatically acyclic:
ChildSessionStartupLease retains a discard closure capturing runner -> machines.
Registry -> coordinator -> retained payload -> startup lease -> runner -> registry
would retain itself. Resolve that real edge in the selected ownership contract.
No additional global claim inventory is needed to describe these corrections.
