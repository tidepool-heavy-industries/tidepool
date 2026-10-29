# Interactive core integration checkpoint

Work follows the [delivery gates](execution-waves.md) for the
[approved reliable interactive core](README.md). This file owns exact candidate,
executed and joined status. Full historical G3 inventory/performance/matrix completion is
deferred unless a reachable core defect requires a bounded repair; the narrowed
core itself is not yet qualified.

## Current source and scope

Integration: `/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`, branch
`integration/g2-domain-runtime-20261023`, code HEAD
`63ec26be0be82d4c99d6e4715a00bcdb39a46af6`.
The approved scope is source-only local delivery: fresh source capture and automatic
compilation, strict same-run reopening, and no prepared catalog/workspace deployment.
Portable distribution is deferred.

At `81a83ff443`, the production local runtime builds and the actual public
`exomonad check` compiles Persona's workspace and every selected AgentSpec profile.
Its finite compiler owner confirms action/daemon exit 0, worker/socket retirement
and source settlement. The persistent compiler and public check now use that same
existing ownership protocol. Seven joined host controls pass, including two actual
rooted compiler cases; the earlier missing-publication/resource fixture failures
are resolved without changing the lost-publication refusal oracle.

The first live init at that revision refused before actor admission: tmux and its
shell changed the retained runtime PATH. Its startup cleanup completed with actual
compiler/source retirement. `63ec26be0b` replaces shell serialization in the shared
tmux owner with direct argv plus explicit environment application, preserves literal
arguments and refuses executable spellings that `env` would treat as assignments.
Four production controls pass, including real isolated create/spawn/unary execution;
independent review has no remaining blocking finding. The production consumer then
built and the second init passed at `63ec26be0b`: actual Persona root `1@1` reached
embedded readiness with DeepSeek Flash/high. Its authored memory/runtime/effects
seed matches the provider Store publication exactly, and all 35 retained memory
files remain unchanged. The bounded coding task then failed after 35 settled tool
calls: immutable compiler input issuance hit `EMFILE`. Two compile refusals left
the actor usable, but a later command-result carrier failure left cleanup
unconfirmed and the root actor became lost. A prior Haskell cell committed, and an
authored type error remained unpublished while the actor continued. Full
coding/helper/reload/restart/shutdown acceptance remains open.

The retained failure evidence records 847 checked-value row issuances. After the
actor failure, 179 distinct arena descriptors contained 77 distinct byte images;
this establishes repeated physical materialization, not that all issued arenas
leaked. Source review finds that the TYPE-only projection carries exact bindings
and payloads but omits their existing physical row owners. Its host-value consumer
then recreates the dependency closure. The existing sharing control bypasses that
projection. The user approved removing implicit `Cmd.Job` notebook bindings and
hidden Text bindings for pruned results. Explicit typed job lookup/binding and
canonical result inspection remain available. The Haskell and Rust command paths
must migrate together; pruning must preserve original Store output before selecting
provider presentation. Implementation is isolated and not yet joined or qualified.

Evidence: [public Persona check](/srv/swarm/evidence/inanna/g3-source-only-20261029/persona-public-check-04.log),
[compiler retirement](/srv/swarm/evidence/inanna/g3-source-only-20261029/persona-public-check-04-owner.json),
[joined host controls](/srv/swarm/evidence/inanna/g3-source-only-plan-20261029/host-joined-verification/receipt.json),
[tmux controls](/srv/swarm/evidence/inanna/g3-source-only-20261029/tmux-launch-controls/receipt.json),
[actual Persona startup](/srv/swarm/evidence/inanna/g3-source-only-20261029/persona-startup-02.json),
[actual workflow failure](/srv/swarm/evidence/inanna/g3-source-only-20261029/persona-fd-failure/summary.json).
The failed init also exposed a readiness-observation gap: an early host refusal
before publishing status can leave init waiting 420 seconds while its compiler
window remains live. This is a separate bounded follow-up, not evidence that the
host ran successfully. Disk cleanup retained source/WIP and verified products while
recovering about 117 GiB; storage is no longer the active blocker.

