# Tidepool contributor guide

Tidepool compiles typed Haskell effect programs into Cranelift state machines
and services them from Rust. Haskell is the high-level language for authored
programs and agent harnesses; Rust owns runtime mechanics such as processes,
providers, scheduling, resources, persistence, and argument parsing.

## Start here

1. Read this file, then `docs/GLOSSARY.md` for names. `README.md` says what the
   system is for.
2. Before editing a subsystem, read the nearest nested `AGENTS.md` or
   `CLAUDE.md`. They state that crate's boundaries and invariants.
3. Build and test through the `justfile`, a thin frontend to declared Buck targets.
   Prepare and retain this revision's selected pinned Nix tools with
   `bash scripts/buck2-configure.sh --tests`, which publishes Buck configuration
   only after realizing and rooting its selected outputs. Include `--browser`
   when the selected target declares browser inputs. Rust test families own their
   compiler, runtime resources and isolation; narrowing a selection does not change
   those inputs. See `docs/swarm-builds.md` and `build/native-targets.json` for
   declared families, build inputs, bind mounts and resource admission.
   Use `just test-native` with the owning Rust family or selection alias, then
   `--exact FULL_NAME --expected-count 1` for one case. Generic `test-lib`,
   `test-target` and `test-bin` execution is supported only for a homogeneous
   family; mixed binaries may be compiled or listed, but require a named family
   to execute. Compile-only builds do not establish execution evidence.
   `just verify` is a broad integration gate; do not run it as a routine spot check.
4. To run it, follow `exomonad/docs/getting-started.md`: `exomonad new` creates a
   project workspace with a pinned shared-source submodule, while `exomonad init`
   captures source and starts a run. In this repository
   `just --set native_profile production exomonad-init --workspace PATH`
   selects the declared local runtime. See `build/package/README.md` for its
   retained compiler, source, assets and Nix closure contract.
   To see the system from the model's side, read `exomonad/prompts/base.md`
   and the installed skills under `.exomonad/workspace/skills/`. Drive a
   session with `exomonad proxy` (`exomonad/docs/operator-http.md`).

`just exomonad-build` builds the local runtime without starting a run. Fresh
admission retains its inputs before compiling workspace source. Restart reopens
those exact run-owned inputs and committed products; missing state is a refusal,
never permission to recapture or replay. Local delivery requires an actual
Persona workflow through that runtime, separately from component test results.
Portable distribution is a separate, deferred qualification target.

Most changes touch one of three layers, and it helps to know which:

- **The engine**: prepared STG to Cranelift, the heap and collector, the effect
  machine (`tidepool-repr`, `tidepool-heap`, `tidepool-codegen`). Correctness
  is differential against GHC. Changes here are rare and carefully tested.
- **The resident runtime**: sessions, the workbench, actors, effects and their
  handlers (`tidepool-runtime`, `exomonad-actor`, `tidepool-protocol`,
  `tidepool-handlers`). Most feature work lands here.
- **The model-facing surface**: the Haskell library in `bridge/haskell/lib`, the
  shipped prompts in `exomonad/prompts/`, and the skills. Text here is read by a
  model on every turn: use the glossary, retain concepts that change recognition
  or decisions, and remove duplication. Judge wording through resulting decisions
  and artifacts; prompt size alone is not a quality criterion. A Haskell snippet
  in a prompt or skill must be one that has been compiled.

## How to work here

- Prefer one clear owner and one implementation for each mechanism. Before
  adding a cache, registry, path resolver, process launcher, durable log, ID
  issuer, parser, or supervision primitive, consult the ownership map below
  and extend the owner.
- Search for the production consumer before adding public surface. A helper
  used only by its new test is usually a sketch, not an abstraction.
- Put invariants in the owning entry point. Do not require every caller to
  remember a pre-check or reproduce policy.
- Treat surprising or needlessly complicated code as a finding. Fix it when
  it is in scope; otherwise report it plainly. Prefer deleting obsolete paths
  to preserving them through adapters.
