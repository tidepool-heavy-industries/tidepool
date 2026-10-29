# Task 2.2 — One actor execution authority and terminal settlement

Status: partial implementation joined at `35079040ef`; shared lifecycle and
ordinary-abandonment interface held for paired design review. The finite compiler
work repair in 2.2.1 is joined and independently accepted at `bdc05191fc`.
The bounded HostInputCustody parcel is joined and independently accepted below.
See the [stage/shutdown review](../../reviews/astra/runtime-stage-shutdown-review-0a26.md)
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
publication phase alone cannot discharge it. Migrating PrivateHostMount's whole-
admission hold must preserve its exact per-write backing; a weak reference alone
cannot replace that custody.

### Stage transfer and disposal contract

The stage replacement and affine carrier remain held. The independent owned-
checkout foundation does not release them. Resolve these boundaries in the owning
API before implementation:

- At the reviewed base the private phases are Open/Freezing/Frozen/Superseded and
  final_intent is a OnceLock of Arc<FrozenWorldExecution>. Replace that split
  layout through an explicit migration of those transitions. A frozen intent is not a publication
  commitment: `publish_private_execution` can freeze and then return Cancelled.
  Trace freeze failure, cancellation before claim, claimed/unconfirmed commit,
  committed result and subsequent private cleanup against the same decision.
- Authenticate the exact issued execution, scope, recorded epoch and original
  PublicationDecision association. An epoch inequality or caller-supplied
  Terminated/Published decision cannot replace that authority. Keep the capability
  in its retained claim while the fallible runtime operation borrows it; returning
  a moved token only on Result::Err does not preserve it on unwind. Record partial
  effects before a retry can re-enter them.
- Account for all execution-owned lexical holds, including the frozen intent's
  `_private_scope_lease`. A surviving Weak upgrade proves held custody, not a
  callback transfer: uncertain-source targets and ordinary consumers retain the
  same Arc too. Identify the surviving owner and its obligation before issuing a
  transfer receipt. Preserve compiler uncertainty and active-work settlement.
- Separate queued HOST debt, in-flight cleanup claims and live external leases.
  Authenticate each original PendingHostValueWrite by runtime owner, epoch,
  execution, scope, binder, physical id and write proof under the reviewed lock
  order. durable_owner is an optional RecoveryPublicOwner shared across cells,
  not a private-execution identity. The pending-host index is not the queue of
  abandoned writes or the inventory of externally held leases.
  Claim a queued write into the single externally retained affine cleanup claim,
  leaving its pending id/kind until successful settlement. Do not put whole
  AbandonedPrivateHostBinding values inside the admission-owned stage:
  PrivateHostMount.execution strongly owns that same admission and would form a
  self-cycle. Retain each exact write once through refusal and fault; moving its
  authentication to separate identity/backing would require an explicit migration,
  not a Weak substitution. Synchronize claiming with the existing batch cleanup
  consumer. A pending id absent from this claim may belong to another claimed
  batch or a newly queued drop; it does not prove a live external lease.
  Define exact live-scope staging retirement using the existing
  `retire_binding_owner_settled` machinery, preserving World association, metadata,
  visibility and independently leased backing. Its cleanup authorization remains
  a release gate: under the reviewed source transition, authenticate the original
  runtime owner/admission, recorded scope/epoch and canonical record, exact write
  and binding/root/generation/association. The private lexical record authenticates
  scope_lease and that lease's own original_source; compiler_basis.original_source
  belongs to the admitted published World and has its own canonical record. Keep
  that original, public target and prerequisite custody distinct. Validate the
  canonical source/lease DAG using each node's actual issuer and recorded epoch,
  acquiring issuer locks in the existing total order; do not impose the private
  caller's owner/epoch on every prerequisite. Preserve the inspection base's owner,
  epoch, source, target and actual retained_world_key_is_current semantics: an
  unchanged key or successful matches_revalidated_bindings against the scope
  snapshot. Do not replace that fallback with unconditional key equality or
  source hashes. Recorded validation is a proposed terminal operation, not a
  relaxation of current forward admission.
  Current `retire_private_host_binding_owner` requires Open and current-epoch
  forward checks. Split the recorded cleanup authorization from those checks;
  never reacquire their source read lock under the issuer writer.
  The public retirement wrapper drains custody; do not reenter it under claim
  locks. Keep `settle_retired_scope`'s dead-scope contract and pending accounting
  for its actual callers. Completed values are CertifiedPrivateValueWrite records,
  including authored captures, not pending mounts; retire them through their own
  authenticated operation. Consume each row only after success and preserve that
  progress on later refusal, so retry neither repeats an effect nor requires its
  deleted binding entry. Do not classify accepted writes solely from
  `unapplied_visible_hosts`, which omits applied progress.
