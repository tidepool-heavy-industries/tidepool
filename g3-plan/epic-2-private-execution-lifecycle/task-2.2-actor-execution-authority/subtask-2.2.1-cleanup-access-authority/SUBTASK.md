# Subtask 2.2.1 — Restrict cleanup to this execution's resources

Status: Implementing; exact acceptance remains pending. Parent: [task contract](../TASK.md).
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

`A3-07`, `A4-05`, and `ARGON-R4-07` resource capability signatures (single-slot `ContinuationResourceOwner` with `ContinuationOwnerToken`, affine `RuntimeScopeDisposal`, and `with_sources_and_targets` in `retire_private_host_binding_owner`) and stored-epoch semantics specified in [Argon round 4](../../../reviews/argon/round-4-response.md); 2.1.1 lock changes integrated before touching admission/source owners.

Own `tidepool/runtime/src/session/{mod,resident,admission}.rs` cleanup access only; `exomonad/actor/src/resident_workbench.rs` access wrappers at 13740–13775,15437–15515. Hand off runtime files before 2.3 drain integration.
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

ResidentSessionCleanup authenticates exact session and stored OwnerStamp, then checks owner-issued resource handles or same-lifecycle obligation membership. It exposes only owned cleanup, including ordinary abandonment and proof-required supersession. No set_actor_execution, authored execution or broad mutable-session escape.

Delete cleanup via retired private/public execution contexts and the empty-checkpoint workaround when its callers migrate. restore_lexical_scope is absent at base, not a completed deletion. Raw ScopeId/string plus a session stamp is not resource authority. Never refresh a stale epoch from the current session.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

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