Two earlier candidates remain separate from integration: `c4d4b25d1f` for the
compiler-owned inherited-environment policy/named boot fields, and `7fea0de39f`
for typed startup failure aggregation. The former compiled 19 consumers and passed
7/9 Rust cases; two fixture corrections are being checked. The latter compiled
eight consumers and passed 3/3 selected cases. Independent source review is clear
within those scopes. The current startup lane extends that aggregate with exact
Host-pane observation; a larger supervision redesign is deferred.

The [approved implementation wave](execution-waves.md) is active in six isolated
checkouts from `822454f7bc`, except startup, which extends the retained host
candidate. It covers command IDs, canonical result projection, keyed physical TYPE
reuse, typed resource errors, startup observation, and qualification friction.
An Astra-high peer reviews candidates and joined consumers. Cross-service proxy
migration is explicitly unsupported; restart qualification uses current operator
commands without editing stale records. New evidence is retained under
[/srv/swarm/evidence/inanna/persona-reliability-wave-20261029](/srv/swarm/evidence/inanna/persona-reliability-wave-20261029).
Source findings and replacement options are retained under
[/srv/swarm/evidence/inanna/g3-source-only-20261029/scouts](/srv/swarm/evidence/inanna/g3-source-only-20261029/scouts).

| Active lane | Integrated or candidate source | Current evidence and remaining gate |
|---|---|---|
| Physical abort and cancellation cause | Integrated bf18d24ae0, 80948a905c and issuer-control simplification bc9b4df76c | Exact-22a actor/runtime controls pass. Follow-up 489d has actor compilation, exact native control and independent acceptance; joined hosted acceptance remains open |
| Failure facts and failed-cell reporting | Integrated a6059867e0; host oracle and publication-policy docs at 8e72861028 | Sole facts owner and typed failed-unit receipts integrated. Actor and runtime controls pass at 22a. Fresh dc935 hosted failed-cell/next-cell case aborted during common startup with stack overflow, before its assertions |
| Lifecycle / atomic issue and enroll | Integrated 223f3c938e plus test-owner/compiler-mode repair 22a5b36af1 | Actor run includes zero-hole loss, successor transfer, retained private payload and activation controls. Runtime six-case selection passed at 22a; no full lifecycle, physical-removal or same-SHA core acceptance |
| Stateful replacement deletion | Source integrated through dfb2ece9e2 | Prior isolated worktree, custody, notebook and ReplaceSpec-fence evidence remains bounded. Real hosted ReplaceSpec/reload/recipes are not accepted; bootstrap's original host failures remain unresolved |
| Bootstrap compiler basis | Held outside integration | Actual owner control 1/1 passed. Both original host cases failed with InterfacePhaseHomeConflict. Full/minimal diagnostic passes neither explain nor replace those failures; hosted qualification remains blocked |
| Typed startup failure | Candidate 1da11d652a integrated as de241ba1d2 | Actor/host consumers compile and nine candidate controls pass. Fresh dc935 host binary compiles, but both selected cases abort with stack overflow during common startup; causality is unresolved |
| Paired installed-program facts | Accepted 1c3defc765 + 9f339fd8d5 integrated as 4bc9fbdbb0 + c1a61ae15e | Runtime library/test compilation and three actual candidate controls pass; exact-case compiler declaration verified. Integrated consumer checks remain pending; no full zero-root or support graph-equivalence claim |
| Named standing Tools output | Separate bounded reporting follow-up open | Generic Kernel failure still drops retained output; independent machine fencing is unchanged. No global output-preservation claim |
| Earlier joined foundations | Fused start, C/D1 normal shutdown, realm reconciliation, canonical registry and OwnedCheckout | Their source-specific receipts below remain valid within scope; they do not qualify this HEAD or substitute for current hosted checks |
| Source-only startup and retained run | Integrated through 63ec26be0b | Production public Persona source/AgentSpec check and seven joined host controls pass at 81a. Tmux repair has four passing controls. Second actual init passes with exact provider startup seed and unchanged memory; actual coding fails with compiler-input descriptor exhaustion. Complete workflow/reload/restart remain unqualified |
| Local core qualification | Not accepted | Same-SHA local CLI/core histories, scoped joined audit and actual Persona DeepSeek Flash/high coding run with memory/helper/shell/reload/restart required; portable frozen bundle deferred |

