# Task 2.2 — One actor execution authority and terminal settlement

Status: Draft; handle-authenticated `ResidentSessionCleanup` (`A3-07`, `A4-05`, `A5-04`),
`ARGON-R4-07`..`08` (`ARGON-R4-09` retracted), and parse-at-the-edge `CheckpointToken`/`CapturedCheckpointScope`/`HostInputCustody`/enum state hygiene (`ARGON-R6-03`) specified in [Argon round 3](../../reviews/argon/round-3-response.md),
[Argon round 4](../../reviews/argon/round-4-response.md), [Astra round 5](../../reviews/astra/round-5-handover.md), and [Argon round 6](../../reviews/argon/round-6-type-hygiene-and-anti-jank.md); agree shared state with 2.3.
Parent: [Epic 2](../EPIC.md).
Parcels: [2.2.1 cleanup access](subtask-2.2.1-cleanup-access-authority/SUBTASK.md)
and [2.2.2 lifecycle/outcomes](subtask-2.2.2-terminal-outcomes/SUBTASK.md).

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
decision, exact session/epoch (`OwnerStamp`) and admitted private scope. CleanupOnly
owns exact continuation/host-lease/checkpoint/private-retirement obligations and
recorded completions. ExecutionSettlement records outcome and confirmed/unconfirmed
cleanup. None means no private admission; it cannot substitute for a completed
cleanup receipt.

