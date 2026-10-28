# Task 2.2 — One actor execution authority and terminal settlement

Status: partial implementation joined at `35079040ef`; shared lifecycle and
ordinary-abandonment interface held for paired design review. The finite compiler
work repair in 2.2.1 is independently accepted at `fd6eafec2e`, still unjoined.
See the [current disposition](../../reviews/astra/runtime-contract-revision-350790.md)
and [live evidence](../../wave-1-checkpoint.md). Older source anchors below are
planning context, not evidence that a proposed API exists.
Parent: [Epic 2](../EPIC.md).
Parcels: [2.2.1 cleanup access](subtask-2.2.1-cleanup-access-authority/SUBTASK.md)
and [2.2.2 lifecycle/outcomes](subtask-2.2.2-terminal-outcomes/SUBTASK.md).

## Release gate for the shared lifecycle

Review 2.2 and 2.3 as one central transition contract, then dispatch bounded
implementation slices. Before ordinary abandonment is released, specify:

1. The runtime issuer, exact execution/scope and original `PublicationDecision`
   allocation bound to its affine obligation. Retained context or a scope number
   cannot mint this authority.
2. The task/completion guard that owns and transfers it before every handoff.
   `Arc<ExecutionPrivateScope>` may retain facts; its last drop cannot be the
   task-loss trigger. Identify normal disarm by a retirement receipt or confirmed
   transfer of every remaining obligation.
3. The source-transition lock, current-versus-recorded epoch rule, and treatment
   of live source work and uncertain compiler custody. Existing checkpoint
   disposal checks the current stamp; the lexical reaper checks record epoch
   **and no live lexical lease**, preserving held source admission. Retiring a
   live private scope across an epoch change would be a stronger right, requiring
   explicit review, not reuse of either existing invariant.
4. The separation between publication and cleanup. Keep the existing
   `PublicationDecision` as the only commit/cancellation owner. `Terminated`
   does not prove compiler END or native settlement; `Published` does not prove
   cleanup or directory durability. Unresolved `CommitClaimed` stays uncertain
   until its actual owner resolves it. Continuing publication preserves its
   committed receipt even though the decision returns to `Running` or
   `CancellationRequested`.
5. Survival of transferred callbacks, children and externally retained custody. Blanket
   retirement of a published private scope is forbidden. Preserve the real
   `retained_display_runs_after_private_admission_settles_and_current_scope_changes`
   control as a lexical-lifetime check; it does not execute ActorDisplays
   publication. Add actual registry publication followed by cell failure/task
   loss and registry-selected expansion, with refused and unconfirmed display
   controls, to verify the transfer. A private HOST
   acceptance transfers into private progress; it does not itself publish a name.
   Preserve `retired_source_refuses_pending_hosts_and_discards_accepted_hosts_without_reconciliation`
   alongside external-custody survival controls.

The proposed `PrivateExecutionAbandonment` type is a design candidate, not an
approved implementation signature. Missing scope/record, enqueue success and a
publication phase alone cannot discharge it. Do not weaken `PrivateHostMount`'s
strong admission custody to make a reference count reach zero.

### Disposal contract after the fcefec3b60 peer review

The proposed `PrivateExecutionDisposal` does not yet satisfy this gate. Review
the [release adjudication](../../reviews/astra/runtime-release-adjudication-fcefec.md)
before implementation. Resolve these concrete boundaries in the owning API:

- Use the actual private phases Open/Freezing/Frozen/Superseded and
  `final_intent: OnceLock<Arc<FrozenWorldExecution>>`. Any new terminal state needs
  an explicit migration of those transitions. A frozen intent is not a publication
  commitment: `publish_private_execution` can freeze and then return Cancelled.
  Trace freeze failure, cancellation before claim, claimed/unconfirmed commit,
  committed result and subsequent private cleanup against the same decision.