The [joined cleanup evidence](/srv/swarm/evidence/inanna/g3-three-cleanups-joined-20261028)
retains the exact selections, logs and individual reports. At 22a5,
[joined actor execution](/srv/swarm/evidence/inanna/g3-three-cleanups-joined-20261028/joined-actor-tests.log)
finished with 28 passed, zero failed and exit 0. The separate
[runtime six-case run](/srv/swarm/evidence/inanna/g3-three-cleanups-joined-20261028/joined-runtime-tests.log)
finished with six passed, zero failed and exit 0. The indexed
[joined actor receipt](/srv/swarm/evidence/inanna/g3-three-cleanups-joined-20261028/joined-actor-acceptance.json)
and [runtime receipt](/srv/swarm/evidence/inanna/g3-three-cleanups-joined-20261028/joined-runtime-acceptance.json)
bind those results to 22a5; they do not qualify a later revision. [Typed startup candidate evidence](/srv/swarm/evidence/inanna/g3-typed-startup-failure-20261028)
and [paired-facts candidate evidence](/srv/swarm/evidence/inanna/g3-paired-program-facts-20261028)
remain separate from the integration run.

## Immediate delivery questions

The current gate is repeated Persona workflow execution without repeated immutable
dependency materialization exhausting descriptors. Rooted service acquisition,
finite check and actual startup pass. Prove the TYPE-projection repair through its
production consumer and delete the approved implicit bindings. Retain exact issuer checks and
measure descriptor/byte growth separately for shared dependencies and genuinely
new retained values. Keep host restart independent and strict; orderly stop must
observe host release and actual compiler worker/socket/source retirement. The
historical component questions below do not replace this live-workflow gate.

1. Why do both fresh dc935 host smokes overflow the native Rust stack during
   initial-generation World completion? Both cores identify the same instruction
   in `ResidentMachineAccess::with_machine_wait` through
   `complete_actor_generation_world`. The compiler had returned successfully;
   neither failed-cell nor two-request scenario assertions ran. The retained
   [core frames](/srv/swarm/evidence/inanna/g3-delivery-assessment-20261028/core-frames.json)
   show cumulative finite poll-stack usage, including a 514,896-byte caller stack
   delta in stabilize_program; the fault is in with_machine_wait's entry probe.
   This proves the libtest overflow, not separately compiled CLI behavior or
   attribution to a recent change. Verify the actual delivered runtime/profile;
   some Persona tests explicitly use a larger stack.
   [Exact products and reports](/srv/swarm/evidence/inanna/g3-delivery-assessment-20261028/host-stack-overflow-evidence.json).
2. Which phase-home invariant rejects the held bootstrap carrier during
   imports-only World planning? Existing failures identify ToolEffects and Row,
   but the canonical failure catcher drops InterfaceInputFailure and the current
   diagnostic covers only one refusal site. Preserve typed failure/phase evidence
   and distinguish metadata mismatch from changed HMI/details allocation, without
   weakening either check. Diagnostic passes alone do not close this question.
3. Once startup works, do typed helper requests, failed-cell nonpublication,
   cancellation, retained displays, source reload and shutdown pass together on
   one integrated revision? Prove ordinary multi-cell and helper success first,
   then exercise supported failure/recovery boundaries through source-only fresh
   launch and strict same-run reopen. Prepared deployment is being deleted; no
   bundle preparation prerequisite remains for the local probe.
4. Does the actual local source-only run support bounded live coding with existing
   Persona/DeepSeek Flash/high, memory, shell, helpers, reload and same-run restart?
   No current-source local/live acceptance exists. Verify retained final binaries,
   compiler declaration, sources/assets/tools and run-lifetime Nix roots before
   restart; service epoch retirement must not destroy run dependencies. Portable
   bundles are deferred. The standing Tools reporting gap remains a supported-route
   obligation even though basic Persona uses installed AgentSpec/workbench dispatch.

Shared-machine mode remains the production default. Dedicated capability comparison
is deferred; no mode removal is authorized. Eager completed-value/per-write
reclamation, generalized fault-retry/orphan scheduling and transparent live notebook
recovery are deferred. Unsafe native state requires explicit restart of the same
durable run, preserving committed evidence and refusing uncertain effect replay.