ExecutionResourceOwners becomes storage for this same lifecycle, not another
private OnceLock/state machine. OwnedExecution/workbench views borrow it.
**Manage `callback_scope` and duplicate `Arc` clones (`ARGON-R3-03`, `ARGON-R4-08`)**:
remove the duplicate `Arc<ExecutionPrivateScope>` clone in
`owned.workbench.private_execution` (`owned_workbench.rs:1173`). Keep
`owned.state.effects.callback_scope` (`1165`) while the cell is `Active` so
committed cells that publish selectable/expandable displays retain their
`CallbackExecution.scope` lease (`display_callback_tests.rs:291–391`), and `.take()`
`owned.state.effects.callback_scope` when transitioning `Active -> CleanupOnly`
(and at normal finalization entry), rolling back uncommitted display/source/watch/reply-tool
registrations when a cell is not published (`ARGON-R4-08`). Also route Branch 3
of `begin_owned_finalization` (`owned_workbench.rs:2446`, ordinary cell failure/rejection/cancellation)
through `CleanupOnly` -> `with_execution_cleanup` -> `cleanup_session.abandon_private_execution(&private.admission)`,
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
// Handle-authenticated cleanup methods on ResidentSessionCleanup<'a, H, O>:
// - abort_owned_continuation(&mut self, cont_id: &str, owner_token: &ContinuationOwnerToken, reason: String) -> Result<bool, ResidentError>
// - retire_private_host_binding_lease(&mut self, lease: &mut PrivateHostBindingLease) -> Result<(), ResidentError>
// - retire_checkpoint_scope(&mut self, disposal: &mut RuntimeScopeDisposal) -> Result<ScopeRetirement, SessionError>
// - abandon_private_execution(&mut self, execution: &PrivateExecutionAdmission) -> Result<ScopeRetirement, SessionError>
// - settle_superseded_private_execution(&mut self, execution: &PrivateExecutionAdmission, proof: &RuntimeSourceRetirementProof) -> Result<SupersededPrivateExecution, SessionError>
// - post-drain observation matches queued writes to the exact execution (Weak identity), not its shared source
```

1. **Runtime (`tidepool/runtime/src/session/mod.rs:634–648`, `resident.rs`, `admission.rs`)**:
   - Expose `OwnerStamp { owner: self.owner.clone(), epoch: self.owner_epoch }` via
     `RuntimeLexicalScopeLease::owner_stamp(&self)` and `PrivateExecutionAdmission::owner_stamp(&self)`.
     Cleanup never refreshes those stored stamps from the current owner. Fresh
     runtime capability issuance may capture its own issuer/epoch once at minting;
     that is not a replacement for a retained handle's stored stamp.
   - **Fix `retire_private_host_binding_owner` catch-22 (`resident.rs:7460–7463`, `ARGON-R4-07`)**:
     Replace `facts.original_source.with_open_target(&target, ...)` with
     `RuntimeOriginalSource::with_sources_and_targets([facts.original_source.clone()], [target.clone()], |_, _| ...)`
     so cleanup authenticates retained source/target custody without requiring
     the source to remain open. Preserve the exact pending write, execution,
     binder, epoch, live target and association checks; this is not fresh admission.
     The source refusal path is verified, not yet an executed permanent-deadlock
     reproduction. Test explicit lease retirement and queued dropped-host cleanup
     after actual source retirement, before superseded settlement. Also preserve
     the already-retired-scope settlement path and foreign-lease refusal.
   - **Handle-authenticated `ResidentSessionCleanup` (`A3-07`, `A4-05` in [Argon round 4](../../reviews/argon/round-4-response.md))**:
     - **Single-slot `ContinuationResourceOwner` carrying `ContinuationOwnerToken`**:
       `with_continuation_resource_owner` (`resident.rs:5071–5082`) replaces a single slot already used by `ExecutionResourceOwners` (`resident_workbench.rs:9196–9217`). Attach `cleanup_token: Option<ContinuationOwnerToken>` directly to `ContinuationResourceOwner` (`ContinuationResourceOwner::new_with_token(custody, token)`) and embed `ContinuationOwnerToken` inside `ExecutionResourceOwners` so the single `session.with_continuation_resource_owner(resource_owners.continuation_owner(), ...)` call at `resident_workbench.rs:9212` installs both `ExecutionResourceOwners` custody and the runtime-verifiable `ContinuationOwnerToken` without nesting or slot displacement. Also migrate `retain_continuation_resource_owner` and `classify_parked` resource deduplication (`resident.rs:5087–5108,10392–10410`), preserving custody allocation identity and token on resuspension. A token is privately issued with the lifecycle; a UUID parsed or minted by an arbitrary caller is not cleanup authority. `abort_owned_continuation` verifies `entry.resource_owners.iter().any(|o| o.cleanup_token() == Some(owner_token))`.
     - **Retry-preserving affine checkpoint disposal and parse-at-the-edge `CheckpointToken` (`A5-04` in [Astra round 5](../../reviews/astra/round-5-handover.md), `ARGON-R6-03` in [Argon round 6](../../reviews/argon/round-6-type-hygiene-and-anti-jank.md))**:
       - **Source-audited lifetime correction (2026-10-27):**
         `capture_retained_context_scope` creates token root A, then
         `retain_lexical_scope(A)` creates independently retained capsule scope B.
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
         not the cloneable `CheckpointLease` preview. Migrate both
         `settle_checkpoints` and existing `release_checkpoint` /
         `confirm_checkpoint_release` (`lineage.rs:396–528`) through the same
         transfer/acknowledgement owner, retaining its retry behavior.
         Cleanup borrows `&mut RuntimeScopeDisposal` from the retained obligation.
         Verify exact session/epoch, nonroot scope, issued lease and registration
         ownership before mutation. Validation Err or unwind must leave that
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
     - `abandon_private_execution` and `settle_superseded_private_execution`
       take `&PrivateExecutionAdmission` and verify `execution.owner_stamp() == self.stamp`.
2. **Actor (`exomonad/actor/src/resident_workbench.rs`)**:
   - `with_active_execution` (and the task-local gate inside `with_machine_wait_mode`
     when an owned cell lifecycle is bound) validates `ExecutionLifecycle` inside the
     checkout closure before `set_actor_execution`: requires
     `PrivateExecutionAuthority::Active(active)`, `owner_stamp.matches(...)`, and
     when `active.private` exists, requires `context.placement.lexical_scope` to match
     `active.private.private_scope` (or active `callback_scope`), rejecting any
     stale/cloned `public_scope` or post-`Active` context.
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