- Preserve callback dependencies as well as scope liveness. DisplaySlot owns
  CallbackExecution and RootCustody with ProgramProvenance; it does not store an
  explicit BindingLease for every captured value. Actual retained imports become
  BatchImport::Existing entries in installed RootWords; live-program marking and
  compaction follow those roots. Binding retirement also preserves actual leases.
  Verify that dependency backing through a published display capturing hidden
  private input and accepted visible HOST values, then suffix failure, disposal,
  collection and registry-selected expansion. Include refused/unconfirmed display
  controls and callback custody coexisting with source uncertainty. A literal-only
  callback cannot discriminate this boundary; no root-corruption claim follows
  from the source layout alone. Release execution-owned lexical shares and use the
  exact-record reaper; Arc counts do not identify a callback or a transfer receipt.

Ordinary staging cleanup must preserve held source admission and uncertain
original/target custody. `RetireSourceAdmission` removes both the canonical record
and that uncertainty; preserving a heap frame alone does not preserve callback
compiler admission. Keep callback commitment in ActorDisplays rather than passing
a new display-specific witness into runtime cleanup. Callback custody and compiler
uncertainty may coexist and require independent accounting.

Preserve the same frozen selection on eligible publication retry and account for
all other intent aliases. Terminal cutoff is irreversible: recoverable cleanup
refusal restores the exact stage payload under cleanup-only authority, never
reopens Open/Frozen work admission. CleanupOnly rejects new starts, preparations,
HOST acceptance and ordinary reentry, but settles the exact already-issued checked
owner by discarding captures or recording failure without another item/publication.
Migrate the actual `CheckedTurnCompletion::settle_captured` and
`adopt_checked_declaration` entrypoints, including their prechecks: replacing only
ensure_open/active_terminal leaves lexical/source-issuer and current-predecessor
checks before terminal settlement. Authenticate the selected ticket/prefix,
reservation, admission and recorded identity under the reviewed lock order.
RuntimeCheckedItemAdmission.ticket is the real Arc<CheckedItemReservation>;
a declaration reservation pairs CellPhase::Reserved with PrivateAuthoredProgram::Active.
Validate that ticket/snapshot and Active prefix allocation, not just a digest or
Ready phase. Keep full forward checks for Open work and revalidate after unlocking.
The actor reserves, then adopts in a second with_compiler_machine call. Its fresh
Active admission occurs inside the machine checkout, after set_actor_execution;
invocation close or the live lexical-context gate can refuse before adoption.
Retain the exact reservation with the stage claim and reach a narrow issued-
reservation terminal operation through cleanup checkout, without set_actor_execution,
a fresh compiler ticket/transaction or a generic CleanupOnly compiler mode. The
existing with_cleanup_owner checks a current-epoch stamp; recorded-owner access
must be explicit. source_transaction == None refuses ordinary source admission
but does not itself authorize terminal mutation. Moving an Arc reservation is not
once-only consumption: authenticate the matching ticket/snapshot and Active prefix
under the owning locks, and retain unresolved custody on refusal or checkout fault.
Preserve RunningCheckedTicket/CheckedCaptureTicket failure fallbacks and the last
RuntimeCheckedPrefix drop fallback; Reserved declarations have no reservation Drop.
A refused second admission does not necessarily strand Active state.

Carry a typed terminal-discard result through both value and declaration consumers.
Current SupersededReturn becomes a Committed step and can allocate after_tool;
ResidentWorkbenchStep::Superseded is not an existing recipient. Ordinary cleanup
must end the item/cell without installation, Committed projection, after_tool,
trailing work or publication. Move current-unit operations, effect output and
recovered bindings into a non-Committed terminal receipt before releasing the
cursor; returning only prior receipts lets workbench_response erase this evidence
as NotRun. Preserve settled operation dispositions and the actual cancellation or
failure cause. WorkbenchOperationDisposition has no Cancelled variant, and cleanup
alone cannot justify RequestCancelled. Reuse the evidence-owning failure path and
provide the corresponding cancellation terminal receipt. Source-superseded
projection still requires the actual control-bound RuntimeSourceRetirementProof,
including when CleanupOnly is also present; transport it from its real owner rather
than infer it from the declaration reservation. Settle the real owner before taking
its stage under checked-prefix/private/source exclusion. Cancellation or unconfirmed
compiler END does not authorize abortion of Running/Parked/Capturing.

