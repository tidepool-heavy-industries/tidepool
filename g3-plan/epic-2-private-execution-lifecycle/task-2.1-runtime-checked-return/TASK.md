# Task 2.1 — Item-owned checked return and ordinary reentry

Status: Draft; atomic issuance, global lock hierarchy and Drop edges (`A3-05`, `A4-03`), and zero-ambient-lookup
child transport with `SynchronousScope` vs `GreenThread` borrow lifetime (`A3-06`, `A4-04`) specified in
[Argon round 3](../../reviews/argon/round-3-response.md) and [Argon round 4](../../reviews/argon/round-4-response.md)
(responding to [Astra round 3](../../reviews/astra/round-3-handover.md) and [Astra round 4](../../reviews/astra/round-4-reconciliation.md)). Parent: [Epic 2](../EPIC.md).
Parcels: [2.1.1 atomic issuance](subtask-2.1.1-atomic-return-issuance/SUBTASK.md),
then [2.1.2 child transport](subtask-2.1.2-child-borrow-transport/SUBTASK.md).
Own tidepool/runtime/src/session/{admission,resident,source_admission}.rs:
admission 205, 1555, 2709, 2895–2903, 2945–3217, 3410–3479, 4307–4325, 5025–5042, 5178–5330; source_admission 881–896;
resident 1648, 2755, 5813–5860, 9065, 9858, 9916–10050, 10171–10197, 10524–10619 and ordinary reentry validation;
`exomonad/actor/src/resident_workbench.rs:14710–14732` (`run_owned_scope_callback`).
Own focused activation_input_tests/superseded_execution.rs callers.
Read-only: source fence, exact session/epoch/scope lease and affine item completion.
Coordinate common runtime edits with 2.3 and actor calls with 2.2.

## Proposed interface

```rust
impl PrivateExecutionAdmission {
    pub fn capture_checked_return_owner(
        self: &Arc<Self>, session: &PersistentSession,
    ) -> Result<RuntimeCheckedReturnOwner, SessionError>;
}
// Existing issuer method retains its shape, but performs sealing itself:
fn retire_with_checked_return(
    self, successor: NotebookGenerationId,
    checked_return: Option<RuntimeCheckedReturnOwner>,
) -> Result<RuntimeSourceRetirementProof, (Self, SourceAdmissionError)>;

enum HoleCheckedAuthority {
    None,
    Root(Arc<CheckedTurnCompletion>),
    BorrowedChild(CheckedItemBorrow),
}
```

`RuntimeCheckedReturnOwner` privately binds `prefix: Weak<RuntimeCheckedPrefix>`,
`execution: Weak<PrivateExecutionAdmission>`, `running: Weak<RunningCheckedItem>`,
`source: RuntimeSourceAdmission`, and `admission_digest`. It has no hole ID.
In `capture_checked_return_owner`, inspect `PrivateAuthoredProgram::Active` to
clone `prefix: Arc<RuntimeCheckedPrefix>`, release the lookup lock, then validate
the prefix/private/source tuple under the reviewed synchronization protocol below.
Verify `private_guard.phase == PrivateExecutionPhase::Open`,
`final_intent.get().is_none()`, `PrivateAuthoredProgram::Active` still points to
`prefix`, and `prefix_guard.phase` is `CellPhase::Parked(running)` with
`running.retirement.get().is_none()`. Missing or stale active item refuses.

`ScopeRun`/`Green` child frames carry
`HoleCheckedAuthority::BorrowedChild(CheckedItemBorrow)` while the root retains
`HoleCheckedAuthority::Root`. **Zero-ambient-lookup transport (`A3-06`):**
1. Capture the exact parent hole's authority only when constructing a
   ScopeRun/AsyncSpawn callback payload. Reuse the exact-hole lookup underlying
   `live_payload_handle`/`live_payload_handle_owned_by` (`resident.rs:5813–5860`),
   with explicit `ChildBorrowKind` at those production callers. Do not attach a
   running-item borrow to general payload handles used by long-lived displays or
   tools. Transport it in private callback `RootCustody.child_borrow`.
