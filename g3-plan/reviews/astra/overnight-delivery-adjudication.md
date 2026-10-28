# Delivery sequence and Argon investigation handover

Integration checkpoint: `efabc9c38778b785dba1b72956452e6252c822e7`.
This supersedes stale candidate states in the proposed overnight sequence;
the existing task contracts and semantic acceptance gates remain in force.
The [current dispatch](critical-path-review-dispatch.md) owns newer candidate,
join and execution status; this note preserves the decisions at its stated base.

## Where delivery stands

- All seven supplemental parcels are joined and scoped acceptance is complete.
  The two joined batches passed 246 tests plus eight corpus programs, with exact
  checkpoint separation in [the supplemental record](supplemental-review-join.md).
- Daemon rotation `84ca6d1451` and host typed errors `7fb6c04e04` passed fresh
  adversarial review and are now joined as `b603c64f46..efabc9c387`. Joined
  execution is running; candidate evidence is not relabeled as joined evidence.
- Compiler input-basis/module eligibility `bca506927f` has seven passing focused
  cases and fresh review. Two independent traces reject the claimed fallback
  defect; the real fallback and World controls passed again unchanged. Full
  sealed-inventory/target/certification migration
  is still ahead; this foundation does not close Tasks 1.1/1.2.
- Checkpoint capture/disposal `b5b48d1843` has 3 runtime and 20 actor component
  controls passing. The duplicated cancellation block is already deleted.
  Three additional controls passed. The real runtime Haskell delayed-child history
  now passes at `9b997b20c7` after fixing the namespace-sensitive oracle and dropping
  actual retained fixture custody. Two actor histories and the foreign-source
  refusal are running against the genuine source-capsule fixture at `7e01b7592c`.
  The first real actor history now passes source setup but fails child startup:
  `source lexical lease belongs to a stale issuing epoch`. The runtime history
  keeps the captured public parent alive; the actor history retires that parent.
  Capture independence across this actual retirement remains unproved.
- World phase `136226e4d679d07480d549902204ef49dd9333c9` fixes the demonstrated
  Aeson observation mismatch, but the complete three-leaf run passed only 1/3.
  Core frontend replay, carried-type physical proof association, and loss of a
  typed World failure through Make are open. The after-load owner consolidation
  remains a separate unfinished slice.
- Actor workspace custody `faa21a5e9d` passed seven controls. Follow-up `3b55f68fa8`
  replaces the copied terminal notification with the exact retained-exit handle,
  preserving notification readiness and the actual workspace ownership boundary.
- Dedicated-session residency/teardown remains design work, separate from the
  checkpoint capability repair. Full owner deletions, fast matrices and frozen
  hosted qualification have not passed.

A direct source diagnostic at `efabc9c387` reports 102 G3-C01 matches and 17
G3-C04 matches, with zero G3-C03 matches. The inventory modules required by C02
are still on the accepted unjoined branch, so the checker exits 2 for missing
inputs. These are migration references, not 119 confirmed defects or a declared
snapshot acceptance run. The retained report is
`/srv/swarm/evidence/inanna/g3-joined-boundaries-20261027/contract-baseline.json`.

## Corrections to Argon's proposed actions

1. **Workspace transfer commits before actor handoff.** Root and the independent
   reviewer traced `ActorWorkspaceCustody::transfer_to` in host `actor_host.rs`
   through `BindingTable::transfer` in worktree `binding.rs:353–391`: successful
   transfer durably changes A to Released and B to Active, updates the lease
   generation, and returns B's custody. The later actor oneshot commits different
   handler/source custody. Delaying B's observer until that send would leave an
   already committed B binding without its terminal observer. The earlier empty-
   terminal test expectation was incorrect for this history. The accepted control
   observes B Failed and no A terminal. This does not activate B's code early.
   [Independent source adjudication](/srv/swarm/evidence/inanna/g3-foundations-20261027/actor-terminal/fresh-review-ownership-adjudication.md).
2. **Inventory fallback refusal is not demonstrated at the cited candidate.**
   `validatePriorModule` does not exist at `bca506927f`. The returned/adoptable
   worklist has `sourceInputs = Nothing`; the World worklist is private, and
   `CompilerRequest.withPreparationInputs` explicitly does not reuse it. Thus the
   enriched-prior/fallback combination is not an established production route.
   Run the actual generation-change fallback and World source-only controls;
   do not change an input or claim a defect based on the nonexistent validator.
   [Exact trace](/srv/swarm/evidence/inanna/g3-foundations-20261027/inventory/fallback-trace-bca.md).
3. **World structural sign-off is not behavioral acceptance.** `24c8b62f7e`
   failed its mixed-input gate; `136226e4` repairs that cause but exposes further
   real consumer failures. No gate may be skipped to enact the proposed merge.
   [Current independent findings](/srv/swarm/evidence/inanna/g3-wave2-20261027/phase-environment/world-completion-fresh-review-round3.md).
4. **The final custody-zero claim must be bounded.** Lease-last ordering and a
   post-zero second drain address machine-affine counted owners. Portable
   `ResidentParcel` provenance and cloned `RuntimeOriginalSource` can legitimately
   outlive them and enqueue later source-release notifications. They cannot mint
   new machine custody without another exclusive checkout. Do not strengthen this
   into a false claim that all source references are gone or that the queue can
   never receive another event; do not put residency in persistent metadata.

## Focused Argon swarm requests

Keep these read-only against recorded commits and write findings/evidence outside
the active implementation files. Give each reviewer one primary question plus
the adjacent failure/refusal check. No additional cosmetic refactor frontier is
needed until these foundations join.

