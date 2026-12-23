//! Measure alias dependency growth through the production alias issuer.

use super::*;
use std::hint::black_box;

#[test]
fn alias_chain_capture_cost_preserves_frozen_readers() {
    for length in [1, 10, 100] {
        let mut tree = ScopeTree::new();
        let owner = tree.mint_isolated();
        let mut table = BindingTable::new();
        let source = table
            .bind_in(owner, super::promotion_tests::entry("source", 1))
            .unwrap();
        let first = tree.mint_isolated();
        table.seed_detached_scope(&tree, owner, first);
        let (elapsed, allocations) = super::cost_tests::measure(|| {
            let mut predecessor = source;
            for index in 0..length {
                let mut entry =
                    super::promotion_tests::entry(&format!("alias{index}"), 2 + index as u64);
                entry.value.handle = table.get(predecessor).unwrap().value.handle;
                let (alias, released) = table.bind_alias_in(owner, entry, predecessor).unwrap();
                assert!(released.evicted.is_empty());
                predecessor = alias;
            }
            black_box(predecessor);
        });
        let latest = tree.mint_isolated();
        table.seed_detached_scope(&tree, owner, latest);
        assert_eq!(
            table.scope_reachable_binding_ids(&tree, first),
            vec![source]
        );
        assert_eq!(
            table.scope_reachable_binding_ids(&tree, latest).len(),
            length + 1,
        );
        eprintln!(
            "alias_chain_capture_cost {}",
            serde_json::json!({"length": length, "elapsed_ns": elapsed, "allocations": allocations}),
        );
        tree.retire(owner);
        assert!(table.drain_scope(owner).is_empty());
        tree.retire(first);
        assert!(table.drain_scope(first).is_empty());
        tree.retire(latest);
        assert_eq!(table.drain_scope(latest).len(), length + 1);
        assert!(table.is_empty());
    }
}