- Authenticate the exact issued execution, scope and recorded epoch. An epoch
  inequality alone does not replace the required record association. Keep the
  capability in its retained claim while the fallible runtime operation borrows
  it; returning a moved token only on Result::Err does not preserve it on unwind.
  Record partial effects before a retry can re-enter them.
- Account for all execution-owned lexical holds, including the frozen intent's
  `_private_scope_lease`. A surviving Weak upgrade proves held custody, not a
  callback transfer: uncertain-source targets and ordinary consumers retain the
  same Arc too. Identify the surviving owner and its obligation before issuing a
  transfer receipt. Preserve compiler uncertainty and active-work settlement.
- Separate queued HOST debt, in-flight cleanup claims and live external leases.
  Preserve the exact write identity and validate the queue/claim snapshot under
  the reviewed lock order. `settle_retired_scope` currently requires an actually
  dead scope; a new live-scope staging cleanup needs its own validated operation.
  Do not classify accepted writes solely from `unapplied_visible_hosts`, which
  omits already-applied private progress.
  Public binding retirement itself drains custody; a locked staging operation
  must use a reviewed settled primitive without recursive queue/state entry,
  preserving metadata and visibility updates.
- Preserve callback dependencies as well as scope liveness. Binding retirement
  already preserves leased roots, so neither blanket retention nor blanket
  deletion follows from a category name. Test a real published display capturing
  hidden private input and accepted visible HOST values, then suffix failure,
  disposal, collection and registry-selected expansion. A literal-only callback
  cannot discriminate this dependency boundary.

The [next bounded review](../../reviews/astra/runtime-bounded-adjudication-4f17.md)
accepts take-and-restore claim custody, not Table 1A's source-retirement rules.
Ordinary staging cleanup must preserve held source admission and uncertain
original/target custody. `RetireSourceAdmission` removes both the canonical record
and that uncertainty; preserving a heap frame alone does not preserve callback
compiler admission. Keep callback commitment in ActorDisplays rather than passing
a new display-specific witness into runtime cleanup. Callback custody and compiler
uncertainty may coexist and require independent accounting.

Mutable frozen-intent storage is only a candidate for terminal custody extraction:
preserve the same frozen selection on eligible retry, synchronize extraction with
the real decision/private lifecycle, and account for all other intent aliases.
Do not clear it as an ordinary cache. A restored claim after panic retains debt
and partial-effect evidence; it does not authorize retry on the faulted machine
that `with_host_machine` retires. Prefix abortion must obey the real checked-item
phase predicate, not infer permission from cancellation or unconfirmed compiler END.

## Private issuance versus terminal close

Reuse the existing InvocationWork compiler registration enclosing private
installation and `on_installed` issuance in `with_compiler_world` /
`with_compiler_machine_for`. Enroll the private disposal obligation inside that
operation before its source transaction settles. Invocation close refuses later
ticket registration; an already-admitted operation remains pending until issuance
fails or transfers its obligation to the same terminal owner. Cleanup cannot
confirm before those registrations settle, and late enrollment cannot restore
Active. This is an overlap/linearization requirement for the migration, not an
established current defect. Do not add a pending-operation registry.

`InvocationWork::close()` synchronously closes admission/requests cancellation;
it is not an awaitable settlement barrier. The retained cleanup owner must wait
for admitted compiler registrations and enrollment to settle before confirmation.
Disarming the private obligation requires its actual retirement or transfer
receipt, including after publication; preserve the existing notification-delivery
owner rather than introducing a parallel notification journal.

C1 machine residency is separate from this enrollment fence. Test cancellation
before ticket admission, during native issuance and after issuance but before
async delivery, with zero parked holes. The blocking owner survives waiter loss.

## Owned paths at c07fc9f467

