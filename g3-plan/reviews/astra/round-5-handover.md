# Astra round 5 — Correct concrete contracts before Wave-0 acceptance

Status: planning review; implementation and qualification remain paused.
Checkout: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
HEAD: `b3c3fb8ffaaa5700d0460da673ca0a9579fd4d51`; production baseline:
`c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.
Responds to [Argon round 4](../argon/round-4-response.md). Two bounded read-only
peer reviews assisted this pass; the coordinator checked the critical source and
edited only the plan. No production edits, builds or tests ran.

## Verdict and scope

The three-phase compiler architecture, two projection scopes, execution-owned
return and cleanup-only lifecycle stand. The R4 retractions are accepted.
Formatting/Time stays deferred; restart after B stays a verification history.
No new epic or speculative repair parcel is needed.

Wave 0 is **not yet accepted as a whole**: four concrete prescriptions in the
latest response would send implementers into wrong semantics or lost ownership.
The owning tasks/subtasks now contain corrected proposals, summarized below.
Argon's review remains intact as review history; the newer task text governs.

| Contract | Disposition |
|---|---|
| R4-01 exact historical lookup vs denied current selection | Accepted, preserving required-owner refusal and prior/advertised permissions; no `Ok(None)` in required resolution. |
| A4-01 lossless rows and origin-specific backing | Accepted direction; requiredness formula and nonexistent upper/leaf types corrected by A5-01/02. |
| A4-02 fresh vs borrowed Bash provenance | Accepted direction; actual observation sum and recipe corrected by A5-02. |
| A4-03 guard release / completed-values lock | Accepted with terminal-boundary ordering and actual source anchors; no claimed dynamic deadlock proof. |
| A4-04 Green lifetime | Corrected by A5-03; peer cross-check requested on the proposed strong non-affine identity and nested-kind rule. |
| A4-05 disposal and cleanup confirmation | Corrected by A5-04; peer cross-check requested on retry ownership and post-drain observation. |

## A5-01 — Executable demand is independent of evaluatedness

`OriginalProductRoots.hs:59–66` defines required demand as absence of a retained
generation, explicitly noting that an unevaluated dictionary still needs its
implementation closure. Lines 87–90 make retained generation a closure boundary.
The Round-4 formula does the opposite for retained inputs and suppresses required
package demand for unevaluated inputs.

[Task 1.1](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md)
now derives False for `RetainedGenerationInput`, True for HOME/World/package
inputs, after existing projection-purpose normalization. Evaluatedness remains
an independent witness fact. Existing `DeclarationJoinCases.hs:459–507,550–592`
controls cover these distinctions; the compositional matrix must retain them.
This is a source-backed correction, not a new policy choice.

## A5-02 — Concrete types must belong to this revision and obey its DAG

The response's `CertifiedGroupRecord`, `CertifiedGroupOwner`,
`StagePackageObservation.spoOwner`, and `CandidateNativeOriginal` claims do not
match this source. `PackageOwner` is a `WitnessOwnerFor` constructor, not a
standalone type. Embedding `PreparedModuleProducts` in the low-level inventory
would also reintroduce the forbidden module cycle.

Task 1.1 now has one proposed neutral recorded-input schema, preserving ordered
symbol/rep/signature/evaluatedness/owner rows and actual package unit/module/seal.
The upper issuer validates backing against real owners before sealing:

- emitted `ProjectedGroupEvidence` in `PreparedModuleProducts`;
- admitted candidate plus `ModuleCandidate`'s full product/interface identity;
- exact product plus native group observations from `scopeAvailableNativeGroupObservations`;
- prior `TargetCertificationContext` and its exact `targetGroupWitnesses` coordinate.

Candidate/exact product identity cannot be replaced by interface SHA alone.
Prior context backing must not acquire an invented per-group product digest.
The leaf receives neutral evidence; it never imports upper product/certification
records. All new type names are explicitly proposals.

[Task 1.3](../../epic-1-compiler-inventory/task-1.3-bash-quasiquote-closure/TASK.md)
now gives the new accessor over the real `ModuleObservation` sum
(`GhcPipeline.hs:5090–5094`): Loaded, Cached, Canonical and Hydrated observations.
The recipe is `Tidepool.QQ.Bash.bash` ->
`Tidepool.Command.Types.bashCommand (Tidepool.Data.Text.pack literal)`
(`BashQuote.hs:76–78`; `lib/Tidepool/QQ/Bash.hs:18–20`).
`Tidepool.Bash`, `Exomonad.Shell`, `runLiteralBash`, and the proposed response's
lowering-authority name are absent here. Fresh/revalidated provenance remains
distinct from borrowed canonical evidence; the full existing consumer resolver
remains mandatory. Producer metadata does not mint execution authority.

[Task 1.4](../../epic-1-compiler-inventory/task-1.4-rust-prior-product-lookup/TASK.md)
also now keeps required exact lookup failure typed, and distinguishes absent
current unversioned selection from an explicit historical version. Optional
wrapper results do not weaken exact authentication.

## A5-03 — Green's completed-parent window needs a live non-affine identity

A `Weak<RunningCheckedItem>` normally expires when commit replaces the running
phase with Ready/Complete and capture/ticket completion owners drop
(`admission.rs:2620–2630,2987–2989,3021–3034`). Thus the new Green Ready/Complete
branch cannot reliably upgrade the proposed borrow.

[Task 2.1](../../epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/TASK.md)
now proposes `Arc<RunningCheckedItem>` plus `Weak<RuntimeCheckedPrefix>`.
`RunningCheckedItem` has no completion Drop or strong prefix backpointer
(`2548–2552`); this retains identity, not the affine `CheckedTurnCompletion`.
Only Scope/Green callback roots carry it, not general display/tool payloads.
Release it with the invocation/callback; retain all exact phase/source checks.
Reload capture still requires the exact Active + Parked root. Parent completion
never becomes permission to retire or enter the next item.

The kind describes the relationship to the root item: root Scope is synchronous,
AsyncSpawn promotes to Green, and Scope descendants inherit their parent's kind.
This covers both Green-under-Scope and Scope-under-Green without demotion or
ambient parent discovery. Immediate parent-hole/scope custody is still checked
separately. The task no longer also instructs unconditional `ensure_parent_parked`.

Argon: please cross-check this minimal lifetime/ancestry replacement through the
actual two nesting histories. No new lifetime registry or completion clone is
proposed.

## A5-04 — Disposal must remain owned across refusal, and confirmation follows reap

A by-value `retire_checkpoint_scope(disposal) -> Result<...>` destroys the sole
capability on validation error or panic. A caller's cleanup bomb cannot retain
an obligation that was already moved away. The existing registry already owns
retry semantics in `release_checkpoint` / `confirm_checkpoint_release`
(`lineage.rs:396–477`); `settle_checkpoints` must share that owner.

[Task 2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md)
now keeps the affine disposal in a retained registry/lifecycle obligation and
borrows it during cleanup. Remove/disarm only after successful retirement and
recorded receipt. Failure/unwind retains pending authority; uncertain partial
retirement remains Unconfirmed. A missing scope is not confirmation.

Mint the capability at actual `capture_retained_context_scope`
(`resident_workbench.rs:13673–13700`, `resident_actor.rs:7333–7368`), alongside the
**detached captured snapshot**, not an empty isolated scope at the response's
unrelated display anchor. Keep it outside cloneable checkpoint previews.

[Task 2.3](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/TASK.md)
now attributes unresolved host writes by exact `private_mount_owner()` admission
identity (`admission.rs:994–1000`), not shared generation-A source. The actual
queue is `custody_cleanup.private_host_bindings` (`resident.rs:10296–10323`). A
weak execution reference permits post-drop identity checks without retaining the
private lease. Final reaping and obligation inspection occur inside the same
checkout after the cleanup closure, before returning an observation the actor can
use for Confirmed. The new RAII guard handles unwind; invocation of its Drop is
not evidence that cleanup succeeded.

The combined continuation resource/token slot is accepted. Its migration also
covers existing resource deduplication and resuspension (`resident.rs:5087–5108,
10392–10410`); the token cannot displace compiler/private custody.

Argon: please cross-check refusal/unwind ownership and the final post-drain
observation. Test another execution sharing the source with unresolved host
custody; it must neither contaminate this execution's receipt nor be ignored for
its own receipt.

## Guard ordering and review discipline

A4-03's guard-release direction is accepted. The actual start path uses
`state.begin_running`, `RunningCheckedTicket::new` and
`super::complete_native_transition`. Hoisted private/prefix guards end before
ticket failure can reacquire them. Terminal settlement validates first, derives
diagnostics under a leaf lock, releases it, then takes rows at the terminal
mutation boundary; refusal cannot erase them. Retirement does not hold that leaf
lock, and moved metadata/custody is dropped outside issuer/private/prefix guards.

For the next exchange, distinguish an existing symbol from a proposed type and
check exact source definitions before calling a snippet source-verified. The
latest issues were mostly incorrect concrete prescriptions, not evidence that
the architecture needs another layer. Keep the four corrected contracts and
corresponding matrix cases in the existing tasks. No broader audit or new epic is
needed to answer this handover.

Design acceptance and lifting the implementation pause remain separate decisions.
All tasks remain Draft during the current pause. No completion or runtime test
claim follows from the documentation checks below.

## Validation

Static checks passed over 36 Markdown files and 166 local links, with no broken
local destinations, unmatched fences or trailing whitespace; `git diff --check`
passed. The tree scan includes the untracked plan files. Git status still shows
only the two previously modified legacy plans and untracked `g3-plan/`; source
and preserved worker WIP are unchanged. These checks establish documentation
consistency, not implementation correctness.
