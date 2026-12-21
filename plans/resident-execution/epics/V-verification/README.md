# V · Verify demand, reuse and delivered turns

The verification owner maintains the independent comparisons and joined histories.
Start from the current eager worker. B supplies the demand decisions and stable
group identities. C supplies the exact admitted versions, acquired occurrences
and successor decisions. The coordinator owns shared schemas and the joined build.
Keep the eager comparison in tests only. Never issue authority from a report.

## Start with one real history

After [build admission](../../../../docs/swarm-builds.md), check repeated
promotion, run all three toolchain histories together, then run the runtime
case. Keep all three commands at cutover. The single first-demand alias
omits the separate shared-leaf and retained-value checks.

```sh
swarm-build --disk-growth-gib 1 -- just --set native_profile production test-native \
  //tidepool/toolchain:tidepool_toolchain_owned_tests \
  --exact certified_products::tests::repeated_retained_core_promotion_preserves_exact_original_membership \
  --expected-count 1
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native \
  //tidepool/toolchain:tidepool_toolchain_owned_tests --ignored --jobs 1 \
  --exact artifacts::world_value_selection_tests::prior_source_home_links_bind_first_packagefree_and_packageful_targets \
  --exact artifacts::world_value_selection_tests::same_stage_home_package_history_is_coherent_for_later_demand \
  --exact declaration_context::source_dependency::tests::source_observation_consumes_a_checked_world_retained_terminal \
  --expected-count 3
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native \
  //tidepool/runtime:runtime_staged_world_first_demands_test --expected-count 1
```

* The promotion case checks row sharing even when both origins are retained
  Core. The restart case checks the same product reached as a recovered
  original and as a new promotion. Preserve both origins in their respective
  roles and retain the exact issuer check.
* The toolchain history compiles `PriorSourceModule.hs` and
  `PriorSourceFirstDemands.hs` in `tidepool/toolchain/tests/fixtures/world-native/`.
  Observe the sealed target for each executable item. No Module grant at item 0,
  then the exact `plainNumber` and `textNumber` exports at 2 and 4 respectively.
  Check zero versus positive package slots, original ordinal and issuance.
  Keep the existing unused CURRENT/PRIOR and wrong slot count/order controls
  exercised on actual producer inputs when sparse production removes their premise.
* The five-stage history uses different helpers. Verify reuse separately
  with `same_stage_home_package_history_is_coherent_for_later_demand`
  in the same Rust module. Its later item uses the same package-bearing
  leaf under a new manifest. Check the complete borrowed occurrence tree,
  exact ordered slots, receipt owners and both call orders. Run the three
  affected cases together after changes to the shared bind template.
* The runtime history in `tidepool/runtime/src/session/staged_world_acceptance_tests.rs`
  compiles `fixtures/staged-world-first-demands.hs`. Keep the GHC comparison,
  declaration-only stages, lexical imports and absence of effects through END.
  The delivered trace must grow from `[11,12,13,9,50]` through 51 and 52 to 53
  after cold reopen without authored source. Old heap bindings stay absent.
  The first two items retain the interface for SegmentProbeSupport. Whole
  module issuance supplies both helpers at item 2, with distinct first grants
  at 2 and 4. At fragment cutover require separate physical first acquisitions.
  The independent reopen before first demand uses relocated frozen inputs.
  Keep the canonical recovery case without authored source as a separate test.

## Build independent comparisons in parallel

1. **Producer.** On identical inputs, compute reachability from the eager output
   and compiler-issued execution and publication roots. Walk exact symbol owners,
   whole recursive groups and ordered slots to a fixed point. Compare with B by
   source version, original ordinal, qualified binders, body and resolved evidence.
   Include implicit class/instance exports, an introduced dependency and duplicate
   names in distinct versions. Change an unused group to an unsupported body, then
   demand it. The latter must refuse before publication. A missing root in both
   paths needs a separate consumer that actually calls the export.
2. **Admission.** Extend `staged_native_histories_match_raw_fact_model` and
   `dependency_deltas_match_full_distinct_row_census` under
   `//tidepool/toolchain:toolchain_compiler_free_index_view_tests`.
   Compare each admitted delta to fresh reconstruction after append, overlapping
   demand, withdrawal, shadow, branch and recovery. Compare selected HOME bindings
   to the matching subset of acquired grants. Follow imported historical children
   separately. Package occurrence identity includes stage and index. Check
   repeated slots in order even when they share a child.
3. **Refusal.** From a passing real history, vary one owner, generation, seal,
   ordinal, dependency, package slot or prior scope at a time. Require the intended
   typed rejection or an authorized cold rebuild. Cancel before END and before
   publication. Check unchanged public state, no effect replay, and a successful
   next turn on the last committed world. Retain failing inputs and shrink
   generated histories. Escalate any unclassified divergence before enabling reuse.

## Measure the same work

* For a bounded diagnostic run, select
  `session::turn::scaling_tests::resident_capture_cells_2_baseline` in
  `//tidepool/runtime:tidepool_runtime_owned_tests` with `--ignored --exact`,
  `--expected-count 1 --jobs 1 --retain-artifacts --trace-profile full` and a
  fresh `--output-dir`. Check all three guarded results (42) in the runner.
  [Compare the linked trace](../../evidence.md) with ordered stage directories.
  The guarded item has one external HOME group in the eager capture. Keep local
  entry bodies, publication roots and retained references separate from that
  external count. Record available, lowered, transferred, selected and linked
  separately. Reusing bytes can leave graph traversal intact. Missing
  observations remain unknown.
* Follow the [hosted recipes](../../../../docs/swarm-builds.md) in production
  on matched sources, worker counts and resource limits. Compare 50 warm
  displays through the next provider request, then ten waves of eight distinct
  actors with two workers. Count wave duration once. Run full attribution separately
  for the same display with zero or 128 bindings crossed with zero or 128 messages.
  Join `operation-timings.jsonl` by operation and physical request. Linked counts
  are in `timing.seal.work`. A capacity refusal has no latency sample and requires
  its own cleanup evidence.
* Deliver source and patch digests, host and worker identities, commands, discovery,
  executed counts, exits, reports, source/result parity and cleanup. Report
  median, p95, throughput, service versus queue time, allocation, peak residency,
  worker turnover, artifact bytes and scratch growth. Repeat if ordering or
  pressure could explain the gain. Follow [profiling guidance](../../../../docs/compiler-profiling.md)
  and run `just fixtures-check` after translation or format changes. Hold cutover
  on lost behavior, unaccounted work, or a faster partial run.
