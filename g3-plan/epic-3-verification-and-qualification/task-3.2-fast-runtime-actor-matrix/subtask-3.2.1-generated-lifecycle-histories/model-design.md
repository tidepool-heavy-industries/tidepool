# Generated lifecycle history model

Historical broader design, deferred from the reliable interactive core. The
[current subtask](SUBTASK.md) governs any bounded reuse; this document is not an
active dispatch or a full-matrix release prerequisite.

Design checkpoint for Task 3.2.1. Exact inspected source:
`331c7ad23745662803a35000eacf1f0753d9cbdd`; production contract baseline:
`c07fc9f467`. This note specifies tests pending the Task 2.1–2.3 production
interfaces. It does not report compiled tests, executed histories, accepted
interleavings, or hosted qualification. The implementation pause in the task
document has been lifted for Wave 1; this parcel owns this design note only
until tests are separately assigned.

## 1. What does the independent model predict?

The model is a small list of issued facts and operation results beside the four
Task 3.2 selectors. It is not a second implementation of `ExecutionLifecycle`.
Logical identities are allocated by the driver before invoking production:
execution E, item (E, ordinal), hole H, host input W, checkpoint C, and obligation O.
On successful issuance, bind the logical identity to the opaque production handle
only after checking uniqueness against all still-retained identities. In
particular, E0 and E1 share source A but must have distinct private admissions,
scopes and hole owners. Equal payload, actor, or source does not identify an
execution. Checkpoint and detached-scope identities are also separate.

The expected execution record retains independent dimensions:

- The requested item sequence, authored declaration/value names, expression
  observations, accepted host names, and items actually run.
- Root-item state: not admitted, parked, returned, failed, or unrun suffix.
  Child relationships retain the exact root item and effective synchronous or
  Green borrow kind; they never acquire root completion authority.
- Source state: open, fenced, or retired; the exact selected retirement attempt
  and the committed reload operation, if any. A fence refusal does not reopen A.
- Publication result, semantic failure/cancellation, committed operation receipts,
  and cleanup result as separate facts. A cleanup error cannot overwrite a suffix
  error or convert a committed reload into a rejected effect.
- Settlement obligations and their responsible owners at each observed cut.

Each issued obligation has exactly one of these descriptions at an observed cut:

| State | Evidence required |
| --- | --- |
| Held(owner) | The named owner still retains the exact obligation, including an in-flight claim. |
| Transferred(owner, commitment) | The actual recipient accepted that obligation; record both recipient and commitment. |
| Released(receipt) | Its owner recorded successful physical settlement of that exact obligation. |
| Uncertain(owner, cause) | A responsible retry/cleanup owner retains the remainder and the failure or lost-confirmation distinction. |

These are states of settlement responsibility, not Arc cardinalities. Borrowed
handles may coexist with an affine terminal claim. Transfer is observable history:
keep checking the receiving owner after the sender releases its claim. If a
transfer leads to another settlement obligation in an existing owner, retain the
relationship between those obligations rather than counting it as a release.
No new production registry, authority constructor, or shadow ledger is needed.

Operation laws are deliberately different:

| Operation | Model transition and refusal law |
| --- | --- |
| Retire selected source/item | Retirement plus grant commits together. Refusal preserves the fence and grants nothing. Cancellation after commitment preserves the retirement and receipt. |
| Ordinary reentry | Rejected validation/answer retains H; a consumed frame is never recreated after a later failure. Only the selected root item and valid child borrow may return. |
| Accept private host | `accept()` success transfers W into accepted host progress before sender disarm. Refusal retains the same W and lease for cleanup. Acceptance is not release. |
| Deliver checkpoint | Successful delivery transfers C to the registry's published responsibility. Later cell-boundary failure affects only still-pending captures. |
| Release checkpoint | Revocation prevents new admission immediately. Failed disposal keeps the same issued disposal authority for retry; only successful retirement and acknowledgement release it. |
| Terminal cleanup | Revoke execution admission, then settle remaining obligations. Partial progress stays recorded; failure or unwind retains the remainder. Missing machine/executor is uncertainty, never a release receipt. |
| Exact execution retry | Return the retained terminal outcome and committed operations. Neither reload nor already-successful disposal executes again. |

