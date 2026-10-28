# Subtask 2.2.2 — One lifecycle and orthogonal terminal facts

Status: returned-program completion accounting joined at `35079040ef`; remaining
shared lifecycle implementation held by the [parent release gate](../TASK.md#release-gate-for-the-shared-lifecycle).
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

2.1 selected return/ordinary resume and 2.2.1 restricted cleanup (`A4-05`, `ARGON-R4-07`, `ARGON-R4-08`); common lifecycle/guard interface reviewed with 2.3 in [Argon round 4](../../../reviews/argon/round-4-response.md).

Own `exomonad/actor/src/resident_actor/owned_workbench.rs` authority/finalization; resident_actor.rs after_tool; source_effect.rs and local_actor/run_control.rs proof transport; runtime returned-after-retirement/write accounting by explicit shared-file handoff.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

One ExecutionLifecycle owns None/Active/CleanupOnly/Settled. Transition before retirement; record continuation drain once. Project committed effects, actual authored writes, synthetic observations, unfinished tail, suffix failure and cleanup independently. Skip after_tool before creating a frame. Cache the terminal receipt for retries. Make workbench nonoptional only with removal of its existing consuming
private-view transition; normalize the local effect-state control to its actual
Arc type. A named ReadyBlockObservation has nonoptional CheckedExpressionLift.
Do not implement the invented two-phase after-tool enum; retain its real
prepare/run/answer/finish lifecycle and the supersession guard. See
[Astra round 6](../../../reviews/astra/round-6-type-contract-review.md).

Delete duplicate private authority fields/OnceLock and independently usable context clones; delete alternate superseded resume and dead presentation cases. Preserve the joined `ReturnedProgramCompletion` and expression-observation
filter that replaced `publication_empty`; do not redispatch that deletion. Preserve unconditional CheckedTurnCompletion::fail. No public-scope execution fallback or empty DiscardedPrivateWrites for an unstarted tail.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

## Publication and cleanup are separate owners

Use the existing `Arc<PublicationDecision>` for commit/cancellation arbitration;
do not add a competing lock or infer cleanup from its phase. At the review base,
the variants are `Running`, `CancellationRequested`,
`CommitClaimed { cancellation_pending }`, `Published` and `Terminated`.
`published_continuing` returns to Running/CancellationRequested while retaining
committed operation receipts. Unknown claim outcome stays unknown. Neither visible
publication nor a returned `Ok` without an actual disposal/transfer receipt may
disarm unrelated finalization obligations.

The affine task guard must remain with the task/finalization/completion envelope;
putting it in shared `ExecutionResourceOwners` would repeat the last-Arc trigger.
Keep resource custody shared where needed and task-loss responsibility affine.
After publication, preserve transferred display/callback scopes and continue
InvocationWork, checkpoint and provider cleanup outside the machine checkout.

## Acceptance and handoff

Bindingless complete return, real writes, unrun tail, earlier observation, suffix failure/cancellation, late cancellation and retry. Retain old context copies to prove they cannot run after transition. Account for all resource holders before claiming lease release.

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_supersession_publication_and_tail_matrix --expected-count 1
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. Existing joined controls remain required. New lifecycle controls await the
reviewed interface; design and source review may proceed while it is held.

