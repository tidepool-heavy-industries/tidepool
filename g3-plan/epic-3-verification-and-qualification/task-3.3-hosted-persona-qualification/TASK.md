# Task 3.3 — Joined hosted histories and one frozen bundle

Status: Draft; blocked on accepted 3.1/3.2 and independent joined deletion audit; `ARGON-R3-06` and `ARGON-R3-07` added from [Argon round-2 review](../../reviews/argon/round-2-response.md).
Parent: [Epic 3](../EPIC.md). No hosted run or provider call is authorized by
writing this plan during the current pause.
The isolated [3.3.1 qualification contract parcel](subtask-3.3.1-frozen-cohort-contract/SUBTASK.md)
can be implemented and unit-tested earlier once planning resumes; it does not
unlock hosted execution. Source corrections: `A3-09` in
[Astra round 3](../../reviews/astra/round-3-handover.md).
Optional [3.3.2 roster audit](subtask-3.3.2-roster-audit/SUBTASK.md) is a bounded
Luna-high evidence task after 3.3.1; policy decisions remain with the parent.

## Owned source and read-only contracts

exomonad/host/src/actor_host/coherent_reload_acceptance_tests.rs:693–1040,
startup_context_acceptance_tests.rs:209 onward;
exomonad/host/src/exomonad/production_restart_acceptance_tests.rs:1340–1450;
build/package/qualification.py:64–88, 213–362, 3153–3192 and
scripts/tests/test_native_bundle_qualification.py.
Migration checks are separately owned by [Task 3.4](../task-3.4-migration-contract-checks/TASK.md);
they do not alter frozen qualification policy.
Frozen package contract: build/package/README.md:319–325, 417–436 and owning
cohort sections. Read-only: pinned Harness uncertain-effect semantics, exact
bundle/source/profile identity and deployed provider configuration.

## Qualification changes and deletion gate (`ARGON-R3-06`, `ARGON-R3-07`)

1. **Enforce confirmed cleanup and `runner_reaped` across owned-resident cohorts (`ARGON-R3-06`)**:
   At `build/package/qualification.py:213–362` there are 22 owned-resident cohorts;
   5 set `"require_confirmed_cleanup": True` and 17 omit it. `persona-release-contracts`
   already sets it. `actor-notebook-contracts` is not a cohort in this function
   (the actor notebook native target is a separate resource/runner contract).
   Enable `"require_confirmed_cleanup": True` on all owned-resident cohorts
   and require both `owner_receipt.get("runner_reaped") is True`
   and `case_process_cleanup_status == "confirmed"` in final `completed`.
   `case_confirmed` continues to check each record's process/hosted/compiler
   fields. The aggregate `case_process_cleanup_status` is currently computed
   later (3213–3236) and attached to the owner receipt (3259); it is NOT an
   existing per-case input. Move/derive that aggregate once before final acceptance,
   then reuse it for reporting. Do not invent a second cleanup classifier.
   The runner already waits before returning `runner_reaped=True` (690–701),
   and isolated-libtest.py:1624–1628 requires process cleanup for `passed`.
   The explicit outer reaped/aggregate gate is defense in depth, not evidence
   of a reproduced normal success with an unreaped runner. Missing cohort-wide
   hosted/compiler checks are a separate strengthening.
   Add a unit regression in `scripts/tests/test_native_bundle_qualification.py`
   refusing otherwise passing evidence when reaping is false/missing or any
   required cleanup field is missing/unconfirmed, using the actual record shape.
   Confirm producers supply genuine no-resource/cleanup evidence where applicable;
   never fabricate `confirmed` to make a newly gated cohort pass.
2. **Register coherent reload acceptance selectors, `released_root_startup_already_owns_its_source_generation`, and `A -> B -> C` reload in `qualification.py` (`ARGON-R3-07`)**:
   `PERSONA_STARTUP_TESTS` already includes an older coherent reload case at 85;
   it does not include the five selectors below, the released-root startup
   selector, or the new A -> B -> C history. Add those obligations once through
   the appropriate existing host cohort (or a justified new descriptor-owned
   cohort), preserving the old obligation. Register the new history after its
   actual executable/test identity exists. Do not assume the actor notebook
   target's selectors run in the host libtest binary.

Do not add a parallel qualification script or an uncertain-effect recovery mode.
Remove obsolete selectors/duplicate fixture setup only after their behavioral
obligation is assigned. No hand-edited frozen descriptors or ambient compiler/
libtest overrides. Source changes require rebuilt/refrozen products.

```sh
rg -n 'outer-restart|persona-startup|builtin-startup|require_confirmed_cleanup' build/package/qualification.py
rg -n 'UncertainEffects|VisibleHistory' exomonad/host/src/exomonad/production_restart_acceptance_tests.rs
```

