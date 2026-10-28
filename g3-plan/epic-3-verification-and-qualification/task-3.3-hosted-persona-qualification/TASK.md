# Task 3.3 — Joined hosted histories and one frozen bundle

Status: cleanup/roster mechanisms implemented in the joined source; full hosted
qualification remains gated on accepted 3.1/3.2 and the joined deletion audit.
Parent: [Epic 3](../EPIC.md). The [live ledger](../../wave-1-checkpoint.md) owns
bounded execution evidence. Source registration does not establish a frozen pass.
The [3.3.1 qualification contract parcel](subtask-3.3.1-frozen-cohort-contract/SUBTASK.md)
can be reviewed and unit-tested independently; it does not unlock hosted execution.
Source corrections: `A3-09` in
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

1. **Preserve implemented cleanup acceptance.** The joined qualification owner
   already enables required confirmed cleanup for owned-resident cohorts, derives
   aggregate process cleanup, and requires both runner_reaped and aggregate
   confirmed for behavioral completion. Verify those existing producer/consumer
   contracts and missing/false/unconfirmed regression controls on the candidate;
   do not add another classifier or redispatch the historical flag migration.
   Preserve genuine no-resource evidence and strict missing-evidence refusal.
2. **Verify the complete exact roster and remaining histories.** The five reload
   selectors below and released-root startup are already registered in
   PERSONA_STARTUP_TESTS. Preserve them with their actual binary/resources.
   Audit the full descriptor-owned discovered roster and map any missing
   A -> B -> C/restart obligation to its real executable history before adding
   a selector. Existing registration is not evidence that the integrated bundle
   executed it. The actor notebook target remains a distinct resource contract.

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

