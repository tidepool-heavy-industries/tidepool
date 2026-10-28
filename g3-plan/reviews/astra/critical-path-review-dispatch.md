# Critical-path review dispatch to Argon

Review immutable commits and their actual production consumers. The workers may
have newer unreviewed diffs. The [delivery adjudication](overnight-delivery-adjudication.md)
records scope and corrections; this file identifies the current frontier.

## Joined checkpoints and current acceptance

Current integration: `11b92b86a9b7fae5e91f4f34e76e3c0b0d407d67`.
The owning compiler/actor/host targets compiled at `e4104e7a1a`; its 17 native
tests and three workflow test targets passed. The newer runtime/rooted-service
combined campaign passed on the current exact integration commit: six runtime
custody controls and two genuine rooted-service controls. The first activation
invocation used the wrong direct runner mode and failed setup; its corrected
owned-resident invocation passed without a source/assertion change. Both receipts
are retained.

| Parcel | Accepted candidate | Joined commits | Current evidence |
|---|---|---|---|
| Seven supplemental parcels | See [supplemental record](supplemental-review-join.md) | Through `f7842fb2ec` | 246 tests across two checkpoints plus eight corpus programs; scoped acceptance complete |
| Daemon rotation | `84ca6d1451ed4ddde2d4c8bb52f861446f22e228` | `b603c64f46..8cfc150edd` | Nine joined controls pass; see genuine rooted acceptance below |
| Host typed errors | `7fb6c04e04aa1c2754298231218e9911b9d3e305` | `06f12ed8eb..efabc9c387` | 14 joined controls and host compile pass |
| Compiler input basis/module gate | `bca506927f59a6b612f900be9b56f94c70ad7805` | `9171391114..3fd5603260` | Seven joined compiler controls and independent joined source review pass at e410 |
| Actor terminal/workspace custody | `3b55f68fa81bd450f5c46a3166a2a7473d3d1d75` | `c7ec4af0d9..b40d9a9fd5` | Seven joined terminal controls, three status controls, owning compile and independent joined review pass at e410 |
| Genuine rooted service acceptance | `e50b84c062b38035f7c17155ac03cd73595bc5e6` | Fast-forward to exact candidate | Positive lifecycle and real-worker boot-refusal controls pass 2/2; independent review accepts |
| Runtime custody drop ordering | `e90226dd581e28c8ada21e1759303361e92e6f6d` | `8c27aa75de`, `11b92b86a9` | Six joined controls pass; three worker old-order mutants fail the intended assertions |

`41afb02999` adapts the newly joined actor cohort to S01's `RuntimeInputs` record.
The full 27-package generator check passes with no generated BUCK change. The
initial check invocation omitted required package arguments and exited 2 without
checking anything; its log is retained separately.

The daemon/host joined campaign ran at exact `efabc9c38778b785dba1b72956452e6252c822e7`:
23 tests passed, all six commands exited zero. Commands, reports, hashes and
joined-source reviews are in `/srv/swarm/evidence/inanna/g3-joined-boundaries-20261027/`.
No earlier worker count is substituted for the new integrated revision.
The e410 campaign and ten copied counted actor reports are retained in
`/srv/swarm/evidence/inanna/g3-joined-foundations-20261027/`. The current campaign
is in `/srv/swarm/evidence/inanna/g3-joined-custody-rooted-20261028/`.

The diagnostic contract scan at e410 reads 991 files with no missing inputs:
G3-C01 has 84 matches, G3-C04 has 17, and C02/C03 have zero. The checker exits 1.
These are outstanding bounded deletion obligations, not semantic test counts.

## 1. Checkpoint independence across actual parent retirement

Checkout: `/srv/swarm/checkouts/tidepool-g3-w2-child-transport-20261027`.
Cumulative base: `c9589cffe3fc0c94f49e79174410a79ed0bb2f65`.
Latest reviewed candidate: `d43c9c04d714562b303d7550624c4f5a78181bca`.
[Exact review](/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/checkpoint-epoch-fixture-review-d43.md).