Terminal cleanup has an explicit order: abort/drain all still-owned parked
continuations (Step 2) before superseded private settlement (Step 4). A rejected
return retains its exact parked frame and affine completion obligation. Step 4
must refuse until the actual abort/drain settles that obligation; the return
refusal does not release it. Retire unaccepted host leases before Step 4 too.
Failures preserve the remaining obligations and already-recorded partial progress.
This precondition is source-checked in the
[Wave-1 review](../../../reviews/argon/wave-1-checkpoint-review.md).

For publication, compute expected writes from the authored scenario and actual
successful host acceptances, not from item count, compiler progress, lifecycle
flags, or rendered names. A complete bindingless authorized return is committed
with generation reset. Unrun trailing units are NotRun and reject publication
without invented discarded writes. Prior expression observations are not authored
writes. Failed/cancelled suffixes retain their real outcome and reload receipt.

## 2. Which issuers and observations make this a production-entry test?

These are source anchors at the exact inspected revision; planned replacements
are identified explicitly. The driver must migrate to real interfaces once
available, without preserving obsolete routes as compatibility helpers.

| Fact | Existing owner / production path | Driver obligation |
| --- | --- | --- |
| Authored cell admission | `ResidentKernelBehavior::dispatch_owned_workbench`, `preflight_workbench`, `WorkbenchExecutions::admit_source_invocation` in `resident_actor/owned_workbench.rs` | Use the selected installed actor request/endpoint and genuine source admission. The local `model_tests::execution` fixture uses `for_inspection`, has no mounted machine, and cannot issue positive private execution authority. |
| Private scope | `ResidentActorRunner::begin_private_execution` in `resident_workbench.rs`, then resident `begin_private_execution` | Keep returned exact private admission; do not write private state or synthesize source authority. |
| Checked item/root return | `admit_checked_item`, `turn::consume_cell_program_item`, actual resident run and suspension | Reuse immutable prepared programs with fresh mutable executions. Root return uses Task 2.1's planned `PrivateExecutionAdmission::capture_checked_return_owner`; baseline resident leaf scan is being removed. |
| Child return | Actual ScopeRun/AsyncSpawn callback construction and `run_owned_scope_callback`; Task 2.1's planned `CheckedItemBorrow` transport | Keep immediate parent custody and root-item identity distinct. Scope-under-Green stays Green; spawning under Scope promotes to Green. No ambient active-item lookup. |
| Reload | Installed source effect in `resident_actor/source_effect.rs` and the real source publication/retirement issuer | A fake Right ReloadOutcome is a refusal control only. Retain actual operation receipt and successor identity. |
| Host input | `HostInputRetirement::keep_binding` in `resident_workbench.rs`, `PrivateHostBindingLease::accept` | Both Open and Freezing publication windows need valid acceptances; failures must reach this boundary with a real lease. Task 2.2 replaces host alternatives with `HostInputCustody`. |
| Checkpoint capture/delivery | Actual capture effect, `capture_retained_context_scope`, `ActorAdmissionRegistry::settle_checkpoint` | Task 2.2's `CapturedCheckpointScope` must pair the same detached capsule and disposal owner. Do not use registry-only empty/unretained capture as the positive fixture. |
| Checkpoint revoke/dispose | `release_checkpoint`, `confirm_checkpoint_release`, `pending_release_scopes` in `lineage.rs`; Task 2.2's restricted borrowed disposal operation | Preserve canonical token spelling, namespace/session/phase refusal ordering, exact disposal identity, and retry ownership. |
| Task/completion handoff | `OwnedActorTask::into_execution`, `OwnedActorCompletion`, `spawn_actor_task`, `KernelMessage::ActorStepCompleted` | Move one affine guard task → completion → envelope. Queue ownership and matching-step application are distinct. Failed enqueue, stale envelope and actor stop must drop/retain the real claim. |
| Cleanup | Planned `ExecutionLifecycleGuard` and `with_execution_cleanup` into `ResidentSession::with_cleanup_owner` | Cleanup uses exact session/epoch/handle authority, never captured active context. Ordinary abandonment has no supersession proof; superseded settlement requires its actual proof. |