Use one external affine PrivateExecutionStageClaim for the capability, exact claimed
writes and per-write receipts. The stage remains in the admission until taken;
then the claim owns it once, including compiler_basis and frozen-intent custody.
No duplicate box or claimed-write inventory belongs in admission. A retained slot
bound to the original incarnation owns the claim while idle or faulted. Dispatch
moves that same claim into a blocking-operation guard; the slot records the claim
in flight without holding its mutex across dispatch or native work. The operation
borrows the guard's claim. Refusal restores cleanup-only stage state and returns
the complete claim; dispatch refusal, unwind and outer checkout fault retain it in
the same surviving slot. Keep detached metadata destruction and source-uncertainty
retention outside issuer/private/prefix exclusion; never retry a faulted machine.

The selected terminal owner and exact-incarnation retention share that slot, not
copies of its claim. Enrollment precedes the issuing handoff, and the same payload
survives actor/behavior loss and registry replacement/removal. RetainedActorExit
currently holds compiler registrations/outcomes, not stage debt: its new retained
field and removal handoff must be implemented explicitly. This all-state survivor
replaces the proposed session-local fault queue and summary-only settlement.
Disarm only after actual retirement and outer checkout settlement, or confirmed
transfer of the remaining obligations, including those surviving publication. The concrete issuer/recipient integration remains
held; proving it does not require the complete future scheduler.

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

C1 machine residency is separate from this enrollment fence. Preserve actual
PrivatePreparationWork/CellAdmissionWork and their retained source/target/operand
custody; preparation may exist before an active checked prefix. A prefix-phase
check alone therefore cannot authorize stage taking. Map issued borrowers to their
existing facts and closed-stage refusal without making them retain whole staging
again. Test cancellation before ticket admission, during native issuance and after
issuance but before async delivery, with zero parked holes. The blocking owner
survives waiter loss.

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

## Replacement architecture and deletion target

The object to replace is the current combination of shared admission identity,
mutable staging and permanent resource custody. PrivateExecutionAdmission owns an
unconditional scope lease, completed values and a frozen intent; queued HOST
writes and ExecutionResourceOwners retain that whole object for authentication.
That layout makes terminal cleanup depend on releasing the object that its own
cleanup debt still retains. Adding another drop guard or changing final_intent
alone does not remove the dependency.

Keep shared admission identity and validation available to legitimate compiler,
HOST and checked-prefix borrowers. Put execution-owned staging in one runtime
payload governed by the existing lifecycle lock: its own lexical/source shares,
completed writes, pending/accepted HOST progress and frozen-publication custody.
The private phase owns this payload; do not add another optional payload beside
independent phase/final-intent classifiers. compiler_basis is custody-bearing
(original source, public target and published association), so it belongs in this
migration too. Terminal settlement must take or transfer the payload exactly once
while borrowers retain the exact resources they legitimately earned. A surviving
admission reference must not silently keep already-settled staging alive.
This is the selected replacement direction; the exact payload and terminal API
remain subject to the release gate above.

Move the actual proof payloads intact: PrivateAuthoredProgram, SessionVarId-keyed
CertifiedPrivateValueWrite and PendingHostKind inventories, unapplied SessionVarIds,
accepted/applied revisions and `Option<Arc<PrivateHostBindingProgress>>`. That progress
contains compiler-issued exact binding rows; a counter cannot replace it. The first
ownership migration does not also replace physical ids with strings or redesign
these proof schemas. Type retained admitted-view metadata explicitly: the existing
PublicVisibilitySnapshot/PublicationViewWitness contains identity/selection facts;
compiler_basis or InspectionWorldAssociation cannot be declared custody-free by
renaming it. Preserve the issued selection rather than rebuilding it from inventory.

Compare the alternatives explicitly:

- Making the entire admission affine would rewrite legitimate concurrent
  borrowers merely to encode terminal ownership. Keep those shared facts.
- Making each field independently optional and adding cleanup flags would retain
  the same competing routes. Use a single stage transition with exact receipts.
