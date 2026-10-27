# Wave 1 dispatch and first interface checkpoint

The coordinator explicitly lifted the implementation pause. This ledger owns
live execution status; the accepted design/review snapshot remains intact.
This checkpoint is an early interface handover, not acceptance of either full
owner refactor or the fast matrices. Hosted qualification has not started.
The joined production/tooling checkpoint is
`8df94d27a25217736dc856680a4ee4f31fe54a69`; the subsequent documentation commit
records this ledger and the backing-contract discussion.

The bounded repair pass responds to
[Argon's review](reviews/argon/wave-1-checkpoint-review.md) of documentation
checkpoint `0c7801373a`. The Rust, runtime, Bash and checker owners have resumed
in their existing isolated checkouts. Two independent reviewers inspect the
historical-query contract and reentry transition. The
[response](reviews/astra/wave-1-repair-response.md) records accepted findings and
the remaining refusal distinction. These repairs do not dispatch later owner
migrations or establish matrix/hosted acceptance.

## Base, integration and isolated lanes

Branch: `integration/g2-domain-runtime-20261023` in
`/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
Before creating worker checkouts, commit
`331c7ad23745662803a35000eacf1f0753d9cbdd` recorded exactly the accepted 45-file
`g3-plan/` tree and both G2 plan pointers. This is every lane's dispatch base.
Production at dispatch matches `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.

Seven isolated Sol-high lanes started. The coordinator retains epic ownership,
direct interface/consumer review and integration. Finished oracle workers also
independently reviewed the runtime and Rust first-interface candidates.
No Wave-2 implementation worker has started.

| Lane | Worker branch | Reviewable candidate | Current boundary |
|---|---|---|---|
| Compiler 1.1 + atomic 1.2 admission slice | `g3/w1-compiler-20261026` | `c40c72f567826700ca7292b0493ebc07d3db3db4` | Neutral ordered input-row adapter and actual `freshGroup` consumer compile; full inventory not implemented. Not merged. |
| Runtime 2.1.1 | `g3/w1-runtime-20261026` | `fc3927659ca1fcbbe9a34dab510d32cf74d4c1e4` | Six controls pass; actor production/unit-test targets compile. Child transport, cleanup and host checks remain. Not merged. |
| Rust 1.4 | `g3/w1-rust-lookup-20261026` | `e1f3daaacfbe96d28f8a956f3e06462c67d25670` | Exact query and coupled target entry/origin joined as `e562b212a7` + `8df94d27a2`; two joined controls pass. |
| Bash 1.3 | `g3/w1-bash-20261026` | `37a4eb27d0a97670e03d811ddafcd16bd2c0b8e9` | Focused binary compiles; carried-Bash passes 1/1 with genuine published issuance. Not merged. |
| Compiler oracle 3.1.1 | `g3/w1-compiler-oracle-20261026` | `097b3923c24aa4a7318a090a0bb8c630af8257d6` | Design only; joined as `e74fc92207`. |
| Lifecycle oracle 3.2.1 | `g3/w1-lifecycle-oracle-20261026` | `f5fa04b710f533735bed82893e6e7282099c699a` | Design only; joined as `d55eaa61e3`. |
| Migration checks 3.4 | `g3/w1-checks-20261026` | `a80e64505451e2ab6ec6a62089c5634bbd2a37f3` | Checker and native workflow tests joined as `5f9cf399df` and `02b2a515a6`. Final deletion gate remains failing by design. |

Worker checkout names are `tidepool-g3-w1-{compiler,runtime,rust-lookup,bash,compiler-oracle,lifecycle-oracle,checks}-20261026`
under `/srv/swarm/checkouts/`. Each has its own provisioned Buck bind mount.
Detailed commands, outputs and source identities are retained under
`/srv/swarm/evidence/inanna/g3-wave1-20261026/`; `dispatch.json` was written
before worker checkouts were cut. Nothing imports the old paused workers' WIP.

## Backing decision and the next compiler interface

The first compiler interface proposed `StageNativeInventory groupBacking` with
an upper backing sum. Direct review held that proposal: a lower certification
consumer cannot unpack an upper private type, and a new identity was not
justified by an actual cross-inventory counterexample.

[Argon's full consumer trace](reviews/argon/wave-1-backing-resolution.md) resolves
this through concrete neutral backing records below their consumers. The
coordinator accepts that direction. Move the small admitted wrapper records;
keep IO/GHC admission workflows with their current owners. Only the public
inventory facade and the three actual issuers (GhcPipeline, CompilerProducts,
CertifiedProducts) may import the constructor module. No backing parameter,
callback layer or new inventory identity is approved.

The [coordinator's concrete corrections](reviews/astra/wave-1-backing-review.md)
are now folded into Tasks 1.1, 1.2 and 3.4:

- Sealed dependency rows keep their full classified owner and order;
  `Maybe Generation` belongs only to the raw projected-input adapter.
- Move the thin reconciliation record/check below OriginalProductRoots too.
- Relocated maps remain derived indexes behind one exhaustive provenance query;
  consumers cannot retain the old HOME/Original/prior fallback classifier.
- The declared constructor-fence input set must include nested source and tests.

The next compiler checkpoint must show one emitted and one borrowed backing
through the sealed owner query and a real target/later-prior consumer, with the
corresponding old records deleted. The current preparatory branch does not do
that yet. No constructor migration or later wave was dispatched at this handover.

The original worker proposal is preserved at
`g3-plan/epic-1-compiler-inventory/task-1.1-inventory-and-projection/issuer-interface-proposal.md`
in its candidate. Argon's response and the coordinator's correction supersede
its generic-backing alternative.

## Review corrections already made

- Runtime `70a10a344f` dropped capture prerequisites formerly supplied by the
  old return path. Direct and independent review required checkpoint,
  predecessor and scoped-item validation; `f635ef60ac` restores them. Retirement
  seals the selected grant under prefix/private/source exclusion. Ordinary
  reentry checks authority before consuming the parked hole. A refused sibling
  return therefore leaves a real cleanup obligation; the fixture now explicitly
  aborts it before attempting private settlement.
- Rust target linkage initially resolved entry and origin separately. The
  reviewed candidate returns a private-field `ResolvedTargetSource` carrying
  both from the same selection. Native linkage and the stage-anchor test
  consume that result. Matching current-version permission refusal cannot
  fall through to broader passive custody. Exact historical queries retain
  version, ordinal and binder. Synthetic unit fixtures remain consumer checks;
  they do not replace the real stage-anchor issuance history.
- The Bash borrowed-interface reader initially supplied an incomplete TYPE
  closure. Its correction uses the existing exact reader with the selected
  proof's requirements; it adds no second hydration issuer. Producer recipe
  dependencies remain pure. Fresh observation metadata alone is not an
  unforgeable authority. Repeated TYPE closure walks/reads remain unmeasured.
  The first final-Core assertion also had a false premise: actual optimization
  retains `bashCommand1` and inlines `pack`. The corrected test checks exact
  recipe Names in type uses and independently checks the real optimized native
  dependencies against their selected Original proofs. It adds no artificial
  executable import or NOINLINE marker.
- Checker review found omitted legacy names and 28 generated actor source files
  missing from the declared snapshot. The final candidate covers the exact
  manifest names and uses the existing actor snapshot owner. Its declared and
  checkout scans now agree on all 300 intended paths.

## Executed evidence and limits

The migration-check lane executed:

- `swarm-build just test-workflow-scripts`: three native targets passed. A
  follow-up detailed run of those same targets reported **183 Python script
  cases** (including 20 G3 checker cases), **5 persistence cases**, and **1 native
  service-refusal control**. Exact detailed command and build IDs are in
  `checks/acceptance.json`; final test build ID
  `455b70d0-b3e6-444b-a8c7-0abb93934cd1`.
- `swarm-build just build //scripts:g3_contract_check`: expected refusal,
  action exit 2 / Buck+Just exit 3. It scans 300 files, reports 142 surviving
  legacy violations and missing `StageNativeInventory`. This is successful
  refusal evidence, **not a passing production deletion gate**. Build ID
  `582e91bd-d245-475c-bd62-34a70170d178`.
- `git diff --check`: passed on the checker candidate. Its owned idle Buck
  daemon was stopped after results were retained.

The joined checkpoint separately ran `swarm-build just test-workflow-scripts`
with all three native targets passing (build
`70228ab2-73a3-47d1-b26d-5daf3404ecc7`). After Rust integration it ran:

```sh
swarm-build just test-lib tidepool-toolchain \
  --exact certified_products::tests::prior_native_nominal_queries_preserve_disjoint_history_and_refuse_competing_proofs \
  --exact certified_products::tests::original_binding_receipts_require_selected_pair_symbol_and_permission \
  --expected-count 2
```

Both cases executed and passed, exit 0, build
`39bcdac1-f1df-4d38-9391-54e9f237c7ce`. The executed binary SHA-256 is
`21d44d90dc93d63e541567d602f766ed34ef7e629892f6f3d275195e92db6f28`.
`joined-evidence.json` records commands, artifact and retained case receipts.
The updated joined deletion scan has **zero G3-C03 violations**, 125 remaining
C01/C04 violations and the missing Haskell inventory; it still correctly fails.

Worker evidence, not yet joined for the three unmerged production lanes:

| Lane | Executed result | Limits / retained record |
|---|---|---|
| Compiler | Pinned Cabal inputs generated; `swarm-build just build //bridge/haskell:tidepool_extract_internal` passed at `c40c72f567`. | Zero tests; modified SourceBootCases harness remains uncompiled. `compiler/compile-handoff-c40c72f567.md`. |
| Runtime | Six distinct compiler-backed controls passed; actor unit-test target and normal library compiled. | Five passes at `e529f53159`, then new stale-owner case at `fc3927659c`, same executed Rust binary. Actor tests/host consumers, child transport and cleanup remain pending. Exact commands and SHA in `runtime/HANDOFF.md` and `runtime/runtime-result-summary.json`. |
| Rust | Production library and two counted controls passed; removing exact-reference matching made the intended control fail on competing issuers; restored source passed again. | Real staged-compiler transition cohort not executed. `rust-lookup/source-checkpoint.md` and `sensitivity.log`. |
| Bash | `swarm-build just build //bridge/haskell:source_boot_product_reuse_test_bin` passed; `swarm-build just test-native //bridge/haskell:source_boot_product_reuse_test --pattern 'World carried literal Bash keeps its original quoter without source'` passed 1/1 at `c67621e51e` (69.99 s), with one genuine Published issuer test passing inside it. | Cold/warm assertions execute inside that one Tasty case; do not count them as additional tests. Actual next-stage linker and extra refusal matrix remain pending. Worker Task 1.3 `EVIDENCE.md` and `bash/test-carried-bash-corrected-boundary.log`. |

Failures were retained and classified. Runtime first failed compilation on a
missed `freezing` use, then its new test lacked declared compiler-service
resources; the predicate and registration were repaired. Rust's first cfg(test)
compile exposed two API/type errors, repaired before its passing run. Bash
first had test-local scoping errors, then a packet-work/source-root containment
mistake, then the optimized-name assertion error described above. Its helper now
rejects the invalid layout before starting the issuer. These are not presented
as additional production defects.

Oracle notes are reviewed designs, not generated-test execution. The full
compiler/runtime matrices, their generated campaigns and sensitivity controls,
hosted histories and frozen qualification remain unrun.

Setup refusals were retained and repaired through existing owners: new worker
configuration required initializing the exact recorded workspace submodule;
the integration checkout needed its previously absent Buck bind mount
provisioned before configuration. No toolchain/configuration bypass was used.
Strict integration-status reports `local_main_missing`; it cannot prove
containment without that local ref. Cached origin/main is `545d9950e5`; no
branch switch or invented containment claim resolves it.

Resource observations are separate from correctness evidence. Approximately
123 GiB scratch was free at dispatch and about 115 GiB at handover.
The installed build launcher does not implement the staged disk-reservation
flags. Cold heavy lanes were admitted against observed growth and headroom;
the second Rust harness waited until the first runtime compile's growth was
measured. Worker jobs are settled and their owned idle Buck daemons stopped;
source, outputs, Nix roots and evidence remain retained.

## Four-question acceptance record

| Question | Answer at this checkpoint |
|---|---|
| Which failure categories are prevented or detected? | Joined Rust preserves exact query coordinates, selected backing and matching-current permission refusal across consumers. The checker detects known competing routes; the two oracle designs specify independent handoff checks. Runtime and Bash worker evidence covers their focused boundaries, not complete owner migrations. |
| Which competing decision-makers disappeared? | Joined Rust deletes split prior lookups and the second target-origin lookup (G3-C03 zero). Runtime candidate deletes leaf-hole return-owner discovery, delayed `accept_retired_return`, and both superseded-resume APIs, but remains unmerged. Haskell standing maps and actor lifecycle alternatives remain open. |
| Which counterexample or mutant demonstrates the distinction? | Twenty checker cases plus baseline refusal; two passing exact-lookup controls and a detected exact-reference mutant; six runtime grant/refusal controls; source-less published Bash cold/warm assertions with actual optimized dependencies. Full generated-history/schedule mutants remain unrun. |
| What remains dynamic or unproven? | Exact issuer/group membership and grant/session/epoch checks remain runtime obligations. Real cross-stage linker histories, child transport, cleanup completion, generated matrices and frozen qualification remain pending. The checker is bounded lexical detection; expanded constructor-fence coverage and default lint integration are still migration obligations. |

## Next bounded work

The backing direction is resolved with the concrete task corrections above.
Next, implement its smallest issuer-to-consumer slice and review it before broad
compiler migration. Carry the retained runtime and Bash candidates forward with
their explicit remaining checks, then join the child-borrow/cleanup work under
the existing owners. The new constructor fence needs the expanded declared
importer roster and its sensitivity tests. Only reviewed, compiled coherent
slices may join production. Both complete fast matrices remain prerequisites
for heavy hosted qualification.
