//! Snapshot creation shares exact membership without retaining a live lease.

use super::*;

#[test]
fn admission_snapshots_share_membership_independently_of_live_readers() {
    let mut costs = Vec::new();
    for length in [1, 1024] {
        let mut table = BindingTable::new();
        let owner = table.mint_isolated();
        for generation in 1..=length {
            table
                .bind_in(owner, super::promotion_tests::entry("value", generation))
                .unwrap();
        }
        let reader = table.fork_scope(owner).unwrap();
        let captured = table.scope_snapshot(reader).unwrap();
        let mut snapshot = None;
        let (_, allocations) = super::cost_tests::measure(|| {
            snapshot = Some(table.scope_snapshot(owner).unwrap());
        });
        costs.push(allocations.requested_bytes());
        let snapshot = snapshot.unwrap();
        assert!(snapshot.dependencies.ptr_eq(&captured.dependencies));
        assert!(snapshot.names.ptr_eq(&captured.names));
        let latest = SessionVarId::from_extract(length);
        let (retired, after) = table
            .retire_owner_with_scope_snapshot(owner, latest)
            .unwrap();
        assert!(retired.evicted.is_none());
        assert!(!after.dependencies.contains(&latest));
        assert_eq!(table.resolve_in(reader, "value").unwrap().id, latest);

        assert!(table.retire_scope(owner).unwrap().bindings.is_empty());

        assert_eq!(
            table.retire_scope(reader).unwrap().bindings.len(),
            length as usize
        );
        assert!(table.is_empty());
        assert!(snapshot.dependencies.contains(&latest));
        assert!(captured.dependencies.contains(&latest));
    }
    assert_eq!(costs[0], costs[1], "admission copied the binding inventory");
}
