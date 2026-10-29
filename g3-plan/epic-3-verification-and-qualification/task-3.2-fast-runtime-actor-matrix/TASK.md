# Task 3.2 — Return, settlement and task-loss oracle

Status: matrix incomplete; targeted joined controls are recorded in the
[live ledger](../../wave-1-checkpoint.md). Parent: [Epic 3](../EPIC.md).
Runtime replacement review base: `fe31f3cd6f`; HOST custody sum joined at
`c71355651c`. Older anchors are historical.
Dependencies: design alongside 2.1–2.3; their integrated candidate for acceptance.
Parcel: [3.2.1 generated lifecycle histories](subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md)
owns the independent obligation model and deterministic handoff schedules used by
these same production-entry tests.

## Owned paths and read-only contracts

tidepool/runtime/src/session/activation_input_tests/superseded_execution.rs:
634–940; exomonad/actor/src/resident_actor/owned_workbench/model_tests.rs;
resident_tools.rs tests (1929 onward); adjacent real Haskell fixtures and
generated build declarations. Read admission.rs:3171–3217, 3410–3452, 5178–5330,
owned workbench dispatch, actual generation publication and replay owner.
Read exomonad/actor/lifecycle-tests.md: a component publication decision does
not establish hosted Reload.

## Required production-entry test interfaces

Add these exact unit selectors under owned_workbench::model_tests:

- g3_supersession_publication_and_tail_matrix
- g3_retired_execution_rejects_new_admission_and_after_tool
- g3_execution_drop_cleanup_without_observer_checkout
- g3_execution_cleanup_failure_retains_uncertainty

Each drives actual dispatch_owned_workbench/its production entry rather than a
standalone state enum. A small scenario table may share immutable prepared
fixtures; fresh machines and real source/admission issuers own each run.
Reference expectations come from the scenario's writes/effects/unrun items, not
from the implementation's flags. Keep explicit coverage counts for every row.

## Matrix and observations

1. Direct, ScopeRun and Green reload; root completion remains affine and children
   carry only CheckedItemBorrow (no root completion clone). Pure suffix, throwing suffix, cancellation and another
   already-prepared suffix suspension each consume only the authorized return.
2. Complete bindingless return -> Committed/GenerationReset. Prior authored
   declaration/value/accepted host write -> rejected publication with real names.
   reload; trailing unit -> Rejected/NotRun and zero invented discarded writes.
   Earlier expression observations must not create authored-write receipts.
3. Fake Right ReloadOutcome, foreign execution, stale source and refused
   retirement do not grant return. Refusal occurs before consuming the hole.
   No fresh compilation/mount/after_tool or automatic rebinding to B.
4. Nonempty checkpoint capture before reload/failure; late cancellation during
   commit; repeated finalization. One continuation drain, exact owned checkpoint
   retirement, no DeadScope and no duplicate after_tool frame.
5. Actual task destruction with N parked holes, zero holes after last resume,
   an unaccepted `PrivateHostBindingLease` (`HostInputRetirement` before Step 4,
   `ARGON-R3-02`), a nonempty checkpoint boundary before `begin_workbench_finalization`
   (`ARGON-R3-04`), and completion mailbox loss. Confirm cleanup autonomously
   before any observer checkout can trigger reaping. Assert scopes, roots,
   staged interfaces and checkpoint/source leases settled (`ARGON-R3-03`).
6. Queue/checkout failure, missing session, interrupted cleanup and retry retain
   Unconfirmed plus remaining obligations. Earlier sleep expiry/continuing
   publication cannot mask later uncertainty. Normal completion schedules no
   extra drop cleanup.
7. Same execution retry returns its terminal result and committed reload receipt;
   no second reload effect or successor generation is produced.
8. Forward admission rejects a stale stored epoch; exact cleanup separately
   authenticates the issued capability and canonical recorded epoch under its
   reviewed transition. Another execution's scope/hole never grants that authority,
   even in the same live session. Test ordinary pre-reload abandonment separately
   from proof-validated supersession. Panic during cleanup must run the specified
   unwind teardown or retain observable Unconfirmed; it cannot silently skip reap.
   Exercise the lock protocol's contested empty-program/retirement boundaries,
   without claiming a source lock-order inversion alone proves reachable deadlock.

