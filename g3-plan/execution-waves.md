# Small parcels, explicit dependencies and joined review

The current [shared-foundation sequencing](shared-foundations.md) specifies the
compiled owner boundaries required before further parallel forks.
The [active frontier](frontier-dispatch.md) reserves precise functions and
mechanisms for concurrent implementation and review.

Status: the coordinator lifted the implementation pause and dispatched Wave 1
from `331c7ad23745662803a35000eacf1f0753d9cbdd`. The
[checkpoint and dispatch ledger](wave-1-checkpoint.md) owns live lane status,
evidence and open interface decisions. The [independent dispatch](wave-2-dispatch.md)
resumes 2.1.2 and 3.3.1 with first-interface review. Task 1.3 resumes its first
implementation checkpoint under the [Revision 7 disposition](reviews/astra/wave-1-phase-environment-revision-7-disposition.md).
Parent: [overall plan](README.md). Current design questions and source corrections:
[Astra round 3](reviews/astra/round-3-handover.md).
Latest: [Argon round-5 sign-off](reviews/argon/round-5-crosscheck.md) accepts
Wave-0 architecture. [Astra round 6](reviews/astra/round-6-type-contract-review.md)
and [Argon round-6 cross-check](reviews/argon/round-6-crosscheck.md) close the
bounded Round-6 hygiene contracts (`R6-01`–`R6-04`) and Task 3.4 (`G3-C01`–`G3-C04`).
Those review records preserve the accepted design snapshot; live dispatch status
supersedes their earlier pause/Draft wording.
The [correctness enforcement extension](reviews/astra/round-7-correctness-enforcement.md)
and [Argon round-7 cross-check](reviews/argon/round-7-crosscheck.md) close the
acceptance laws and the two oracle parcels below (`A7-01`–`A7-05`) without another
production mechanism.

The objective is short reviewable changes through a real consumer, not maximum
worker count. Astra-high epic owners retain design/integration responsibility;
Sol-high workers handle semantic tasks/parcels. Optional Luna-high work is limited
to bounded mechanical audits after contracts exist. These are requested model
roles, not assumptions about available configured IDs at future dispatch.

## Wave 0 — Accepted shared interfaces and counterexample contracts

The Wave-0 architecture and bounded R6 refinements below are accepted. Tasks remain Draft while the
implementation pause is in force. Once resumed, epic owners verify each parcel's
actual dependencies and first consumer before dispatch; unrelated lanes need
not wait for one another:

| Lane | Design boundary / bounded R6 refinement | Parallel independent work |
|---|---|---|
| Compiler inventory, 1.1/1.2 | A5-01 demand semantics; A5-02 neutral rows and actual backing; both scopes; ARGON-R6-01 nominal `ModuleOwnerKey`/`NativeGroupKey`/`Sha256Hex`/`EvaluationGuarantee`/`ExecutableDemandRole` | 3.1 history/oracle design, 1.4 exact-origin review |
| Bash, 1.3 | A5-02 actual observations/recipe; real World selected-authority route; ARGON-R6-01 named `BashQuoteAuthority` + `ModuleOwnerKey` | Read-only source trace; positive published fixture design |
| Rust exact lookup, 1.4 | ARGON-R4-01 Branch A/B lookup; ARGON-R6-02 `SourceReceiptQuery`/`SourceDemandPolicy` and self-contained `PriorNativeProductReference` | 3.1 World linker controls |
| Runtime/actor, 2.1/2.2/2.3 | A4-03 lock/terminal ordering; A5-03 non-affine child lifetime; A5-04 retained disposal and post-drain confirmation; ARGON-R6-03 `CheckpointToken`/`CapturedCheckpointScope`/`HostInputCustody`/enum state hygiene | 3.2 drop/return counterexample design |
| Qualification policy, 3.3.1 | A3-09 receipt shape and cohort mapping | Source roster inventory; no hosted run |
| Migration checks, 3.4 | Bounded legacy API/import rules; typed contracts and matrices remain authoritative | Independent declared-input checker/test work after refinement review |

The epic owner reviews concrete signatures and one issuer-to-consumer trace,
not just type names. A small acquisition graph or evidence-schema example can
close a question; no further architectural layer is presumed necessary.

## Waves 1–3 — Migration checkpoints

Rows below are dependency order within a lane. Independent lanes may run together
after their contracts are Ready and the coordinator resumes implementation.
Wave numbers are not a requirement to wait for unrelated lanes.

