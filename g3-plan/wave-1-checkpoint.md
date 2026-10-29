# G3 integration checkpoint and dispatch ledger

Foundations and owner migrations are underway. The complete compiler/runtime
matrices, final deletion gate and frozen hosted qualification have not passed.
This file owns live acceptance status; detailed reviewer exchanges remain in the
[critical-path dispatch](reviews/astra/critical-path-review-dispatch.md).
Earlier checkpoints and superseded handoffs remain in Git and retained evidence.

## Exact source and joined acceptance

Integration branch: `integration/g2-domain-runtime-20261023` in
`/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
Latest tested joined source: `405428318c76042d9f1ba4a793fdc9d1e3f1f2b3`.
HOST custody and common source-action have independently accepted bounded joined
checks. Each row below retains its exact source and scope; these are not full matrices.
Bounded phase and cleanup joins pass the checks recorded below. Complete Task 1.3,
remaining owner migrations and release qualification remain open.
The original dispatch base `331c7ad23745662803a35000eacf1f0753d9cbdd` committed
the accepted plan and G2 pointers before worker creation; its production source
matched planning revision `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.
Implementation authorization remains in effect.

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

## Active owner migrations and join conditions

| Owner lane | Reviewed frontier | Remaining condition |
|---|---|---|
| Compiler inventory 1.1/1.2 | Sealed census and certification join at `4ef241d103`; four joined compiler cases pass | Target-demand candidate `2562391714` has bounded independent acceptance and local execution, but is unjoined. Preserve full versioned backing and legitimate same-source readmission; declaration roots, recovery filters and standing reconstruction remain open |
| World/phase environment 1.3 | Closed phase/provenance foundation and corrected W1-20 receipt fixture are joined; twenty internal mixed-input scenarios pass at `f976c97342` | Unlisted-reuse mutation sensitivity and typed Make failure transport remain unqualified. Repeated resident calls are not successor-publication replay; full Task 1.3 remains open |
| Runtime child/checkpoint custody | Cumulative candidate `9a7b176e50` is joined; actual delayed-child actor 2/2 and runtime admission/release 9/9 pass at `f976c97342` | Runtime foreign-observation-edge fallback with unchanged local frame and nonempty TYPE enrichment remain unqualified; dedicated-session teardown is separate |
| Cleanup-only authority, drop cleanup and dedicated-session teardown | Checkpoint/HOST cleanup, source-action owner, successor custody, superseded completion and C1 compiler-work residency are joined | OwnedCheckout `77e5067444` retains the source-clear foundation plus a repaired fixture and declared mode. Required component/consumer gates and supported publisher history pass; final default-selector receipt and joining remain pending. Stage claim, shutdown payload and placement retain the contracts below; renderer, source-action accounting and final removal remain separate |

The [current stage/shutdown review](reviews/astra/runtime-stage-shutdown-review-0a26.md)
records four Astra peer reviews and the coordinator's source checks. The
[bounded interface releases](reviews/astra/runtime-interface-review-96a53.md)
remain active: OwnedCheckout's initial actor cohort passed 28/29. Exact-base runs
in both compiler modes reproduce the remaining fixture's premature World/lease
release. The fixture now adopts only after selecting its final World; the actual
publisher loss history passes in owned-resident mode. A separate declared-mode
correction is source-clear and its default-selector gate is running. Notebook 5/5,
classification 2/2 and all five consumer compilations pass. Source-action and HOST
custody are joined and independently accepted above; the source-action candidate's
two baseline failures remain explicitly unqualified.
DisplayState is joined and accepted above. The source parcel preserves lazy
admission and settlement-before-close-sink; ledger, wake and removal remain separate.

The active owner replacement is actor registry consolidation: delete the
access wrappers' child maps and use the one actor registry through real provisioning,
teardown and reconstructed callbacks. This changes coordination visibility; it does
not qualify the existing source-uncertainty removal predicate.
Candidate production is independently source-clear; three new actual-owner
controls pass and their matched old-map probes fail at the intended assertions.
Required existing consumer/default, host and notebook gates are still running.
The next bounded runtime parcel reconciles all removed realm-frame metadata before
observer callbacks, preserving notify-before-drop order; it adds no placement policy.

