# Dedicated-session teardown: review boundary

Current review base: `f3130b3b6dd1ff9f0efc7bbe4792b11c7b4b15aa`.
The capture/disposal repair remains independently authorized in the child-transport
checkout. This note does not authorize expanding that writer into session removal.

The [source adjudication and active-compiler appendix](/srv/swarm/evidence/inanna/g3-foundations-20261027/checkpoint-teardown-design-adjudication.md)
answers the transport/registration questions below but leaves the final zero/removal
proof open: admitted off-checkout source work needs actual counted custody through
both transaction and ticket settlement. The [adjacent source audit](/srv/swarm/evidence/inanna/g3-foundations-20261027/checkpoint-teardown-adjacent-source-audit.md)
separates confirmed transport requirements from nonexistent or already guarded APIs.
No proposed `uncertain_source_custody_count` or registry method is existing-source
evidence until its issuer and consumer are implemented and checked.

The [source-traced proposal](/srv/swarm/evidence/inanna/g3-foundations-20261027/checkpoint-teardown-continuation-design.md)
extends the existing native `CustodyLease` with an opaque residency pin, transports
it through actual checkpoint/placement/actor custody, and always retains the
existing pending teardown worker once retirement is requested. This is preferable
to maintaining a second actor/session count, but is not yet accepted for implementation.

The coordinator's required distinctions are:

- A's affine disposal, B's lexical capsule, and destination C's placement keep
  their own lifetimes. Residency only prevents machine removal; it authorizes
  neither execution nor scope disposal. Metadata observers carry no residency.
- Eligibility for removal and registration of an autonomous remover are separate
  obligations. Dropping the last pin cannot repair an absent pending owner.
- The final exclusive checkout must observe zero residency and drain queued
  native cleanup before confirming removal. Weak-reference zero alone does not
  prove physical release. Disposal refusal retains both capability and residency.
- Abnormal task loss must have an owning retirement path even when `stopped`
  never runs. The actor terminal parcel's callback is not automatically proof
  that this separate machine-removal obligation is covered.

## Concrete additional replacement history

Fresh review found a missing producer/consumer in the proposal. A replacement
can use a different dedicated session: `ActorReplaceWith` reaches
`ResidentActorStart::capture`; `capture_decoded` chooses a fresh session when
the admitted profile lacks `RepoEvent`, and `stage_replacement` provisions it.
The replacement invariant requires compatible effects/permissions, not equal
session IDs.

`RetainedHandler` then carries the predecessor placement/resources into the
successor. Predecessor `finish_actor(Replaced)` calls `replacement_retired`, not
`stopped`. Successor shutdown eventually retires the old placement, while its
ordinary stopped path requests teardown only for the successor session. Perfect
pin transport would still leave the old machine without a pending remover.

Before accepting the design, cover retained predecessor residency and identify
the existing owner that synchronously registers old-session teardown. Compare
registration at replacement retirement with registration at retained-placement
finalization, including rollback, refusal, and successor loss. Do not solve this
by adding another mirrored registry or a caller-maintained boolean.

## Questions for Argon

1. Does the existing custody mechanism support the proposed residency transport
   without a cycle or an uncounted admitted entry path? Inspect fresh, same-session,
   replacement, retained-predecessor, and failed-placement paths.
2. Which current owner should register dedicated-session teardown on normal exit,
   replacement, and abnormal loss? Registration must survive observer cancellation
   and need no later unrelated checkout.
3. Can the final zero/drain probe be made atomic with existing checkout ownership,
   including a last B drop and refused host cleanup, without a new closing protocol?

Required discriminating histories remain: late A confirmation after shutdown's
deadline, delayed child admission surviving A release, final B cancellation,
live sibling, and a distinct-session replacement retaining its predecessor.
These are proposed acceptance gates, not executed evidence. The independent
review will record exact source findings separately from this design proposal.