**Highest priority, newer than the original five requests below:** investigate
the checkpoint parent-retirement failure at `7e01b7592c92c3c9947f50b498b90b3cef28faa6`
in `tidepool-g3-w2-child-transport-20261027`. Evidence:
`/srv/swarm/evidence/inanna/g3-foundations-20261027/cleanup/checkpoint-actor-owned-boot.log`.
Trace exact parent/A/B/C source admission and lexical prerequisite ownership,
actor retirement, and the first stale-epoch check. Compare the passing runtime
Haskell history's retained public parent with actual actor shutdown. Establish
whether B is incorrectly dependent on the retired parent or failure occurs later
at C adoption; preserve stale/foreign-source refusals. The checkpoint writer owns
the repair. Do not add machine residency to a lexical lease or relax validation.

**Second priority:** the off-checkout source transaction carrier in request 3.
The review found `CompilerWorkTicket`, `RuntimeSourceCompilerTransaction`, and
`AdmittedInspectionWorld` source/target custody without a counted machine lease;
`with_compiler_world` moves them from checkout into detached blocking work.
Trace all actual machine-removal predicates before treating this inventory fact
as a demonstrated race. Require an exact admitted-work-to-uncertainty-settlement
owner if the proposed residency proof otherwise has a hole.

1. **Core replay owner:** at phase candidate `136226e4d679d07480d549902204ef49dd9333c9`
   in `tidepool-g3-w1-bash-20261026`, trace the reached-physical-child positive to
   `CandidateFrontendReplayRefused Tidepool.Effects.Core`. Identify which admission/
   scheduling decision sends a canonical reused module back through its frontend.
   Compare the corresponding source/Session/SOURCE contracts and the actual memo
   evidence. Do not bypass the guard or broaden candidate authority.
   New compiled repair `99cecdf4ab` defers actual no-code canonical inputs; the
   real CarriedType history then reaches a missing target because the World
   after-load transition still has Make's pruned graph. Review the current closed
   transition with the author instead of duplicating the already completed
   replay trace. Raw Make scheduling and completed semantic source graphs must
   remain distinct, each installed at its owning phase.
2. **Carried-type physical proof association:** same exact candidate, real
   committed `CarriedType` history at `Lib.G162`. Retain the exact compared owner,
   path, summary/hash and source provenance values at the refusal. Decide whether
   the observation is wrongly assembled or a legitimate prefix/virtual summary is
   being checked under the wrong contract. Separately confirm preservation of the
   typed failure through Make's existing failure join. The phase writer owns fixes.
3. **Residency/removal proof:** integration `54b813627e` runtime/actor source is
   unchanged by the two boundary joins. Independently audit explicit Drop/move/
   cancellation paths, counted-owner release ordering, and all possible zero-to-one
   issuers around the final exclusive drain. Include distinct-session replacement,
   a failed retained placement, and abnormal loss before `stopped`. Preserve the
   portable-source distinction above. The
   [design boundary](checkpoint-teardown-review-questions.md) and fresh adjudication
   in `/srv/swarm/evidence/inanna/g3-foundations-20261027/` own the proposed scope.
   In particular, trace `RuntimeSourceLeaseClaim::retain_unconfirmed` and source
   transaction settlement outside checkout: identify the real counted owner that
   survives until uncertainty is registered, or demonstrate missing transport.
   `uncertain_source_custody_count` is a proposed owner-derived observation, not
   an existing method on this revision and not proof against a late producer.
4. **Rooted daemon acceptance input:** optional, bounded investigation of the
   existing immutable ServicePackageSource/profile fixture needed to execute the
   actual rooted boot/replacement refusal, not only `fail_boot`'s production helper.
   Candidate `84ca6d1451` is joined at `8cfc150edd`. Return the exact declared target,
   genuine issuer and trigger, or a concrete missing fixture contract. Do not mint
   a test-only package authority or assemble the full hosted bundle prematurely.
5. **World completion handle:** the phase writer has identified unfinished
   transport from the actual selected hydrated phase handle to
   `retainWorldCellOriginal`. `WorldCellInputs` still carries accumulated immutable
   closure custody. Review a minimal issuer-to-completion boundary preserving the
   selected ModIface/ModDetails allocation, demanded target inputs versus passive
   boot-shadowed support, and immutable product custody. Do not reconstruct the
   selected home from spelling, matching hashes or a generic HPT lookup. Current
   after-load checkpoint is `a413b0ee75b3d98af99ad9b948e15d22b3498fc7`; this path is
   explicitly unfinished, not a new accepted foundation.

## Autonomous sequence and stopping conditions

1. Finish current joined boundary checks. Integrate each foundation once its
   scoped consumers pass and exact candidate review closes; do not wait for
   unrelated lanes. Preserve source, test artifacts and unresolved limits.
2. Fork owner migrations from those actual joined SHAs. Compiler sealing, target
   demand and certification must delete the competing classifier, even if this
   requires one atomic parcel. Runtime guard/registrations/drain use the real
   cleanup authority. Residency transport starts from its reviewed carrier and
   final-drain contract, preserving A/B/C lifetimes and uncertainty.
3. Run the complete deletion checks and compiler/runtime fast matrices at one
   joined revision. Generated histories must enter real issuers/consumers and
   detect their intended mutations; passing component totals are not substitutes.
4. Only then assemble/freeze the matched bundle and run the mandatory hosted
   roster, retaining per-cohort cleanup and provider evidence.

The principal uncertainty is semantic integration, not worker availability.
Current World failures and the unimplemented teardown path prevent a responsible
promise of hosted qualification overnight. Resource pressure, missing genuine
fixtures, provider failures and product failures must be distinguished. Continue
independent authorized work when one lane blocks; retain an exact handoff for an
external blocker. Native Codex goals remain disabled by repository policy.