The held stage consumer needs one externally retained full attempt, exact issued
terminal validation and cleanup authorization without admission/write self-cycles.
Private lexical source identity differs from the published World compiler basis.
Already-issued declaration settlement must survive the second checkout's cutoff,
and ordinary discard must preserve current-unit receipts and the actual terminal
cause without entering Committed/after_tool consumers.
The bounded shutdown consumer should use the existing behavior box's owned packet
and its actual pre-await/channel transfers; its surviving recipient and placement
outcome remain held. Nested replacement envelopes must normalize without recipient
cycles, and the recipient must retain debt across last run-owner loss. A typed
custody handle through the existing host error return is under review; moving debt
into a registry's last Arc does not establish survival. Deferral
cannot revoke a retained callback's source admission; placement eligibility must
also cover live native handles and run observers/destructors outside source locks.
These gates do not require completion of a generic cleanup framework. C1 and the
stale-destructor repair are already joined and accepted above. No plan percentage or historical scan count
is a release forecast, and no generic settlement callback or removal protocol
is released by the checkout foundation.

The runtime binding owner checkpoint `db29c52bc` factors a private infallible
post-mutation snapshot builder behind validated bind/retire operations. HOST
transport at `ff2cae304f` carries its actual proof and preflights both public and
binding counters before mutation; `b40945048b` replaces the rollback tuple with a
named affine receipt. The counter fixture sets only an unissued scope's budget;
normal production issuers create its authority. MAX-1 refuses before installation,
MAX-2 executes installation and rollback, and MAX-3 executes successful mount and
normal retirement while preserving native custody. It does not force the separate
immediate postmount failure branch. See [worker evidence and limits](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/host-checkpoint-b409.md).

The three World admission gates carry the captured association's exact key and
binding proof through reservation, begin and Ready/HostCarrier checks. Strict
compiler-cache equality and the Active installed-predecessor route remain
distinct. [Independent first-interface review](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/world-admission-pair/first-review.md)
and [test review](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/world-admission-pair/test-review.md)
are followed by the joined positive/refusal controls above. The own-edge negative
can change the local frame; it does not substitute for the still-missing foreign
edge history whose local frame and reachable-ID union remain unchanged.

The first W1-20 receipt fixture failed after compiler completion because it
queried selected physical module edges through `worldCellExactImports`. The
corrected joined fixture checks selected edges in `SourceSelectedOriginals`,
fresh edges in `preparedFreshDependencies`, and fresh-to-selected carried edges
in `worldCellExactImports`. Fixed source/proof expectations, unique endpoints,
TYPE/native evidence and complementary absence checks remain intact. See
[independent repair review](/srv/swarm/evidence/inanna/g3-phase-joined-20261028/w1-20-receipt-domain-repair-review.md)
and [detection-gap record](/srv/swarm/evidence/inanna/g3-phase-joined-20261028/w1-20-receipt-domain-correction.md).
The source-less Text control asserts no physical source receipt is fabricated.

The off-checkout residency review additionally requires overlap from each
checkout-issued carrier into the compiler ticket through both settlement stages.
Existing uncertain source-custody vectors need an owning count in the final
post-zero drain proof; carrier pins alone do not qualify session removal. See
[residency adjudication](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/residency-settlement-adjudication.md).

The [Task 2.3 frontier trace](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/task23-frontier-review.md)
confirms that an isolated new cell-terminal guard would duplicate ownership:
the shared Task 2.2 lifecycle, continuation token and ordinary abandonment
authority are still missing. Its bounded abort lead is now repaired as above.
Broader reentry retains operation-local owners across different calls. The
`classify_parked` observer ordering defect is now repaired and tested as recorded
above; a generic reap-on-unwind wrapper and autonomous whole-cell cleanup are not
qualified by that bounded repair.
The next central tranche must join the shared authority to a real task/drop
consumer, preserving existing checkpoint claims and terminal-operation receipts.

Workers retain separate checkouts and mechanism ownership. The compiler inventory
writer does not edit phase/HPT functions or ExactHydration; the phase writer owns
those functions. Active runtime capture and actor cleanup interfaces must join
before dependent residency transport forks. Read the [shared foundations](shared-foundations.md)
and [frontier reservations](frontier-dispatch.md) with the current dispatch,
alongside explicit current release gates in the owning tasks.