The atomic late-registration cutoff and A/B lifetime separation are accepted
component contracts. The actual delayed-child history demonstrated that B still
depended on retired P before C could be minted. The capture-owner repair issues
independent snapshot ownership and retains authenticated external prerequisites.
The independent-source observation and complete external-DAG issuance guards are
repaired. The adjacent unleased notebook adoption now validates saved epoch and
provenance before removing its old record. Eight native controls pass, including
actual private WorldBorrowHit and standalone no-library capture.

Actual delayed-actor acceptance is still pending. The prior fixture admitted two
cells on one launcher and then changed that launcher's public World while both
waited. Independent launchers plus a third same-machine responsiveness probe now
separate those histories. Diagnostic `30f10c27e3` identifies the actual failed
comparison: only BindingScopeWitness.dependency_revision changes (3030 to 3032);
library, generation, local frame, compiler_inputs and public epoch stay equal.
The binding owner explicitly distinguishes its cache witness from semantic
admission. The exact issued/current scoped snapshots are being compared before
repair. Preserve visible-name/frame checks and prospective-publication semantics;
a bare BindingScopeSnapshot does not describe every visible-name mutation. Both
caller commits and both child readers remain required; no actor pass is claimed.
The capture writer owns this parcel; machine residency remains separate.

## 2. Dedicated-session residency and active compiler work

Reference actor/runtime source for current design: `efabc9c387` (before the actor
terminal join). [Design and source-work appendix](/srv/swarm/evidence/inanna/g3-foundations-20261027/checkpoint-teardown-design-adjudication.md).
[Adjacent-claim adjudication](/srv/swarm/evidence/inanna/g3-foundations-20261027/checkpoint-teardown-adjacent-source-audit.md).

The proposed zero/removal proof remains open without residency on actual admitted
off-checkout compiler work. Carry the existing counted owner from native capture
through runtime transaction settlement and ticket close, including uncertainty.
Do not mint it from portable source metadata. Runtime/actor interfaces and real
consumer wiring must be one coherent reviewed migration before removing the old
retention predicate. Scope/placement failures retain their original owning pin.

Several supplied adjacent claims do not match this source: there is no
`SessionRegistry::acquire_session_residency`; `record_startup_cleanup` retains
ActorCleanup(Unconfirmed); named ReplacementCustody helpers are absent. Require
exact source before adding speculative repairs. Retained predecessor pin ordering,
synchronous teardown registration, and field release ordering remain required.
The narrowly independent drop-order parcel is now joined. Its guarantee concerns
whole-wrapper abandonment; consuming partial moves remain protected by the
existing exclusive checkout. It neither adds residency nor changes teardown.

Focused open proof: a caller may have obtained a registry entry/checkout waiter
before removal. Trace its actual terminal/epoch refusal after removal, and show
that failed off-checkout compiler settlement publishes its retained obligation
before its final counted pin drops. Do not cite a proposed API as existing code.

## 3. Compiler sealing and final target/certification migration

The input-basis/module-gate candidate is joined above. Two independent traces
and actual fallback controls reject the alleged prior-enriched fallback failure:
`validatePriorModule` does not exist at bca, World preparation has no reusable
worklist, and exposed ordinary worklists have no prior enrichment.

The [next sealed parcel](/srv/swarm/evidence/inanna/g3-foundations-20261027/inventory/next-sealed-parcel.md)
is active from exact e410 in the existing inventory checkout on
`g3/sealed-inventory-20261027`. The writer owns concrete backing, the actual final
target consumer and certification standing deletion; certification still rebuilds
standing and therefore belongs in the atomic migration. The first compiling
interface is an intermediate review checkpoint, not parent acceptance. The
GhcPipeline phase/HPT and ExactHydration writer remains separate.