exomonad/actor/src/resident_actor/owned_workbench.rs:196–230, 401–430,
676–715, 1065–1174, 2408–2605 and mark_generation_reset;
resident_workbench.rs:3193–3197, 4450–4493, 5367–5465, 9189–9200, 12380–12405, 13273–13330, 13740–13775, 15437–15515;
lineage.rs:497–528 (`settle_checkpoints`);
resident_actor.rs:11596–11638, 12039–12054, 12384–12405;
resident_actor/source_effect.rs and local_actor/run_control.rs exact supersession
transport; resident_tools.rs terminal outcome consumers.
Runtime cleanup-owner and settlement changes at tidepool/runtime/src/session/
{mod.rs:634–648, resident.rs:5692–5699, 7460–7463, admission.rs:188, 205, 1410, 2121, 3410–3479, 5178–5330}
are jointly assigned with 2.1, not edited concurrently.
Read-only: publication decision, runtime proof issuer, recorded operation receipt
and WorkbenchExecutions replay contract.

## Proposed replacement owner

```rust
enum PrivateExecutionAuthority {
    None,
    Active(ActivePrivateExecution),
    CleanupOnly(PrivateCleanup),
    Settled(ExecutionSettlement),
}
struct ExecutionLifecycle { /* one synchronized authority and obligation state */ }
```

Payload constructors are private. Active binds actor, execution/publication
decision and exact execution identity. The guard exists before private admission;
attach a private scope and stored OwnerStamp only from its actual runtime issuer.
The reviewed None/Active representation must retain invocation/checkpoint cleanup
through this pre-private interval. CleanupOnly
owns exact continuation/host-lease/checkpoint/private-retirement obligations and
recorded completions. Private enrollment is orthogonal to whole-cell mode: a
running cell may not yet have private admission, but still owns invocation and
checkpoint obligations. The final representation should express this once,
rather than give consumers competing None/Active classifiers.

Terminal response publication does not remove unresolved cleanup custody.
Settled is entered only after obligations are discharged or explicitly transferred
to a retained owner whose receipt is recorded. An unconfirmed observation without
such a transfer leaves cleanup ownership live. None means no private admission,
not absence of a cell cleanup owner or proof of completion.

ExecutionResourceOwners becomes storage for this same lifecycle, not another
private OnceLock/state machine. OwnedExecution/workbench views borrow it.
**Manage `callback_scope` and duplicate `Arc` clones (`ARGON-R3-03`, `ARGON-R4-08`)**:
remove the duplicate `Arc<ExecutionPrivateScope>` clone in
`owned.workbench.private_execution` (`owned_workbench.rs:1173`). Keep
`owned.state.effects.callback_scope` (`1165`) while the cell is `Active` so
display operations can transfer their exact `CallbackExecution.scope` lease to
the existing registry, and `.take()`
`owned.state.effects.callback_scope` when transitioning `Active -> CleanupOnly`
(and at normal finalization entry). Release the cell's share while preserving
custody already transferred to each registration's existing owner. For displays,
`ActorDisplays::stage` retains pending `CallbackExecution` and `reconcile` follows
the exact `DisplayPublication` outcome: confirmed display publication survives a
later cell suffix failure; refused publication releases its pending custody;
unconfirmed publication retains it. A cell-level NotPublished result cannot undo
that independent commitment. Apply source/watch/reply-tool owners' actual
commitment and rollback contracts, not a blanket cell-publication predicate.
No new callback registry or capability is needed. Also route Branch 3
of `begin_owned_finalization` (`owned_workbench.rs:2446`, ordinary cell failure/rejection/cancellation)
through the shared cleanup owner once the abandonment release gate above is met,
and migrate private `HostInputRetirement` off the captured active-context closure.

**Bounded state hygiene (`R6`, corrected by [Astra round 6](../../reviews/astra/round-6-type-contract-review.md))**:
- A `HostInputCustody::{Private, Public}` sum replaces contradictory cleanup
  alternatives and no-op callbacks. Retain `MountedHostInput`, its `BindingLease`,
  and the real `PendingHostValueWrite` custody. The private branch refers to the
  lifecycle's same registered lease obligation, not another retirement owner.
  `keep_binding` must call the fallible `PrivateHostBindingLease::accept()` before
  disarming custody. Failure retains the lease for cleanup; merely taking/dropping
  it queues abandonment (`resident.rs:2435–2455`). Public background retirement
  stays distinct. A weak lifecycle link avoids a cycle, but failed upgrade must
  still transfer custody to the existing cleanup owner, never lose it.
