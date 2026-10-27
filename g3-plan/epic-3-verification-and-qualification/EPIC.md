# Epic 3 — Compositional verification and exact qualification

Status: Draft/paused. Wave-0 and bounded R6 contracts accepted in
[Argon round-6 cross-check](../reviews/argon/round-6-crosscheck.md); the
[correctness enforcement extension](../reviews/astra/round-7-correctness-enforcement.md)
adds maintained oracle and handoff requirements for review.
Proposed owner: Astra high; task implementers: Sol high.
Parent: [overall plan](../README.md). Design the oracles alongside epics 1/2;
execute only after implementation is resumed and required inputs are ready.
See [Astra round 3](../reviews/astra/round-3-handover.md) for added historical-edge,
cleanup-capability and qualification evidence controls, and
[Astra round 6](../reviews/astra/round-6-type-contract-review.md) for the bounded
[3.4 migration-check task](task-3.4-migration-contract-checks/TASK.md), separate
from frozen qualification. [Execution waves](../execution-waves.md) separate early
contract/unit work from late hosted runs. No blanket syntax bans or unmeasured
latency promises are part of acceptance.

## Contract, owned files and upstream boundaries

Verification follows issued facts through the next actual consumer. The test
must distinguish the claimed invariant from an unrelated setup failure.
One passing helper or producer assertion is not a completed history.

| Owning source at c07fc9f467 | Obligation |
|---|---|
| bridge/haskell/test-source-boot/{Main,RequestInputsTest,SourceBootCases}.hs; Main:25–90, RequestInputsTest:2594–2758 | Compiler history, source-less Bash, independent producer checks |
| tidepool/toolchain/src/artifacts/world_value_selection_tests.rs:1023–1610 | Real certified World item and prior-stage native link |
| runtime activation_input_tests/superseded_execution.rs:634–940 | Genuine checked-return controls |
| actor resident_actor/owned_workbench/model_tests.rs and resident_tools.rs:1929 onward | Actual dispatch, lifecycle and recorded response |
| host actor_host/coherent_reload_acceptance_tests.rs:693–1040; startup_context_acceptance_tests.rs:209 onward | Hosted reload and startup |
| host exomonad/production_restart_acceptance_tests.rs:1340–1450 | Pending effects refuse recovery without replay |
| build/package/qualification.py:239–272, 3153 onward; scripts/tests/test_native_bundle_qualification.py | Exact frozen roster and cleanup requirements |
| scripts/check-g3-contracts.py; scripts/tests/test_g3_contracts.py; scripts/BUCK; scripts/native-workflow.py | Bounded legacy-route/dependency checks; no tuple/digest/arity style ban |

Runtime/actor/host paths use their respective tidepool/runtime/src or
exomonad/{actor,host}/src prefixes. Read owner AGENTS/CLAUDE, actor
lifecycle-tests.md, docs/property-testing.md and build/package/README.md before
implementation. Do not copy old fixture admission shortcuts.

## Tasks and required order

1. [3.1 Fast compiler matrix](task-3.1-fast-compiler-matrix/TASK.md):
   reproduce both sides of stage handoff, certification and actual Rust linkage.
2. [3.2 Fast runtime/actor matrix](task-3.2-fast-runtime-actor-matrix/TASK.md):
   actual dispatch, selected return, terminal cleanup, real task destruction.
3. [3.4 Migration checks](task-3.4-migration-contract-checks/TASK.md) automate bounded
   deletion/import checks independently of qualification policy. Compile every changed production/test consumer; inspect deletion searches and
   independent sensitivity results. Epic owners review integrated candidate,
   then Argon independently audits it. Resolve findings and re-review.
4. [3.3 Hosted/frozen qualification](task-3.3-hosted-persona-qualification/TASK.md):
   default + four reload controls, fresh B/C execution, restart contract,
   full prepared corpus and one frozen bundle with bounded Persona/provider smoke.

The two fast matrices MUST pass before the hosted qualification run. Test design
can start earlier; a small owned consumer compile during implementation is not
release qualification. Measure warm and cold costs separately; do not promise a
seconds-long runtime without evidence.

## Test interfaces and deletion gate

The two matrices each have one bounded oracle parcel:
[3.1.1 compiler histories](task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md)
and [3.2.1 lifecycle histories](task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md).
They add generated histories, independent expectations, shrinking, coverage and
intermediate obligation observations to the parent's fixtures. Immutable compiled
inputs may be reused; mutable execution/selection state is fresh per replay.
Actual GHC production, certified-product replay, sequential transition properties
and controlled race schedules remain separate evidence. None proves the others.

No test-only certificate issuer, private-field state assembler or compatibility
resume route. New scenarios use production issuance, retirement, dispatch and
certification. Reuse immutable compiled resources with fresh mutable state.
Test helpers compose these public/owning APIs and carry their real returned
leases. Declare adjacent Haskell fixtures in the generated build resources.

Replace producer-only assertions that fail to consume the transformed result.
Delete tests tied solely to removed APIs, retaining their meaningful refusal
obligations at the real boundary. Do not delete independent format/corruption
tests merely because production construction is now typed. Maintain one coverage
table per matrix; avoid a second giant fixture family with the same assertions.

Every test/result record includes exact source/candidate, command, artifact/hash,
selected and executed count, exit status, logs, intended observation and cleanup.
Reserved test names in TASK files are additions to implement, not evidence of
existing execution. Discovery or linking is not a passing test.

## Independent review and release limits

Reviewers attempt to falsify a property through an owner-issued transformed value,
historical alternative, crossed proof, interrupted construction or dropped owner.
Use a narrow deliberate mutation or equivalent negative control to prove each
new oracle catches its target failure. A mutation failure at fixture setup does
not count. Record unresolved scope and distinguish untested from refused.

Maintain Exact/VisibleHistory UncertainEffects behavior. Freeze once per accepted
integrated candidate; source changes invalidate matching artifacts and require a
new candidate. G2 acceptance is exact-bundle evidence, not aggregate historical
passes. Deployment and live external effects remain separately identified steps.