2. `run_scoped_child_entry` validates the borrow before consuming the rooted
   callback, then carries `HoleCheckedAuthority::BorrowedChild` through child
   suspension, completion and ordinary reentry. It never calls root `park()` or
   `capture_ticket()`, and never clones `CheckedTurnCompletion`.
3. Every child entry, completion and reentry uses the same kind-sensitive
   `CheckedItemBorrow` validation. Delete the contradictory unconditional
   `ensure_parent_parked` instruction. Immediate parent-hole/callback scope
   custody remains independently checked; the root-item borrow cannot replace it.

**Corrected child lifetime (`A5-03`, [Astra round 5](../../reviews/astra/round-5-handover.md)):**
The proposed borrow has private fields:

```rust
struct CheckedItemBorrow {
    prefix: Weak<RuntimeCheckedPrefix>,
    running: Arc<RunningCheckedItem>,
    item_index: usize,
    kind: ChildBorrowKind,
}
```

`RunningCheckedItem` (`admission.rs:2548–2552`) has no affine completion Drop or
strong backpointer to the prefix. Retaining it preserves identity while Green
finishes its current drive; retaining `CheckedTurnCompletion` would duplicate the
root obligation. A weak running field expires after `Ready`/`Complete` replaces
`Capturing(running)` and the completion ticket drops (`2620–2630,2987–2989,3021–3034`).
The callback/invocation releases this borrow when settled/dropped; no registry
or general callback retention is introduced.

`ChildBorrowKind` describes the effective relationship to the **root item**:
root -> Scope is `SynchronousScope`; any AsyncSpawn promotes to `GreenThread`;
a ScopeRun descendant inherits its parent's kind. Never demote a Green descendant
or blindly retain synchronous kind when spawning under a scope. Exact immediate
parent custody and root-item identity are separate checks.

Under the reviewed prefix -> private -> source synchronization:
- Validate exact session/epoch, scope lease, private phase, prefix identity and
  source issuer. Never replace the captured item with an ambient active item.
- With source Open, synchronous children require `Parked(current)` with
  `Arc::ptr_eq(current, &running)`. Green descendants allow matching Parked or
  Running, or Ready/Complete with `snapshot.compiler_prefix.next_item() ==
  item_index + 1` and no retirement grant. This last window exists because Green
  polls parent resume before running the queued child callback (`green.rs:229–236,
  595–619`); parent completion is harvested when that drive returns.
- Failed, ReturnedAfterRetirement, a later reservation, a different running item,
  or a later compiler prefix refuses. A completed prefix never authorizes reload:
  `capture_checked_return_owner` still requires `Active(prefix)` plus the exact
  `Parked(running)` root, before committing any retirement.
- With source Retired, both kinds require a sealed proof for this source and
  exact `Parked(current)` identity. This permits child reload in spawn -> await,
  not reload from an unawaited child after its parent completed.

Controls cover spawn -> await, spawn -> parent completion before child entry,
child reload after completion/later item, Scope-under-Green and Green-under-Scope.
Validate both successful ordinary child work and refusal before retirement/hole
consumption; merely accepting an expired weak borrow is not a control.

The R6 mode enums are acceptable when they preserve existing predicates:
`ScopeSourceRetirement` distinguishes retiring source admission from preserving
held source custody; `PrivateHostMountWindow::FreezingForPublication` accepts
**Open or Freezing**, as the existing freezing path does. Named
`SettledNativeBinding` fields preserve the original iterator's exact values.
These names cannot narrow admission or alter retirement semantics.
See [Astra round 6](../../reviews/astra/round-6-type-contract-review.md).

## Atomic transition and ordinary resume

**Proposed synchronization protocol (`A3-05`, refined by `A4-03`):**
Address the following three identified `Lock 3 (with_open_sources) -> Lock 2 (execution.state)`
inversions in `admission.rs`. The intended hierarchy is `Lock 1 (RuntimeCheckedPrefix.state)
-> Lock 2 (PrivateExecutionAdmission.state) -> Lock 3 (source/issuer locks)
-> Lock 4 (completed_values)`; the three hoists alone do not establish it globally:
1. **`admission.rs:5025–5042` (`begin_world_cell_program` empty branch)**: Hoist
   `let mut private_lifecycle = execution.zip(preparation).map(|(exec, prep)| (exec.state.lock(), prep));`
   before `admission.with_open_sources`.
