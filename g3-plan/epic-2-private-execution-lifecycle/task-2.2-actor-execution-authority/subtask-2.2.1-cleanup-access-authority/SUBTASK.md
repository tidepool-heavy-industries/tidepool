# Subtask 2.2.1 — Exact cleanup access and finite compiler-work residency

Status: checkpoint/HOST cleanup and inspection residency joined; finite cell-work
repair (C1) joined and independently accepted at `bdc05191fc`. Ordinary abandonment is held by the
[parent release gate](../TASK.md#release-gate-for-the-shared-lifecycle).
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
The [joined C1 receipt](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/host-operation-residency/joined-bdc05191/acceptance.json)
records five compiled targets, 11 passing cases including 25 operation histories,
and ten retained products with independent source/evidence verification. Older line
anchors refer to `c07fc9f467`; use named symbols at the assigned revision.

## Dependency and owned boundary

`A3-07`, `A4-05`, and `ARGON-R4-07` resource capability signatures (single-slot `ContinuationResourceOwner` with `ContinuationOwnerToken`, affine `RuntimeScopeDisposal`, and `with_sources_and_targets` in `retire_private_host_binding_owner`) and stored-epoch semantics specified in [Argon round 4](../../../reviews/argon/round-4-response.md); 2.1.1 lock changes integrated before touching admission/source owners.

Own `tidepool/runtime/src/session/{mod,resident,admission}.rs` cleanup access only; `exomonad/actor/src/resident_workbench.rs` access wrappers at 13740–13775,15437–15515. Hand off runtime files before 2.3 drain integration.
The released C1 parcel additionally owns finite-work transport in
`session/turn.rs`, actor `termination.rs` ticket/payload pairing and
`resident_workbench.rs` preparation handoffs, plus affected runtime/actor/session-
binary/host test callers and necessary declared test inputs. Reserve those
mechanisms with the same worker; this is not authority to edit renderer, scheduler
or removal policy.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

Corrected capture lifetime: mint isolated token root A and capsule B from the
same parent snapshot inside the owning runtime capture operation. A receives
opaque affine disposal authority with stored issuer/epoch and no lexical lease;
B alone receives refcounted capsule custody. Return opaque CapturedCheckpointScope
coupling the resources. Actor capture registers pending custody in that same
checkout before returning across an await. Token release retires A while prior
admitted children retain B through successful child source adoption. Cloneable
checkpoint metadata must not carry B. Keep library-free native capture valid.
See the [constructor and completion correction](../../../reviews/astra/checkpoint-custody-round2-disposition.md),
including the held late-completion/dedicated-session teardown boundary.
Parse external checkpoint tokens once, preserving spelling/refusal semantics and
registry-owned namespace/session/phase checks. Migrate the existing release/confirm
retry owner. The HostInputCustody sum preserves mounted input, binding lease and
fallible private lease acceptance before disarm. See the parent and
[Astra round 6](../../../reviews/astra/round-6-type-contract-review.md).

ResidentSessionCleanup authenticates exact session and stored OwnerStamp, then
checks owner-issued resource handles or same-lifecycle obligation membership.
Proof-required supersession remains distinct from the proposed ordinary
abandonment capability. The latter is not released by this subtask. No
set_actor_execution, authored execution or broad mutable-session escape.

Delete cleanup via retired private/public execution contexts and the empty-checkpoint workaround when its callers migrate. restore_lexical_scope is absent at base, not a completed deletion. Raw ScopeId/string plus a session stamp is not resource authority. Never refresh a stale epoch from the current session.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

## Released C1 repair: finite work, retained facts

The concrete worker interface is privately issued `ResidentSessionWork<T>` with
`facts: Arc<T>` and `residency: ResidentSessionResidency`. Use the same factual
allocation at every existing validation gate. A work clone retains those facts
and an already-issued counted lease; it does not mint execution authority.
Constructors remain with the actual runtime issuers, and actor-specific
`ResidentCompilerWork` pairing stays in exomonad-actor.

- `PrivatePreparationWork` and `CellAdmissionWork` carry finite preparation work.
  Shared `PrivatePreparationSnapshot`, `RuntimeCellAdmission`, `CellCheck` and
  `RuntimeCheckedPrefix` facts carry no new work-residency lease. Preserve their
  real selected-value, operand and binding custody.
- `PreparedRuntimeCell` and pending `SettledCellProgram` retain their owned work
  packet through compiler END and queued installation. Successful
  `begin_cell_program` consumes the packet into `StartedCellProgram`, retaining
  only the existing captured source origin and cancellation facts needed by the
  started prefix. Do not create a parallel program/work matching protocol or
  revoke a token through a shared mutable Option.
- The actor operation's `CellPreparationCustody`/`HostOperation` bridges all
  preparation checkouts, including empty programs and the gap between begin and
  the actual `BindingLease` acquisition. Return does not release that operation
  guard until the receiving binding custody exists.
- Every blocking compiler handoff owns its payload and a counted residency through
  both transaction context settlement and the ticket close sink, including error,
  cancellation, unused ticket and unwind. The public runtime convenience compiler
  path needs the same full-transaction guard even without an actor ticket.
- Validate the exact residency owner before reservation or installation effects.
  Keep compiler worlds, cached associations and retained factual metadata free of
  standing work leases. A missing lease field on portable data is not by itself a
  defect; trace the actual finite operation before adding a token.

The worker's recorded C1 counterexample retained a completed prefix and reported
`outstanding_custody() == 2` instead of zero in
`retired_checked_returns_preserve_results_and_discard_unpublished_captures`.
Acceptance requires that unchanged regression plus a normal completion history
which keeps snapshot, admission, CellCheck and prefix facts live after all finite
work packets have settled/dropped. A still-owned pending work clone legitimately
retains residency. Use a genuine
zero-capture fixture for the zero-work-count assertion: a captured value may
legitimately retain a `BindingLease`. Add refusal/unwind through the standalone
runtime convenience path, and preserve the real host-branch cancellation,
wrong-owner-before-effects and paired-ticket histories. Compile runtime, actor,
session binary and affected host test consumers; inspect the final cumulative
patch before integration.

The [candidate receipt](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/host-operation-residency/acceptance.json)
records 11 executed/passing focused cases and five compiled targets. Independent
review verified the exact candidate source and retained artifacts. Joined checks
remain required; these counts do not qualify the separate follow-ups below.

## Separate follow-ups

Activation preview/renderer work (C2 in the earlier review) needs its own finite
carrier from checkout issuance through renderer Wait/Produce, compiler settlement
and final preview validation. Retained `RuntimeActivationPreviewAdmission` facts
must remain free of new standing work leases. Review one actual issuer/consumer
and cancellation history before releasing that parcel. C1 does not implement it.

Dedicated-session removal is a different boundary owned by
[2.3.2](../../task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md).
It requires uncertainty accounting and the final zero/drain proof; neither C1 nor
activation work alone qualifies removal. Do not reuse the C2 label for removal
and silently omit renderer coverage.

## Acceptance and handoff

Foreign scope/hole in the same session refuses; stale stored epoch refuses; nonempty checkpoint cleanup succeeds without a live private scope. Error paths reap or preserve Unconfirmed. Concrete new selector names belong to 3.2.

```sh
swarm-build just test-lib exomonad-actor --exact resident_actor::owned_workbench::model_tests::g3_retired_execution_rejects_new_admission_and_after_tool --expected-count 1
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. Preserve the parent's real delayed-child
and capture-lifetime controls through this migration.