- A new lifecycle must own the existing obligations and delete their old owners.
  It must use the original PublicationDecision; it cannot arbitrate commit again.

The actor task owns one affine cleanup obligation from OwnedExecution birth,
including before private issuance. Shared ExecutionResourceOwners provides
borrowed authority/resource custody; it is not a last-Arc task-loss trigger.
Runtime private enrollment happens inside its registered issuing operation.
Invocation close and late enrollment must meet at that same owner; no new
pending-operation registry is needed.

### Required removals in the first migrated consumer

| Existing mechanism | Replacement and deletion condition |
|---|---|
| Unconditional admission.scope_lease plus permanent final_intent custody | Terminal extraction/transfer of the one stage payload. Preserve immutable frozen selection on eligible retry and explicit external intent aliases. Delete permanent execution-owned holds from the retained admission route. |
| ExecutionResourceOwners.private OnceLock and duplicate OwnedExecution/workbench private classifiers | One enrolled private stage/obligation. Borrow its facts where needed; remove the alternate classification and duplicate private workbench view together. |
| OwnedExecution.workbench Option used for consuming private-view installation | Nonoptional workbench after removing that consuming installation route. No dummy replacement or unwrap-based adapter. |
| Optional WorkbenchEffectState.control and reply-derived terminal fallback | Actual nonoptional WorkbenchExecutionControl at this normalized boundary. Other optional-control APIs keep their distinct contracts. |
| Cell-level ParkedHoleAbortGuard and private HostInputRetirement decision path | The same affine execution obligation owns cell cleanup, including zero holes. Preserve narrow non-cell hole custody and independent public binding retirement. |
| Dead-scope HOST receipt used as a proposed live-scope cleanup shortcut | Exact terminal staging retirement with original write/admission identity. Use reviewed non-draining binding primitives and preserve World, visibility and metadata updates. Keep settle_retired_scope only for actual dead-scope callers. |

The [HostInputCustody representation parcel](../task-2.3-autonomous-drop-cleanup/subtask-2.3.1-guard-and-registrations/SUBTASK.md#released-hostinputcustody-representation-parcel)
is **joined** at `1b386ecb5e` plus `c71355651c`, independently of stage/lifecycle
work. Candidate controls passed 14/14 and public replay passed; the joined two-case
gate passed 2/2. The sum preserves MountedHostInput,
BindingLease, exact private writes and existing public/private cleanup mechanisms;
keep_binding still accepts before disarming. It claims no autonomous cleanup.

The held stage migration keeps exact mount admission/backing in the external claim
and removes execution-owned stage holds on terminal extraction. Surviving admission
facts must not retain a settled stage. A Weak substitution is not that migration.

### First coherent consumer

Migrate ordinary failing/cancelled cell finalization from runtime private issuance
through the OwnedExecution completion path and exact staging settlement. Include
a non-suspending private binding and a real HOST-backed display published by an
earlier unit before a later unit fails. The result must release execution-owned
staging while registry-selected callback expansion still uses its captured values
and source authority. Also cover queued HOST debt, an actual external HOST holder,
frozen retry/cancellation and uncertain compiler END. A literal-only callback or
an extraction-only helper does not qualify this replacement.

The cell releases its callback_scope share on terminal transition; ActorDisplays
continues to own confirmed, refused and unconfirmed display publication outcomes.
Callbacks, checkpoint capsules, source uncertainty and finite compiler residency
retain their separate lifetimes. This redesign consolidates decision owners,
without equating all resource lifetimes or treating Published as cleanup proof.

Unresolved release details are the exact terminal stage/write transition, its
recorded-epoch authority and lock order, and transfer of the execution's own lease
share. Machine panic retains faulted debt and last confirmed receipts; it never
permits retry on the removed machine. These are requirements on the replacement
operation, rather than additional fallback branches around the old layout.

### Adjacent bounded type hygiene

Keep the previously scoped ReadyBlock.observation migration: its constructor
rejects missing CheckedExpressionLift, so carry a named binding/lift record and
remove the nested Option<bool> encoding. This is independently bounded hygiene,
not lifecycle acceptance. Preserve the real multi-stage after-tool preparation,
running fragment and asynchronous finish; a synthetic two-case replacement is
not authorized. Explicit actor replacement remains a same-generation closure
swap, with no new source-publication authority.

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