The existing runtime `start_parked_return` fixture demonstrates genuine checked
item admission and execution, and `retire_return` demonstrates the actual fence
issuer. Its compiler/source fixture premises must remain explicit. These runtime
controls stay with Task 2.1; the actor matrix must still enter dispatch rather
than only exercise these lower-level helpers.

Independent observations have different costs and boundaries:

| Observation | Permitted use / missing support |
| --- | --- |
| `parked_holes`, `parked_realm_named`, `parked_count`, `stowed_roots_count` | Nonmutating resident reads. Relate exact issued H to the registered frame and owner token. Global counts alone do not establish execution isolation. |
| `pending_release_scopes(session)` and existing checkpoint phase watch | Nonmutating registry reads. They establish pending physical disposal or published/released phase, not confirmed retirement merely from absence. A bounded read-only snapshot inside `lineage.rs` is needed for exact pending/confirmed disposal evidence without cloning a scope lease. |
| Real workbench response/failure and retained `WorkbenchExecutions` result | Establish item outcomes, actual authored names, after-tool invocation count and committed operation receipts. Retry must observe the retained result without redispatching. |
| Runtime pending host queue | Inspect the real `custody_cleanup.private_host_bindings`, joining `write.private_mount_owner()` to the weak exact E identity. `facts.original_source` and `custody_cleanup.unresolved` are insufficient. Include the E1 pending-write control while E0 cleans successfully. |
| Scope/root/staged-interface state | Capture a bounded owner snapshot from resident state, distinguishing parked roots, persistent roots, value handles, scope/binding/interface identities and pending queues. Class counts may supplement exact known identities; unrelated machine resources need not be empty. |
| Completion of autonomous drain | Await the retained owner completion witness **after** wrapper final reap and exact inspection. Queue acceptance, Drop callback execution, or sleep expiry is not that witness. |

At this baseline, `ResidentSession::value_handle_count(&mut self)` and
`persistent_roots_count(&mut self)` both call `settle_dropped_custody`.
`set_actor_execution` also reaps. Therefore none can be an intermediate
observation proving autonomous cleanup. A fresh `with_machine` observation can
likewise change the result and is forbidden before that proof.

Required narrow observation seam: the runtime owner captures immutable IDs,
counts and typed per-obligation receipts from actual state while still holding
its original exact checkout, after the final reap. Publish that bounded snapshot
with the completion witness. For the pre-reap cut, capture actual state before
reaping and before releasing that checkout. Do not expose a mutable session,
clone a private scope lease, or derive this snapshot solely from lifecycle done
bits. Test support may read private owner state beside the owning tests; it may
not issue, settle, or repair authority. Production owners implement these seams.

Negative controls cross-wire genuinely issued foreign execution/hole/scope,
wrong-session checkpoint, another namespace's real token, stale retained owner
epoch and refused fence. They assert the intended boundary was reached. Invalid
fixture setup is a failure, never a silently skipped operation.

## 3. Which controlled schedules test the race claims?

Sequential generated histories check transition laws only. The following
deterministic schedules supplement them; no sleep establishes admission. Narrow
test gates belong to the owner of the transition, not to a model-side imitation.