- A migration or refactoring is complete only when its superseded implementation,
  APIs, fallback routes and test-only escape hatches are deleted. Remove the old
  surface so missed callers become compile failures, then migrate those callers
  and their meaningful tests through the new production boundary. Do not keep a
  legacy implementation just to satisfy its tests, or hide it behind `cfg(test)`.
  Preserve independent decoder/refusal tests at their actual data boundary.
  An intermediate coexistence checkpoint must be described as incomplete; verify
  removal across language, command, generated-build and documentation consumers.
- Backward compatibility is not a goal when it would preserve a bad internal
  boundary. Serialized formats and externally consumed APIs still require an
  explicit migration decision.
- Carry authoritative facts from their issuing owner through consumers and
  recovery. Do not reconstruct exact selections from broader inventories, infer
  ownership from names, or treat missing state as proof of successful cleanup.
  Preserve distinctions such as available versus selected and completed versus
  released in the types and their production constructors. Share immutable
  evidence through exact references rather than embedding complete snapshots
  at every consumer. Preserve typed failure distinctions, including missing
  versus inaccessible storage; a failed observation does not establish absence.
  State the scope of each uniqueness rule. A retained collection may contain
  alternatives that cannot coexist in one selected execution. Check conflicts
  at that selection boundary; do not apply its namespace policy to all custody.
- Keep a value coupled to the metadata required to interpret it, through return
  values, storage and presentation. Audit downstream consumers when admission
  enriches metadata; correct execution with an older rendering table is still
  incorrect. Prefer one complete result over parallel raw and enriched APIs.
  Preserve typed error causes across actor replies; render them at the reporting
  boundary rather than stringify and reclassify them between owners.
- Use types for control flow. If a string has a closed or partly closed set of
  meanings, represent it with an enum (an `Other(String)` case is fine).
  Rendered error text and labels must not secretly drive behavior.
- Comments explain current contracts, invariants, or non-obvious reasons.
  Delete incident narratives, archaeology, stale morphology, and comments
  that merely narrate the code. Git is the history.
- Keep imports and warnings clean. When a test needs a substantial Haskell
  program, put it in an adjacent fixture file and use `include_str!` instead
  of maintaining an escaped Rust string. Regenerate and check its declared
  Buck input mappings through the owning source generator; a file present in
  the checkout is not automatically an input to its isolated build action.

## Choose the investigation and evidence

Recover the intended outcome, constraints, available tools, and unresolved
decisions from the task. Preserve user corrections as distinctions the result
must maintain. Define acceptance through something a recipient can inspect,
reproduce, or decide from: an integrated change, a minimal counterexample, a
measured comparison, or a recommendation with discriminating evidence. A broad
investigation can have a small independently verifiable handoff.

Recognize targets by relationships, not just names. Use the relevant lenses;
they are starting points for extrapolation, not a checklist for every change:

| Relationship | Useful methods and evidence |
|---|---|
| Derived state maintained from primary facts | Full recomputation as an independent oracle; stateful histories for invalidation, aliasing, replacement and retirement |
| Several representations of one contract | Differential testing, refinement and metamorphic relations; check common-mode failures when producer and verifier share assumptions |
| Ownership or authority crossing a boundary | Trace issuance, transfer, use and release; test refusal, partial effects, cancellation and stale settlement through the real consumer |
| Many symptoms sharing a dependency | Trace the dependency graph and critical path; compare deleting work, moving responsibility and improving the mechanism |
| A claimed improvement visible only through measurement | Controlled comparisons, sensitivity checks and cost decomposition; separate workload outcomes from failures of the measurement |

Use value of information: choose observations likely to change a consequential
decision relative to their cost. Inspect a consumer or minimize a reproducer
before building a large abstraction. Amortize repeated exploration with generators,
reference models and analyzers when actual reuse justifies them. A known local
defect may need only a direct repair and a focused regression.

