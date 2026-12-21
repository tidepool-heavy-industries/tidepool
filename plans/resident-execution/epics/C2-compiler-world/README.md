# C2 · Advance the compiler World incrementally

Keep an immutable checked predecessor and apply the changes from each ordered
item. Preserve the independent initial issuer of external native demand.
Start against current complete carriers. Switch the input to C1's checked
additions at the B3 format cut.

## First history

```sh
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native //tidepool/toolchain:toolchain_world_value_selection_test \
  --exact artifacts::world_value_selection_tests::real_world_value_selection_preserves_physical_owner_and_item_prefix \
  --expected-count 1
```

Use `tidepool/toolchain/src/artifacts/world_value_selection_tests.rs` to
compare each successor with a cold construction from the same inputs. Compare
ordered TYPE selections, runtime inputs, compiler roles, exact scoped edges,
visible aliases and reachable payloads. Branch from the same predecessor,
shadow a binding, refuse a stale successor and retry from the surviving branch.

## Divide the work

* **Compiler worker.** In `bridge/haskell/src/Tidepool/GhcPipeline.hs`,
  `retainHeldWorldSuccessor` already carries prepared tables and updates
  aliases in a fresh reference. Trace which inputs are rebuilt in
  `scopedPrepareWorldCellStage`. Reuse immutable checked facts under matching
  producer, profile, source domain, primary inputs and dependency evidence.
  Each attempt owns mutable typechecking state, diagnostics and cleanup.
  Invalidate dependent entries on source, interface, instance or plugin
  changes. Preserve cold admission after eviction and release failed successors.
* **Rust host.** Under `tidepool/toolchain/src`, keep
  `compiler_world/native_demand.rs::WorldNativeDemandCompletion` fixed while
  `declaration_context.rs::WorldProgramContinuation` advances source and TYPE
  support. Extend `CheckedProgramExtension` in
  `artifact_inventory/compiler_projection.rs`. Stage changes privately,
  checkpoint, then advance the prefix once. A prior-stage fragment must cite
  its actual earlier issuer. Later TYPE support cannot authorize a native root.
* **Exact selection.** Attribute `ExactSelectionNodeVisit` in
  `exact_context.rs::nodes_from_seeds` and `ScopeProofVisit` separately
  across `scope_proofs_for_nodes`, `artifact_inventory.rs` and
  `artifact_inventory/ordered_custody.rs`. Both counters include duplicates.
  Carry closed membership from the owning view across unchanged edges.
  Stop a traversal only at an identical scoped binding with checked children
  and retained payloads. On removal, preserve nodes reachable through other
  roots and drop unreachable siblings. Keep proof ancestry separate from
  payload ownership. Cold readers authenticate the entire restored selection.

## Handoff and stop rule

Coordinate edits to `GhcPipeline.hs` and `compiler_world.rs` with the shared
owner. Pass C3 the existing `CheckedWorldSuccessor` from `item_successor` or
`declaration_item_successor` for the actual predecessor and item. Exercise
empty and TYPE-only Worlds, missing interfaces, equal bodies with different
dependencies, cancellation before settlement, publication and cold recovery.
Compare repeated and distinct overlapping histories against independently
saved expected snapshots. Show whether fixed demand still walks unrelated
history as bindings grow. Record visited nodes, proof edges, bytes retained,
GC and elapsed time separately. If B eliminates the walks, close that part
with paired evidence and leave the full cold verifier intact.
