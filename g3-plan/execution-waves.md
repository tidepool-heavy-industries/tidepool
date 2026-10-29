# Delivery gates for the interactive core

Status: active work order, reconciled against code c1a61ae15e and the dc935 hosted
failures. [README](README.md) owns the supported product; the
[checkpoint](wave-1-checkpoint.md) binds claims to exact source and artifacts.
Completion of refactors is not a forecast of delivery readiness.

## Work admission

Finish the joined checks for accepted changes. Start no miscellaneous cleanup,
broader compiler migration, lifecycle redesign or historical full matrix. A new
repair needs a concrete failure of the supported core, an owning mechanism and a
discriminating check. Independent source investigation may proceed alongside the
current gate; implementation should not get ahead of its evidence.

Do not remove helpers, typed requests, refresh, source reload, equal-surface
ReplaceSpec or committed callbacks to obtain a pass. If evidence makes a support
change materially simpler, present the cost and lost behavior to the user first.
The approved replacement deletion and other deferrals remain unchanged.

## Ordered milestones

| Gate | Immediate work | Evidence required to advance |
|---|---|---|
| 0. Close the integrated tranche | Compile directly affected runtime/actor/host consumers and execute the focused joined checks for the completed typed-startup and paired-facts changes. Preserve their candidate receipts separately. | Exact joined source, artifacts, nonzero executed counts and cleanup; no unsupported aggregate green claim. |
| 1. Establish actual startup | Distinguish native poll-stack pressure from a test-only execution contract mismatch. Inspect the retained core and actual CLI runtime/profile before choosing a repair. In parallel, identify the exact phase-home refusal in the isolated bootstrap carrier; do not merge it merely because diagnostic variants passed. | Actual host reaches initialized interactive state using its own runtime, compiler and assets. Confirm ordinary first-World identity. Re-run the named host controls after the relevant repair; a crash before their assertions is not a semantic verdict. |
| 2. Prove ordinary usefulness | On that integrated candidate, run successive notebook cells, a real file effect, and a helper that receives two typed requests, replies and finishes. | Expected values/effects, retained earlier results, next-cell progress and truthful shutdown evidence through production consumers. This milestone is usable-path evidence, not release acceptance. |
| 3. Prove the supported boundaries | Run the scoped Task 3.2 histories: failed-cell nonpublication/evidence, cancellation, callback survival, reload/ReplaceSpec refusal, task loss, handler retirement and explicit same-run restart without uncertain replay. Complete the independent joined review. | Every required relationship maps to a real selector/run and exact receipt, including provider-visible output where supported. Retain missing coverage and unresolved failures explicitly. |
| 4. Qualify the delivery | Freeze the final matched bundle, execute its applicable mandatory qualification cohorts and a bounded real Persona interaction with helper completion, refresh, restart and cleanup. | One final source/profile/compiler/assets contract and actual live-provider result. Scripted Persona or component tests alone do not qualify delivery. |

Gate 1 must not be postponed until all component matrices are green. If the real
CLI probe requires a frozen descriptor, assemble and freeze an explicitly
unqualified candidate through the existing package owner early. Freezing is
artifact preparation, not acceptance. Measure scratch growth and use a clean
recorded checkout; preserve protected WIP. Rebuild/refreeze after code changes.
Do not create an ad-hoc descriptor or alternate qualification runner.

## Questions that select the next repair

1. **Does the startup crash reproduce under the delivered execution contract?**
   The two dc935 controls use current-thread libtests; the CLI uses Tokio workers.
   Some hosted Persona tests explicitly use an 8 MiB thread. Their pass cannot
   establish default CLI stack safety. The retained core shows large finite poll
   frames and does not show recursive error conversion. The existing hosted helper
   documents an earlier fast-dev stack allowance; verify the current source and
   profile before treating this as a new production defect. A test-only stack
   increase is not a production repair. Record profile and thread policy with
   the result.
2. **What exact compiler invariant rejects the bootstrap candidate?** Both original
   failures occur during imports-only World planning, before their scenario work.
   Retain typed phase-home failure evidence at the existing catch owner; separate
   metadata mismatch from allocation-identity loss. Keep refusal and laziness
   unchanged. Reproduce on the relevant source before selecting the repair.
3. **Which supported failure/output routes remain unqualified?** Notebook failure
   facts have bounded passes; standing `serveTools` still has a confirmed reporting
   gap. Basic Persona uses installed AgentSpec/workbench dispatch, so this gap does
   not prevent that first probe. It remains a Task 3.2 obligation for supported
   standing tools; no silent scope deletion or inference of machine safety follows.
4. **Can the candidate be frozen and restarted with truthful cleanup?** Current
   source has no matched frozen/live acceptance. Determine exact required cohorts,
   resource growth and restart evidence before making a delivery claim. Full-roster
   reporting mismatches do not authorize fabricated cleanup or skipped mandatory
   checks.

## Stopping and escalation

After a failed run, retain inputs and name which competing explanation the next
observation will distinguish. Do not repeat a broad run with unchanged evidence.
If a diagnostic pass differs in worker/artifacts, explain that difference before
calling the original failure resolved. A fix that requires a new ownership model
or a supported-use change returns to review; local cleanup opportunities go to
the deferred backlog. No ETA or completion percentage follows from the number of
closed parcels.

The former wave design is preserved in Git and the
[pre-scope-change copy](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/core-scope-before/g3-plan/execution-waves.md).