- `OwnedExecution.workbench` is currently taken at `owned_workbench.rs:1170–1174`
  to call consuming `with_private_execution`. Make it nonoptional together with
  the already-planned removal of that duplicate private view; do not claim it was
  never taken or add a dummy replacement. In `WorkbenchEffectState` specifically,
  constructors normalize control to Some: use the actual `Arc<WorkbenchExecutionControl>`
  directly there. Other optional control APIs retain their distinct contracts.
- Replace `ReadyBlock.observation` with a named record containing `binding_name`
  and nonoptional `CheckedExpressionLift`. The sole constructor already rejects
  missing lift (`resident_workbench.rs:17190–17222`); do not preserve a nested
  Option/default-false state.
- Do not impose R6's invented two-case AfterToolPhase. Actual after-tool state
  carries preparation result, running fragment, answer and asynchronous finish
  (`resident_actor.rs:3469,11220–11305`; `owned_workbench.rs:1507–1643`). Keep the
  planned supersession skip; any broader state simplification needs that full
  transition trace, and is outside this bounded hygiene addition.

`ARGON-R4-09` remains retracted: explicit replacement is a same-generation live
closure swap, not a new source-publication path.

## Cleanup access boundary (`ResidentSessionCleanup` + exact resource ownership, `A3-07`, `ARGON-R4-07`)

```rust
impl<H, O> ResidentSession<H, O> {
    pub fn with_cleanup_owner<R>(
        &mut self,
        expected_session: SessionId,
        stamp: &OwnerStamp,
        f: impl FnOnce(&mut ResidentSessionCleanup<'_, H, O>) -> R,
    ) -> Result<R, ResidentError>;
}
// Existing handle-authenticated cleanup methods on ResidentSessionCleanup<'a, H, O>:
// - retire_private_host_binding_lease(&mut self, execution: &PrivateExecutionAdmission, lease: &mut PrivateHostBindingLease) -> Result<(), ResidentError>
// - retire_checkpoint_scope(&mut self, disposal: &mut RuntimeScopeDisposal) -> Result<ScopeRetirement, SessionError>
// Proposed restricted additions, subject to the shared release gate:
// - abort_owned_continuation(&mut self, cont_id: &str, owner_token: &ContinuationOwnerToken, reason: String) -> Result<bool, ResidentError>
// - ordinary abandonment: capability/signature held by the release gate above
// - settle_superseded_private_execution(&mut self, execution: &PrivateExecutionAdmission, proof: &RuntimeSourceRetirementProof) -> Result<SupersededPrivateExecution, SessionError>
// - post-drain observation matches queued writes to the exact execution (Weak identity), not its shared source
```