The revised first interface compiles and two real consumers pass. It distinguishes
required target entries from optional generated helpers, preserves package-row
order, and checks actual duplicate backing seals. Broad certification migration
is held while the candidate issuer is traced: ModuleCandidate raw globals plus
product seals are not yet proven to supply exact historical native edge owners.
Reclassification through the current selected binder map is not an accepted
substitute for that evidence. The existing Rust record and deployment custody
already carry the native census under the Census role (32 MiB bound). A separate
paired manifest producer/consumer parcel now forks from compiled intermediate
`761b852c82`; it will carry that exact descriptor in FreshFiles and continued
custody, with a matched manifest version change. The inventory owner retains
opaque census admission and exact OriginalBinding resolution responsibilities.

## 4. World phase and selected completion

Checkout: `/srv/swarm/checkouts/tidepool-g3-w1-bash-20261026`.
Accepted bounded World candidate: `e7456867519b8b8a1bb038f2518e7408b5c7d5f8`.
[Bounded acceptance](/srv/swarm/evidence/inanna/g3-wave2-20261027/phase-environment/world-completion-fresh-review-round7-acceptance.md).

Three World controls pass (19 internal mixed cases), plus 14 phase-consumer
controls. Broader after-load source review and Available/stale-knot sensitivity
remain distinct obligations. Selected-handle completion at
`a61c5ba48fb2d3498124f38bbc575a592f47808c` is independently accepted with six real
controls. The earlier alias finding was a source-contract adjacency, not a
demonstrated failing history; its first canonical reuse control also passed.

The next bounded parcel stores the actual opaque selected handle on
PrefixHomeInterfaces instead of separate home/closure fields. At `25f3c2fb2e`, a
real CarriedType history observes absent incoming ordinary homes and resolves
LibG142.retainedMemo's INLINE body through the selected CarriedFreshSource
constructor with an Int field. Candidate `838d9d180c` wires the completed-prefix
ordinary roster through the existing phase issuer and passes that actual Available
selection plus refusal of a separately compiled Bool-field dependency (1/1).
Independent scoped source review accepts. Exact candidate execution passes 20
registered controls: one Available history, 14 SOURCE/Session controls, and five
World controls. Mutation sensitivity remains separate and is running.

Preserve actual prefix/import/operand/target handles through completion; incoming
new aliases authenticate against their actual issuer, not the older handle's
alias set. Do not delete `sameWorldCellHome` globally: it still has phase/candidate
consumers. Investigate deferred canonical homes against the admitted source-order
roster without giving arbitrary present HPT entries authority or widening Make's
load graph.

## 5. Genuine rooted daemon acceptance

The immutable `compiler_service_deployment` producer and owned lifecycle target
exist and have now been exercised with their genuine worker. The positive fixture
previously stopped its own service while the workload was running; that conflicts
with the owner's fail-closed supervision contract. The revised fixture preserves
isolation/artifact checks and tests stale genuine endpoint refusal after confirmed
retirement. Production supervision is unchanged.

The negative uses the unchanged genuine deployment with an outside-profile libdir.
It proves acquisition, the actual Haskell worker's pre-runGhc boot refusal, no Ready
endpoint/workload, and receipted worker/socket/source settlement. It does not claim
fresh GHC package validation completed on that refusal. Worker replacement with
locally recomputed digests would not establish this contract. Real rooted periodic
rotation and replacement/obstruction controls remain separately unqualified.
[Exact evidence](/srv/swarm/evidence/inanna/g3-buttressing-20261027/rooted-boot/handoff.md).

## Four-question acceptance record

1. New owner types must reach their real production consumers and delete the
   competing decision route; a compiled foundation does not close its parent task.
2. Remaining deletion obligations include compiler standing maps and the old
   cell lifecycle/cleanup routes. The checker is diagnostic until all required
   inputs and semantic migrations are joined.
3. Every checkpoint records source/artifact hashes, commands, nonzero executed
   counts, refusal/partial-effect controls and independent review. Joined tests
   must cover interactions with S01/S04 and the current compiler worker.
4. No complete fast-matrix, frozen bundle or hosted Persona acceptance follows
   from these component joins. Source/fixture/provider failures keep separate
   evidence; no assertions or cleanup gates are weakened for green counts.