| Lane | First checkpoint | Next checkpoint | Final owner migration |
|---|---|---|---|
| Compiler | 1.1 leaf + both scopes with a real lowering caller | [1.2.1](epic-1-compiler-inventory/task-1.2-pipeline-and-certification/subtask-1.2.1-input-basis-integration/SUBTASK.md) input basis/recovery | [1.2.2](epic-1-compiler-inventory/task-1.2-pipeline-and-certification/subtask-1.2.2-target-demand-integration/SUBTASK.md) final demand -> [1.2.3](epic-1-compiler-inventory/task-1.2-pipeline-and-certification/subtask-1.2.3-certification-integration/SUBTASK.md) certification/deletions |
| Runtime return | [2.1.1](epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/subtask-2.1.1-atomic-return-issuance/SUBTASK.md) retirement/grant | [2.1.2](epic-2-private-execution-lifecycle/task-2.1-runtime-checked-return/subtask-2.1.2-child-borrow-transport/SUBTASK.md) child transport/ordinary resume | Joined runtime and actor consumers, no alternate resume |
| Actor lifecycle | [2.2.1](epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/subtask-2.2.1-cleanup-access-authority/SUBTASK.md) restricted cleanup (after conflicting runtime edits) | [2.2.2](epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/subtask-2.2.2-terminal-outcomes/SUBTASK.md) lifecycle/outcomes | [2.3.1](epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.1-guard-and-registrations/SUBTASK.md) affine guard -> [2.3.2](epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/subtask-2.3.2-cleanup-drain/SUBTASK.md) autonomous drain |
| Bash | 1.3 producer closure through publication | Consumer selected-input hydration | Positive published route + unchanged exact-selection negatives |
| Rust exact lookup | 1.4 selected-origin result and issuer | Migrate all dependency/normalization consumers | Delete old queries; independent crossed/historical controls |
| Compiler oracle | [3.1.1](epic-3-verification-and-qualification/task-3.1-fast-compiler-matrix/subtask-3.1.1-generated-compiler-histories/SUBTASK.md) scenario/independent model and genuine fixture setup | Generated selection/index histories after owner APIs exist | Actual next-consumer certification/linkage plus bounded fresh GHC histories |
| Lifecycle oracle | [3.2.1](epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/subtask-3.2.1-generated-lifecycle-histories/SUBTASK.md) operation/obligation model and cut design | Generated dispatch histories after owner APIs exist | Intermediate conservation, controlled races, shrink/replay and sensitivity |
| Qualification policy | [3.3.1](epic-3-verification-and-qualification/task-3.3-hosted-persona-qualification/subtask-3.3.1-frozen-cohort-contract/SUBTASK.md) cleanup/roster unit checks | [3.3.2](epic-3-verification-and-qualification/task-3.3-hosted-persona-qualification/subtask-3.3.2-roster-audit/SUBTASK.md) optional independent roster audit | Await fast matrices/joined review before hosted execution |
| Migration checks | [3.4](epic-3-verification-and-qualification/task-3.4-migration-contract-checks/TASK.md) reviewed rule/input list | Checker fixtures and declared workflow integration | Joined deletion evidence, complementary to semantic matrices |

Do not create compatibility wrappers to make a parcel artificially independent.
If a type migration cannot compile separately from its consumer, the epic owner
joins that atomic code change under one writer. Separate reviews and independent
test design still provide parallel work. A checkpoint is not parent acceptance;
the parent remains open until competing decision-makers are deleted.

## File ownership and useful parallelism

| Collision | Rule |
|---|---|
| 1.1 leaf/projection and 1.2 consumers | Agree interfaces first; 1.1 owns shared type changes. Integrate an early real consumer, not unused abstractions. |
| 1.2.1/1.2.2/1.2.3 in CompilerProducts | Sequential handoff at each named owner boundary; do not let three branches redesign admission independently. |
| 1.2 and 1.3 in GhcPipeline | Explicit function reservation: input/census/recovery vs module dependency/quote input hooks; serialize if hooks overlap. |
| 1.3 and 3.1 in RequestInputsTest/Main | One fixture/registration writer; oracle reviewer supplies cases or works in separate fixture files assigned by that writer. |
| 1.4 and 3.1 in certified_products.rs | 1.4 owns implementation and adjacent unit edits; 3.1 owns separate World linker history files. |
| 2.1/2.2.1/2.3.2 runtime files | Serialize owner/proof/access migrations. Read-only review and independent test fixture preparation can overlap. |
| 2.2/2.3 actor lifecycle files | Shared lifecycle has one writer per checkpoint; guard/drain workers use the agreed state, never clone it into another registry. |
| 3.2 matrix vs actor implementation | Matrix owner edits assigned tests/fixtures, reviews actual entry points and does not rewrite implementation concurrently. |
| Oracle parcels vs parent matrices | One fixture/runner writer per matrix; oracle worker uses assigned test paths. Production owners add any needed narrow barriers. Model design can overlap implementation; integration waits for the real issuer/consumer. |
| 3.3.1 policy vs 3.3.2 audit | Policy writer changes Python; optional audit worker writes only its evidence report. |
| 3.4 checks vs implementation lanes | Check worker owns scripts/workflow inputs only; epic owners supply the accepted deletion/import rules. No production rewrites to satisfy syntactic preferences. |

Separate implementation checkouts with recorded bases are required once work
resumes. No concurrent edits to a shared index/HEAD. An epic owner supplies its
worker the base, allowed files/functions, upstream contracts, deletion gate,
smallest executable checks and escalation condition. Resource admission uses
measured headroom; this plan does not authorize simultaneous heavy builds merely
because source work is independent.

## Review and acceptance sequence

1. Review the first interface diff and its production consumer. Challenge authority,
   historical identity, failure paths and whether the new abstraction deletes an
   old decision-maker. Give corrective guidance before broad call-site migration.
   Inspect constructor/export fences and the operation's commitment/refusal law.
2. Compile changed production and test consumers early. Execute the smallest
   discriminating controls; record failures honestly. New names in plan commands
   are additions to implement, not passing tests.
3. Integrate each accepted code boundary and inspect the cumulative diff for
   surviving fallback routes. Test owners maintain one matrix per epic, not a
   new fixture family per worker. Check an independent sensitivity control.
   Require operation coverage and intermediate handoff observations; source scans
   and final empty-state checks alone cannot accept the owner migration.
4. Run both fast matrices at one joined candidate; epic owners and Argon review
   deletion evidence and real next-consumer behavior. Resolve findings first.
5. Only then run hosted histories and the required frozen-bundle/Persona/provider
   roster from 3.3. Component evidence does not establish release readiness.

Optional Luna-high work never adjudicates provenance, lock order, source authority
or cleanup success. It can inventory exact selectors/links/evidence and report
mismatches for its parent to decide. More workers are useful only when their
outputs are independently reviewable and do not split the owner again.