The canonical notebook closure contract is in
[Task 2.2](epic-2-private-execution-lifecycle/task-2.2-actor-execution-authority/TASK.md).
The approved surface deletion is in
[Task 2.3](epic-2-private-execution-lifecycle/task-2.3-autonomous-drop-cleanup/TASK.md).
The [core matrix](epic-3-verification-and-qualification/task-3.2-fast-runtime-actor-matrix/TASK.md)
owns same-SHA acceptance; do not reconstruct dispatch from historical review headers.

[Realm candidate independent acceptance](/srv/swarm/evidence/inanna/g3-realm-reconciliation-20261028/review/sol-final-acceptance.json)
records the exact base/patch, two executed candidate cases, baseline/mutant failures,
nine independently hashed restored products and diagnostic limits. Compiler/process
cleanup is confirmed there; full placement, future source-writer safety and physical
cleanup receipts are unqualified. The
[registry joined run directory](/srv/swarm/evidence/inanna/g3-actor-registry-owner-20261028/joined-e1df9c988a)
retains actual run/case artifacts. Its [independent exact-e1df closeout review](/srv/swarm/evidence/inanna/g3-actor-registry-owner-20261028/joined-e1df9c988a/independent-review.md)
accepts six joined controls and actor-test compilation, rehashing the sealed
closeout. Five owned cases confirm compiler cleanup and all six confirm process
cleanup; the direct case remains compiler-not_observed. Directory resource hashes
remain incomplete, and this evidence does not qualify a later integration revision.

[C/D1 exact candidate acceptance](/srv/swarm/evidence/inanna/g3-shutdown-observation-20261028/review/FINAL-b6d76bbf.md)
records eight executed host component cases at b6d76bbfcc64a8c2e8112dfb7a5fdd85d4cf0a50
and actor/host/CLI cfg(test) compilation. Each case confirms process cleanup;
hosted/compiler cleanup is not_observed, not confirmed. The listing observer timeout
is excluded from passing evidence. The two production joins preserve D1 normal-
shutdown-only scope. Their eight component cases also passed on joined 84ded634c9.

[Joined 84ded acceptance](/srv/swarm/evidence/inanna/g3-core-joined-84ded634c9-20261028/acceptance.json)
records five compiled targets, ten retained products and 10/10 executed cases:
one realm case with two histories, one resuspension case and eight shutdown cases.
All ten confirm process cleanup; the two compiler-backed cases confirm compiler
cleanup and the eight shutdown components report not_observed. The realm diagnostic
capture remains incomplete (scratch_without_capture_marker_count=2); complete
stdout/stderr and required cleanup are retained. This is bounded joined verification,
not a hosted bundle, final-removal or new implementation-candidate acceptance.

[Fused joined receipt](/srv/swarm/evidence/inanna/g3-fused-checked-start-20261028/joined-267193e71a/acceptance.json)
(SHA-256 486309a5d56fb7d0d5724a0bad229125d01a6cc275b5dfedcdab3664fe36c5e4)
records exact 267193e71a, two compiled targets, two executed/passing discriminating
cases and twelve retained products. Isolated candidate evidence separately retains
six runtime controls, actor controls, five notebook cases and guard-negative kills.
Its intended mutants, initial wrong-mode failure and corrected graph invocation
remain identified; there is no aggregate “18 green” or full hosted/core claim.

Native failures use the typed failed-unit receipt owner; compile/check failures
remain Rejected. Failed cells keep new bindings/declarations unpublished, preserve
prior public state and output/effect receipts, and allow a next cell after ordinary
settlement. Completed private-binding receipts are execution evidence, not public
publication; strict runtime refusal remains. Independently committed display/
callback publications, including earlier in the same cell, retain their backing.
The integrated host oracle notebook_failed_cells_preserve_public_state_and_receipts
still requires its actual hosted execution result.

The bounded bootstrap carrier remains under
[Task 1.1](epic-1-compiler-inventory/task-1.1-inventory-and-projection/TASK.md).
Its [qualification status](/srv/swarm/evidence/inanna/g3-bootstrap-world-basis-20261028/qualification-status.json)
separates the owner pass, two original host failures and diagnostic-only passes.
The [carrier review](/srv/swarm/evidence/inanna/g3-cleanup-options-20261028/constructor-identity/bootstrap-basis-first-review.md)
and [producer-to-World trace](/srv/swarm/evidence/inanna/g3-cleanup-options-20261028/constructor-identity/bootstrap-world-handoff.md)
retain the source evidence. Keep strict constructor identity and runtime refusal;
do not infer resolution from a changed diagnostic run or weaken decoding.