| Cut and actual owner | State established before pausing | Competing action and observable result |
| --- | --- | --- |
| Before/after retirement critical section: `RuntimeSourceFence::retire_with_checked_return` and its caller | Before: valid parked selected item plus captured owner and fenced attempt. After: source retirement and selected grant committed; all prefix/private/source guards released. | Foreign return/refused attempt/cancellation. Before refusal: no grant and selected H remains. After commitment: valid ordinary return succeeds with receipt preserved; foreign H refuses without consumption. No await or arbitrary hook runs while issuer locks are held. |
| Parent completion buffered before Green child entry: `InvocationExecution::drive` and `GreenBoundary::Spawn` in `resident_actor/green.rs` | Parent resume future is actually ready in retained `MaybeDone`; child callback not yet entered; parent item still identified. | Ordinary child succeeds in its permitted same-drive completion interval, but child reload refuses without granting return. Exercise both nesting orders and the next-item exclusion. A poll-level gate returns Pending with a retained wake/abandon path; it cannot block a machine thread under locks. |
| Completion prepared before mailbox acceptance: `OwnedActorTask::into_execution`, then `spawn_actor_task` after `worker.await` before `send_message` | Task has produced a real completion holding its claim; sender has not transferred it into the mailbox. | Drop worker/completion or stop actor then refuse enqueue; exact remaining obligations enter cleanup. Separate accepted queue followed by stale-step rejection/actor stop: the queue owns the envelope until it is applied or dropped. No sender disarm before transfer. |
| Cleanup claims taken: planned actor drain and `with_cleanup_owner` | Lifecycle has revoked fresh execution and owns real remaining hole/host/checkpoint/private obligations, with partial-success receipts. | Fail checkout/interrupt/panic, then retry. Same obligation remains accountable; successful earlier steps are not repeated and committed effect/real suffix failure survives. |
| Last owners released before final reap: restricted cleanup closure, then runtime wrapper | All lexical/callback/capture owners that can enqueue drops have been released inside checkout; pre-reap snapshot records pending state. | Gate wrapper continuation, then final reap and exact inspection. No Confirmed before this point. Unwind must use specified teardown or retain Unconfirmed. E1 same-source pending hosts neither prevent E0 confirmation nor count as E0 success. |

The Green observation must identify whether the parent prefix is Ready/Complete
at item_index + 1, not merely whether an async future returned Ready. The required
reload refusal still enters the real exact-parked-root issuer; a fixture rejecting
earlier for absent source admission does not cover it.

Every gate owns an abandonment path that releases its wait and lets task guards
settle on assertion failure. Gate receipts carry logical operation identity and
the owner's actual event. Timeouts bound a stuck test, not establish ordering.
Keep cold fixture preparation outside the transition timeout. Process death is
an untested boundary here; Task 3.3 owns frozen hosted qualification.

## 4. How will generation, shrinking and sensitivity be checked?

Use a small operation enum, a linear list model, and the existing Proptest
runner. Parameter domains are two executions sharing A, a few items, 0/1/N holes,
two host writes and two checkpoints. Operations cover admit, root/Scope/Green
return, host accept/refuse, checkpoint capture/deliver/revoke/dispose/retry,
reload/refused reload, pure/throwing/unrun suffix, cancel, task drop, completion
loss, cleanup retry and retained execution retry. An observation is explicit
when it changes state; the invariant checker only uses nonmutating reads.

Generate a valid construction spine plus short arbitrary legal prefixes and
suffixes. A selector fixes the mechanism under test; operands and neighboring
operations vary. Record explicit intended refusals. Do not turn absent operands
into no-ops or discard most cases with broad precondition filters. First assert
source admission, selected item, pending write/checkpoint and gate premise; then
inject the fault. Successful transitions, intended refusals, setup failures and
unreached partitions have distinct counters.

Shrinking removes irrelevant operations using a dependency graph from logical
issuance to use, retaining the target relation. It may simplify names, nesting,
or hole count only when the failure predicate still holds. A cross-execution
failure must keep E0 != E1 and shared source A; a checkpoint-retry failure must
keep revoke → failed disposal → retry with the same C; a same-drive Green failure
must keep spawn, buffered parent completion and child entry in order. Validate
every shrunk trace's premises independently before classifying a product defect.
Persist the minimal trace and seed through existing Proptest regression support.