2. **`admission.rs:2895–2903` (`RuntimeCheckedPrefix::start`)**: Acquire
   `let private_state = self.admission.private_execution().map(|p| p.state.lock());`
   after `self.state.lock()` (Lock 1) and *before* `self.admission.with_open_sources`
   (Lock 3), passing `private_state.as_deref()` into `is_current_predecessor_locked`.
3. **`admission.rs:4307–4325` (`PersistentSession::reserve_checked_item`)**: Acquire
   `let mut private_state = prefix.admission.private_execution().map(|p| p.state.lock());`
   after `prefix.state.lock()` (Lock 1) and *before* `prefix.admission.with_open_sources`
   (Lock 3), passing `private_state.as_deref_mut()` into `is_current_predecessor_locked`
   and `claim_authored_program_locked`.

4. **Drop-safe guard release in `RuntimeCheckedPrefix::start` (`admission.rs:2825, 2895–2913`, `A4-03`)**:
   Hoist `let private_state = self.admission.private_execution().map(|p| p.state.lock());` after `let mut state = self.state.lock();` and *before* the first `is_current_predecessor` check at `2825`, passing `private_state.as_deref()` into `is_current_predecessor_locked` at both `2825` and `2898`. After `state.begin_running(execution)` installs the running phase, **drop the newly hoisted private guard and the existing prefix guard before `RunningCheckedTicket::new` (`2908`) and `super::complete_native_transition(admission)` (`2909`)**, because on failure/unwind `RunningCheckedTicket::drop` calls `completion.fail()` -> `private.fail_authored_program()`, which acquires `Lock 1 -> Lock 2`.
5. **Eliminate the `Lock 4 (completed_values) -> Lock 3 (retire_scope_exclusive)` edge (`admission.rs:5276–5322`, `A4-03`)**:
   Do not hold `completed_values` across scope retirement. After all fallible
   owner/source/proof/frontier validation, derive write diagnostics under the leaf
   lock and release it. At the terminal mutation boundary, take the rows with
   `std::mem::take(&mut *execution.completed_values.lock())`, releasing that guard
   immediately, then retire. Ordinary abandonment follows the same ordering:
   refusal before the terminal boundary preserves rows and phase. Drop moved
   metadata/custody outside source/private/prefix guards. Do not mechanically take
   the rows at function entry or introduce a fallible operation after taking them
   without retaining the terminal obligation.
   The existing exclusion is `RuntimeAdmissionOwner::source_issuance`
   (`admission.rs:2072–2081`); `retire_source_admission` takes lexical/source
   custody locks (`4830` onward). These are actual lock edges, not evidence that
   `retire_scope_exclusive` recursively takes the same transition lock.


Required semantics regardless of protocol:
1. Upgrade the exact prefix/private/running owners; revalidate owner, epoch,
   source, digest, `Open`, `Active(prefix)` and `Parked(running)` identity.
2. Validate the matching fenced attempt and zero claims/unconfirmed work.
3. Source retirement and the selected running item's grant are one observable
   transition, before reply or await. Grant publication has one writer; any
   `OnceLock::set` failure must be impossible by the enforced synchronization,
   not a fallible step after source mutation. Failed validation changes neither.
4. Ordinary resume validates the same transition; no observation can see a
   committed selected retirement with its grant missing. Keep the no-selected-
   return retirement path closed to every checked continuation.

In `settle_superseded_private_execution` (`admission.rs:5277–5293`), filter out
`CertifiedPrivateValueProof::Execution(item)` where `item.item().kind() == CheckedItemKind::Expression`
from `completed_values` so pre-reload expression observations (`"observation0"`)
are not reported as discarded binding writes, and delete `publication_empty: bool`
from `PrivateAuthoredProgram::ReturnedAfterRetirement` (`admission.rs:205, 3436–3448`,
`ARGON-R3-05`).
**Runtime type-hygiene replacements (`ARGON-R6-03`, [Argon round 6](../../reviews/argon/round-6-type-hygiene-and-anti-jank.md))**:
- Replace `retire_scope_exclusive(scope, retire_source: bool)` (`persistent.rs:5233`, `admission.rs:5321`) with `enum ScopeSourceRetirement { RetireSourceAdmission, PreserveHeldSourceAdmission }`.
- Replace `reconcile_private_visible_hosts(..., freezing: bool)` (`admission.rs:5333`) with `enum PrivateHostMountWindow { OpenExecution, FreezingForPublication }`.
- Replace `settled_native_bindings(&self) -> impl Iterator<Item = (&str, &SymbolIdentity, u64, u64)>` (`admission.rs:2756`) with `SettledNativeBinding<'a>`.

