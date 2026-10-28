# Subtask 2.1.1 — Linearize retirement with the selected item grant

Status: bounded runtime repairs/controls joined; remaining migration and full
acceptance require current-source dispatch under the [parent contract](../TASK.md).
No blanket planning pause applies.
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

`A3-05` and `A4-03` lock/acquisition, Drop-edge release before `RunningCheckedTicket`, and `std::mem::take(&mut *execution.completed_values.lock())` leaf-lock protocol specified in [Argon round 4](../../../reviews/argon/round-4-response.md).

Own `tidepool/runtime/src/session/admission.rs:2945–3217,5025–5036` and `source_admission.rs:116,881–896`; focused superseded_execution.rs controls. Serialize runtime owner edits with 2.2.1.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

A5 guard refinement: release both guards before the actual RunningCheckedTicket::new / super::complete_native_transition path. Validate and derive diagnostics before terminal row transfer; a refused settlement preserves completed_values and phase. Do not hold its leaf guard during retirement or drop moved custody under issuer/private/prefix locks. Replace `retire_scope_exclusive(..., retire_source: bool)`, `reconcile_private_visible_hosts(..., freezing: bool)`, and the 4-tuple `settled_native_bindings` iterator item with `ScopeSourceRetirement`, `PrivateHostMountWindow`, and `SettledNativeBinding<'a>` (`ARGON-R6-03` in [Argon round 6](../../../reviews/argon/round-6-type-hygiene-and-anti-jank.md)). See [Astra round 5](../../../reviews/astra/round-5-handover.md) and the parent contract.

Capture RuntimeCheckedReturnOwner from the private admission's exact active prefix/running item, without a hole string. Validate identities and phases under the agreed synchronization protocol. Source retirement and grant publication become one observable transition; failure changes neither. Return owner names RunningCheckedItem.

Delete hole identity and delayed accept_retired_return authority issuance. No grant writer outside retirement; no fallible insertion after source mutation. Do not assert prefix/private/source is established order: source->private already exists. Remove/prove exclusion of the inverse before choosing locks.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

## Acceptance and handoff

Refused retirement leaves no grant; unauthorized/cross-execution return still refuses; same selected item resumes ordinarily. Exercise contested empty-program/retirement transitions with an independent scheduling control, not timing-only sleeps.

```sh
swarm-build just test-lib tidepool-runtime --exact session::resident::activation_input_tests::superseded_execution::refused_source_retirement_cannot_seal_selected_return --expected-count 1
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. See the live ledger for exact joined evidence and remaining controls.