The delayed-child histories now reach actual actor completion after parent
retirement and token release. Their former dependency-revision refusal is repaired
through semantic binding proof revalidation; strict compiler cache matching remains.
Token root A's receipted disposal, capsule B's delayed-child lifetime and final
session removal remain separate. The first two are exercised here; the third is
not implied by them.

The sealed inventory is joined. Candidate DependencyKind::Original uses existing
TPEXACTSCOPE field6 CertifiedRecoveryProduct backing, not WorldOriginalReference.
The World entry guard enforces the disjoint candidate lane before compiler entry;
strict missing-group refusal remains. Target demand/package attachment must still
consume one issued selection before competing scans are deleted. Allocation
identity alone cannot reject legitimate independent admission of the same products.

Latest evidence: [inventory four-case join](/srv/swarm/evidence/inanna/g3-foundations-20261027/inventory/join-7b60737049/acceptance.json)
and [combined six-case join](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/join-35079040/acceptance.json).
The latter retains commands, counts, reports, stream checksums and executable
hashes. Incomplete diagnostics remain explicitly recorded; these are behavioral
checks, not complete timing or release qualification.

## Deletions and verification still required

The diagnostic contract scan at `321da96abc6e726cfd39dd3ef096690c04c47554`
read 999 files with no missing inputs
([report](/srv/swarm/evidence/inanna/g3-runtime-phase-joined-20261028/contracts.json)):
**G3-C01 = 84, G3-C04 = 17, G3-C02 = 0, G3-C03 = 0; exit 1.**
These are remaining bounded source matches, not test counts or a passing final gate.
The concrete inventory and lifecycle migrations own their removal. Do not weaken
the manifest or preserve obsolete routes behind adapters/test-only helpers.

After the reviewed foundations and owner migrations join:

1. Run the declared 3.4 contract/deletion gate and workflow tests on the same source.
2. Run complete 3.1/3.1.1 compiler histories and 3.2/3.2.1 lifecycle histories,
   including independent oracles, mutation sensitivity and real production paths.
   Run affected fixture/corpus checks for translation or serialization changes.
3. Only then assemble and freeze the matched native bundle and execute 3.3 hosted
   Persona/provider qualification against that exact descriptor.

Component counts and source-review acceptance do not replace those gates. Full
qualification is not scheduled from the number of remaining known bugs; native
ownership, phase interactions, deletion completeness and provider transport still
carry independent uncertainty.

## Four-question acceptance record

1. **Which failure categories are prevented or detected?** Joined parcels preserve
   exact input provenance, typed causes, terminal/workspace ownership, real service
   boot/refusal evidence and release-before-final-notification ordering. The active
   phase/runtime joins additionally transport selected phase homes and captured
   binding proofs, distinguish unrelated revision changes from relevant mutations,
   and preserve independent checkpoint token/capsule lifetimes through actual
   delayed-child completion. Abort additionally runs the existing custody drain
   after frame-owner release, before ordinary/error return. The sealed inventory
   foundation is joined; downstream owner migration and full cleanup remain unfinished.
2. **Which competing decision routes disappeared?** Exact Rust Source selectors,
   duplicate terminal lookup, typed-error downcast/control-flow detours and bounded
   tuple/parallel-map routes have been removed in accepted parcels. Compiler standing
   maps and legacy cleanup/return routes still produce C01/C04 matches above.
3. **What discriminating evidence supports the distinctions?** Exact joined command
   records above, stale/foreign refusal pairs, actual rooted boot receipts, three
   old-order mutants, and the phase worker's genuine separately compiled conflicting
   dependency. The latest frozen source executes twelve native cases and one
   mixed-Bash leaf with twenty internal scenarios; the later abort checkpoint
   passes two joined cases after a genuine baseline failure. Worker evidence remains
   identified separately from joined execution.
4. **What remains runtime-checked or unproven?** Authority/epoch/hash/allocation checks
   remain necessary. Foreign-edge fallback, nonempty TYPE enrichment, unlisted-home
   mutation sensitivity, typed Make failure transport, off-checkout residency/removal,
   complete migration deletion, whole fast matrices and frozen hosted qualification
   remain open. Tests keep their semantic obligations and cleanup evidence.