A5-03/04 cases are mandatory within this matrix: Scope-under-Green and
Green-under-Scope; ordinary child entry after parent completion in the same drive;
reload refusal from that completed parent; checkpoint validation failure and panic
with the disposal token still owned for retry; exact execution cleanup isolation
when another execution shares the source and retains a pending host write.

The [R6 type migrations](../../reviews/astra/round-6-type-contract-review.md)
must preserve their existing transition/refusal controls: private host acceptance
calls the fallible lease accept before disarming cleanup; a refused acceptance
retains the obligation. Checkpoint tokens retain canonical issued spelling and
foreign-namespace/unavailable/wrong-session/phase distinctions. Exercise both
Open and Freezing publication windows, and an independently delivered checkpoint
followed by boundary failure (already-published custody stays published). The
captured-scope record must identify its actual detached capsule, not its parent.
Extend the owning focused controls where these cases fit; do not duplicate the
full dispatch matrix solely for renamed fields.

Preserve the suffix's real failure and operation receipt when cleanup fails.
Observe resource release through owner completion plus independent state, not
Arc counts. Do not wait for a subsequent unrelated cell to hide delayed cleanup.

## Current ownership-boundary acceptance additions

These histories refine the existing matrix; they are not evidence of passing
full qualification. The owning Task 2.2/2.3 release gates decide when their
implementation may proceed. The [current stage/shutdown review](../../reviews/astra/runtime-stage-shutdown-review-0a26.md)
sharpens the issued-owner, packet and placement boundaries below.

| Boundary | Discriminating history and oracle |
|---|---|
| Finite compiler work / retained facts | Keep completed snapshot, admission, CellCheck and prefix facts alive after a genuine zero-capture program; new work residency must be gone. Separately retain real captured values and check their legitimate binding custody. Preserve the unchanged superseded-return 2-versus-0 regression. |
| Detached compiler settlement | Cancel/error/unwind reused, cold-private and cold-ordinary host operations and the standalone runtime convenience compiler. Keep counted residency through transaction context settlement and close sink; preserve uncertain source debt after unconfirmed END. |
| Activation renderer | Cover Wait and Produce with caller cancellation before final preview validation, plus actual compiler END. No standing token in cached/retained preview facts. |
| Affine abandonment | Zero-hole loss before first park and after last resume, with dropped HOST debt and a real live holder. A queued or already-claimed pending write is not a live external lease. Cross CleanupOnly during actual capture and declaration completion: the issued owner settles once while new items, HOST acceptance and publication refuse. |
| Stage epochs and World | Retain an exact old-epoch stage across owner advancement, then issue distinct new-epoch work. Authenticate old cleanup against its recorded source owner without refreshing the stamp or granting new work. Separately vary original-source validity and World association/currentness; source identity is not a valid World, and World metadata is not cleanup authority. Foreign execution, library, scope and incarnation controls must leave both stages intact. |
| Issued checked return | Cut off after declaration compilation but before its second checkout/completion, as well as during capture. The exact issued owner can settle/discard under cutoff without installing bindings or declarations. Ordinary discard must not emit Committed/GenerationReset, invoke after_tool, run the trailing item or manufacture a supersession proof. Preserve the actual failure/NotRun result through finalization. |
| Terminal item evidence | Discard after a current-unit committed or uncertain effect. Preserve that unit's operation receipts, explicit output, recovered bindings and actual failure/cancellation cause; an empty NotRun receipt cannot replace work already performed. |
| Stage claim and fault | Claim a pending write, refuse and retry without removing pending accounting early. Retire completed v1 before v2 defers; retry must not query v1's deleted binding. Fault after partial effects, destroy the actor journal and native session, and inspect the actual survivor's unresolved payload. Drop all genuine holders and detect admission/write or cleanup/payload cycles. |
| Publication cuts | Lose the async caller after actual commit claim, and after visible publication before cleanup. The surviving claim owner resolves the commit; retain Unknown while unresolved. Preserve committed receipts and durability obligations. Keep the direct callback lexical-lifetime control, and add actual ActorDisplays publication→cell suffix failure/task loss→registry expansion, plus refused/unconfirmed display cases. |
| Scheduler | Enqueue around last drain/settlement/final recheck; cancel the async waiter; block/release a holder; replace the entry epoch; panic in drain/inspection. Observe single-driver and single-receipt behavior, no spin and no lost obligations. |
| Behavior loss | Exercise serial panic, rejected/accepted-then-dropped completion and independent stale Rejoined. The existing B owns its armed packet; ordinary invocation Err and Park leave it usable. Cancel completion application after B restoration and distinguish surviving state from state destruction; do not assume cancellation calls normal shutdown. Cancel the actual pre-await shutdown extraction and retain its packet/tail. |
| Replacement packet intake | At shutdown, close/drain a staged receiver in both send orders, including a buffered armed ReplacementCustody. Also fail workspace validation or source adoption after normal activation receives it. The destination accepts responsibility before disarm; stored payload has no nested sink path back to its retaining inbox. Preserve normal commit/send-before-activation ordering. |
| Retained packet and successor | Drop the last producer, forget actor metadata, then release the last actor-run owner only through an explicit retained-custody transfer. Inspect the receiving owner's exact payload, not an Unconfirmed summary or a leaked cycle. Refuse/lose an unsent successor abort reply: retain the pending candidate and committed workspace relationship without publishing successful successor evidence. Retained acceptance is not placement disposal. |
| Placement settlement | Preserve every Some(boot) discriminator, including Workbench. Defer with a callback/shared source gate and expand the callback; debt cannot fence admission. Hold a real native RootCustody value handle in the selected realm; empty parked-frame and lexical-share observations must not hide that holder. Distinguish siblings, independent descendant gates, ROOT/dead scopes, exact retry, stale incarnation and partial effects; receipt covers both enrolled realm and lexical responsibility. |
| Placement lock boundary | Queue lexical release before the writer-held transition and detect public-drain reentry. Use real continuation observers and external Any payload destructors that reenter source ownership; callbacks/destructors must run after the writer is released, while the owning result retains their exact effects. A renamed no-drain helper alone does not prove a safe leaf operation. |
| Released realm reconciliation | Close a realm containing two real parked frames while a sibling survives; panic in the first Retired observer. Before any observer checkout or cleanup getter, resident parked IDs must match surviving native IDs. Preserve ordinary per-entry notification-before-drop order and counts. This qualifies existing close_realm coherence, not placement eligibility or durable cleanup receipts. |
| Removal | Count originals and targets in uncertain source custody; release-before-count ordering and post-zero second drain; old waiter/new epoch refusal. Preserve A/B/C checkpoint and predecessor/successor session lifetimes. |

