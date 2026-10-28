# Runtime replacement contract after the c2 review

Current release decision: [1a95 replacement review](runtime-replacement-review-1a95.md).
The architectural directions below stand; its owned-checkout foundation is now
released with the narrower API and deletion contract in Subtask 2.3.2.

Source reviewed: `fe31f3cd6fe3b53405009120ab18dfd65b4e85bf`.
This responds to [Argon's revised first-consumer specification](/home/inanna/.gemini/antigravity-cli/brain/9bc29193-195c-4f0d-9905-dc913b8a6eb4/argon_review_c2e991e3a5.md)
and supersedes the open design directions in the [4f17 review](runtime-bounded-adjudication-4f17.md).
Four Astra-high peers and direct coordinator source reads support this revision:
[disposal](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/disposal-replacement.md),
[scheduler](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-c2-scheduler.md),
[shutdown](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/argon-c2-shutdown.md),
[independent architecture review](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/replacement-architecture.md).
These are design/source reviews, not execution of the proposed replacements.

## Change the systems producing the failures

The deliverable is an ownership replacement with deleted competing routes.
Adding missing guards, queues and counters around the current layout leaves
procedural agreement between independent representations as the correctness rule.
The owning [Epic 2](../../epic-2-private-execution-lifecycle/EPIC.md#architectural-replacement-objective)
now names five replacement targets and their deletion gates.

1. **Private staging:** keep shared admission identity/validation, but make one
   runtime phase payload own the producer's leases, compiler-basis custody,
   authored/HOST progress and frozen selection. Terminal settlement transfers
   that payload once. Delete permanent staging ownership from the shared
   admission and the separate phase/final-intent consistency rule. Genuine
   publication attempts, callbacks and compiler work retain their own custody.
2. **Cell lifetime:** one affine obligation travels on OwnedExecution through
   actual completion delivery and application. Reuse the execution lifecycle and
   InvocationWork enrollment. Delete cell-terminal hole-based cleanup and
   independently authoritative private views; preserve non-cell hole ownership.
3. **Machine access and scheduling:** carry machine and receipt as one owned
   checkout; attach actor coordination to the canonical registry incarnation.
   Delete wrapper-owned cleanup maps, competing notifier/worker routes and manual
   post-detachment settlement branches. Existing runtime queues remain owners.
4. **Source work:** use one runtime action constructor and settlement path for
   direct lease claims and compiler transactions, with exact issuer membership.
   Delete duplicated collection/settlement loops. A new pair of numerical
   projections is not a replacement for that owner.
5. **Actor shutdown:** transfer actual affine behavior resources to one resident
   teardown payload and operation used by normal and abnormal loss. Delete
   consumption-by-await-order, boot discard, discarded placement receipts and
   parallel abnormal resource teardown. Exit observations and workspace terminal
   projection keep their existing distinct owners.

Each new abstraction must identify its actual issuer, production consumer and
old surface removed. A smaller intermediate compile checkpoint may be useful;
it remains incomplete while its old decision route survives. Do not add a
framework whose first complete consumer is a test.

## Argon corrections accepted, remaining contracts narrowed

Accept preservation of held source admission, independent callback/uncertainty
accounting, immutable frozen retry, the direct affine task carrier, canonical
registry allocation, drain-outside-writer, close-before-drain intake and committed
workspace transfer. Those corrections resolve important parts of the prior hold.

The remaining issues belong in the owning replacement operation:

| Boundary | Source-backed constraint and required resolution |
|---|---|
| Private stage retirement | `PrivateExecutionAdmission.scope_lease` and custody-bearing `compiler_basis` remain held after taking final_intent; queued HOST writes retain the whole admission. `settle_retired_scope` refuses a live scope. Move that custody into the stage payload and define exact live-scope staging retirement, preserving per-write backing and World/visibility updates. |
| Active completion | Closing new work does not permit aborting Running/Parked/Capturing checked work. Settle the actual return/continuation owner before taking its stage. Keep unresolved commit and native fault debt with the exact owner. |
| Source-action observation | Gate claims deduplicate gates while sources/targets can belong to multiple runtime issuers. `admit_local` does not know that membership. Two independent active/unconfirmed atomics do not provide a synchronized transition. Define membership and settlement once on the aggregate action, including partial refusal, additional targets and close-sink unwind. |
| Final removal | Late lease Drops do not take source_issuance. Repeated empty-queue snapshots do not prove the queue-to-close handoff. Specify that handoff and keep sealed machine/receipt together until destruction; maintain dedicated-session eligibility independently. |
| Placement confirmation | ActorRunTarget returns counts, not `Result`; the wrapper discards them. Define a typed outcome preserving remaining debt. A claim captured only by operation drops before outer machine settlement; the detached checkout must own it through that boundary. |
| Shutdown delivery | A once abnormal callback cannot by itself own late serial behavior. Accepted envelope destruction needs a surviving payload consumer; stale completion must not retire a live actor. Preserve staged placement policy when taking boot before the first await. |
| Workspace projection | The existing successor observer is bound to its own exit. A predecessor alias of transferred custody cannot project a successor terminal or authorize rollback. Preserve terminal-before-projection and unconditional host retirement delivery. |

The counter observation criticism invalidates the proposed counter-only proof;
it does not claim every normal uncertainty path currently permits removal.
Current paths often append canonical uncertainty before releasing gate claims.
Likewise, all-zero placement counts may be legitimate idempotence; they simply
do not establish complete cleanup.

## Delivery sequence and review decision

Review the owned detached checkout first with the actual with_host_machine
consumer, deleting its split settlement path. Then deliver the ordinary
failing-cell stage/affine handoff through real HOST-backed callback and task-loss
histories. Resident shutdown migrates through the same retained cleanup boundary.
Source-action accounting and final dedicated removal have separate acceptance.

The exact stage/write settlement, retained cleanup recipient, source-action
membership and shutdown handoff still need concrete interface review before
implementation. This is not a blanket release. The next Argon review should
challenge these replacement/deletion contracts and the first consumer, rather
than expand another global state table or patch each failure independently.

C1, registry destruction, ENTER emitter cleanup and workflow-test registration
are joined and independently verified. The [live checkpoint](../../wave-1-checkpoint.md)
records exact revisions and executed counts. They do not qualify the held
lifecycle, complete matrices, deletion gate or frozen hosted bundle.
