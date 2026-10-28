# G3 integration checkpoint and dispatch ledger

Foundations and owner migrations are underway. The complete compiler/runtime
matrices, final deletion gate and frozen hosted qualification have not passed.
This file owns live acceptance status; detailed reviewer exchanges remain in the
[critical-path dispatch](reviews/astra/critical-path-review-dispatch.md).
Earlier checkpoints and superseded handoffs remain in Git and retained evidence.

## Exact source and joined acceptance

Integration branch: `integration/g2-domain-runtime-20261023` in
`/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
Latest tested joined source: `6f2d3cefb2cd800334221b5dd79d9bdf7a2aee6b`.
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

Counts belong to those exact checkpoints, not a single accumulated release run.
The last campaign retains one failed activation setup invocation using direct
compiler mode; the same case passes with its required owned-resident mode.
No source or assertion was changed for that correction. Three old-order mutants
in the custody worker fail their intended assertions. The drop-order guarantee
covers complete-wrapper abandonment; consuming partial moves retain the existing
exclusive-checkout boundary. It does not implement session residency or removal.

Exact commands, exit codes, reports, executable hashes and copied evidence:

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
| Compiler inventory 1.1/1.2 | Input basis/module eligibility is joined; TPMCAN12, strict candidate census and mandatory prior backing/DATA-native split compile at `4f594d6ec9`; six focused cases pass in the worker | The conditional Source-to-World proof gap remains held: ordinary histories are refused by earlier candidate gates, while exhaustive reachability is unproved. No protocol extension or cumulative join yet; fresh unversioned World groups remain valid |
| World/phase environment 1.3 | Candidate `788d40225f` is joined at `ad3b241213`; independent cumulative and conflict reviews accepted source; five targets compile | Mixed-Bash selected-versus-available oracle is repaired and passes; direct consumers pass. Check complete W1-20 fixture premises; unlisted-reuse mutation sensitivity and Make failure transport remain unqualified |
| Runtime child/checkpoint custody | Binding-owner and HOST transport checkpoint `b40945048b` compiles; seven binding-owner cases and one runtime counter-boundary case pass at that exact tip, with earlier actual runtime/actor HOST consumers passing at `ff2cae304f` | Captured World admission-pair production `0c4543605c` is reviewed and compiled, joined into the worker at `5a3fe521a7`; actual delayed-child actor execution and new admission controls remain pending. No cumulative integration join yet |
| Cleanup-only authority, drop cleanup and dedicated-session teardown | Native drop ordering is joined; broader residency/removal design has source review | Carry counted residency through actual off-checkout compiler work, A/B/C custody and actor placement; prove settlement-before-final-drop and registry removal/waiter exclusion through real histories |

The runtime binding owner checkpoint `db29c52bc` factors a private infallible
post-mutation snapshot builder behind validated bind/retire operations. HOST
transport at `ff2cae304f` carries its actual proof and preflights both public and
binding counters before mutation; `b40945048b` replaces the rollback tuple with a
named affine receipt. The counter fixture sets only an unissued scope's budget;
normal production issuers create its authority. MAX-1 refuses before installation,
MAX-2 executes installation and rollback, and MAX-3 executes successful mount and
normal retirement while preserving native custody. It does not force the separate
immediate postmount failure branch. See [worker evidence and limits](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/host-checkpoint-b409.md).

The three World admission gates now carry the captured association's exact key
and binding proof through reservation, begin and Ready/HostCarrier checks in the
compiled candidate `0c4543605c`. Strict compiler-cache equality and the Active
installed-predecessor route remain distinct. [Independent first-interface review](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/world-admission-pair/first-review.md)
accepts the source boundary; real unrelated-positive/relevant-negative controls
and delayed-child execution still own behavioral acceptance.

The W1-20 test-only candidate `6b67cc7f40` adds the missing fresh QQ/Command plus
source-less selected Text premise. Its first execution failed a new provider-edge
assertion after compiler completion. The issuer partitions selected physical
module edges into `SourceSelectedOriginals` evidence and excludes their owners
from `worldCellExactImports`; the test must respect those receipt domains.
The failure is retained while the exact output is traced, and the candidate is
not joined or accepted as passing.

The off-checkout residency review additionally requires overlap from each
checkout-issued carrier into the compiler ticket through both settlement stages.
Existing uncertain source-custody vectors need an owning count in the final
post-zero drain proof; carrier pins alone do not qualify session removal. See
[residency adjudication](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/residency-settlement-adjudication.md).

Workers retain separate checkouts and mechanism ownership. The compiler inventory
writer does not edit phase/HPT functions or ExactHydration; the phase writer owns
those functions. Active runtime capture and actor cleanup interfaces must join
before dependent residency transport forks. Read the [shared foundations](shared-foundations.md)
and [frontier reservations](frontier-dispatch.md) with the current dispatch,
not superseded paused headers in the design archive.

The checkpoint actor diagnostic isolates a dependency revision change while all
other recorded base fields remain equal. The binding owner documents that a
changed cache witness requires semantic recomputation, not automatic stale
admission. A complete repair must preserve inherited/local-frame and visible-name
changes, exact scoped observation edges, prospective publication, and strict
compile-cache matching. The failing history and temporary diagnostic revisions
remain evidence; neither a successful side effect nor eight native passes counts
as an accepted actor completion.

The compiler candidate adapter currently reconstructs native edge owners from
selected bindings. Its actual candidate issuer evidence is under investigation;
passing the first target consumer does not establish sealed inventory acceptance.
The ordered package view must also reach its real downstream consumers before
the old scans disappear.

## Deletions and verification still required

The diagnostic contract scan at `c2e2ae56ba` read 996 files with no missing inputs
([report](/srv/swarm/evidence/inanna/g3-phase-joined-20261028/contracts.json)):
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
   parcels address selected phase-home transport, sealed inventory and independent
   checkpoint lifetimes; their full joined workflows are not accepted yet.
2. **Which competing decision routes disappeared?** Exact Rust Source selectors,
   duplicate terminal lookup, typed-error downcast/control-flow detours and bounded
   tuple/parallel-map routes have been removed in accepted parcels. Compiler standing
   maps and legacy cleanup/return routes still produce C01/C04 matches above.
3. **What discriminating evidence supports the distinctions?** Exact joined command
   records above, stale/foreign refusal pairs, actual rooted boot receipts, three
   old-order mutants, and the phase worker's genuine separately compiled conflicting
   dependency. Worker evidence is identified separately from joined execution.
4. **What remains runtime-checked or unproven?** Authority/epoch/hash/allocation checks
   remain necessary. Delayed actor completion, off-checkout residency/removal,
   complete migration deletion, whole fast matrices and frozen hosted qualification
   remain open. Tests keep their original semantic obligations and cleanup evidence.
