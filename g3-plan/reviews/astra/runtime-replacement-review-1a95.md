# Replacement review: release owned checkout, correct the remaining contracts

Current release follow-up: [96a53 interface review](runtime-interface-review-96a53.md).
The owned-checkout release below remains in force.

Reviewed plan `1a95f9761c274175c385a441a197374c8f491dd8`; production source
`fe31f3cd6fe3b53405009120ab18dfd65b4e85bf`. This adjudicates
[Argon's replacement specification](/home/inanna/.gemini/antigravity-cli/brain/9bc29193-195c-4f0d-9905-dc913b8a6eb4/argon_review_1a95f9761c.md).
The five architectural replacements in the [prior contract](runtime-replacement-contract-c2.md)
stand. This review releases one bounded foundation and corrects the remaining
first-consumer interfaces. It does not qualify their implementation or the bundle.

Four Astra-high peers reviewed the actual owning source, with direct coordinator
reads of registry/checkout, HOST acceptance, source retention and serial delivery:
[checkout](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-1a95-checkout.md),
[stage and affine carrier](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-1a95-stage.md),
[scheduler and source action](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-1a95-scheduler.md),
[shutdown](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-1a95-shutdown.md).
These are source/design reviews. No new runtime tests are claimed here.

## Released: replace the detached checkout receipt

[Subtask 2.3.2](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md#released-foundation-owned-detached-checkout)
now releases private Arc-backed registry storage, affine OwnedCheckout, and the
actual with_host_machine consumer. The machine stays boxed and inseparable from
its issuing registry/entry until restore or retirement. The owner spans mutable
setup, blocking dispatch, operation, post-turn inspection and settlement. Its
Drop retires a matching detached entry; stale ownership never mutates a successor.

The deletion is broader than Argon's receipt list: settle_wedged is test-only;
mark_wedged and the Wedged slot/projection/terminal-error branch have no other
production issuer. Remove that dead route with its property-model artifacts,
subject to the complete caller search. Preserve legitimate borrowed Checkout
restoration, FIFO admission, replacement and administrative removal.

Three corrections are mandatory:

1. Keep the owner armed until the registry mutation commits. Perform reason
   conversion before the lock; move displaced slots and generic hole payloads
   outside it before destruction.
2. A registry waiter must be notified even if machine destruction panics. Wake
   outside the lock before destruction, or guarantee notification on unwind.
   Registry observation is not physical cleanup confirmation.
3. Defer generic claim/on_settled and public ticket-admission APIs. No current
   production consumer needs those frameworks. Later placement settlement must
   receive an actual owner-issued result: calling restore does not prove
   restoration when the entry was replaced and the old machine was destroyed.

All split test fixtures migrate with production, including runtime session
integration and actor publication fixtures. Require compilation, deterministic
unwind/cancellation/stale-entry execution, exact-candidate adversarial review and
joined checks. Existing child removal policy is preserved and remains unqualified.

## Corrections inside the accepted replacement architectures

| Target | Retained direction | Required before releasing its first consumer |
|---|---|---|
| 1: private stage | One phase-owned detachable payload; shared admission retains identity and validation | Move actual typed proof payloads intact; refusal restores custody under irreversible cleanup-only authority; fault retains the exact stage/partial effects with a surviving recipient; live-HOST staging retirement uses original execution/write authority |
| 2: affine execution | One non-Clone carrier on OwnedExecution and a real public/private HOST sum | Follow the existing completion closure; preserve every actual mounted input/binding/write owner; remove competing private/hole authority without inventing another task result protocol |
| 3: canonical coordination | Private actor registry with exact-incarnation driver over existing queues | Atomically retain predecessor debt on replacement; define failed-insertion and driver handoff; preserve access cloning's non-cleanup roles |
| 4: source action/removal | One affine action replaces both admission/hold loops; closed-queue final cut | Exact owner/gate sets, delta rollback, publication transfer and full close lifetime; wake on action settlement; observe canonical uncertainty under final issuer exclusion |
| 5: actor shutdown | One live-custody handoff and resident shutdown operation | Issue custody before serial B can be lost; define normal application versus loss transfer; issue exact placement/debt outcomes through actual outer settlement |

### Stage and HOST source corrections

PrivateHostBindingProgress is compiler-issued evidence containing occurrences,
symbols, physical ids, defining scopes and checked artifacts. It cannot become
a counter during the ownership move. Retain SessionVarId-keyed writes,
PendingHostKind and the accepted/applied proof semantics. durable_owner is an
optional RecoveryPublicOwner shared across cells, not an execution identity.

PendingHostValueWrite::accept checks the private phase. Restoring Open after a
terminal cleanup refusal can therefore reopen admission even if the publication
decision was terminated. Restore the payload under the same irreversible cutoff;
preterminal Frozen publication retry has a different contract. Bind the decision
to its original issued capability, never an arbitrary caller-supplied decision.

Settled(Faulted) plus retained source uncertainty is not an owner of partially
retired HOST/native staging. Retain that exact debt across outer checkout failure;
do not retry mutation on the retired machine. A new live-scope staging operation
must authenticate exact writes and preserve callback backing/World metadata;
keep settle_retired_scope's actual dead-scope contract for its genuine callers.

The claimed HostInputRetirement acceptance-order defect is absent. Current
keep_binding calls fallible lease.accept before clearing custody. The closure
bag/no-op branch is real, but Public { CustodyLease } would lose MountedHostInput,
BindingLease and public retirement behavior. The sum must own the actual resources
and preserve the existing refusal guarantee. run_owned_step already carries the
whole OwnedExecution inside OwnedWorkbenchCompletion; no new StepOutcome is needed.

### Source action and final cut

One owner mutex for active/unconfirmed counts fixes the local transition window
in the earlier two-atomic proposal. Counts are acceptable when maintained only by
the affine action; we do not require another action-ID map. Define that action's
exact facts, gate claims and unique issuer membership, failure-atomic extension,
ordinary/uncertain Drop and close-sink lifetime. Keep the once-only supplemental
hook when deleting SourceCompilerHolds. Lock owners by immutable identity(), not
nonexistent owner.session/owner.owner_epoch fields.

Ordinary action completion must wake the canonical cleanup driver even when
factual source/lease Arcs survive. Last-Drop notification alone misses that case.
Also, actual retain_unconfirmed_source_custody methods can append uncertainty
under issuer read without a new action charge. Observing empty before the final
writer, then checking only action counts, can miss that append. Recheck actual
canonical uncertainty under the writer or first migrate every producer through
the enforced action boundary. Keep the same retired-queue guard across empty
check and close; suppress only late releases discharged by whole-machine teardown.

### Shutdown handoff

The serial path gives Box<B> to run, catches its panic, then constructs Lost.
B can already be gone before any ActorStepCompleted envelope exists. A guard
added only to that envelope cannot own its former resources. Conversely, normal
Rejoined behavior still needs those resources during completion and later turns.
Name the live owner installed before serial transfer, its normal acceptance
point and the admitted surviving loss consumer. RetainedActorExit currently
records outcomes/compiler custody; it is not already such a payload driver.

Placement counts plus placement_absent/has_retained_uncertainty booleans do not
define the missing receipt. Exact placement disposal, already-disposed evidence,
stale/unavailable registry state and unrelated session debt must stay distinct.
Carry the actual claim through dispatch, native operation, witnessed settlement
and delivery; retain debt on failure instead of predicting Restored/Retired from
the chosen branch. The actual retained fields are retained_replacements and
ReplacementCustody; shutdown's first await cleans InvocationWork, and
release_session_state owns overlapping normal consumption. Delete these real
routes as the single operation replaces them.

## Next peer work

Implement/review the released checkout parcel now. Argon's useful parallel work
is three small concrete interface proposals: (1) exact stage refusal/fault and
live-HOST settlement; (2) affine source action extension/settlement and the final
uncertainty cut; (3) live B custody before serial loss and exact placement receipt.
Each must map actual constructors, consumers and deleted paths, with one
discriminating failure history. Avoid another global framework or table expansion.
Canonical coordination can be corrected within its current ownership direction.

The [live checkpoint](../../wave-1-checkpoint.md) retains joined evidence. These
plan edits do not change production, qualify final removal, or predict overnight
completion. Remaining compiler migrations and full matrix/bundle gates are open.