On an anomaly, retain its inputs, source and construction history; distinguish
competing explanations with a controlled change. Search for analogous consumers
once the mechanism is established, and name the missing relationship when an
analogy does not apply. A quiet search establishes only what its inputs and
observations could reveal. Separate a product finding, a broken investigative
procedure and unresolved uncertainty. Check the failing history against the
pre-change implementation before calling it a regression; record an unknown
origin explicitly. Verify that relevant events were enabled and retained before
using their absence as evidence that a path did not execute.
Follow [property testing](docs/property-testing.md),
[compiler profiling](docs/compiler-profiling.md), or [workflow audits](docs/rsi-loop.md)
for the evidence needed by that method.

Treat bugs and suspiciously awkward code as signals to strengthen property
coverage around the mechanism and its immediate conceptual neighbors, including
related producers, consumers and implementations of the same invariant. Follow
[property testing](docs/property-testing.md#expand-from-a-finding) for the bounded
search and evidence; a code smell is a lead, not a confirmed defect.

When a finding exposes a reusable failure category, delegate a bounded independent
search while its owner repairs the instance. Include related producers, consumers
and test paths, and revisit earlier one-off repairs for missed analogues. Give the
searcher the violated invariant, known counterexample and current owners so work
does not collide. Seek a shared typed boundary, owner-derived generation or
executable property that prevents or detects the category; another reminder or a
clean text search is not such a guarantee. Record confirmed findings, intentional
exceptions and untested boundaries separately, and compile and test each repair.

Learn from each mistake, including mistakes in tests, tooling and our own
reasoning. Ask both why it happened and why the existing checks missed it;
repair the mechanism and the detection gap. Keep retrospectives blameless:
examine contracts, available evidence, workload assumptions and integration
feedback. Distinguish latent defects exposed by a new workload from regressions
introduced by a change; do not infer causes from worker count or chronology.
Prefer an enforced invariant or
executable check over another reminder. Update the nearest owning guidance
when a reusable decision rule is missing, and replace obsolete advice rather
than accumulating incident checklists. See [learning from mistakes](docs/rsi-loop.md#learning-from-mistakes).

## Planning improvements

For every RSI pass and audit, reconstruct the full workflow before tuning the
mechanism where friction appeared: intended outcome, actual steps, participant
knowledge, ownership, dependencies and continuation. Consider how the flow could
work differently, including removing steps or changing responsibility and
admission order. Compare alternatives against retained wave evidence before
choosing a repair. See [the RSI method](docs/rsi-loop.md#method-reconstruct-the-workflow-before-tuning-its-mechanisms).

After removing a subsystem or specializing a boundary, investigate each axis:
runtime latency and throughput; allocation and retained memory; generated code
size; artifact and scratch-disk use; build and test time; dependency fanout;
API and control-flow simplicity; code volume; documentation and prompt clarity;
correctness and failure isolation; observability; and maintenance cost.
Look for newly impossible states, duplicate owners, needless conversions,
repeated fixed-fixture compilation, and tests of deleted behavior. Preserve
real failure cases. Measure costs before proposing larger caches or dispatch
redesigns, and distinguish structural savings from measured speedups.

For persistent state, compare the size of a logical change with the work it
triggers. Investigate whole-graph encoding, hashing, validation and writes for
small metadata updates. Measure unique facts, references, encoded bytes and
expanded memory separately; compact serialization alone does not establish
cheap decoding or incremental publication.

Give each resource limit an explicit purpose: external format constraint,
operational budget, cache retention policy or runaway safeguard. Record its
workload/resource basis and report observed usage and the limit on refusal.
Do not turn an inherited constant into an unexplained limit on valid work.
Check before expensive allocation where feasible; a check after serialization
does not bound serialization memory. Review limits against current resources
without weakening identity checks or reflexively raising every limit.

## Architecture and language boundary

- Keep model-facing Haskell familiar, typed, and small. Optimize it as an LLM
  interaction surface, not as a comprehensive mirror of low-level runtime
  failures.
- Express workflow policy in workspace Haskell by composing existing effects.
  For example, an `afterTurn` hook can send a reminder through the actor inbox.
  Before adding a primitive, identify the missing event, fact or guarantee
  and give it to the subsystem that can establish it.
- Keep the Haskell / `Jev` (System 1) / model-actor (System 2) boundary sharp.
  Haskell owns exact facts, tool-call predicates, path membership, counts, and
  one-shot reminder cooldowns. `Jev` is System-1 fuzzy pattern recognition
  (`recognize a messy pattern -> select a prepared next action`) over a narrow
  unstructured slice after Haskell establishes the trigger: write direct,
  clause-free recognition questions without `"Require ... / Exclude ..."`
  preconditions, and connect every `Jev` call to a live continuation rather
  than passive per-turn rubric telemetry. Multi-step dataflow and
  counterfactual code/test verification belong in System-2 model turns or
  hosted review actors; enforce contributor design rules through types,
  property tests, and review rather than transcribing them into per-turn `Jev`
  checklists.
- Notebook cells of raw Haskell are the primary resident-agent interaction surface.
  Do not add JSON/tool-call ceremony where ordinary Haskell syntax suffices.
- Prefer `Member Effect effects` constraints to naming or depending on a
  concrete effect-stack order. Effects are ordinary extensible API, not a
  hidden frozen list.
- Rust interpreters enforce runtime authority. Haskell definitions and effect
  membership express intent; opaque handles, principals, and grants authorize
  concrete resources.
- Do not put CLI parsing, subprocess lifecycle, provider protocol details,
  resource registries, or actor scheduling into Haskell.
- Preserve the IR boundary: GHC types, casts, and ticks are erased before the
  prepared-STG wire program; union tags are unboxed indices in the effect list.

## Repository navigation

- `bridge/haskell/`: extractor worker and the model-facing `Tidepool` library.
- `tidepool-repr`, `tidepool-heap`, `tidepool-codegen`: IR, heap, and
  JIT/effect machine. GHC is the independent language oracle for
  differential testing; there is no separate Rust reference interpreter.
- `tidepool-toolchain`, `tidepool-runtime`: compilation policy and resident
  machine/session substrate.
- `tidepool-protocol`, `tidepool-mcp`, `tidepool-handlers`: effect schemas,
  generated bridge, and concrete interpreters.
- `exomonad-model`: provider-neutral conversations. Provider tool-call parsing
  belongs to the pinned Harness runtime.
- `exomonad-actor`: actor identity, lifecycle, mailbox, and resident workbench.
- `tidepool`: the generic public facade, standard library and utility binaries.
- `exomonad-host`: actor launch, runtime composition and operator interfaces.
- `exomonad-cli`, `exomonad-node`: the Exomonad command and the view helper.
- `exomonad-workspace`, `exomonad-assets`: authored workspace capture and
  build-owned Haskell, prompts and scaffold data.
- `exomonad-run-state`, `exomonad-run-map`: shared status and trace records
  and the reader for retained run artifacts.
- `exomonad-model-turn`: cell model invocations and retained Harness callbacks.
- `exomonad-worktree`: managed coding checkouts and repository observation.

Read the nearest nested `AGENTS.md` before editing a subsystem. Use
`docs/GLOSSARY.md` for names, especially model-facing text. Keep plans focused
on open decisions and actionable work, verified against source and execution
evidence. Remove completed handoffs and checkpoint history; Git retains them.
The root `CLAUDE.md` is a short repository overview;
this file owns contributor rules and the cross-crate ownership map. A nested
`CLAUDE.md` governs its own crate. Verify architectural claims against owning
source and production consumers.
Keep detailed design references out of always-loaded instructions.

## Shared-context development

Maintain one integration `main` per repository and integrate reviewed parcels regularly.
Keep qualification at exact tags and bundle identities; an integration tip is not
release evidence. Preserve active branches and WIP when transferring work.
Before integration or delivery, run `python3 scripts/integration-status.py --strict`
through the admitted project environment. It reads cached tracking refs without
fetching; fetch deliberately before claiming remote freshness. Use repeated
`--candidate REF` arguments to inspect containment and patch uniqueness, and
`--harness-repo PATH --required-harness-ancestor EXACT_OID` to check an explicitly
required Harness change against Tidepool's selected pin. This status command
reports evidence; it does not merge, prune, move branches or block pushes.

- Delegate only when an independent result justifies another agent. A spawned
  Exomonad agent is idle until it receives a typed request. Choose its captured
  or fresh context, actual `AgentSpec`, and workspace explicitly; `SameDir`
  shares the writable files, index, and HEAD. Labels are optional descriptive
  text, not identities or grouping controls.
- Give each assignment its source revision, owned paths, dependencies,
  acceptance evidence, and escalation condition. Keep shared contracts and
  accepted decisions visible in the parent workspace; a child's captured
  context does not receive later changes automatically. Review the concrete
  result and failure paths, then verify the integrated revision. Handoffs name
  both base and final revision. Integrate and compare the complete base-to-tip
  delta; a final review-fix or test commit may depend on earlier implementation
  commits that are not yet on the receiving branch.
- Give review and investigation passes one primary goal and two or three
  adjacent secondary questions that reuse the same source context. For example,
  while verifying ownership, inspect bypass APIs, redundant copying, and whether
  tests enter through production consumers. The primary goal defines completion;
  secondary findings need concrete evidence and bounded follow-ups, not silent
  scope expansion. A refactoring tranche is not complete until an independent
  adversarial audit of the consolidated revision tries to falsify its claimed
  invariants. Trace joined production consumers, incomplete migrations, surviving
  bypasses and obsolete paths; challenge whether tests exercise the promised
  behavior and detect its failure. Resolve findings, verify repairs in the joined
  tree, and repeat the scoped independent audit until it reports no unresolved
  findings. Record the reviewed revision, scope, and untested boundaries; a clean
  scoped audit is not evidence of repository-wide correctness. Compilation,
  component passes and the implementer's own review do not replace this audit.
- The coordinator owns technical and editorial judgment throughout delivery.
  Read critical diffs and production consumers directly; challenge proposed
  boundaries, unnecessary mechanisms, and tests that do not exercise the claimed
  behavior. Give workers concrete in-progress steering and take over bounded
  critical work when direct intervention improves correctness or delivery time.
  Delegation does not discharge this responsibility: status collection, task
  routing, and passing counts alone are insufficient review. Distinguish fixture
  mistakes from product defects, verify that each oracle detects its intended
  failure, and require joined evidence for the actual user workflow. Use findings
  to simplify or redirect the work before accepting more implementation.
- Use an authored project workflow when Git delivery benefits from recursive
  implementation, exact-candidate review, repair, and integration. It is an
  optional composition, not a required agent role or hierarchy. General
  exploration and investigation need no project workflow.
- Preserve the evidence trail that changes decisions: distinguish hypotheses,
  findings, accepted decisions, and unresolved questions. Reassign work when
  evidence changes the critical path; local acceptance does not replace
  combined acceptance.
- Close each lane with its checkout/daemon owner, active commands, output and
  runtime dependencies, retained evidence, and next expected build. After a
  review or qualification handoff, the coordinator releases the lane's idle Buck
  daemon when no near-term rebuild is planned; keep active delivery caches warm.
  Artifact reclamation has a separate retention decision. Preserve source,
  Git and WIP, and follow [resource closeout](docs/swarm-builds.md#resource-closeout).
- Exomonad owns continuation: native Codex goals are disabled on every node,
  including root.
- Judge cache preservation using actual normalized provider requests and usage,
  not rollout metadata alone. Reuse existing opt-in tracing; keep full-context
  captures private and bounded, and report incomplete evidence explicitly.

## Ownership map

| Mechanism | Owning source |
|---|---|
| Exomonad CLI, actor launch composition, prompt assembly | `exomonad/cli/src/bin/exomonad.rs`, `exomonad/host/src/exomonad.rs`, `exomonad/host/src/actor_host.rs`, `exomonad/host/src/actor_host/prompt_catalog.rs` |
| Shipped resident instructions and shared API guide | `exomonad/prompts/` |
| Installed workspace skills | `.exomonad/workspace/skills/` in the shared Gitlink. See `exomonad/examples/workspace/README.md` for publication. |
| Repository skill links and sources | `.agents/skills/` links to `exomonad/examples/workspace/.exomonad/skills/` |
| Agent spec discovery, reload, and lifecycle hooks | `exomonad/actor/src/{agent_spec,tool_contract,resident_actor}.rs`, provider integration in `exomonad/host/src/actor_host/embedded_harness.rs`, reload publication in `exomonad/actor/src/resident_actor/owned_workbench/reload.rs`; Haskell side in `bridge/haskell/lib/Tidepool/Reload.hs` and `bridge/haskell/lib/Tidepool/Agent/Contract.hs` |
| Comparing two declared tool surfaces | `exomonad/tool/src/surface.rs` |
| Source layers: capture, typecheck, atomic publication, drift | `exomonad/workspace/src/capture.rs`, `exomonad/host/src/exomonad/source.rs` |
| Jev operators | the pinned `jev-dsl` flake input, fronted per workspace by `.exomonad/Jev/Operators.hs` |
| Run trace (structured JSONL under `.exomonad/logs/`) | `exomonad/run-state/src/trace.rs`, `exomonad/host/src/exomonad.rs` |
| Actor identity, lifecycle, mailbox, resident actor workbench | `exomonad-actor` |
| Native provider transport and actor attachment | `exomonad/host/src/actor_host/{embedded_service,embedded_harness,provider_attachment}.rs`; provider transport and tool-call parsing in pinned Harness |
| Process mount boundary and durable inbox | `exomonad/node/src/process_boundary.rs`, `exomonad/node/src/inbox.rs` |
| Git invocation and managed checkout registry | `exomonad/worktree/src/git.rs`, `exomonad/worktree/src/registry.rs` |
| Discovery, artifact cache, paths and toolchain fingerprints | `tidepool-toolchain`; extractor process/daemon invocation: `tidepool-extract-cmd` |
| Machine-session checkout, parked continuations and source sequencing | `tidepool/runtime/src/session/{registry,resident,workbench}.rs` |
| Durable JSONL append/read mechanism | `tidepool/repr/src/jsonl.rs`; format versions belong to each durable owner |
| Effect schemas and generated bridge | `tidepool-protocol`; generated consumers in `tidepool-mcp` and `haskell` |

## Verification

- Keep maintained property tests at component and component-cluster boundaries,
  with independent oracles, shrinking and observable coverage. See
  [property testing](docs/property-testing.md); end-to-end gates complement these tests.
  Exercise accumulation over publication, branching, reuse and recovery histories.
  Test transitions in composition: after narrowing, projecting or replacing a
  value, pass that resulting value to the downstream consumer and recovery path.
  Testing the transformation and then consuming the unchanged parent misses the
  boundary. Keep owner-issued transformations distinct from deliberate corruption.
  For shared snapshots, cover both repeated identical references and distinct
  snapshots with overlapping contents. Check structural growth and restored
  sharing alongside semantic round trips through the production writer/reader.
  Compare retained snapshots with independently saved model contents, not with
  values just read from that same snapshot. Include interrupted construction and
  unpublished reservations; allocation ceilings are not published inventories.
- Construct behavioral fixtures through the owning production APIs. Build the
  ordered history through ordinary request, update and admission calls; issue
  claims and captures at the same points as production. Use the real issuer for
  authority and provenance. Do not bypass those APIs with SQL,
  private-field writes or forged records, then repair positions or metadata to
  make the scenario pass. Reuse small helpers that compose the real APIs, and
  remove obsolete fixture paths instead of adding compatibility machinery.
  Trace callers when retiring a fixture and remove otherwise-unused production
  escape hatches that existed only to manufacture its unsupported state.
  Direct storage manipulation belongs in storage, migration or deliberate
  corruption tests whose purpose requires it; identify that boundary and keep
  a valid control constructed through the appropriate owner.
  When fixture setup fails, inspect the issuer's returned ownership contract
  before changing the next field or assertion. Retaining a capability's handle
  need not put its private evidence into the caller's view. Follow the owner API
  rather than assembling a view that merely resembles its internal graph.
- Assert an independently observable contract. Check the exact scripted message
  through its parsed structure, attachment access after owner retirement, or an
  execution witness from the test body. Do not substitute a substring search
  over serialized JSON, incidental reference counts or generated names,
  arithmetic tautologies, or comparison against the same constant or algorithm
  that produced the result. Exact representations belong in tests of that
  representation's contract. For a negative case, establish the valid path
  first and assert the intended typed refusal plus unchanged state where
  atomicity is promised; an unrelated setup error must not count as success.
- For a changed ownership or evidence boundary, review the downstream journey,
  not only the newly constructed value. Exercise issuance, handoff and use by
  the next real consumer; include another handoff when the result is reusable.
  Ask which distinction the change preserves and which executable case fails
  if it is collapsed. Component checks complement, rather than replace, this
  representative joined history.
- Compile every changed or directly affected target and run the smallest tests
  that prove its behavior, including meaningful refusal and cleanup controls.
  Each worker runs these checks through the admitted repository commands;
  ordinary builds do not require a build owner's approval. Compile affected
  test targets early, including `cfg(test)` and integration callers of changed
  APIs, before describing a parcel as integration-ready. Formatting, metadata
  checks and source review do not replace compilation. Compile joined changes
  incrementally rather than deferring the first compile to release assembly.
  Choose the joined compile set from changed owning crates and direct consumers,
  including each owner's test target; a familiar top-level package list can
  omit the changed crate's `cfg(test)` code even when its library builds.
  An owner library build does not compile downstream test callers. Name any
  uncompiled consumer explicitly in the handoff instead of calling the change
  integration-ready.
- Keep the ordinary feedback path cheap: use the selected fast-development
  profile, with unoptimized first-party tests and optimized dependencies or
  explicitly justified hot libraries. Optimization belongs to profile and
  target policy, not unconditional compiler-toolchain flags. Preserve the
  production profile for release and performance qualification. Check effective
  compiler arguments across repository/cell boundaries; a profile name alone
  does not prove which policy ran. A timed rustc action includes optimization
  and code generation as well as linking; do not call it linker time without
  separate evidence.
- Give each retained test a distinct behavioral obligation. Consolidate repeated
  setup and assertions, retire obsolete cases and their otherwise-unused escape
  hatches, and move pure checks to their owning component. Keep independent
  oracles and real boundary/recovery checks. Test counts are not a quality goal.
  Declare test-only sources and resources only on consumers that need them, so
  editing a fixture does not rebuild production libraries or browser assets.
  Reuse immutable build products, never shared mutable test state.
- Run a small representative history through the joined production path early,
  using its declared compiler and runtime resources. For a changed boundary,
  follow the same issued facts through publication, reuse, recovery and final
  observation where applicable. Test through the public consumer, not only a
  new private helper. Integrate and replay that history before accumulating
  further dependent changes. Component passes and a
  shrinking defect list do not establish release readiness. Final acceptance
  belongs to the exact integrated bundle. Separate implementation, qualification
  and deployment in estimates, and state the unresolved uncertainty rather than
  predicting completion from the number of known bugs.
  For changes spanning the pinned Harness browser and native host, build
  `//web:dist` through `just build` before full host assembly. This exercises
  the matched schema, dependency and sealing graph; it is not a substitute for
  native asset admission or browser execution.
- Use actual process peaks, enclosing cgroup limits and host headroom to admit
  independent builds and tests in parallel. Coordinate concrete conflicts over
  checkout/configuration/output ownership or insufficient resources, not every
  command. CPU count alone is not a safe heavy-test process count. Follow
  `docs/swarm-builds.md`; do not retain a blanket single-build policy from a
  smaller machine. When a check must be deferred, record the observed blocker,
  exact pending command and unqualified status, preserving source and evidence.
  Use the smallest affected targets for feedback; reserve full bundle assembly
  and freezing for release qualification.
- Run Rust cases through their canonical family or selection alias:
  `just test-native LABEL --exact FULL_NAME --expected-count N`. Find the owner in
  `build/native-targets.json`; for example, actor unit families are
  `//exomonad/actor:exomonad_actor_pure_tests` and
  `//exomonad/actor:exomonad_actor_owned_tests`. Generic `test-lib`, `test-target`
  and `test-bin` execution refuses mixed binaries before Buck. `just test-list`
  may list them, and `just build` may compile them; neither proves execution.
- A selection alias only narrows its family. Exact selectors may narrow that
  selection further, but cannot change its compiler, resources, isolation or
  watchdog policy. The family includes its ignored members without caller
  overrides. Measurements require deliberate selection; child support entrypoints
  run only through their actual parent.
- `just test-native LABEL --pattern PATTERN` selects a named Haskell Tasty target.
  Native runners reject empty selection and preserve declared compiler, source
  and runtime resources. Rust cases run in separate bounded processes; Tasty
  selection runs selected leaves serially.
- `scripts/buck2-first-party.py` generates `build/native-targets.json` from Cargo
  targets and the reviewed family ownership map. Cargo owns package/target
  discovery; actual libtest discovery verifies that every case belongs to exactly
  one family and rejects stale or empty selections. Retain
  `discovery/family-discovery.json` with executed reports. Empty harnesses remain
  compile-only and cannot be accepted as executed suites.
- `just suite PACKAGE` and `just verify` enumerate ordinary canonical families
  once and report omitted measurement/support families separately. `just check`
  compiles native consumers without executing tests. `just quick` selects the
  explicit engine unit packages; fixed fixture build actions may need GHC on
  a cold build. `just lint` uses declared formatting/Clippy inputs.
- After compiler translation or serialization changes, run
  `just fixtures-check`. Optional cohort names select existing native corpus
  targets. Prepared fixture/corpus producers emit immutable runtime resources
  from declared compiler, source, ordered-root, target and package inputs.
  Corpus validation checks nonzero programs and typed outcomes against the
  independent oracle. Generated prepared artifacts are not checked in;
  change their owning sources/targets and let Buck rebuild their producers.
- Use `tidepool-test-data` for representation-only fixtures, `tidepool-testing`
  for evaluation, and `tidepool-prepared-corpus` for corpus execution. Test-only
  dependency edges do not become production features or certificate issuers.
  No local development feature union or `test-support` authority factory is
  supported. Reuse immutable compiled fixtures with fresh mutable machines.
- Keep GHC API and package dependencies in their owning native actions. The
  production worker retains its production package closure; Tasty dependencies
  belong to the separate host test toolchain. Tests must fail on missing or
  broken required compiler inputs, rather than return a passing skip.
  `bridge/haskell/tidepool-extract.cabal` declares the Tasty suites. The pinned
  Cabal metadata producer and `scripts/buck2-haskell-components.py` own their
  native component projection; discovery owns case counts and execution owns
  passing evidence.
- Retain the source OID, actual artifact/hash, command, selected/executed counts,
  exit status and log/report. Report compilation, execution and unqualified
  work separately. Frozen release acceptance must use one bundle-owned source,
  profile, compiler and asset contract through the central qualification owner.
- Run pinned language-appropriate formatting and `git diff --check` before
  assembling the frozen candidate, including after small follow-up fixes. A
  later source correction needs a matching build; do not relabel prior artifacts
  or repeat unaffected behavioral tests solely for a whitespace-only change.
  Review the final diff for stale callers, duplicated policy, unused surface, rendered-string
  control flow and obsolete comments. Keep the open migration obligations in
  `plans/typed-build-and-test-delivery.md`; qualification requires actual runs.