Native closure verification is bounded: no new work, exact continuations/pending
HOST and exact restored checkout. The last capability may queue the ordinary
lexical reaper; immediate zero of all lexical roots is not its receipt. Eager
completed-value reclamation remains deferred. The unresolved named Tools output
path likewise prevents a global output-preservation claim without changing the
separate unsafe-machine fence.

## Retained acceptance history

The following source-specific records remain valid within their stated limits.
They are not a cumulative final core run, and their former full-G3 completion
conditions are deferred rather than silently accepted. Exact earlier dispatch and
all prior checkpoint prose remain in the
[pre-scope-change checkpoint](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/core-scope-before/g3-plan/wave-1-checkpoint.md)
and Git history. Candidate builds, executed cases and joined acceptance remain
separate below.

| Joined scope | Exact evidence checkpoint | Executed evidence and limits |
|---|---|---|
| Rust exact Source lookup and recovery model | `263e7e6da2`, `878cd0ff24` | Earlier reviewed lookup/recovery repairs retained; broader compiler matrix still open |
| Seven supplemental parcels S01–S07 | `f3130b3b6d`, `54b813627e` | 246 cases across two checkpoints and eight corpus programs; all seven joined and scoped reviews complete |
| Daemon slot rotation and host typed errors | `efabc9c38778b785dba1b72956452e6252c822e7` | 23 native cases and host compilation pass; six commands exit zero |
| Compiler input basis/module eligibility and actor terminal/workspace custody | `e4104e7a1aa3883e6853c53666775ad60d6f3cae` | Owning compiler/actor/host targets compile; 17 native cases and three workflow targets pass; independent joined reviews clear |
| Genuine rooted service and runtime custody drop ordering | `11b92b86a9b7fae5e91f4f34e76e3c0b0d407d67` | Actor consumer compiles; six runtime cases and two genuine rooted-service cases pass; independent candidate reviews clear |
| JSONL, worktree identity, compiler response and command queue cleanup | `8dbc6b795024a54cb7a5709d421cb020cbbb50bb`, `94ac499c2ac4cc068ea4e45d118f0940ae5ee91b` | 11 distinct joined cases pass across two checkpoints; independent reviews accepted all four parcels |
| Closed phase environment and World provenance | `ad3b24121366d0b30d02490b588a6375db5abd31` | Five affected targets compile (463 local actions); first source-boot gate executes eight cases, seven pass and its mixed-Bash oracle fails; five direct consumers pass at `a534eed2e0`; the independently reviewed oracle repair at `6f2d3cefb2` then passes literal and mixed Bash, including 19 internal mixed controls |
| Cache-stat ownership and independent request fixture repair | `5df9dbd329` | Registered cache target passes; four Rust request cases and one Haskell wire case pass; old-version negative controls remain intact |
| Overlay command-resource consumer migration | `a534eed2e0285ff0f0bf0d0776dcb91f631b6d50` | Exact ignored OOM/COW case executes and passes through the public typed client; worker whole-node compilation and independent review passed |
| Typed operator admission and request construction | `cea4f8aaa3457967e7e69df9db58d5eebe62a61b` | Independent source review; worker library/test/CLI compile and seven controls pass; three joined HTTP/input controls pass |
| Checkpoint custody, retained World admission and mixed Bash receipts | `f976c9734242650e98d38dbe6a42afacbb5b82f8` | Twelve native cases pass: abnormal actor retirement, both actual delayed-child histories, four initial World admission controls, Active-frontier refusal/retirement, HOST counter rollback and three release/cancellation controls. One Haskell mixed-Bash leaf passes all 20 internal scenarios, including fresh QQ/Command with source-less selected Text |
| Abort frame-owner drain | `da3cd19cfff24cd7878efbed891a594f06dee750` | New raw-scope regression and actual actor armed-hole-drop consumer pass 2/2 on integration; worker new control plus three adjacent refusal/owner controls pass 4/4. The baseline regression fails its intended assertion before the repair |
| World candidate entry exclusion | `4e136c2a8c` | Existing admission recipe leaf passes 1/1 in 97.38s, including three candidate-bearing selection refusals followed by successful preparation on the same admission. Baseline enters a deeper purpose check and fails; it does not establish candidate manifest IO or native coexistence. Independent exact-diff review accepted |
| Observer-safe successor custody | `2b886dc0d64636919d818166039434ff9e3fc757` | Baseline reproduces native successor without resident custody after Retired callback panic. Worker repaired regression plus two adjacent controls pass 3/3; joined runtime regression and actor panic consumer pass 2/2 with compiler/process cleanup confirmed. Runtime custody is installed before callbacks; explicit abort recovery is qualified, Deferred replay and full autonomous lifecycle are not |
| Sealed candidate inventory and certification | `4ef241d103202c4a902a978c94fb5dbda87a6a04` | Reviewed `7b60737049` joins TPMCAN12 transport, full Source backing checks and both census certification consumers. Joined candidate transport, candidate-to-exact-Original, mixed Bash and World admission recipe pass 4/4; worker eight focused/corpus cases pass. Full fixture qualification remains open |
| Inspection compiler residency and superseded completion | `35079040ef7bd1b35a4e67203a1a829a0445763a` | Reviewed `6ddf21924f` and `a5184b38de` join. Six joined cases pass: three runtime return/refusal/frozen controls, deterministic ticket lifetime, physical World lifetime and actor scoped query. Five physical cases confirm compiler/process cleanup; synthetic ticket control observes no physical compiler. Host-operation residency and full lifecycle/removal remain incomplete |
| Registry stale-machine destruction | `1d0dbb168389c4998875cb242d6d6ce0f2f5aa7e` | Stale removed/replaced machines drop outside the registry lock; 45 joined controls pass. Baseline destructor probe exposes the defect. No scheduler/removal acceptance |
| Finite cell work and host-operation residency (C1) | `bdc05191fced27fe1a4925e811383f99a947bf96` | Five targets compile; 11 joined cases pass, including 25 operation histories. Ten retained products and 81 bounded source/evidence checks independently verified. Renderer, ordinary abandonment, scheduler and final removal remain separate |
| Dead ENTER emitter cleanup and disposition-test registration | `fe31f3cd6fe3b53405009120ab18dfd65b4e85bf` | Codegen production/test targets compile and three joined controls pass. Actual workflow target executes 530 tests, including all 22 newly registered disposition cases exactly once. Both exact candidate and joined evidence independently accepted |
| Named lazy DisplayState and preview owner | `34b0eb17b3ce3231576cfefb0ce3ced87dd135d3` | Reviewed candidate `4942bf12` joins; owning display_tree_test wrapper executes 65/65 passing cases. Both new laziness controls pass the original/candidate and kill their intended compiled mutants. Exact joined patch, artifact, 114 resources and cleanup independently verified |
| Public/private HOST custody sum | `1b386ecb5e`, `c71355651c` | Candidate actor/host consumers compile and 14 distinct native cases plus public default replay pass. Joined public/private controls pass 2/2 with declared owned-resident defaults and confirmed compiler/process cleanup; exact patch/artifacts independently accepted. Initial mixed ignored/nonignored selection refused before execution and is excluded. No autonomous lifecycle or removal claim |
| Common admitted source-action custody | `405428318c76042d9f1ba4a793fdc9d1e3f1f2b3` | Candidate five targets compile; 19/21 controls pass, with two failures reproduced on baseline products. New lazy-admission control kills the compiled eager mutant. Joined delta-refusal, uncertain-token settlement, pure continuation and actual compiler close/sink controls pass 4/4; exact composition/artifacts independently accepted. One actual compiler cleanup confirmed; three compiler-free controls correctly report not_observed. Ledger, wake, complete continuation and removal qualification remain open |
| Owned detached checkout | `e0085780c2`, `7ca69910a5`, `8122ecd0aa` | Reviewed foundation, fixture sequencing and declared publisher compiler mode joined. Actual joined registry 53, machine-turn 4, publisher loss 1 and runtime session 1 pass: 59/59, all process cleanup confirmed, publisher compiler cleanup confirmed. Independent source composition and complete execution/artifact receipts accepted. Candidate's diagnosed fixture/mode failures and negative controls remain separately retained. No final-removal or whole-lifecycle claim |
| Canonical actor registry | `e1df9c988aa8e3966592c131da155b4484b7cf0e` | Candidate `f0eabbf728` independently accepted: owning actor/host compilation and 23 distinct controls pass (18 defaults plus notebook 5); three matched old-map controls fail as intended. Joined source composition clear and all existing compiler-mode declarations preserved; six joined checks and sealed closeout independently accepted at exact e1df; directory resource hashes incomplete and no later-HEAD qualification. One notebook diagnostic timing detail is truncated while actual execution and cleanup evidence are complete; no timing or source-aware removal claim |

