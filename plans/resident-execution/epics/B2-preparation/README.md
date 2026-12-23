# Demand-driven HOME preparation

A single executable World stage (including an import or pragma prologue) and
an authorized activation preview can request individual HOME bindings.
Declarations, complete module certification and multi-stage publication retain
their whole-module obligations. The package path has its own issuer.

## Follow one request

1. [The compiler](../../../../bridge/haskell/src/Tidepool/GhcPipeline.hs) checks
   the complete source or admits a retained interface, Core and package witness.
   GHC still needs the source graph, type environment and instance visibility.
2. [The worklist](../../../../bridge/haskell/src/Tidepool/CompilerProducts.hs)
   follows globals from the actual executable roots. For each missing HOME
   symbol it asks the defining original for a unit. Subsequent edges can add
   roots to an outstanding unit or reopen its projection.
3. [The outline](../../../../bridge/haskell/src/Tidepool/FatIface.hs) keeps
   recursive binding groups intact and joins groups connected through private
   names. [Preparation](../../../../bridge/haskell/src/Tidepool/PreparedStg.hs)
   runs CorePrep and STG lowering for the requested units. Constructor workers
   have an independent unit. A unit can produce several STG groups.
4. [Projection](../../../../bridge/haskell/src/Tidepool/ExecutionProjection.hs)
   emits only reached groups and reports further dependencies to the worklist.
   The complete interface, entry checks, site evidence and package requirements
   still govern each use. Rust receives the issued selection and executes it
   through Cranelift.

## Identity and lifetime

The original's complete Core binding list fixes the coordinate system. Let
`N` be its group count. The worker slot is zero. Each other slot is one plus
the component's anchor in that list. For a zero-based ordinal `i` in the
unit's full STG roster the group coordinate is `slot + (N + 1) * i`.
The issuer checks the 32-bit wire bound before narrowing. Private spellings
use the component anchor and the original name census. Changing selection
order or unrelated demand leaves previously issued coordinates alone.

A selected group can have a different ordinal and private spellings from
whole-module lowering. Certificates still bind the actual emitted bytes.
Old cells retain their own exact native edges. The typed-site identity
`tidepool-typed-site/v3` uses the declaring symbol, its binder kind, site
ordinal, verb, delivery and type syntax. A GHC Unique can change on decode.
Use matched producers and consumers and regenerate prepared fixtures.

A fresh finalization first owns its local units. Only a matching finalized
capture and source certificate can give those units a reusable identity.
The source domain, compiler and lowering profile, original version and site
dependencies constrain reuse. A receiver admits the original in its own
scope and rebinds compiler-local facts before use. A preview can borrow
prepared units without inheriting a World projection or a value.

Each private stage keeps the exact source versions its imports used, even
on a cache hit. The committed memo can supply missing versions. It cannot
replace a private issuer. Only completed, selected alternatives and their
live projections enter recovery. A restarted process recovers Core from
admitted evidence and prepares the units it needs. The prepared cache has
no durable format.

## Regression checks

The source-boot cases use genuine World packets. They cover both demand
orders, a recompiled import, disjoint donors, overlapping publication,
eviction and an independent cold receiver.

```sh
swarm-build --disk-growth-gib 7 -- just test-native //bridge/haskell:source_boot_product_reuse_test --pattern '/World selects transitive HOME groups/ || /candidate request site siblings/ || /World interface-only canonical body/'
swarm-build --disk-growth-gib 7 -- just test-native //bridge/haskell:prepared_stg_pipeline_test --pattern '/site private components/ || /original product catalogue/'
swarm-build --disk-growth-gib 12 -- just test-native //tidepool/runtime:tidepool_runtime_owned_tests --exact session::resident::activation_input_tests::world_and_preview_share_exact_home_helpers_without_replaying_actions --exact session::resident::activation_input_tests::preview_first_home_demand_is_followed_by_the_same_world --expected-count 2
```

The Rust pair uses one Haskell module and two different first demands.
With full compiler traces, follow the same worker through World, preview,
then World. Inspect `original_home_selected_core_groups`,
`original_home_prepared_core_groups` and `original_home_reused_core_groups`
beside `activation.world_component_hits` and `world.cell.preview_component_hits`.
A deferred source acquisition can succeed entirely from retained units.
Constructor workers have their own task and contribute zero Core groups.
Concurrent joins can share physical preparation. Use an isolated history
when accounting for prepared and reused work per request.

The [next fragment work](../B3-fragments/) concerns native product identity
and cross-process transfer. Prepared-unit reuse is process-local. Cold
packaging of prechecked libraries would also need to preserve import choices,
source overrides and transitive invalidation.
