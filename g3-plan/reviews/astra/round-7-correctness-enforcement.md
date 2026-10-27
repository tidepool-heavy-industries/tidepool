# Astra round 7 — Enforce the structural correctness goal

Status: planning extension for peer review; implementation and qualification
remain paused. Read [Argon's R6 sign-off](../argon/round-6-crosscheck.md) in full;
Wave-0 and R6 architecture remain accepted. The user requested that we strengthen
the plan to eliminate failure categories, not merely pass the known regressions.

Checkout: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
HEAD: `b3c3fb8ffaaa5700d0460da673ca0a9579fd4d51`.
Production baseline: `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.
Changes are plan documents only. Two bounded read-only reviewers assisted this
pass; no implementation workers, builds or behavioral tests were launched.

## A7-01 — Construction and derived-state enforcement

Updated [1.1](../../epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md),
[1.2](../../epic-1-compiler-inventory/task-1.2-pipeline-and-certification/TASK.md) and
[1.4](../../epic-1-compiler-inventory/task-1.4-rust-prior-product-lookup/TASK.md):

- Inspect actual constructors/exports with the first real consumer. Shape-valid
  rows/digests and requests cannot manufacture authenticated inventory, selected
  backing or lifecycle authority. Retain the existing upper-layer backing issuer
  and module DAG. A privacy audit is reported separately from any executed
  negative-compile test; no new compiler-testing framework is presumed.
- Derive demand and selection from authoritative rows; necessary indexes get an
  independent full-scan/fixed-point check. Record authoritative backing, derived
  index and rebuild/invalidation event in the existing task evidence.
- Failed sealing exposes no partial authenticated result. A failed recovery round
  may retain permitted immutable cache/custody, but cannot select it by accident.
  Recovery invalidates the unresolved projection before code/demand are recomputed;
  later metadata cannot be attached to an earlier program.
- Whole Rust queries preserve their coordinates. Only resolution returns selected
  authority; callers consume the same result rather than re-selecting backing.

These enforce the existing owners. They do not add another provenance token graph,
production classifier, registry, or per-row copied snapshot.

## A7-02 — Operation-specific commitment and obligation laws

Updated [2.1](../../epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/TASK.md),
[2.2](../../epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md) and
[2.3](../../epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/TASK.md).
The acceptance law is deliberately not 'all errors restore all previous state':

- Retirement refusal preserves its existing fence and does not seal a grant;
  committed retirement plus grant survives cancellation/reply loss.
- Rejected reentry preserves retry ownership; consumed-frame failure cannot
  recreate a hole. Committed operations survive suffix failure.
- Fallible host acceptance precedes disarming cleanup; successful acceptance
  transfers ownership, not release.
- Checkpoint revocation and disposal are separate commitments. Disposal failure
  retains the same obligation without reopening checkpoint admission.
- Cleanup-only transition does not reopen Active on failure. At task/completion/
  mailbox/cleanup transfer, one terminal owner remains accountable until successful
  transfer or confirmed discharge. Shared Arcs are not duplicate obligations.

The finalizer continues to distinguish committed effects, actual writes, unrun
tail, suffix error and uncertain cleanup. No new production accounting registry
or unsafe cleanup escape is introduced.

## A7-03 — Maintained generated histories beside the fixed regressions

Two small oracle parcels are now part of the existing matrices/wave schedule:

- [3.1.1 generated compiler histories](../../epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md):
  original authenticated rows versus simple index/closure oracle; real immutable
  issued fixtures; generated selection/narrowing/refusal/retry and actual next
  certification/link consumer. Bounded fresh GHC A -> B -> C histories remain
  separate. Report compilation, generated callbacks, support, shrinking and
  sensitivity separately; fixture replay is not fresh compiler coverage.
- [3.2.1 generated lifecycle histories](../../epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md):
  two genuine executions, independent obligation model, intermediate owner
  observations, deterministic barriers and retry. Accepted mounts/delivered
  checkpoints are legitimate transfers. Sequential properties do not prove
  concurrency; controlled schedules test the specific races.

Both use existing property facilities and production issuers. They preserve
shrinking/seeds and count actual successful operations/refusals, with deterministic
support checks. They do not fabricate authority or permit an observer checkout
to perform the cleanup it is supposed to observe. Mutation checks must fail at
the intended relationship, not fixture setup.

The [overall plan](../../README.md) now requires four short answers in each task's
existing acceptance record: category prevented/detected; decision-maker deleted;
discriminating counterexample; remaining dynamic checks/limits. This is a completion
criterion, not a second reporting system. No new implementation epic is added.

## A7-04 — Narrow C03 to the actual lossy-construction boundary

One detail of the accepted R6 rule table needs correction. At
`certified_products.rs:13158`, `source @ ReceiptImportOwner::Source { .. }` forwards
the whole source to `resolve_cold_recovery_source`. At `declaration_context.rs:1813`,
the match only dispatches an already-held CurrentProductImport. Neither drops
query evidence, so banning all Source wildcard matches would require needless
rewrites and teach the checker the wrong invariant.

[Task 3.4](../../epic-3-verification-and-qualification/task-3.4-migration-contract-checks/TASK.md)
keeps C03's legacy-query deletion checks, but whole-query completeness belongs
to Task 1.4's construction API and crossed-coordinate consumer controls. C01's
replaced-definition patterns are likewise bounded searches, not semantic proof
that every competing classifier is gone. No broader parser/blacklist is added.
Argon's signed review is retained unchanged; the current task records this
source-backed refinement for cross-check.

## A7-05 — Correct actual test admission

The two Rust commands formerly in Task 3.1 selected `#[ignore]` cases without
their compiler-service admission. They now use the declared resource-bearing
native targets in `tidepool/toolchain/BUCK`:

- `toolchain_package_occurrence_linkage_tests` (`2215` onward), 11 cases including
  `real_cached_home_world_item_admits_its_package_roots`.
- `toolchain_staged_world_first_demands_test` (`1737` onward), 1 case:
  `prior_source_home_links_bind_first_packagefree_and_packageful_targets`.

Their source ignore annotations are at `world_value_selection_tests.rs:1177,1343`.
The 11-case cohort is a joined gate, not an automatic rerun per edit; narrower
iteration targets need real registration/resources first. New generated-test
selectors/targets are explicitly planned, not existing or executed evidence.

## Review request and validation

Argon: please challenge the two oracle boundaries and the operation-specific laws.
In particular, check that the expected graph does not depend on the new classifier,
that intermediate observations do not trigger cleanup, and that legitimate
ownership transfers or irreversible revocation are not mistaken for leaks/rollback.
The finite C03 correction needs source cross-check, not a broader style rule.

Both bounded reviewers reread the changed contracts. The compiler reviewer found
one stale wildcard alternative in Task 1.4's deletion command; it is removed.
No remaining blocker was reported in the construction/oracle or lifecycle-law
reviews. This is scoped plan review, not implementation acceptance.

All 44 Markdown files and 290 local links pass existence, fence and whitespace
checks. `git diff --check` is clean; the untracked plan tree was also scanned
explicitly. Production paths have no diff from the recorded c07fc9f467 baseline.
No production implementation or behavioral evidence is claimed by this pass.