Counts belong to those exact checkpoints, not a single accumulated release run.
An earlier campaign retains one failed activation setup invocation using direct
compiler mode; the same case passes with its required owned-resident mode.
No source or assertion was changed for that correction. Three old-order mutants
in the custody worker fail their intended assertions. The drop-order guarantee
covers complete-wrapper abandonment; consuming partial moves retain the existing
exclusive-checkout boundary. It does not implement session residency or removal.

Exact commands, exit codes, reports, executable hashes and copied evidence:

- [Registry joined acceptance](/srv/swarm/evidence/inanna/g3-registry-stale-drop-20261028/joined/acceptance-index.json).
- [C1 joined acceptance](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/host-operation-residency/joined-bdc05191/acceptance.json).
- [Codegen joined verification](/srv/swarm/evidence/inanna/g3-cleanup-scouts-20261028/enter-cleanup/joined-fe31/independent-joined-verification.json).
- [Workflow registration joined verification](/srv/swarm/evidence/inanna/g3-cleanup-scouts-20261028/disposition-registration/joined-fe31/independent-joined-review.md).
- [DisplayState joined wrapper receipt](/srv/swarm/evidence/inanna/g3-display-state-20261028/joined-34b0/README.md) and [independent acceptance](/srv/swarm/evidence/inanna/g3-display-state-20261028/review/04-joined-34b0-acceptance.md).
- [HOST custody candidate acceptance](/srv/swarm/evidence/inanna/g3-host-input-custody-20261028/review/FINAL-47881e63.md).
- [HOST joined acceptance](/srv/swarm/evidence/inanna/g3-host-input-custody-20261028/joined-c713/independent-joined-review.md).
- [Source-action joined acceptance](/srv/swarm/evidence/inanna/g3-source-action-20261028/joined-405428318c/independent-joined-review.md).
- [OwnedCheckout joined acceptance](/srv/swarm/evidence/inanna/g3-owned-checkout-20261028/joined-8122ecd0aa/independent-acceptance.md) and [source composition](/srv/swarm/evidence/inanna/g3-owned-checkout-20261028/joined/independent-composition-review-8122.md).
- [Actor registry candidate acceptance](/srv/swarm/evidence/inanna/g3-actor-registry-owner-20261028/review/final-independent-review.md) and [joined source composition](/srv/swarm/evidence/inanna/g3-actor-registry-owner-20261028/joined/independent-source-composition.json).
- [Supplemental join record](reviews/astra/supplemental-review-join.md).
- [Daemon/host campaign](/srv/swarm/evidence/inanna/g3-joined-boundaries-20261027/checks.json).
- [Compiler/actor campaign](/srv/swarm/evidence/inanna/g3-joined-foundations-20261027/checks.json).
- [Custody/rooted acceptance index](/srv/swarm/evidence/inanna/g3-joined-custody-rooted-20261028/joined-acceptance-index.json),
  [initial commands](/srv/swarm/evidence/inanna/g3-joined-custody-rooted-20261028/checks.json) and
  [corrected runner/rooted commands](/srv/swarm/evidence/inanna/g3-joined-custody-rooted-20261028/resume-checks.json).