In validate_reentry retain owner, lexical lease, phase and predecessor checks.
Then require either a matching sealed proof validated against this retired
source, or with_open_sources(||()). Validate before consuming a hole.
Ordinary resume handles the authorized item and its nested returns. Other
executions/siblings and stale/replayed grants refuse without consuming their hole.
Grant permits return only; fresh compilation/mounts/trailing items remain revoked.

Captured post-retirement roots and staged interfaces are dropped, never committed
into A or B. Preserve item failure/cleanup bookkeeping and the suffix's real error.
Keep the existing unconditional CheckedTurnCompletion::fail (3171–3180) and
capture-ticket drop path. They need tests, not a new closed-source exception.

## Commitment and refusal laws

The first interface review names the private constructor/issuer and commitment
point for each changed capability. A shaped token or matching scope ID is not
authority; `CheckedItemBorrow` is not an affine completion. Read-only accessors
cannot reconstitute a return grant or promote a child borrow to root completion.

| Operation | Commitment point | Required failure distinction |
|---|---|---|
| `retire_with_checked_return` | Source becomes Retired and the selected running item gets its grant under the reviewed critical section | Validation refusal returns the same fence with no grant; source may already be Fenced and must not be reopened. After commitment, cancellation/reply loss preserves retirement and grant evidence. |
| Ordinary reentry | Native engine consumes the exact parked frame | Rejected validation/answer retains the hole and retry ownership. Failure after consumption fails the item and preserves committed operations; it does not recreate a retryable hole. Preserve Rejected versus Consumed. |
| Terminal private settlement | Validated terminal phase/write accounting installed and retirement begins | Pre-boundary refusal retains rows and capabilities. After mutation, failure retains the terminal obligation/uncertainty; it never restores Active or reports rollback of a committed reload. |

Test at gates immediately before and after the retirement critical section,
without inserting awaits or arbitrary callbacks under its locks. Include refused
fences and another execution on the same source. Record actual transition events;
a sequential property cannot establish atomic visibility or race safety.
[3.2.1](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md)
owns the generated histories and controlled schedules using these laws.

## Deletion gate

Delete RuntimeCheckedReturnOwner.hole, CheckedTurnCompletion::capture_return_owner's
hole argument, accept_retired_return's separate delayed authority path,
ResidentSession::capture_checked_return_owner's parked-leaf scan, and
resume_superseded_classified. Migrate ordinary callers with 2.2.

```sh
rg -n 'resume_superseded_classified|accept_retired_return|hole: String' tidepool/runtime/src/session/admission.rs tidepool/runtime/src/session/resident.rs
```

Expected no legacy implementation matches. Inspect the retained return-owner
fields and capture signature as well; renaming the hole field does not pass.

## Executable acceptance

```sh
swarm-build just test-lib tidepool-runtime --exact session::resident::activation_input_tests::superseded_execution::retired_checked_returns_preserve_results_and_discard_unpublished_captures --expected-count 1
swarm-build just test-lib tidepool-runtime --exact session::resident::activation_input_tests::superseded_execution::retired_checked_return_refuses_sibling_and_unknown_holes_without_consuming --expected-count 1
swarm-build just test-lib tidepool-runtime --exact session::resident::activation_input_tests::superseded_execution::source_retirement_without_selected_return_does_not_authorize_capture --expected-count 1
swarm-build just test-lib tidepool-runtime --exact session::resident::activation_input_tests::superseded_execution::refused_source_retirement_cannot_seal_selected_return --expected-count 1
```

Extend these through parent/child ScopeRun and Green returns, later suffix
suspension and cancellation, then pass 3.2. A direct ordinary-resume test must
catch moving proof sealing back to the removed alternate API. Compile actor and
host test consumers of the changed runtime API before declaring readiness.

