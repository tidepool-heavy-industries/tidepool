//! Snapshot creation shares exact membership without retaining a live lease.

use super::*;

#[test]
fn admission_snapshots_share_membership_independently_of_live_readers() {
    let mut costs = Vec::new();
    for length in [1, 1024] {
        let mut tree = ScopeTree::new();
        let owner = tree.mint_isolated();
        let mut table = BindingTable::new();
        for generation in 1..=length {
            table
                .bind_in(owner, super::promotion_tests::entry("value", generation))
                .unwrap();
        }
        let reader = tree.mint_isolated();
        table.seed_detached_scope(&tree, owner, reader);
        let captured = table.scope_snapshot(&tree, reader).unwrap();
        let mut snapshot = None;
        let (_, allocations) = super::cost_tests::measure(|| {
            snapshot = Some(table.scope_snapshot(&tree, owner).unwrap());
        });
        costs.push(allocations.requested_bytes());
        let snapshot = snapshot.unwrap();
        assert!(snapshot.dependencies.ptr_eq(&captured.dependencies));
        let latest = SessionVarId::from_extract(length);
        let (retired, after) = table
            .retire_owner_with_scope_snapshot(&tree, owner, latest)
            .unwrap();
        assert!(retired.evicted.is_none());
        assert!(!after.dependencies.contains(&latest));
        assert_eq!(table.resolve_in(&tree, reader, "value").unwrap().id, latest);
        tree.retire(owner);
        assert!(table.drain_scope(owner).is_empty());
        tree.retire(reader);
        assert_eq!(table.drain_scope(reader).len(), length as usize);
        assert!(table.is_empty());
        assert!(snapshot.dependencies.contains(&latest));
        assert!(captured.dependencies.contains(&latest));
    }
    assert_eq!(costs[0], costs[1], "admission copied the binding inventory");
}
