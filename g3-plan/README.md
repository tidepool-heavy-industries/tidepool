# Structural consolidation plan

**Status: foundations and owner migrations underway; hosted qualification has not started.**
The [Wave-1 checkpoint and dispatch ledger](wave-1-checkpoint.md) owns live status.
The owning task's current release gate controls implementation. Historical
review headers describe their source snapshot; they neither release a new
boundary nor override an explicit hold in an updated task.
This tree is the shared working plan for Astra and Argon. It replaces the active
instructions in [the first draft](../plans/g2-structural-consolidation-20261026.md).
The directory name does not defer these repairs until after G2: they are the
structural work needed to make the current delivery viable. G2 remains unqualified.

Planning source: `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.
Working checkout: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`,
Accepted contract/dispatch base: `331c7ad23745662803a35000eacf1f0753d9cbdd`.
Source anchors below refer to the planning source; use named symbols after edits.
Uncommitted worker code is evidence to inspect, not an accepted implementation.

## Intended outcome

One owner decides each compiler provenance and execution-lifecycle fact, and
consumers carry that decision through projection, publication, reuse and cleanup.
Completion includes deletion of the old decision-makers. A wrapper over two
independent maps or resume paths does not satisfy this plan.

The compiler has three phases: admitted inputs, admitted HOME products, and a
target selection with authenticated external demand. Module provenance and
target-local emission are different decisions. The runtime has one admitted
item's return authority and one actor execution lifecycle; cleanup authority
cannot admit new work under a retired generation.

## Epic and task tree

| Epic | Result | Tasks |
|---|---|---|
| [1. Compiler inventory](epic-1-compiler-inventory/EPIC.md) | One admitted provenance basis, two explicit projection scopes, one exact prior-product lookup | 1.1 inventory/projection; 1.2 pipeline/certification; 1.3 Bash closure; 1.4 Rust lookup |
| [2. Private execution lifecycle](epic-2-private-execution-lifecycle/EPIC.md) | Item-owned return, cleanup-only settlement, autonomous task-loss cleanup | 2.1 runtime return; 2.2 actor authority; 2.3 drop cleanup |
| [3. Verification and qualification](epic-3-verification-and-qualification/EPIC.md) | Compositional counterexamples and exact integrated release evidence | 3.1 compiler matrix; 3.2 lifecycle matrix; 3.3 hosted/frozen qualification; 3.4 bounded migration checks |

```mermaid
flowchart TD
  Design[Shared interface and review decisions] --> C11[1.1 Inventory and projection]
  C11 --> C12[1.2 Pipeline and certification]
  Design --> C13[1.3 Bash closure]
  Design --> C14[1.4 Exact Rust lookup]
  Design --> R21[2.1 Runtime return]
  Design --> V34[3.4 Bounded migration checks]
  R21 --> R22[2.2 Actor authority]
  R22 --> R23[2.3 Autonomous cleanup]
  C12 --> V31[3.1 Compiler matrix]
  C13 --> V31
  C14 --> V31
  R21 --> V32[3.2 Runtime/actor matrix]
  R22 --> V32
  R23 --> V32
  V31 --> Audit[Independent joined audit and repair]
  V32 --> Audit
  V34 --> Audit
  Audit --> V33[3.3 Hosted and frozen qualification]
```

Test design starts with the interface design, not after implementation. The arrows
govern final acceptance, not permission to design a counterexample. Run a small
representative joined consumer history as each dependency lands; do not defer the
first integrated execution until the whole matrix implementation is complete.
Tasks 1.2/1.3 share GhcPipeline; tasks 2.1/2.3 share runtime files. Epic owners
serialize overlapping edits or assign disjoint functions explicitly.
The [execution waves and parcel ownership](execution-waves.md) split the large
migrations into smaller reviewed changes. Dependencies determine safe parallelism;
overlapping mechanisms stay with one writer, while explicitly reserved disjoint
functions can proceed in separate checkouts. Optional Luna-high work is a
bounded roster/evidence audit after the semantic contract exists.

## Non-negotiable distinctions

- Canonical interface observation, validity and HPT reuse remain valid even when
  a World Original is ineligible for HOME body recovery.
- Availability, selected authority and lexical visibility are distinct. HPT Names,
  module names and interface presence do not issue native authority.
- External World Originals have module/symbol evidence before demand; do not
  invent their hidden group graph in Haskell.
- Historical groups retain exact unit/module/version/ordinal coordinates.
  Passive alternatives may coexist; conflicts belong at selected execution.
- Recursive groups remain atomic; entry, auxiliary and exported declaration roots
  remain local where required. Nullary constructor objects remain local.
- Demand and certification use the final projection. Independent witness checks
  and Rust linker refusal remain; one inventory is not permission for a circular oracle.
- Actual retirement authorizes only the selected already-prepared item, including
  its nested frames. It never authorizes fresh admission, an unstarted tail,
  another execution, or after-tool preparation.
- Committed effects, actual discarded writes, unrun items, suffix failure and
  cleanup confirmation are separate facts. Retrying returns the recorded result.
- Exact and VisibleHistory continue to refuse uncertain Pending effects.
  No Harness uncertain-effect override is in this wave.
- Use named domain records/enums at the migrated ownership boundaries. Preserve
  payload meaning, wire spelling, refusal behavior and issuer checks; lexical
  parsing is not authentication. The [Round-6 source review](reviews/astra/round-6-type-contract-review.md)
  corrects the added hygiene prescriptions. [Task 3.4](epic-3-verification-and-qualification/task-3.4-migration-contract-checks/TASK.md)
  proposes bounded migration checks, not a blanket syntax/style ban.

