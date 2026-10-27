# Wave 1 repair checkpoint

This ledger owns live execution status. Implementation is authorized, but this
checkpoint does not accept either complete owner refactor or either fast matrix.
Hosted qualification has not started. Earlier checkpoint history remains in Git
and the retained evidence directory.

[Argon's repair cross-check](reviews/argon/wave-1-repair-crosscheck.md) accepts
the joined Rust/checker repairs and held runtime atomic reentry, and resolves
the RetainedCore query distinction. The Bash lane has resumed first-interface
work on graph-relative qualified-source projection. A source-less mixed-input
adjacent contract is under review; no later compiler/lifecycle wave is started.

## Exact base and joined changes

Integration: `integration/g2-domain-runtime-20261023` at
`/srv/swarm/checkouts/tidepool-domain-runtime-join-20261023`.
Dispatch base `331c7ad23745662803a35000eacf1f0753d9cbdd` committed the accepted
45-file plan and G2 pointers before worker checkout creation. Its production
source matches `c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`.

Current joined code/tooling: `878cd0ff2434b13199506b4242689ff546d146df`.
This adds the following to reviewed checkpoint `0c7801373a`:

| Joined commit | Scope |
|---|---|
| `21d478d543` | Argon findings, bounded repair contracts and abort-before-settlement model precondition |
| `909849fb1d` | Recursive checker coverage, four-issuer constructor fence, complete shared declared Haskell snapshot |
| `263e7e6da2` | Actual Source demand in failures, one backing for workflow checks, supplied source-closure authentication, obsolete owned selector deletion |
| `878cd0ff24` | Recovery history tracks current acquired publication; stale-handle refusal and recovered-handle composition remain paired |

[Argon's review](reviews/argon/wave-1-checkpoint-review.md) and the
[coordinator response](reviews/astra/wave-1-repair-response.md) distinguish
accepted findings, corrected review premises and the remaining RetainedCore
refusal-contract question. No later compiler or actor implementation wave was
dispatched during this bounded repair pass.

## Isolated lane status

Worker checkouts are `tidepool-g3-w1-{compiler,runtime,rust-lookup,bash,compiler-oracle,lifecycle-oracle,checks}-20261026`
under `/srv/swarm/checkouts/`, each with its own provisioned Buck bind mount.
The coordinator retains epic ownership, direct consumer review and integration.
The independent oracle designers also reviewed concrete repair candidates.

| Lane | Candidate / joined equivalent | Status and limits |
|---|---|---|
| Compiler 1.1 / 1.2 | `c40c72f567826700ca7292b0493ebc07d3db3db4` | Preparatory ordered-row adapter compiles; zero tests. Full concrete inventory and old-map deletion pending. Unmerged. |
| Runtime 2.1.1 | `c224c6de0ad3361d8c5d245cab22c23c8dd589d2` | Seven distinct controls pass; actor production and test configurations compile. Unmerged until child transport and actor cleanup join. |
| Rust 1.4 | repair `bc6c8a7ed6` / `263e7e6da2`; model `74def66013` / `878cd0ff24` | Eleven focused worker controls and three joined controls pass. Corrected native publication/recovery gate passes 2/2 on the worker. RetainedCore miss precedence remains under review. |
| Bash 1.3 | `1f2a6859d94b7bf993c06164f14cbc2b81e5f180` | Existing source-less positive and exact-metadata controls pass. Mixed history still fails at lawful fresh-source instance visibility; exact owner handoff is recorded for Argon. Unmerged. |
| Compiler oracle 3.1.1 | design joined `e74fc92207` | Reviewed model design, not generated campaign execution. Read-only review diagnosed the recovery fixture's stale live-handle composition. |
| Lifecycle oracle 3.2.1 | design joined `d55eaa61e3` | Reviewed model design, not generated campaign execution. Explicitly drains affine parked obligations before private settlement. |
| Migration checks 3.4 | `e80e861d42d7582844f0fea8f615eaaebadd5397` / `909849fb1d` | Workflow tests pass; constructor implementation and remaining Haskell/lifecycle deletions correctly still fail the final gate. |

The Bash owner-interface question and Rust fixture follow-up below are bounded
consumer work. Bash remains blocked on its supported mixed history. The Rust
model correction passed; the remaining refusal-contract question is explicit.

## What was corrected at the owner

- Source lookup now carries executable demand through missing-owner errors as
  well as permission checks. Wire syntax and normalized queries consume one
  resolved backing without repeating candidate selection. The repair also
  restores the supplied `SourceGroupMap` requirement for non-completed-prior
  receipt consumers; physical artifact membership alone is insufficient.
- `CertifiedSourceSelection::target_original` is deleted, including its three
  actual callers. The similarly named borrowed accessor on
  `NativeTransportAvailability` remains: it lends one already-issued row and
  is not a competing selector. Matching-current denial never falls through.
- Runtime `begin_reentry` now performs validation and Parked-to-Running mutation
  under the same prefix/private/source exclusion. The separate
  `validate_reentry` function is gone. The old split existed at the production
  baseline; this is completion of an incomplete owner repair, not a newly
  introduced race attributed to the worker.
- Bash implicit recipe admission is per input. A selected Text module needs its
  own Original even with a disk source; a fresh quoter may combine it with fresh
  Command source. The resulting mixed history exposed a second handoff:
  `restoreWorldImportBasis` skipped restoring admitted TYPE interfaces whenever
  lexical imports were empty. Its repair uses the existing authenticated HMI
  restoration owner, without inventing lexical edges or source fallback.
- The checker scans 989 declared paths, including all 752 Haskell files. Its
  action and tests share `g3_contract_haskell_sources`; the qualification
  snapshot omitted two example files and was not an all-importer proof.

## Recovery oracle finding

The native `toolchain_retained_output_proof_test` gate executed two cases:
ordinary publication/display passed; generated publication/recovery failed on
both `bc6c8a7ed6` and controlled exact pre-repair `e1f3daaacf` source.
The minimized `(0, [Recover])` history plus mandatory suffix composes an old
publication handle into a recovered context and receives the intended
`acquired HOME binding has competing physical occurrences` refusal.

Direct and independent source review distinguish durable facts from live
acquisition identity. The fixture must reopen the publication from the recovered
context, pair that success with stale-handle refusal/no mutation, and preserve
its separate physical-output oracle. Production identity checks are unchanged.
The corrected model now passes its default native gate on `74def66013`: two
cases pass, including 256 configured generated cases plus the retained failing
seed (257 callbacks). This is worker execution evidence, not a claim that the
whole joined compiler matrix has passed.

## Executed commands and evidence

Evidence root: `/srv/swarm/evidence/inanna/g3-wave1-20261026/`.
Every repeated run is retained, but repeats are not counted as new test cases.

Joined checker at `909849fb1d`:

```sh
swarm-build just test-workflow-scripts
```

Exit 0, three native targets: **190 script tests** (27 G3 cases), **5 persistence
cases**, **1 native service-refusal control**. Build ID
`1d2bb1a2-e634-4a20-b716-bc96af598f7f`; `joined-repair-workflow.json` records
results and detailed logs.

Joined Rust at `263e7e6da2`:

```sh
swarm-build just test-lib tidepool-toolchain \
  --exact certified_products::tests::original_binding_receipts_require_selected_pair_symbol_and_permission \
  --exact certified_products::tests::issued_interface_upgrade_preserves_exact_choice_and_native_authority \
  --exact artifact_inventory::compiler_projection_properties::exact_group_availability_survives_projection_clone_and_cross_inventory_merge \
  --expected-count 3
```

Exit 0, **3 executed / 3 passed**, build
`0b7e9e1a-2616-4cc3-87d5-ee40e518e784`. Executed binary SHA-256
`0358e72eb2823666a561d81d1cc05670681bbce3ba7bfe961184d86b1dd7c7d2`.
`joined-repair-rust.json` retains command, artifact and case receipts.
The worker's final broader selection passed **11/11**; its exact selectors,
logs and fixture-premise corrections are in
`rust-lookup/repair-argon-w1-05-06/`.

Corrected worker history at `74def66013`:

```sh
swarm-build just test-native //tidepool/toolchain:toolchain_retained_output_proof_test
```

Exit 0, **2 executed / 2 passed**, build
`5010365e-266d-4f1c-8aa9-5f0dc5ad6274`. Ordinary publication/display took 8.59 s;
generated history took 396.08 s. Its 257 callbacks exercised 2,295 demands,
893 ordinary compositions, 872 recoveries and 552 reopens; all **872 stale
composition refusals** paired with **872 recovered compositions**. The seven
mutation partitions ran 2,100 refusals; duplicate-row refusal ran 257 times;
carried producer reuse ran 1,319 times. Compiler/process cleanup was confirmed.
These internal operations are not additional libtest cases.

Records: `rust-lookup/repair-argon-w1-05-06/final-native-publication.log` and
`final-native-cases/`. Both baseline failure and the first overly strong
prefix-record assertion are retained. Immediate pre-/post-recovery records,
fixed original publication facts and separate physical output cohorts form
distinct checks in the accepted correction.

The final model is joined as `878cd0ff24`; the joined test target compiled
successfully (exit 0, zero tests executed), build
`21217875-9254-4509-a4b2-86d42314b284`. Artifact/hash and source-tree comparison
are in `joined-recovery-model-build.json`. The 256-case campaign is not repeated
solely for this join: production
Rust/Haskell sources and the native test target match the tested worker. Checker
snapshot/build-file additions are separate, so this comparison is not a matched
frozen-bundle qualification claim.

Final migration scan at this joined source:

```sh
swarm-build just build //scripts:g3_contract_check
```

Expected refusal: action exit 2, outer exit 3; build
`51a0730e-faa7-4d19-ac40-27da17d191a1`. Checkout and declared action both scan
989 files and report **C01 = 102, C03 = 0, C04 = 28**, plus missing public/Internal
inventory modules. This is not a passing deletion gate. Records:
`joined-repair-contracts.json`, `joined-repair-contract-action.log`.

Unmerged runtime evidence: `runtime/W1-09-HANDOFF.md` records exact commands,
seven controls, binary/source hashes, actor compile-only evidence and cleanup.
An instrumented old-window mutant fails the intended rejected-versus-consumed
assertion; restored source passes. Scheduling instrumentation was relocated to
expose the old window; this is not an unchanged-old-code deterministic claim.

Bash at `1f2a6859d9`: the source-less positive passes **1/1** (62.29 s), and
the exact-metadata control passes **1/1** (16.65 s). The mixed-input Tasty leaf
fails after ten internal variants pass (two cold/warm positive conditions and
eight exact refusals); the mixed selected-Text positive fails, and six later
variants are unexecuted. These are internal variants, not separately selected
tests. Guard-removal sensitivity remains unrun. Records are under `bash/`,
including `argon-w1-11-mixed-type-restoration.log`. The missing producer-to-
lexical-projection handoff is the explicit ASTRA-W1-14 question in the response.
The complete compiler/runtime matrices, generated campaigns, corpus gate,
hosted histories and frozen qualification remain unrun.

## Backing contract and next bounded work

The compiler direction remains concrete neutral backing below all consumers,
with opaque public queries and four constructor importers. Canonical interface
observation remains independent from HOME body-recovery eligibility. No backing
parameter, second identity token or parallel classifier is approved. The next
compiler slice must show emitted and borrowed backing through one exhaustive
query and a real later consumer, deleting corresponding old records.
See [backing resolution](reviews/argon/wave-1-backing-resolution.md) and
[concrete corrections](reviews/astra/wave-1-backing-review.md).

Hand over the repair evidence alongside the RetainedCore and Bash source-import
handoff questions. Resolve the latter against its actual source-edge producer
before another Bash production edit. Runtime child-borrow transport and
actor cleanup remain prerequisites for joining that branch. Both complete fast
matrices remain prerequisites for hosted qualification.

## Four-question acceptance record

| Question | Evidence and boundary |
|---|---|
| Which failure categories are prevented or detected? | Joined Rust preserves exact selection, demand-bearing failures and consumer-specific admitted closure. Recursive checks cover nested constructor bypasses. Unmerged runtime closes reentry validation/mutation races. Bash and recovery tests expose producer-to-consumer handoff assumptions. |
| Which competing decision-makers disappeared? | Joined Rust's split prior/target-origin lookups and unused owned target selector are gone (C03 zero). Runtime candidate deletes leaf-hole discovery, delayed return acceptance, separate validation and superseded-resume APIs. Haskell standing maps and actor lifecycle alternatives remain pending, not hidden by wrappers. |
| Which counterexample or mutant demonstrates it? | Supplied-source-map false success before the Rust correction; exact-reference sensitivity; 27 checker cases and missing-module refusal; seven runtime controls plus old-window mutant; retained mixed-Bash failure; native recovery failure reproduced on both repair and baseline. The corrected native recovery history now passes; the mixed Bash history still fails at the separately identified lexical handoff. |
| What remains dynamic or unproven? | Exact issuer/binder membership and grant/session/epoch remain dynamic checks. Different-version RetainedCore miss precedence is an open contract question. Child transport, cleanup, full matrix execution and release qualification remain unproven. Syntax scans are bounded detection, not semantic proof. |

## Resource and source custody

Sources/WIP, output bind mounts, pinned Nix roots and evidence are retained.
At this checkpoint `/srv/build` has approximately 111 GiB free. The installed
launcher does not support the staged disk-reservation flags; no bypass or broad
cache deletion was used. All repair tests are settled; the runtime, Bash, Rust
and checker worker daemons and the integration daemon are stopped. Evidence
records compiler workers, sockets and source cleanup independently. No new
implementation wave is running. Strict integration-status still reports
`local_main_missing`;
no branch switch or invented containment claim substitutes for that missing ref.