New cleanup evidence is in [the joined cleanup index](/srv/swarm/evidence/inanna/g3-cleanup-20261028/joined/acceptance-index.json)
and [additional acceptance index](/srv/swarm/evidence/inanna/g3-cleanup-20261028/joined/additional-acceptance-index.json).
Five phase direct-consumer cases pass in [their separate record](/srv/swarm/evidence/inanna/g3-phase-joined-20261028/direct-consumers-acceptance.json); these do not close the mixed-Bash failure.
Two initial cleanup invocations selected zero tests because their full module names
were wrong; those failures are retained and excluded from passing counts.
The `f976c97342` [joined acceptance index](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/retry/acceptance-index.json)
retains all four commands, twelve native case reports, their executable hashes,
and the Haskell artifact hash observed during execution on the frozen source.
Every native case reports confirmed compiler and process cleanup. Bounded physical
timing records remain truncated; this is behavioral acceptance, not complete
performance evidence. The Haskell leaf took 232.75 seconds.

Runtime candidate `9a7b176e50681de40e4948cc50c2a0fb0228bc01` joined at
`a284009b42b6e16dc29ccec24ca532ed2636b862`; Bash fixture candidate
`1f1d6b799778c8aa99606faae90a119b3fcac2fa` joined at
`321da96abc6e726cfd39dd3ef096690c04c47554`. The initial joined actor build
exposed an unmigrated checkpoint fixture API and executed zero cases. Commits
`756bfd264702f35ae223459ef723058305c64fb8` and `f976c97342` migrate that fixture
through its actual runtime capture owner and preserve all original assertions.
The [independent cumulative review](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/runtime-cumulative-5a-review.md)
records both the repair and the missed consumer; the original failed build remains
in the evidence directory.