1. **Runtime (`tidepool/runtime/src/session/mod.rs:634–648`, `resident.rs`, `admission.rs`)**:
   - Expose `OwnerStamp { owner: self.owner.clone(), epoch: self.owner_epoch }` via
     `RuntimeLexicalScopeLease::owner_stamp(&self)` and `PrivateExecutionAdmission::owner_stamp(&self)`.
     Cleanup never refreshes those stored stamps from the current owner. Fresh
     runtime capability issuance may capture its own issuer/epoch once at minting;
     that is not a replacement for a retained handle's stored stamp.
   - **Preserve the joined bounded HOST cleanup boundary.**
     `retire_private_host_binding_owner` authenticates retained source/target
     custody, exact pending write, execution, binder, epoch, target and association.
     This does not authorize fresh admission or ordinary private abandonment.
     The maintained stale-epoch control retains host debt until actual scope
     retirement; reversing drain order alone cannot release a scope whose queued
     host write still holds its admission. Keep that custody and refusal contract.
   - **Handle-authenticated `ResidentSessionCleanup` (`A3-07`, `A4-05` in [Argon round 4](../../reviews/argon/round-4-response.md))**:
     - **Single-slot `ContinuationResourceOwner` carrying `ContinuationOwnerToken`**:
       `with_continuation_resource_owner` (`resident.rs:5071–5082`) replaces a single slot already used by `ExecutionResourceOwners` (`resident_workbench.rs:9196–9217`). Attach `cleanup_token: Option<ContinuationOwnerToken>` directly to `ContinuationResourceOwner` (`ContinuationResourceOwner::new_with_token(custody, token)`) and embed `ContinuationOwnerToken` inside `ExecutionResourceOwners` so the single `session.with_continuation_resource_owner(resource_owners.continuation_owner(), ...)` call at `resident_workbench.rs:9212` installs both `ExecutionResourceOwners` custody and the runtime-verifiable `ContinuationOwnerToken` without nesting or slot displacement. Also migrate `retain_continuation_resource_owner` and `classify_parked` resource deduplication (`resident.rs:5087–5108,10392–10410`), preserving custody allocation identity and token on resuspension. A token is privately issued with the lifecycle; a UUID parsed or minted by an arbitrary caller is not cleanup authority. `abort_owned_continuation` verifies `entry.resource_owners.iter().any(|o| o.cleanup_token() == Some(owner_token))`.
     - **Retry-preserving affine checkpoint disposal and parse-at-the-edge `CheckpointToken` (`A5-04` in [Astra round 5](../../reviews/astra/round-5-handover.md), `ARGON-R6-03` in [Argon round 6](../../reviews/argon/round-6-type-hygiene-and-anti-jank.md))**:
       - **Preserve the joined capture lifetime:**
         `capture_checkpoint_scope` issues token root A and independently retained
         capsule scope B from the same captured parent state.
         They capture the same environment but have distinct lifetimes: releasing
         the token retires A while already admitted children may still remint from
         B. The earlier same-ScopeId prescription was incorrect. Replace the tuple
         with an opaque `CapturedCheckpointScope` coupling affine disposal of A
         and the retained capsule B; do not derive A's disposal target from B.
         The owning runtime entry point must mint both A and B from the same
         parent snapshot under one checkout. Issue A's opaque affine disposal
         capability without any RuntimeLexicalScopeLease for A; only B has the
         refcounted drop-queued capsule lifetime. This removes the earlier
         registration-order dependency and implicit unreceipted A retirement.
         Preserve real captured bindings and source prerequisites, not an empty
         isolated substitute. Confirming disposal of A does not claim release of
         B while admitted shares remain. See the
         [constructor and completion correction](../../reviews/astra/checkpoint-custody-round2-disposition.md).
         Register pending A/B custody inside the same actor machine checkout
         before returning across an await. Cloneable CheckpointLease metadata
         contains no Arc B; a claimed spawn handoff owns B until successful
         child source adoption. Keep library-free native capture valid and
         authenticate actual session routing at the resident cleanup boundary.
         Pending publication remains distinct from Published retention and
         Failed-with-pending-disposal. Last-share drop is not physical retirement.
         Dedicated-session late-cleanup continuation remains a separate review
         hold; do not claim complete checkpoint teardown until its history passes.
       - Parse external checkpoint text once into `CheckpointToken`/`CheckpointId`
         at ingress, preserving namespace evidence through the registry boundary.
         Preserve the current canonical emitted spelling; a general UUID parser
         must not silently accept alternate spellings that raw lookup refused.
         Missing separator/local invalid or unknown token remains Unavailable;
         foreign namespace remains ProcessRestartUnsupported; session, release and
         capture failure distinctions retain their current ordering. No new wire
         refusal variant is implied. Namespace/session/phase checks stay with the
         registry; `claim_spawn` still authenticates atomically with release
         (`lineage/spawn_admission.rs:89–100`). Internal settle/confirm use already-
         issued typed tokens and need no repeated parse.
       - Named release/obligation records are useful, but preserve both token and
         exact session/scope disposal authority. `CheckpointSettlement::{Publish,Fail}`
         may replace the mode booleans while retaining each operation's guards:
         boundary failure changes only Pending entries, never an independently
         delivered checkpoint already Published (`lineage.rs:497–572`).
       - The affine disposal authority belongs in the private registry obligation,
         not the cloneable `CheckpointLease` preview. Keep boundary settlement
         and explicit checkpoint release on the joined transfer/acknowledgement
         owner, retaining its retry behavior.
         Cleanup borrows `&mut RuntimeScopeDisposal` from the retained obligation.
         Verify exact session/epoch, nonroot scope, issued affine disposal and registry
         ownership before mutation. A has no lexical lease; B's capsule is separate. Validation Err or unwind must leave that
         obligation owned; do not consume the token by value into a fallible call.
         Remove/disarm it only after successful retirement and recorded receipt.
         The drain's RAII obligation claim returns pending tokens on failure/panic;
         successful tokens are not re-retired. A panic with uncertain partial
         retirement stays Unconfirmed; dead-scope observation alone is not a receipt.
         Same-session scope IDs/leases without the issued capability cannot authorize
         disposal, and the lifecycle cannot claim another execution's registry entry.
         Preserve both existing controls:
         `released_capture_preserves_two_admissions_until_last_lexical_share` and
         `captured_haskell_binding_outlives_failed_parent_and_released_token_for_two_delayed_children`.
         Verify sensitivity to both single-scope unification and lease-A-before-B
         issuance; neither may pass the delayed-child lifetime contract.
     - Proof-required superseded settlement authenticates the retained admission
       and its exact retirement proof. The separate ordinary-abandonment capability
       must satisfy the release gate above; do not infer its authority from this
       method or change current-epoch refusal silently.