For each controlled schedule, establish the cut using a real owner event/barrier.
A diagnostic Unknown flag is insufficient if the only capability was discarded.
Observer inspection must not perform the claimed autonomous cleanup. Generated
histories model available retry authority and legitimate transfers, not merely
whether a scope or queue is empty.

The [fcefec3b60 release review](../../reviews/astra/runtime-release-adjudication-fcefec.md)
adds the following discriminators to these same owning rows, without claiming
new passing tests or releasing the held lifecycle:

- Freeze private publication, then cancel before commit claim; separately lose
  the caller with an unresolved claim. Frozen intent is not a committed result.
- Keep a callback lexical share, a frozen-intent share and uncertain-source custody
  in separate histories; surviving Arc counts must not classify them all as
  transferred callbacks. Publish an actual display depending on hidden private
  input and accepted visible HOST values, then fail the suffix, dispose staging,
  collect and expand through the registry.
- Fail or unwind retirement with the capability already claimed; retain it and
  any partial-effect receipt. Exercise queue debt versus a genuine external HOST
  holder, including already-applied accepted progress and a changed owner epoch.
- Drop a blocked holder and request drain while its driver is parked; separately
  check the machine in between Busy observation and parking. Test no-progress
  termination and AgentForget/entry replacement with unresolved debt.
- Cancel retained-predecessor cleanup after roots drop but before placement
  receipt. Exercise both orders of the existing abnormal callback and rejected
  serial completion; retain once-only claims, exact successor ownership and
  terminal publication before workspace projection.
- Exercise mixed callback custody and uncertain compiler END without revoking
  the callback's source admission or dropping uncertainty. Preserve the frozen
  selection across eligible retry, then dispose its terminal custody exactly once.
- Accept a serial completion into a mailbox that is destroyed before application;
  retain its cleanup claim. Race staged custody send with receiver shutdown after
  an Empty observation, and require a settled producer/receiver handoff.
- Queue lexical release immediately before the final-zero issuer fence; detect
  lock reentry rather than waiting on a hang. Treat native panic as retained
  uncertainty on a retired machine, not permission for same-machine mutation retry.

The [replacement contract](../../reviews/astra/runtime-replacement-contract-c2.md)
adds ownership discriminators to the same matrix:

- Keep a shared admission handle after terminal staging transfer; producer-owned
  leases and writes must be released while genuine callback/frozen-attempt custody
  remains valid. Tests must detect retaining the old whole stage behind new types.
- Reconstruct independent access wrappers over one registry and enqueue through
  each; observe one canonical drain owner. Refuse a ticket from a second registry
  even when session id and numeric epoch match.
- Admit sources/targets from distinct issuers sharing a gate, then add a target
  later in the transaction. Exercise partial refusal and uncertain settlement;
  owner membership and settlement must come from the common action issuer.
- Cancel after operation return but before machine receipt settlement. The owned
  checkout must retain the machine and cleanup attempt; injecting a post-operation
  drain/inspection panic cannot strand Running or enable a concurrent retry.
- Reject a stale completion while the current actor stays live. Separately destroy
  an accepted envelope and lose actor state before its serial worker returns;
  the exact payload must reach its surviving teardown owner.
- Take staged boot custody before the first await, then cancel shutdown; preserve
  whole-placement versus realm-only policy. Exercise idempotent placement counts
  separately from source uncertainty and actual confirmed cleanup.

Alongside behavioral results, review deleted production callers and the joined
ownership graph. A new abstraction with the old classifier/worker still active
fails replacement acceptance even when focused tests pass. No new passing evidence
is claimed for these required histories.

## Released actor-registry consolidation gate

The bounded consolidation is released through its owning 2.3.2 contract; these
controls qualify that candidate, not new final-removal policy. Construct fresh
access wrappers A and B independently over the same actor registry, without
calling sharing(). Provision/enroll the child through A, hold real native or
HOST custody, and request teardown through B. Observe the same child lifecycle,
sole pending teardown owner and actual wake after the holder releases. Repeat
through production HOST-retirement and parked-continuation cleanup consumers,
not a helper that directly copies the maps or signals the worker.

Use two different registries with equal SessionId/epoch values as a negative
control: work, eligibility and wakes must remain isolated. Preserve existing
shared/dedicated eligibility, live-actor/checkpoint retention, refusal behavior
and teardown policy. Compile the affected actor/runtime/host consumers and run
nonzero counted cases on the exact candidate, then joined controls. Canonical
storage and one pending owner do not establish the still-held source uncertainty,
placement-receipt or final-zero removal proof.

## Executable gates

In addition to the fixed regression rows, 3.2.1 generates short histories and
checks each issued obligation after intermediate transfers/refusals. A
receipt-confirmed transfer to a public/external owner or a published checkpoint is
not a leak; an accepted private HOST write remains private publication progress
until its owning publication or retirement settles. Failed cleanup retains
explicit responsibility. Compare against independent registry,
hole, pending-write and receipt observations, not just the new lifecycle flags.
Keep sequential transition claims separate from the controlled race schedules.
The parent's existing four selectors host this coverage; no separate general
state-machine framework or production obligation registry is introduced.

New selectors (to be implemented; not passing evidence):

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_supersession_publication_and_tail_matrix --expected-count 1
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_retired_execution_rejects_new_admission_and_after_tool --expected-count 1
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_execution_drop_cleanup_without_observer_checkout --expected-count 1
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_execution_cleanup_failure_retains_uncertainty --expected-count 1
```

Also run 2.1's four runtime controls and compile the joined consumers:

```sh
swarm-build just build //exomonad/actor:exomonad_actor_unit_tests //exomonad/host:exomonad_host //exomonad/host:exomonad_host_unit_tests
swarm-build just test-native //exomonad/actor:actor_notebook_contract_tests
```

The named notebook cohort supplies required Rooted resources and owns its five
selectors: do not append filters. Runtime unit commands compile its cfg(test)
target separately; host compilation does not cover it. These are component/cluster
gates, not frozen hosted qualification. Record actual duration and resources.

## Deletion, sensitivity and independent review

Remove old hole-specific/empty-checkpoint workaround tests after moving their
meaningful obligations to the new owner. No fixture writes private state to
simulate committed retirement. No new test-only privilege issuer.

Reviewer removes/disables the zero-hole cleanup trigger or selected-item seal
in an isolated mutant and requires the intended test to fail. Test genuine task
destruction, not only setting a cancellation flag. Cover task-to-mailbox transfer
and cloned stale contexts. Replay guarantees after process crash remain task 3.3;
the in-process matrix must not claim them.