## Execution and constructive adversarial review

Success means fewer independently made decisions and fewer ways to construct or
lose authority. Passing the original failing fixture alone does not establish
that. The [correctness enforcement handover](reviews/astra/round-7-correctness-enforcement.md)
adds acceptance requirements within the existing architecture:

- Only owning admission paths construct authenticated inventory/selection and
  lifecycle capabilities. Parsing establishes shape; it does not issue authority.
- Store primary facts once. Derive target views and demand roles; check necessary
  indexes against independent recomputation, without another production classifier.
- Each changed authority operation names its commitment point and its refusal,
  partial-effect and retry contract. An error after commitment is not rollback.
- Every settlement obligation remains accounted for through handoff and task
  loss until transfer or confirmed release. Uncertainty retains responsibility.
- The fast matrices include maintained generated histories, independent oracles,
  shrinking and sensitivity controls. Race claims also require controlled schedules.

These requirements belong to the owning tasks and two small oracle subtasks;
they do not create another registry, general test framework or broad cleanup epic.
Wave-0, R6, and R7 ([Argon round-7 cross-check](reviews/argon/round-7-crosscheck.md))
are accepted. Implementation is authorized; the live ledger records current lanes.

Proposed hierarchy: Astra-high epic owners, Sol-high task implementers, and
independent reviewers with sufficient context to challenge the full boundary.
These are planned assignments, not running agents. Use actual configured model
IDs at dispatch; do not infer a model from an actor label.

The epic owner remains accountable. Before delegation, read the relevant issuer
and consumer, resolve the task's open contracts, and give a bounded checkout,
base, owned paths and acceptance gate. During work, inspect the first interface
diff and a real consumer; give concrete corrective guidance early. A task worker
is a colleague whose result needs review, not an authority whose report is enough.

Review the cumulative base-to-tip diff. Try to falsify the invariant with a
counterexample, stale owner, dropped task or crossed receipt. Findings name the
broken relationship, source/evidence, consequence and smallest owner-level repair.
Distinguish defect, hypothesis and design preference. The implementer may rebut
with evidence. Repair and re-review the affected joined consumers; acceptance
requires no unresolved findings in the declared scope, not agreement by assertion.

Each task is Draft -> Ready -> Implementing -> In review -> Accepted.
Blocked questions remain visible. An accepted direction is not acceptance of an
unreviewed capability or scheduler. Update the owning task and affected subtasks
when source evidence changes their contract; keep exact implementation and
qualification evidence in the live ledger.

The current [runtime contract revision](reviews/astra/runtime-contract-revision-350790.md)
releases only the bounded finite-work residency repair. Private abandonment and
autonomous scheduling have explicit design holds in Tasks 2.2/2.3. Independent
compiler work and already reviewed runtime repairs continue. Plan agreement,
implementation acceptance and integrated release qualification are separate gates.

## Shared editing

Read [review exchange](reviews/README.md),
[Astra's source corrections/open questions](reviews/astra/round-2.md),
[Argon's round-2 response and contract resolutions](reviews/argon/round-2-response.md),
[Astra round-3 handover](reviews/astra/round-3-handover.md), and
[Argon's round-3 response and cross-stack whack-a-mole audit](reviews/argon/round-3-response.md).
Latest: [Argon round-5 sign-off](reviews/argon/round-5-crosscheck.md),
[Argon round-6 additions](reviews/argon/round-6-type-hygiene-and-anti-jank.md),
[Astra round-6 source review](reviews/astra/round-6-type-contract-review.md), and
[Argon round-6 cross-check](reviews/argon/round-6-crosscheck.md).
Wave-0 architecture and the bounded Round-6 hygiene/contract-check refinements
(`R6-01`–`R6-04`, including Task 3.4's `G3-C01`–`G3-C04` rule table) are accepted.
The coordinator subsequently lifted the implementation pause; current dispatch
and acceptance are recorded in the live ledger.
The [Round-7 enforcement extension](reviews/astra/round-7-correctness-enforcement.md)
and [Argon round-7 cross-check](reviews/argon/round-7-crosscheck.md) close the
correctness gates, oracle parcels (`3.1.1`, `3.2.1`), and C03/runner refinements
(`A7-01`–`A7-05`) without reopening the architecture.
Earlier review snippets do not supersede current task contracts.
Argon can write targeted notes under `reviews/argon/` and revise task proposals
directly. Give every substantive finding an ID, exact source, status and response;
link it from the owning task. Read current contents before editing a shared file.
Keep discussion in reviewer-owned files and the resolved contract in EPIC/TASK.
Do not maintain a second authoritative plan in chat or another checkout.

[Preserved WIP](reviews/astra/paused-work.md) records the earlier planning hold.
Documentation checks establish only document consistency; current implementation
and executed evidence are in the live checkpoint ledger.

## Completion evidence

Every accepted task records base/tip, deleted symbols, exact commands, executed
counts, logs, failure/refusal controls, cleanup and untested boundaries in its
own directory. Every epic records joined evidence and independent review.
In that same record, answer four questions: which failure category is prevented
or detected; which old decision-maker disappeared; which counterexample or mutant
demonstrates the distinction; and what remains runtime-checked or unproven.
Do not create a second acceptance ledger. Compile/API fences, bounded source scans,
generated transition tests and real integration histories support different claims;
none substitutes for the others.
The coordinator reviews both fast matrices and deletion audits before hosted
qualification, then records one exact frozen bundle and required provider/Persona
results. Green components or a shrinking bug list do not establish release readiness.