The four registered selectors partition the suite as follows:

| Selector suffix | Required support |
| --- | --- |
| `g3_supersession_publication_and_tail_matrix` | Direct/Scope/Green, both nesting orders, no authored writes vs actual writes, expression-only observations, pure/throwing/unrun suffix, committed reload → suffix failure, exact retry with no second reload. |
| `g3_retired_execution_rejects_new_admission_and_after_tool` | Fake/foreign/stale/refused retirement; same-drive ordinary Green child versus refused reload; fresh compile/mount/after-tool refused after retirement without consuming another item. |
| `g3_execution_drop_cleanup_without_observer_checkout` | 0 and N holes, post-last-resume loss, transfer → task destruction, completion mailbox loss, nonempty checkpoint before finalization, no extra drain after normal settlement. |
| `g3_execution_cleanup_failure_retains_uncertainty` | Refusal → valid retry; checkpoint revocation → failed disposal → same-token retry; queue/checkout loss, validation refusal/unwind, one execution's failed cleanup beside another's successful cleanup. |

Deterministic support traces must reach every required partition at least once;
assert their successful/refused transition counts. Generated campaigns report
actual coverage rather than treating enum membership as reachability evidence.
Count physical reload invocations, continuation drains, after-tool frame creation
and disposal successes separately from retries/receipt observations.

Sensitivity has three bounded controls in isolated mutants: missing selected-item
grant, absent zero-hole drop trigger, and premature disarm after a refused private
host acceptance or checkpoint disposal. Each intended assertion must fail at its
intermediate cut, before any observer checkout could hide the loss. The latter
control must show the obligation has neither an accepting recipient nor a
successful release receipt. A final nonempty-scope check alone is too weak.

## Delivery and remaining decisions

First implementation checkpoint requires agreed owner APIs for (1) non-reaping
runtime snapshot/completion, (2) registry disposal snapshot, (3) deterministic
transition gates and (4) admitted actor fixture through dispatch. These are
observation/control seams, not permission to add a privileged issuer. Until the
production candidate exposes them, broad test code would encode obsolete state.

Compile the runtime and actor test configurations, hosted consumers and declared
fixtures through the admitted project entrypoints before reporting implementation
acceptance. Execute the four parent selectors, Task 2.1's runtime controls and the
named actor notebook cohort with exact nonzero counts. Run sensitivity separately.
Retain base/tip, artifact identity, commands, exit status, executed counts, seed,
trace, partition counts and observed schedules in
`/srv/swarm/evidence/inanna/g3-wave1-20261026/lifecycle-oracle/`.

This checkpoint has source inspection and documentation validation only. No
configure, compiler invocation, unit test, generated campaign, mutant, controlled
schedule or hosted process test has run.

The four acceptance questions from the overall plan have these checkpoint answers:

| Question | Design checkpoint answer |
| --- | --- |
| Which failure category is prevented or detected? | The proposed oracle detects lost or misattributed settlement responsibility across irreversible admission, transfer, revocation and partial cleanup. It also distinguishes a refused return from consumed-frame failure and committed reload from later suffix/cleanup failure. No executable detection is claimed yet. |
| Which old decision-maker disappeared? | None in this documentation parcel. Task 2 owns deletion of delayed return-grant issuance, alternate superseded resume, duplicate private authority and cell-terminal hole guards. The test design refuses to preserve those paths as fixtures. |
| Which counterexample or mutant demonstrates the distinction? | Planned controls remove the selected grant, omit zero-hole Drop scheduling, or disarm a refused host/checkpoint obligation. Required relation traces include same-source E0/E1 isolation and published checkpoint followed by cell failure. None has been executed at this checkpoint. |
| What remains runtime-checked or unproven? | Exact session/epoch/handle and source/item checks remain production obligations. The owner snapshots, actual barrier reachability, shrinking, sensitivity and all compiled/executed coverage remain unproven pending the integrated interfaces. Process-loss/restart behavior belongs to Task 3.3. |