Abort candidate `78108959b634f7196e771d1327a7968e1e503e81` joins at `da3cd19cff`.
Its authentic baseline parks two frames, gives each a runtime-issued lexical
lease, and makes each frame its lease's sole owner. Aborting one frame previously
left that scope live after the frame and lease were gone. The repaired owner runs
the existing custody reaper after reconciliation, preserving typed missing/double
abort refusal and the sibling's frame/scope. The test inspects raw state before
any observer checkout; it does not call a getter that performs cleanup.
[Independent boundary review](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/prompt-reap/independent-boundary-review.md),
[worker baseline/fix evidence](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/prompt-reap/artifacts-and-results.json)
and [joined two-case acceptance](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/prompt-reap/joined/acceptance-index.json)
retain exact artifacts and commands. Both joined cases report confirmed compiler
and process cleanup. The actor case's observer checkouts establish narrow hole
abort, not autonomous full-cell resource cleanup. This repair covers ordinary/error
return from abort, not observer unwind, reentry or transitive fixed-point draining.
The phase [merge review](/srv/swarm/evidence/inanna/g3-phase-joined-20261028/merge-review.md),
`build.log` and `sourceboot.log` retain exact join evidence. The initial failed assertion compared full `pprOriginalBindings` availability with
optimized Core demand. The test now compares independently traced finalized Core
reachability with `preparedTargetReferences` from the actual completed World stage
and authored root, retaining exact equality plus separate custody and Original
reference checks. [Repair review](/srv/swarm/evidence/inanna/g3-phase-joined-20261028/literal-bash-selected-native-oracle-review.md)
and [two passing reruns](/srv/swarm/evidence/inanna/g3-phase-joined-20261028/selected-oracle-acceptance.json)
retain the construction and its limits. This observes selected prepared dependencies,
not final emitted package certification; the original failure remains recorded.

The genuine boot-refusal case uses the real deployment/profile/worker and proves
pre-runGhc refusal, no Ready endpoint/workload, and receipted worker/socket/source
settlement. It does not prove fresh GHC package validation or rooted periodic
replacement under cleanup obstruction.

## Remaining core acceptance

On one final source SHA, run actual startup/refresh, multi-cell/file effects,
helpers/typed requests and finish, bounded source reload/equal-surface ReplaceSpec
plus refusals, cancellation with no trailing/after_tool and next-cell progress,
zero-hole loss/late enrollment, pending HOST closure, post-publication loss,
callback-after-failed-suffix, exact parked refusal and explicit native restart
without uncertain replay. Inspect cleanup before observer getters or unrelated
checkouts can mask it. Then use actual local source-only CLI and bounded live
Persona coding with DeepSeek Flash/high, durable memory and strict same-run reopen,
plus scoped adversarial joined review. Portable frozen bundles and the complete
historical G3 matrix are not prerequisites. Source-only deletion does not establish
a fix for the retained compiler or stack failures.

Retain the old diagnostic scan and unjoined inventory/phase obligations in the
[prior checkpoint](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/plan-pair-review/core-scope-before/g3-plan/wave-1-checkpoint.md).
Deferral does not weaken applicable authority/refusal contracts. A reachable core
defect can reopen its smallest owning repair; broader cleanup, inventory and
performance programs are not active dispatch.