2. **Actor (`exomonad/actor/src/resident_workbench.rs`)**:
   - `with_active_execution` (and the task-local gate inside `with_machine_wait_mode`
     when an owned cell lifecycle is bound) validates `ExecutionLifecycle` inside the
     checkout closure before `set_actor_execution`: requires
     `PrivateExecutionAuthority::Active(active)`, `owner_stamp.matches(...)`, and
     when `active.private` exists, requires `context.placement.lexical_scope` to match
     `active.private.private_scope` (or active `callback_scope`), rejecting any
     stale/cloned `public_scope` or post-`Active` context.
   - Bind the lifecycle gate to cell-owned task/operation entrypoints. Registry-
     selected `CallbackExecution` continues through its existing scope/source/
     snapshot checks without requiring the producing cell to remain Active.
     Do not embed the old cell gate in descriptive ActorSessionContext or a
     retained callback. Transfer does not reopen retired source authority.
   - `with_execution_cleanup` takes `&Arc<ExecutionLifecycle>` (in `CleanupOnly`),
     never takes `&ActorSessionContext`, never calls `set_actor_execution`, and
     enters `session.with_cleanup_owner(...)`.
   - Do not restore `public_scope` as execution authority for retired A.
     `ActorSessionContext::restore_lexical_scope` is absent at c07fc9f467;
     resident_workbench.rs:5363 is inside HostInputRetirement. Treat that name as
     a prohibited WIP fallback, not an existing deletion or evidence anchor.

## Transition and result projection

Enter CleanupOnly before private retirement. Drain active continuations once;
record the completion so late cancellation cannot drain the dead private scope.
Retire checkpoints through exact-session cleanup access, even for nonempty lists.
Skip after_tool BEFORE creating a frame on superseded return.

Project response from independent facts:

| Item/tail | Actual writes | Outcome |
|---|---|---|
| Complete authorized return | None | Committed; NotPublished/GenerationReset |
| Unrun trailing units | None | Rejected; trailing items NotRun; zero discarded writes |
| Any discarded authored writes | Present | Rejected publication naming actual writes |
| Failed/cancelled suffix | Either | Preserve failure/cancellation and committed reload operation; cleanup separately |

Expression observations do not count as authored writes, including observations
completed before reload. Derive publication emptiness from real declarations,
authored values and accepted host mounts, not item index/tail length or merely
whether a compiler frontier advanced. Do not discard uncertainty by guessing empty.

Record the terminal reply/failure with committed operations so retry does not
redispatch reload. A fake ReloadOutcome or another execution's retirement cannot
enter the authorized settlement path.

## Commitment and ownership acceptance

Review the API from an ordinary caller: cleanup access exposes only the named
disposal/settlement operations, not a generic mutable ResidentSession escape or
`DerefMut` permitting execution. Keep the existing stamped resource checks even
when the Rust type is private. Cloned descriptive context never restores Active.

| Operation | Commitment and retained responsibility |
|---|---|
| Private host acceptance | The actual lease `accept()` commits the mount. Refusal retains the pending write/lease; success transfers responsibility into accepted host progress before disarming private retirement. Acceptance is not release. |
| Checkpoint release | Registry revocation and physical retirement are separate commitments. Revocation prevents new admission even if checkout/disposal fails; the same disposal obligation remains owned for retry until exact retirement is acknowledged. |
| Independently delivered checkpoint | Delivery transfers responsibility under the registry contract. Later cell-boundary failure cannot revoke that already-published checkpoint as if it were still Pending. |
| Active -> CleanupOnly | New execution admission is revoked before private retirement. Failure during cleanup retains terminal work; it cannot reopen Active or replace a committed effect receipt with a rollback claim. |

Extend existing focused controls with failures around these boundaries and a
valid retry. Do not impose a blanket 'every Err leaves all state unchanged' rule:
fencing, revocation, frame consumption and committed effects are real transitions.
The lifecycle matrix accounts for each transfer using independent resource owners,
not only `PrivateExecutionAuthority` or a final empty-scope observation.

## Deletion and review

Remove resume_superseded_value and its callers, obsolete Tool/ToolDispatch cases
in settle_superseded_fragment, independent private fields/OnceLock, the
retire_context_scopes empty-vector workaround, and public-context execution
fallbacks for cleanup. Preserve general nonprivate machine users through their
proper existing authority; do not globally weaken machine admission.

```sh
rg -n 'resume_superseded_value|ParkedHoleAbortGuard|restore_lexical_scope' exomonad/actor/src
rg -n 'owned\.private|private: std::sync::OnceLock|publication_empty|workbench: Option<ResidentWorkbench>' exomonad/actor/src/resident_actor/owned_workbench.rs tidepool/runtime/src/session/admission.rs
rg -n 'split_once\('\'':'\''\)' exomonad/actor/src/lineage.rs
```

First search's cell-guard migration completes jointly with 2.3; narrow non-cell
hole custody is intentionally distinct. Inspect cleanup and
after_tool consumers manually; an empty search is not proof of authority removal.

## Executable gate

Required new tests under 3.2 (names reserved; not existing passes):

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_supersession_publication_and_tail_matrix --expected-count 1
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_retired_execution_rejects_new_admission_and_after_tool --expected-count 1
swarm-build just test-lib exomonad-actor --exact resident_tools::tests::committed_reload_evidence_survives_failed_task_projection_without_claiming_return --expected-count 1
```

Verify the existing resident_tools module path via source/listing before dispatch.
Compile runtime/actor/host cfg(test) callers. Reviewer deliberately retains old
context/workbench copies and attempts access after transition, injects late
cancellation, and tests nonempty checkpoint retirement. Preserve error causes.
Include stale owner-epoch refusal and same-session foreign-scope/foreign-hole
cleanup refusal. Session identity alone cannot satisfy either control.