These are review aids, not passing evidence. Exact/VisibleHistory both refuse an
unconfirmed Pending effect; explicit provider-continuity fallback is not an
operator override. Preserve restart no-redispatch assertions.

## Joined hosted gate

After the fast matrices and independent review, execute on ONE integrated SHA:

```sh
swarm-build just test-lib exomonad-host --exact actor_host::coherent_reload_acceptance_tests::standard_reload_retains_complete_large_source_receipts_after_publication --expected-count 1
swarm-build just test-lib exomonad-host --exact actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_binding_without_trailing_units --expected-count 1
swarm-build just test-lib exomonad-host --exact actor_host::coherent_reload_acceptance_tests::reload_rejects_staged_declaration_without_trailing_units --expected-count 1
swarm-build just test-lib exomonad-host --exact actor_host::coherent_reload_acceptance_tests::reload_rejects_bound_result_without_trailing_units --expected-count 1
swarm-build just test-lib exomonad-host --exact actor_host::coherent_reload_acceptance_tests::bindingless_reload_rejects_trailing_effects_without_replaying_reload --expected-count 1
swarm-build just test-lib exomonad-host --exact actor_host::startup_context_acceptance_tests::released_root_startup_already_owns_its_source_generation --expected-count 1
swarm-build just fixtures-check
```

The five reload histories must get through fresh B execution/absence probes and
retry, not stop at B publication. Extend a real history to A -> B -> C with JSON/
Job inputs, authored declarations, captured values, source-less Bash and retirement.
No assumed pass count for the new history before registration/discovery.
Include B publication -> outer host restart -> C publication, checking B's exact
source/tools/prompts and selected references before C. New-incarnation ordinal
rebasing is allowed; unchanged boot links are intentional. Inspect public-owner
retention/release by actual obligations. A nonempty captured-child facade history
must use its real production route rather than be assumed for the outer root.
These are verification requirements, not acceptance of the disputed R4-10..12
persistence repairs; see [round-4 reconciliation](../../reviews/astra/round-4-reconciliation.md).
Catalogue/Rooted-required restart and Persona cases run from the frozen cohorts
below, rather than an incomplete raw unit environment.

## Exact frozen qualification

Use the owning README to assemble/configure browser and pinned compiler resources.
Run the qualification Python regression suite through pinned tools:

```sh
swarm-build bash scripts/dev-shell.sh python3 -m unittest discover -s scripts/tests -p test_native_bundle_qualification.py
```

Freeze with the existing entry point. Variables below are explicit retained
candidate paths/tool selections, resolved and recorded before running:

```sh
swarm-build python3 build/package/qualification.py freeze \
  --bundle "$BUCK_NATIVE_BUNDLE" --output "$FINAL_BUNDLE" \
  --source-root "$SOURCE_ROOT" --expect-profile fast-dev \
  --browser-node "$DECLARED_BROWSER_NODE" \
  --playwright-browsers "$DECLARED_PLAYWRIGHT_BROWSERS" \
  --build-log "$SUCCESSFUL_BUILD_LOG" --build-commands "$BUILD_ARGV_JSON"
swarm-build python3 "$(dirname -- "$DESCRIPTOR")/qualification.py" run "$DESCRIPTOR" --cohort builtin-startup --output "$BUILTIN_EVIDENCE" --jobs 1
swarm-build python3 "$(dirname -- "$DESCRIPTOR")/qualification.py" run "$DESCRIPTOR" --cohort persona-startup --output "$PERSONA_EVIDENCE" --jobs 1
swarm-build python3 "$(dirname -- "$DESCRIPTOR")/qualification.py" run "$DESCRIPTOR" --cohort outer-restart --output "$RESTART_EVIDENCE" --jobs 1
swarm-build python3 "$(dirname -- "$DESCRIPTOR")/qualification.py" run "$DESCRIPTOR" --cohort persona-release-contracts --output "$CONTRACT_EVIDENCE" --jobs 1
```

These four are part of the qualification roster, not a claim that they
exhaust the existing G2 completion contract. Before dispatch, attach the complete
descriptor-owned required cohort list and bounded provider-smoke scenario,
account/endpoint and effect/output limits to this task. Resolve missing entries
through Argon's review; do not silently drop a gate or invent credentials.

## Evidence and acceptance

Retain descriptor/hash, exact source/profile/artifacts, raw trace completeness,
selected/executed counts, terminal reply/replay evidence and confirmed process,
compiler, host/session cleanup. A diagnostic sample cap may leave bounded
diagnostic evidence incomplete; it never excuses incomplete required raw traces.
Observe actual Pending crash cut and no redispatch; do not label an unobserved
sleep-entry premise as proven.

Final reviewer audits the exact bundle and untested boundaries. A live Persona
claim needs its actual bounded provider run, not just scripted acceptance.
Do not promise release from the number of remaining failures.

