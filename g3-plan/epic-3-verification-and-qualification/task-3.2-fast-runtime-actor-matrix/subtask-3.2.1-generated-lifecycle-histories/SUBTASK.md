# Subtask 3.2.1 — Generated lifecycle histories and obligation handoffs

Status: model/test design may proceed; implementation against the new shared
lifecycle awaits Tasks 2.2/2.3 release gates. Parent: [Task 3.2](../TASK.md).
Proposed implementer: Sol high; reviewer: Epic 2 owner plus independent reviewer.
Baseline: c07fc9f467. Upstream contracts: Tasks 2.1–2.3, accepted Wave-0/R6/R7 ([Astra round 7](../../../reviews/astra/round-7-correctness-enforcement.md), [Argon round-7 cross-check](../../../reviews/argon/round-7-crosscheck.md)).

## Ownership and dependency

Own assigned tests/helpers in
`exomonad/actor/src/resident_actor/owned_workbench/model_tests.rs` and the parent's
adjacent fixtures. Runtime controls in
`tidepool/runtime/src/session/activation_input_tests/superseded_execution.rs`
remain assigned with Task 2.1. Implementation owners add any necessary narrow
test barriers to their real transitions; this worker does not concurrently
rewrite source admission or introduce a privileged test-only issuer.
Read [property testing](../../../../docs/property-testing.md) and the operation-specific
commitment laws in the parent implementation tasks.

Design the model before migration settles; integrate once real entry points are
available. This is a bounded extension of the parent's four scenario selectors,
not another general-purpose lifecycle framework or production registry.

## Independent model and observations

Model logical executions, items, effects and settlement obligations. Bind them
to opaque handles returned by genuine issuance, checking identity uniqueness first.
Two admitted executions sharing source A must stay distinct. Compare the model
with actual parked frames, registry release/confirmation records, pending host
writes, workbench terminal receipts and final cleanup observations. Reading only
the new ExecutionLifecycle flags would make the oracle circular.

After each handoff/refusal, every issued settlement obligation is exactly one of:

- Held by its current accountable owner, including temporary in-flight claims.
- Transferred with a receipt to a public/external owner or published checkpoint
  (not released merely because the cell returned). Accepting a private HOST write
  only transfers it into private publication progress; it remains held until its
  owning publication or retirement settles.
- Confirmed released by its owner.
- Retained with explicit uncertainty and a responsible retry/cleanup owner.

These categories concern the terminal obligation, not counts of shared Arcs.
The model tracks identity and authorized transfer, not merely a total resource
count. Use existing registry/owner state; do not add a shadow production ledger.
After process/executor loss, preserve Unconfirmed rather than promising cleanup
that cannot run. Task 3.3 still owns actual cross-process qualification.

## Generated histories

Use a small test operation enum over genuine admission, root/Scope/Green return,
host accept/refusal, checkpoint delivery/release/disposal retry, selected reload,
suffix failure, cancellation, task/completion loss and cleanup retry. Retain
operation-specific outcomes: rejected vs consumed frame, fenced vs retired source,
revoked vs disposed checkpoint, committed effect vs publication/cleanup result.

Reuse immutable prepared programs with fresh mutable executions. Generate short
histories and valid prefixes/suffixes around fixed regressions. Cross-wire real
foreign/stale handles for refusal controls; do not write private state or forge
retirement proofs. Assert prerequisites before fault injection. Refusal can be an
expected result, but setup failures cannot silently skip a requested operation.

Shrink while retaining the relevant two-execution/ownership relationship and
persist the minimal trace/seed through the existing Proptest runner. Record
successful transitions, intended refusals and counts for these required pairs:
refusal->retry, committed reload->suffix failure, transfer->task destruction,
checkpoint revocation->failed disposal->retry, and one execution's failed cleanup
beside another's successful cleanup. Deterministic support checks establish that
every required partition is actually reached.

## Controlled schedules and failure cuts

Sequential generated histories establish transition semantics; controlled
interleavings separately test the claimed race boundaries. Use deterministic
barriers/owner progress events, never sleeps as proof of admission. Relevant cuts:

1. Retirement/grant committed, before answer resume; also the refusal side before
   entering that critical section. Do not await or invoke arbitrary hooks under
   the prefix/private/source locks.
2. Parent completion buffered before Green child entry in the same drive.
3. Task completion prepared before mailbox ownership acceptance.
4. Cleanup obligations claimed; then owners released before final reap/confirmation.
5. Enqueue after the final drain, across checkout settlement and the final wake
   recheck; cancel the async waiter without cancelling the blocking settlement owner.
6. A genuine compiler transaction is still settling when the task disappears;
   separately retain unconfirmed END debt after all finite work packets drop.
7. Claim won before commit result, and visible publication before external cleanup.
   Retained callbacks and confirmed transfers remain usable after task loss.
8. Registry epoch replacement or actor behavior loss while an exact cleanup
   obligation is in flight; preserve its retained owner and unresolved outcome.

At these cuts exercise applicable cancellation, foreign reentry, task/mailbox
drop, refusal or retry. Check the exact operations' legal outcomes, not a blanket
requirement that all errors leave the entire session unchanged. Gates must have
an abandonment path so a failed assertion settles the test's own resources.

For autonomous cleanup, await an owner completion witness before any independent
inspection checkout. Intermediate observations must not reap the resource under
test; use existing nonmutating owner observations or a bounded snapshot at the
actual handoff. Never declare success because the assertion itself ran cleanup.

## Sensitivity, commands and deletion

The parent's missing-grant and zero-hole-trigger mutants remain required. Add
one bounded sensitivity control that prematurely disarms a refused host or
checkpoint obligation: the intermediate ownership assertion must fail before a
later checkout could mask the loss. Preserve the committed receipt and real suffix
failure when cleanup is uncertain. Confirm retry does not rerun reload.

Use the parent's four registered selectors and its runtime controls; no separate
production state machine or framework is added. Planned focused commands include:

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_supersession_publication_and_tail_matrix --expected-count 1
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_execution_cleanup_failure_retains_uncertainty --expected-count 1
```

These selectors are planned additions, not passing evidence. Compile their
actual runtime/actor test consumers and declared fixtures. Retain deterministic
regressions when replacing single-hop helper tests; delete obsolete fixture-only
authority paths. Handoff includes source, commands/counts, seed/replay, operation
coverage, sensitivity, observed schedules and untested concurrency/process cuts.
