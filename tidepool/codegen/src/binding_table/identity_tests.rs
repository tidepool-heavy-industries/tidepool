use super::*;
use crate::prepared_program::PreparedHandle;
use crate::suspension::ValueHandle;
use tidepool_repr::execution_schema::{RuntimeRep, SymbolIdentity};
use tidepool_repr::Generation;

fn entry(name: &str, generation: u64) -> BindingEntry {
    BindingEntry {
        name: BindingName(name.into()),
        id: SessionVarId::from_extract(generation),
        module: SessionModule::val(Generation(generation)),
        value: BoundValue {
            handle: PreparedHandle::new(ValueHandle(generation), RuntimeRep::LiftedRef),
            identity: SymbolIdentity {
                unit: "test".into(),
                module: format!("Val.G{generation}"),
                namespace: "value".into(),
                occurrence: name.into(),
                record_parent: None,
            },
        },
        type_display: Some("Int".into()),
        defining_expr: Some("42".into()),
        scope: ScopeId::ROOT,
    }
}

fn assert_indexes(table: &BindingTable) {
    let mut owned = HashMap::<ScopeId, HashSet<SessionVarId>>::new();
    let mut modules = HashMap::<SessionModule, usize>::new();
    for entry in table.live.values() {
        if table
            .owned
            .get(&entry.scope)
            .is_some_and(|ids| ids.contains(&entry.id))
        {
            owned.entry(entry.scope).or_default().insert(entry.id);
        } else {
            assert!(
                table.lease_count(entry.id) > 0,
                "detached storage still needs a reader"
            );
            assert_ne!(table.local_winner(entry.scope, &entry.name), Some(entry.id));
        }
        *modules.entry(entry.module).or_default() += 1;
    }
    assert_eq!(table.owned, owned);
    assert_eq!(table.modules, modules);
    let mut source_owned = HashMap::<ScopeId, HashSet<SourceLeaseKey>>::new();
    for (key, lease) in &table.source_instances {
        source_owned
            .entry(lease.owner)
            .or_default()
            .insert(key.clone());
    }
    assert_eq!(table.source_owned, source_owned);
}

#[test]
fn reservations_deduplicate_exact_ids_without_retaining_handle_peers() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let first = table.bind_in(scope, entry("first", 1)).unwrap();
    let mut peer = entry("peer", 2);
    peer.value.handle = table.get(first).unwrap().value.handle;
    let future = peer.id;
    let cancelled = SessionVarId::from_extract(3);
    let reservation = table.acquire_leases([future, future, cancelled]);
    assert_eq!(reservation.ids(), &[future, cancelled]);
    assert_eq!(table.lease_count(future), 1);
    assert_eq!(table.bind_in(scope, peer).unwrap(), future);
    assert_eq!(table.lease_count(first), 0);
    assert!(table.remove_live(future).is_none());
    assert_eq!(table.remove_live(first).unwrap().evicted.unwrap().id, first);
    assert!(table.retire_owner(future).unwrap().evicted.is_none());
    assert!(table.scope_reachable_binding_ids(scope).is_empty());
    assert!(table.get(future).is_some());
    let released = table.release_leases(reservation).unwrap();
    assert_eq!(released.len(), 1);
    assert_eq!(released[0].id, future);
    assert_eq!(table.lease_count(cancelled), 0);
    assert!(table.is_empty());
    assert_indexes(&table);
}

#[test]
fn host_owner_commit_snapshots_follow_leased_and_retired_bindings() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let (first, bound) = table
        .bind_in_with_scope_snapshot(scope, entry("first", 1))
        .unwrap();
    assert_eq!(*bound, table.scope_snapshot(scope).unwrap());
    let retained = table.fork_scope(scope).unwrap();
    assert_eq!(table.lease_count(first), 1);
    let (cleanup, leased) = table
        .retire_owner_with_scope_snapshot(scope, first)
        .unwrap();
    assert_eq!(cleanup.scope, scope);
    assert!(cleanup.evicted.is_none());
    assert!(table.get(first).is_some());
    assert_eq!(*leased, table.scope_snapshot(scope).unwrap());
    assert!(leased.dependencies.is_empty());
    let after = table.fork_scope(scope).unwrap();
    let identity = &table.get(first).unwrap().value.identity;
    for reader in [scope, after] {
        assert!(table.scope_reachable_binding_ids(reader).is_empty());
        assert!(table.scope_reachable_modules(reader).next().is_none());
        assert!(table
            .resolve_exact_prepared_in(reader, identity, 1)
            .is_none());
    }
    assert_eq!(
        table
            .resolve_exact_prepared_in(retained, identity, 1)
            .unwrap()
            .id,
        first
    );
    assert_eq!(table.lease_count(first), 1);
    let witness = table.scope_witness(scope);
    let revision = table.mutation_revision();
    assert!(table.retire_owner(first).is_none());
    assert_eq!(table.mutation_revision(), revision);

    let evicted = table.retire_scope(retained).unwrap().bindings;
    assert_eq!(evicted.len(), 1);
    assert_eq!(evicted[0].id, first);
    assert_eq!(table.scope_witness(scope), witness);
    assert_eq!(*leased, table.scope_snapshot(scope).unwrap());

    let second = table.bind_in(scope, entry("second", 2)).unwrap();
    table.bind_in(scope, entry("observer", 3)).unwrap();
    let (cleanup, observed) = table
        .retire_owner_with_scope_snapshot(scope, second)
        .unwrap();
    assert_eq!(cleanup.evicted.unwrap().id, second);
    assert!(table.get(second).is_none());
    assert_eq!(*observed, table.scope_snapshot(scope).unwrap());
    assert_indexes(&table);
}

#[test]
fn release_requires_the_original_table_and_preserves_a_frozen_readers_hold() {
    let mut table = BindingTable::new();
    let mut foreign = BindingTable::new();
    let scope = table.mint_isolated();
    assert_eq!(foreign.mint_isolated(), scope);
    let id = table.bind_in(scope, entry("x", 42)).unwrap();
    assert_eq!(foreign.bind_in(scope, entry("x", 42)).unwrap(), id);
    let hold = table.acquire_leases([id, id]);
    let other = foreign.acquire_leases([id]);
    let reader = table.fork_scope(scope).unwrap();
    assert!(table.retire_owner(id).unwrap().evicted.is_none());
    let Err(hold) = foreign.release_leases(hold) else {
        panic!("a different table accepted the receipt");
    };
    assert_eq!(foreign.lease_count(id), 1);
    assert_eq!(table.lease_count(id), 2);
    assert!(table.release_leases(hold).unwrap().is_empty());
    assert_eq!(table.lease_count(id), 1);
    assert_eq!(table.resolve_in(reader, "x").unwrap().id, id);
    let evicted = table.retire_scope(reader).unwrap().bindings;
    assert_eq!(evicted.len(), 1);
    assert_eq!(evicted[0].id, id);
    assert!(foreign.release_leases(other).unwrap().is_empty());
    assert_eq!(foreign.lease_count(id), 0);
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(128))]
    #[test]
    fn interleaved_owner_and_lease_release_preserves_exact_frozen_membership(
        plan in proptest::collection::vec((0u8..12, 0u8..12), 1..=12),
        captures in proptest::array::uniform2(0u8..12),
        reverse_readers in proptest::bool::ANY,
    ) {
        enum Action {
            Withdraw(SessionVarId),
            Release(SessionVarId, BindingRetention),
            Capture,
        }
        let mut table = BindingTable::new();
        let scope = table.mint_isolated();
        let mut events = Vec::new();
        let mut readers = Vec::new();
        let mut owners = HashSet::new();
        for (index, &(withdraw, release)) in plan.iter().enumerate() {
            // Shadowed names and repeated handles do not identify a binding.
            let mut binding = entry("value", index as u64 + 1);
            binding.value.handle = PreparedHandle::new(ValueHandle(1), RuntimeRep::LiftedRef);
            let id = binding.id;
            let receipt = table.acquire_leases([id]);
            assert_eq!(receipt.ids(), &[id]);
            table.bind_in(scope, binding).unwrap();
            owners.insert(id);
            events.push((withdraw, Action::Withdraw(id)));
            events.push((release, Action::Release(id, receipt)));
        }
        events.extend(captures.map(|rank| (rank, Action::Capture)));
        events.sort_by_key(|(rank, _)| *rank);
        let mut reservations = owners.clone();
        let mut live = owners.clone();
        for (_, action) in events {
            let before = table.scope_witness(scope);
            let evicted = match action {
                Action::Withdraw(id) => {
                    owners.remove(&id);
                    let retired = table.retire_owner(id).unwrap();
                    assert_eq!(retired.scope, scope);
                    assert!(table.retire_owner(id).is_none());
                    retired.evicted.into_iter().collect::<Vec<_>>()
                }
                Action::Release(id, receipt) => {
                    reservations.remove(&id);
                    let evicted = table.release_leases(receipt).unwrap();
                    assert_eq!(table.scope_witness(scope), before);
                    evicted
                }
                Action::Capture => {
                    let child = table.fork_scope(scope).unwrap();
                    readers.push((child, owners.clone()));
                    vec![]
                }
            };
            let snapshot = table.scope_snapshot(scope).unwrap();
            assert_eq!(snapshot.dependencies.iter().copied().collect::<HashSet<_>>(), owners);
            assert_eq!(table.scope_reachable_binding_ids(scope).into_iter().collect::<HashSet<_>>(), owners);
            let mut next: HashSet<_> = owners.union(&reservations).copied().collect();
            for (reader, frozen) in &readers {
                assert_eq!(&table.scope_reachable_binding_ids(*reader).into_iter().collect::<HashSet<_>>(), frozen);
                next.extend(frozen.iter().copied());
            }
            let expected: HashSet<_> = live.difference(&next).copied().collect();
            assert_eq!(evicted.len(), expected.len());
            assert_eq!(evicted.iter().map(|entry| entry.id).collect::<HashSet<_>>(), expected);
            assert_eq!(table.iter_live().map(|entry| entry.id).collect::<HashSet<_>>(), next);
            assert_indexes(&table);
            live = next;
        }
        if reverse_readers {
            readers.reverse();
        }
        while let Some((reader, _)) = readers.pop() {

            for entry in table.retire_scope(reader).unwrap().bindings {
                assert!(live.remove(&entry.id));
            }
            let remaining = readers.iter().flat_map(|(_, frozen)| frozen.iter().copied()).collect::<HashSet<_>>();
            assert_eq!(live, remaining);
            assert_indexes(&table);
        }
        assert!(table.is_empty() && live.is_empty());
    }
}

#[test]
fn host_owner_counter_refusal_preserves_binding_and_snapshot() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let existing = table.bind_in(scope, entry("existing", 1)).unwrap();
    table.revision = u64::MAX;
    let before = table.scope_snapshot(scope).unwrap();
    let witness = table.scope_witness(scope);
    assert!(matches!(
        table.bind_in_with_scope_snapshot(scope, entry("refused", 3)),
        Err(BindingScopeMutationError::Selection(
            BindingPromotionError::MutationWitnessExhausted { advances: 2, .. }
        ))
    ));
    assert!(table.get(SessionVarId::from_extract(3)).is_none());
    assert!(matches!(
        table.retire_owner_with_scope_snapshot(scope, existing),
        Err(BindingPromotionError::MutationWitnessExhausted { advances: 1, .. })
    ));
    assert!(table.get(existing).is_some());
    assert_eq!(table.scope_witness(scope), witness);
    assert_eq!(table.scope_snapshot(scope).unwrap(), before);
    assert_indexes(&table);
}

#[test]
fn persistent_membership_roots_share_append_and_unchanged_capture_custody() {
    let mut table = BindingTable::new();
    let owner = table.mint_isolated();
    let first = table.bind_in(owner, entry("first", 1)).unwrap();
    let old = table.fork_scope(owner).unwrap();
    assert!(table.tips[&old]
        .retained
        .ptr_eq(&table.capturable_membership[&owner].retained));
    assert_eq!(table.lease_count(first), 1);
    let second = table.bind_in(owner, entry("second", 2)).unwrap();
    let latest = table.fork_scope(owner).unwrap();
    assert_eq!(table.scope_reachable_binding_ids(old), vec![first]);
    assert_eq!(
        table.scope_reachable_binding_ids(latest),
        vec![first, second]
    );
    assert_eq!(
        table.lease_count(first),
        1,
        "append reuses exact existing physical custody"
    );
    assert_eq!(table.lease_count(second), 1);
    let unchanged = table.fork_scope(owner).unwrap();
    assert!(table.tips[&unchanged]
        .retained
        .ptr_eq(&table.tips[&latest].retained));
    assert!(table.tips[&unchanged]
        .source_instances
        .ptr_eq(&table.tips[&latest].source_instances));
    assert!(Arc::ptr_eq(
        &table.tips[&unchanged].leases,
        &table.tips[&latest].leases
    ));
    let grandchild = table.fork_scope(old).unwrap();
    assert!(table.tips[&grandchild]
        .retained
        .ptr_eq(&table.tips[&old].retained));
    assert_eq!(table.scope_reachable_binding_ids(grandchild), vec![first]);

    assert!(table.retire_scope(owner).unwrap().bindings.is_empty());
    for scope in [old, grandchild, latest] {
        assert!(table.retire_scope(scope).unwrap().bindings.is_empty());
    }

    assert_eq!(table.retire_scope(unchanged).unwrap().bindings.len(), 2);
    assert!(table.capturable_membership.is_empty());
    assert_indexes(&table);
}

#[test]
fn immutable_identity_reinsertion_is_idempotent_and_conflicts_are_atomic() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let foreign = table.mint_isolated();
    let id = table.bind_in(scope, entry("answer", 1)).unwrap();
    let revision = table.mutation_revision();
    let witness = table.scope_witness(scope);
    assert_eq!(table.bind_in(scope, entry("answer", 1)), Ok(id));
    assert_eq!(table.mutation_revision(), revision);
    assert_eq!(table.scope_witness(scope), witness);
    for change in 0..8 {
        let mut changed = entry("answer", 1);
        let changed_scope = if change == 0 { foreign } else { scope };
        match change {
            1 => changed.name = BindingName("other".into()),
            2 => changed.module = SessionModule::val(Generation(2)),
            3 => {
                changed.value.handle = PreparedHandle::new(ValueHandle(1), RuntimeRep::UnliftedRef)
            }
            4 => changed.value.handle = PreparedHandle::new(ValueHandle(2), RuntimeRep::LiftedRef),
            5 => changed.value.identity.record_parent = Some("Record".into()),
            6 => changed.type_display = None,
            7 => changed.defining_expr = None,
            _ => {}
        }
        assert_eq!(
            table.bind_in(changed_scope, changed),
            Err(BindingScopeMutationError::Identity(BindingIdentityError {
                id
            }))
        );
        assert_eq!(table.mutation_revision(), revision);
        assert_eq!(table.scope_witness(scope), witness);
        assert_eq!(table.resolve_in(scope, "answer").unwrap().id, id);
        assert!(table.resolve_in(foreign, "answer").is_none());
        assert_indexes(&table);
    }
    table.remove_current_in(scope, "answer");
    let hidden_revision = table.mutation_revision();
    table.bind_in(scope, entry("answer", 1)).unwrap();
    assert!(table.resolve_in(scope, "answer").is_none());
    assert_eq!(table.mutation_revision(), hidden_revision);
}

#[test]
fn witnesses_follow_owner_mutations_without_invalidating_frozen_siblings() {
    let mut table = BindingTable::new();
    let parent = table.mint_isolated();
    let sibling = table.mint_isolated();
    let first = table.bind_in(parent, entry("answer", 1)).unwrap();
    let child = table.fork_scope(parent).unwrap();
    let frozen = table.scope_witness(child);
    let parent_before = table.scope_witness(parent);
    table.bind_in(parent, entry("answer", 2)).unwrap();
    assert_ne!(table.scope_witness(parent), parent_before);
    assert_eq!(table.scope_witness(child), frozen);
    table.bind_in(sibling, entry("answer", 3)).unwrap();
    assert_eq!(table.scope_witness(child), frozen);
    let leased_revision = table.mutation_revision();
    let shares = table.acquire_leases([first]);
    assert!(table.release_leases(shares).unwrap().is_empty());
    assert_eq!(table.mutation_revision(), leased_revision);
    let child_before = table.scope_witness(child);
    table.remove_current_in(child, "answer");
    assert_ne!(table.scope_witness(child), child_before);
    let hidden = table.scope_witness(child);
    table.remove_current_in(child, "answer");
    assert_eq!(table.scope_witness(child), hidden);
    let dependency_before = table.scope_witness(child);
    assert!(table.retain_scope_dependencies(parent, child));
    assert_ne!(table.scope_witness(child), dependency_before);
    let before_retirement = table.scope_witness(child);
    table.retire_scope(parent).unwrap();
    assert_eq!(table.scope_witness(child), before_retirement);
    assert!(table.get(first).is_some());
    assert_indexes(&table);
    table.retire_scope(child).unwrap();
    assert!(table.get(first).is_none());
    assert_indexes(&table);
}

#[test]
fn publication_validates_the_same_first_invalid_head_at_preflight_and_install() {
    use BindingPromotionError::{DuplicateName, MissingOrForeignBinding, NotCurrentInSource};
    let mut table = BindingTable::new();
    let source = table.mint_isolated();
    let target = table.mint_isolated();
    let hidden = table.bind_in(source, entry("x", 1)).unwrap();
    let x = table.bind_in(source, entry("x", 2)).unwrap();
    let y = table.bind_in(source, entry("y", 3)).unwrap();
    let foreign = table.bind_in(target, entry("x", 4)).unwrap();
    let missing = SessionVarId::from_extract(5);
    let alphabet = [x, y, hidden, foreign, missing];
    // Every ordering up to one more than the number of valid heads,
    // including a duplicate after an unrelated winning head.
    for len in 0..=3 {
        for mut ordinal in 0..alphabet.len().pow(len) {
            let ids: Vec<_> = (0..len)
                .map(|_| {
                    let id = alphabet[ordinal % alphabet.len()];
                    ordinal /= alphabet.len();
                    id
                })
                .collect();
            let expected = ids.iter().enumerate().try_for_each(|(i, &id)| {
                if id == hidden {
                    Err(NotCurrentInSource)
                } else if id != x && id != y {
                    Err(MissingOrForeignBinding)
                } else if ids[..i].contains(&id) {
                    Err(DuplicateName)
                } else {
                    Ok(())
                }
            });
            assert_eq!(
                table.validate_exact_publication_in(source, target, &ids, &[]),
                expected,
                "{ids:?}"
            );
            assert_eq!(
                table
                    .prepare_exact_publication_in(source, target, &ids, &[])
                    .map(drop),
                expected,
                "{ids:?}"
            );
        }
    }
    table.retire_scope(target).unwrap();
    assert_eq!(
        table.validate_exact_publication_in(source, target, &[x], &[]),
        Err(MissingOrForeignBinding)
    );
}

#[test]
fn promotion_and_final_release_keep_witnesses_and_indexes_complete() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let target = table.mint_isolated();
    let id = table.bind_in(scope, entry("source", 1)).unwrap();
    let before = table.scope_witness(target);
    let revision = table.mutation_revision();
    assert!(table
        .promote_exact_bindings_in(scope, target, &[SessionVarId::from_extract(99)])
        .is_err());
    assert_eq!(table.mutation_revision(), revision);
    table
        .promote_exact_bindings_in(scope, target, &[id])
        .unwrap();
    assert_ne!(table.scope_witness(target), before);
    table.retire_scope(scope).unwrap();
    assert!(table.get(id).is_some());
    assert_indexes(&table);
    table.retire_scope(target).unwrap();
    assert!(table.get(id).is_none());
    assert_indexes(&table);
}

#[test]
fn exhausted_revisions_disable_witnesses_without_reusing_an_identity() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    table.revision = u64::MAX;
    let id = table.bind_in(scope, entry("answer", 1)).unwrap();
    assert_eq!(table.mutation_revision(), None);
    assert_eq!(table.scope_witness(scope), None);
    assert_eq!(table.bind_in(scope, entry("answer", 1)), Ok(id));
    assert_eq!(table.mutation_revision(), None);
    assert_indexes(&table);
}

#[test]
fn frozen_exact_ids_exclude_later_ancestor_and_sibling_bindings() {
    let mut table = BindingTable::new();
    let parent = table.mint_isolated();
    let sibling = table.mint_isolated();
    let parent_id = table.bind_in(parent, entry("parent", 1)).unwrap();
    let sibling_entry = entry("sibling", 2);
    let sibling_id = sibling_entry.id;
    let sibling_identity = sibling_entry.value.identity.clone();
    table.bind_in(sibling, sibling_entry).unwrap();
    let child = table.fork_scope(parent).unwrap();
    let witness = table.scope_witness(child);
    assert_eq!(table.scope_witness(child), witness);
    assert_eq!(table.scope_reachable_binding_ids(child), vec![parent_id]);
    assert!(!table
        .scope_reachable_binding_ids(parent)
        .contains(&sibling_id));
    let mut foreign = entry("foreign", 3);
    foreign.module = SessionModule::val(Generation(1));
    foreign.value.identity = sibling_identity.clone();
    table.bind_in(sibling, foreign).unwrap();
    table.bind_in(parent, entry("later", 4)).unwrap();
    assert!(table
        .resolve_exact_prepared_in(child, &sibling_identity, 1)
        .is_none());
    assert_eq!(table.scope_witness(child), witness);
    let grandchild = table.fork_scope(child).unwrap();
    assert_eq!(
        table.scope_reachable_binding_ids(grandchild),
        vec![parent_id]
    );
    let empty_parent = table.mint_isolated();
    let target = table.fork_scope(empty_parent).unwrap();
    assert!(table.retain_scope_dependencies(child, target));
    assert_eq!(table.scope_reachable_binding_ids(target), vec![parent_id]);
}

#[test]
fn world_fork_rejects_hidden_name_even_when_exact_binding_survives() {
    let mut table = BindingTable::new();
    let parent = table.mint_isolated();
    let id = table.bind_in(parent, entry("x", 1)).unwrap();
    let before = table.scope_snapshot(parent).unwrap();
    assert_eq!(table.resolve_in(parent, "x").unwrap().id, id);

    let changes = table
        .prepare_declaration_binding_changes_in(parent, &["x".into()])
        .unwrap();
    table.reserve_declaration(None, changes).unwrap().commit();
    assert!(table.resolve_in(parent, "x").is_none());
    assert_eq!(table.scope_reachable_binding_ids(parent), vec![id]);

    assert_eq!(
        table.fork_world_execution_scope(parent, &before),
        Err(BindingPromotionError::UnverifiableSourceSelection)
    );
    assert_eq!(table.scope_count(), 2);
    assert_eq!(table.lease_count(id), 0);
    let after = table.scope_snapshot(parent).unwrap();
    let child = table.fork_world_execution_scope(parent, &after).unwrap();
    assert!(table.resolve_in(child, "x").is_none());
    assert_eq!(table.scope_reachable_binding_ids(child), vec![id]);
}

#[test]
fn local_placement_of_the_same_inherited_winner_changes_world_admission() {
    let mut table = BindingTable::new();
    let root = ScopeId::ROOT;
    let id = table.bind_in(root, entry("x", 9)).unwrap();
    let target = table.fork_scope(root).unwrap();
    let sibling = table.fork_scope(root).unwrap();
    let inherited = table.scope_snapshot(target).unwrap();
    let prepared = table
        .prepare_exact_publication_in(root, target, &[id], &[])
        .unwrap();
    let (_, projected) = table
        .prepared_promotion_projection(&prepared)
        .unwrap()
        .into_scope_facts()
        .unwrap();
    assert!(inherited
        .visible_bindings()
        .eq(projected.visible_bindings()));
    assert_eq!(inherited.dependencies, projected.dependencies);
    assert_ne!(inherited, projected);
    table.reserve_promotion(prepared).unwrap().commit();
    assert_eq!(table.scope_snapshot(target).unwrap(), projected);
    assert_eq!(
        table.fork_world_execution_scope(target, &inherited),
        Err(BindingPromotionError::UnverifiableSourceSelection)
    );

    // Earlier local writes outrank an inherited winner but cannot replace
    // the same binding when it is already placed in this scope.
    table.bind_in(target, entry("x", 1)).unwrap();
    let local = table.bind_in(sibling, entry("x", 2)).unwrap();
    assert_eq!(table.resolve_in(target, "x").unwrap().id, id);
    assert_eq!(table.resolve_in(sibling, "x").unwrap().id, local);
}

#[test]
fn private_selection_refuses_name_drift_at_both_freeze_and_publication() {
    let mut table = BindingTable::new();
    let public = table.mint_isolated();
    let id = table.bind_in(public, entry("x", 1)).unwrap();
    let admitted = table.scope_snapshot(public).unwrap();
    let private = table.fork_world_execution_scope(public, &admitted).unwrap();
    let before = table.scope_snapshot(private).unwrap();
    let stale = table
        .freeze_world_bindings(&admitted, &before, &[])
        .unwrap();
    table.remove_current_in(private, "x");
    assert_eq!(table.scope_reachable_binding_ids(private), vec![id]);
    assert!(matches!(
        table.freeze_world_bindings(&admitted, &before, &[]),
        Err(BindingPromotionError::ConflictingSourceOrigin)
    ));
    assert!(matches!(
        table.prepare_world_publication(&stale, WorldDeclarationChanges::Unchanged),
        Err(BindingPromotionError::ConflictingSourceOrigin)
    ));
    assert_eq!(table.scope_snapshot(public).unwrap(), admitted);

    // An accepted private native suffix alone cannot publish a private mask.
    let after = table.scope_snapshot(private).unwrap();
    let current = table.freeze_world_bindings(&admitted, &after, &[]).unwrap();
    let prepared = table
        .prepare_world_publication(&current, WorldDeclarationChanges::Unchanged)
        .unwrap();
    table.reserve_promotion(prepared).unwrap().commit();
    assert_eq!(table.scope_snapshot(public).unwrap(), admitted);
}

#[test]
fn fork_refuses_dead_stale_foreign_and_exhausted_before_issuance() {
    let mut table = BindingTable::new();
    let parent = table.mint_isolated();
    let mut other = BindingTable::new();
    assert_eq!(other.mint_isolated(), parent);
    let foreign = other.scope_snapshot(parent).unwrap();
    let before = table.scope_snapshot(parent).unwrap();
    assert_eq!(
        table.fork_world_execution_scope(parent, &foreign),
        Err(BindingPromotionError::UnverifiableSourceSelection)
    );
    let first = table.bind_in(parent, entry("first", 1)).unwrap();
    let reader = table.fork_scope(parent).unwrap();
    assert_eq!(reader, ScopeId(parent.0 + 1));
    let second = table.bind_in(parent, entry("second", 2)).unwrap();
    let next_tip = table.next_tip;
    let revision = table.mutation_revision();
    assert_eq!(
        table.fork_world_execution_scope(parent, &before),
        Err(BindingPromotionError::UnverifiableSourceSelection)
    );
    table.leases.insert(second, NonZeroUsize::MAX);
    assert_eq!(
        table.fork_scope(parent),
        Err(BindingPromotionError::LeaseCountExhausted)
    );
    table.leases.remove(&second);
    assert_eq!(table.scope_count(), 3);
    assert_eq!(table.next_tip, next_tip);
    assert_eq!(table.mutation_revision(), revision);
    assert_eq!(table.lease_count(first), 1);
    let retry = table.fork_scope(parent).unwrap();
    assert_eq!(retry, ScopeId(reader.0 + 1));
    assert_eq!(table.lease_count(first), 1);
    assert_eq!(
        table.lease_count(second),
        1,
        "refusal preserves the pending delta"
    );
    let current = table.scope_snapshot(parent).unwrap();
    let drained = table.retire_scope(parent).unwrap();
    assert!(table.resolve_in(parent, "second").is_none());
    assert_eq!(
        table.fork_scope(parent),
        Err(BindingPromotionError::DeadScope(parent))
    );
    assert_eq!(
        table.fork_world_execution_scope(parent, &current),
        Err(BindingPromotionError::DeadScope(parent))
    );
    assert!(drained.bindings.is_empty());
    assert!(table.is_live(reader));
    assert!(table.resolve_in(reader, "second").is_none());
    assert_eq!(table.resolve_in(retry, "second").unwrap().id, second);

    assert!(table.retire_scope(reader).unwrap().bindings.is_empty());

    assert_eq!(table.retire_scope(retry).unwrap().bindings.len(), 2);
    assert!(table.is_empty());
}

#[test]
fn persistent_name_roots_keep_hiding_and_reader_winners_exact() {
    let mut table = BindingTable::new();
    let parent = table.mint_isolated();
    let original = table.bind_in(parent, entry("answer", 1)).unwrap();
    let child = table.fork_scope(parent).unwrap();
    assert!(table.tips[&child]
        .inherited_names
        .ptr_eq(&table.scopes[&parent].names));
    let unchanged = table.fork_scope(child).unwrap();
    assert!(table.tips[&unchanged]
        .inherited_names
        .ptr_eq(&table.tips[&child].inherited_names));

    let local = table.bind_in(child, entry("answer", 4)).unwrap();

    let shadowed = table.fork_scope(child).unwrap();
    assert_eq!(table.resolve_in(shadowed, "answer").unwrap().id, local);
    assert_eq!(table.resolve_in(unchanged, "answer").unwrap().id, original);

    table.remove_current_in(child, "answer");
    assert!(table.resolve_in(child, "answer").is_none());

    let hidden = table.fork_scope(child).unwrap();
    assert!(table.resolve_in(hidden, "answer").is_none());
    let newer = table.bind_in(child, entry("answer", 5)).unwrap();

    let latest = table.fork_scope(child).unwrap();
    assert_eq!(table.resolve_in(latest, "answer").unwrap().id, newer);
    assert_eq!(table.resolve_in(shadowed, "answer").unwrap().id, local);
    assert!(table.resolve_in(hidden, "answer").is_none());
    assert!(
        table.retire_owner(newer).unwrap().evicted.is_none(),
        "latest reader keeps its exact owner"
    );

    let restored = table.fork_scope(child).unwrap();
    assert_eq!(table.resolve_in(restored, "answer").unwrap().id, original);
    assert_eq!(table.resolve_in(latest, "answer").unwrap().id, newer);
    for scope in [parent, child, unchanged, shadowed, hidden, latest, restored] {
        table.retire_scope(scope).unwrap();
    }
    assert!(table.is_empty());
    assert_eq!(table.scope_count(), 1);
}

#[test]
fn persistent_names_freeze_siblings_before_and_after_changes() {
    let mut table = BindingTable::new();
    let parent = table.mint_isolated();
    let source = table.mint_isolated();
    let inherited = table.bind_in(parent, entry("answer", 10)).unwrap();
    let before = table.fork_scope(parent).unwrap();
    let before_witness = table.scope_witness(before).unwrap();
    let extra = table.bind_in(parent, entry("progress", 11)).unwrap();
    let target = table.fork_scope(parent).unwrap();
    assert_eq!(table.scope_witness(before), Some(before_witness));
    assert!(table.resolve_in(before, "progress").is_none());
    assert_eq!(table.resolve_in(target, "progress").unwrap().id, extra);
    assert_eq!(table.resolve_in(target, "answer").unwrap().id, inherited);
    let newer = table.bind_in(target, entry("answer", 99)).unwrap();
    let old_reader = table.fork_scope(target).unwrap();
    let promoted = table.bind_in(source, entry("answer", 5)).unwrap();
    table
        .promote_exact_bindings_in(source, target, &[promoted])
        .unwrap();

    let promoted_reader = table.fork_scope(target).unwrap();
    assert_eq!(table.resolve_in(old_reader, "answer").unwrap().id, newer);
    assert_eq!(
        table.resolve_in(promoted_reader, "answer").unwrap().id,
        promoted
    );

    for scope in [parent, target, source, before, old_reader, promoted_reader] {
        table.retire_scope(scope).unwrap();
    }
    assert!(table.is_empty());
    assert_eq!(table.scope_count(), 1);
}

#[test]
fn local_witness_changes_for_removed_and_hidden_names_with_retained_roots() {
    for inherited in [false, true] {
        let mut table = BindingTable::new();
        let parent = table.mint_isolated();
        let retained = table.bind_in(parent, entry("retained", 211)).unwrap();
        let scope = if inherited {
            table.fork_scope(parent).unwrap()
        } else {
            parent
        };
        table.bind_in(scope, entry("observation", 212)).unwrap();
        let issued = table.scope_snapshot(scope).unwrap();
        let cache = table.scope_witness(scope).unwrap();
        assert_eq!(table.resolve_in(scope, "retained").unwrap().id, retained);
        table.remove_current_in(scope, "retained");
        assert!(table.resolve_in(scope, "retained").is_none());
        let observed = table.scope_snapshot(scope).unwrap();
        assert_eq!(issued.dependencies, observed.dependencies);
        assert!(observed.dependencies.contains(&retained));
        assert_eq!(issued.available_sources(), observed.available_sources());
        assert_ne!(issued.names, observed.names);
        assert_ne!(issued, observed);
        assert_ne!(cache, table.scope_witness(scope).unwrap());
    }
}

#[test]
fn promoted_names_are_local_for_generation_order_until_forked() {
    let mut table = BindingTable::new();
    let base = table.bind(entry("x", 100)).unwrap();
    let source = table.fork_scope(ScopeId::ROOT).unwrap();
    let target = table.fork_scope(ScopeId::ROOT).unwrap();
    let sibling = table.fork_scope(target).unwrap();

    // A new local name outranks any inherited generation.
    let promoted = table.bind_in(source, entry("x", 80)).unwrap();
    let prepared = table
        .prepare_exact_publication_in(source, target, &[promoted], &[])
        .unwrap();
    let projected = prepared.names.after.clone();
    let projection = table.prepared_promotion_projection(&prepared).unwrap();
    let selected = projection
        .visible_changes()
        .map(|(_, winner)| {
            let winner = winner.unwrap();
            (winner.id, winner.scope)
        })
        .collect::<Vec<_>>();
    assert_eq!(selected, [(promoted, source)]);
    assert_eq!(table.scope_binding_count(target), 0);
    table.reserve_promotion(prepared).unwrap().commit();
    assert!(projected.ptr_eq(&table.scopes[&target].names));
    assert_eq!(table.scope_binding_count(target), 1);

    // An older resumed bind loses to a promotion in this receiving scope.
    // The same promotion is inherited by its reader, so a lower generation
    // there can still shadow it.
    let older = table.bind_in(target, entry("x", 70)).unwrap();
    assert_eq!(table.resolve_in(target, "x").unwrap().id, promoted);
    assert_eq!(
        table.validate_exact_publication_in(target, sibling, &[older], &[]),
        Err(BindingPromotionError::NotCurrentInSource)
    );
    assert_eq!(
        table.validate_exact_publication_in(target, sibling, &[promoted], &[]),
        Err(BindingPromotionError::MissingOrForeignBinding)
    );
    let reader = table.fork_scope(target).unwrap();
    assert_eq!(table.scope_binding_count(reader), 0);
    let local = table.bind_in(reader, entry("x", 30)).unwrap();
    assert_eq!(table.resolve_in(reader, "x").unwrap().id, local);
    let latest = table.bind_in(reader, entry("x", 31)).unwrap();
    assert_eq!(table.resolve_in(reader, "x").unwrap().id, latest);
    assert_eq!(table.scope_binding_count(reader), 1);
    table.retire_owner(latest).unwrap();
    assert_eq!(table.scope_binding_count(reader), 0);
    assert_eq!(table.resolve_in(reader, "x").unwrap().id, promoted);
    assert!(table.scope_reachable_binding_ids(reader).contains(&local));

    table.remove_current_in(target, "x");
    table.retire_owner(older).unwrap();
    assert!(table.resolve_in(target, "x").is_none());
    let fresh = table.fork_scope(target).unwrap();
    assert!(table.resolve_in(fresh, "x").is_none());
    assert_eq!(table.resolve_in(sibling, "x").unwrap().id, base);
    assert_eq!(table.resolve_in(reader, "x").unwrap().id, promoted);
    for scope in [target, source, sibling, reader, fresh] {
        table.retire_scope(scope).unwrap();
    }
    assert_eq!(table.resolve("x").unwrap().id, base);
    assert_eq!(table.len(), 1);
}

#[test]
fn only_issued_scopes_can_bind_prepare_or_publish_even_when_empty() {
    let mut table = BindingTable::new();
    let root = ScopeId::ROOT;
    let value = table.bind(entry("x", 1)).unwrap();
    let root_view = table.scope_snapshot(root).unwrap();
    let root_witness = table.scope_witness(root);
    let unissued = ScopeId(table.next_scope);
    let initial_revision = table.mutation_revision();
    assert_eq!(table.scope_count(), 1);
    assert!(table.is_live(root));
    assert!(table.retire_scope(root).is_none());
    assert!(table.retire_scope(unissued).is_none());
    assert_eq!(table.mutation_revision(), initial_revision);
    assert_eq!(table.resolve("x").unwrap().id, value);

    fn assert_dead(table: &mut BindingTable, scope: ScopeId, value: SessionVarId) {
        let revision = table.mutation_revision();
        let count = table.scope_count();
        let dead = BindingPromotionError::DeadScope(scope);
        assert!(!table.is_live(scope));
        assert!(table.scope_witness(scope).is_none());
        assert!(table.scope_snapshot(scope).is_err());
        assert!(table.resolve_in(scope, "x").is_none());
        assert!(table.iter_current_in(scope).is_empty());
        assert!(table.scope_reachable_binding_ids(scope).is_empty());
        assert_eq!(table.fork_scope(scope), Err(dead));
        assert_eq!(
            table.bind_in(scope, entry("x", 2)),
            Err(BindingScopeMutationError::Selection(dead))
        );
        assert_eq!(
            table.bind_in_with_scope_snapshot(scope, entry("x", 3)),
            Err(BindingScopeMutationError::Selection(dead))
        );
        assert_eq!(
            table
                .prepare_declaration_binding_changes_in(scope, &[])
                .map(drop),
            Err(dead)
        );
        for (source, target) in [(scope, ScopeId::ROOT), (ScopeId::ROOT, scope)] {
            assert_eq!(
                table
                    .prepare_exact_publication_in(source, target, &[], &[])
                    .map(drop),
                Err(BindingPromotionError::MissingOrForeignBinding)
            );
        }
        assert_eq!(
            table
                .prepare_exact_publication_in(ScopeId::ROOT, scope, &[value], &[])
                .map(drop),
            Err(BindingPromotionError::MissingOrForeignBinding)
        );
        assert_eq!(table.scope_count(), count);
        assert_eq!(table.mutation_revision(), revision);
        assert_eq!(table.len(), 1);
    }

    assert_dead(&mut table, unissued, value);
    let scope = table.mint_isolated();
    assert_eq!(scope, unissued);
    assert_eq!(table.scope_count(), 2);
    assert!(table.is_live(scope));
    assert!(table.scope_snapshot(scope).unwrap().dependencies.is_empty());
    assert!(table.resolve_in(scope, "x").is_none());
    let promotion = table
        .prepare_exact_publication_in(root, scope, &[value], &[])
        .unwrap();
    let declaration = table
        .prepare_declaration_binding_changes_in(scope, &[])
        .unwrap();
    let empty = table.retire_scope(scope).unwrap();
    assert!(empty.bindings.is_empty() && empty.source_instances.is_empty());
    let retired_revision = table.mutation_revision();
    assert!(table.retire_scope(scope).is_none());
    assert!(matches!(
        table.prepared_promotion_projection(&promotion),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(matches!(
        table.reserve_promotion(promotion),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(matches!(
        table.reserve_declaration(None, declaration),
        Err(BindingPromotionError::UnverifiableSourceSelection)
    ));
    assert_eq!(table.mutation_revision(), retired_revision);
    assert_eq!(table.lease_count(value), 0);
    assert_dead(&mut table, scope, value);
    let fresh = table.fork_scope(root).unwrap();
    assert!(fresh > scope);
    assert!(!table.is_live(scope));
    assert_eq!(table.resolve_in(fresh, "x").unwrap().id, value);
    assert_eq!(table.scope_snapshot(root).unwrap(), root_view);
    assert_eq!(table.scope_witness(root), root_witness);
    assert_eq!(table.scope_count(), 2);
    assert!(table.retire_scope(fresh).unwrap().bindings.is_empty());
    assert_eq!(table.scope_count(), 1);
    assert_eq!(table.lease_count(value), 0);
}

#[test]
fn frozen_winners_follow_the_issuing_fork_across_public_rebase() {
    let mut table = BindingTable::new();
    let public = table.mint_isolated();
    let inherited = table.bind_in(public, entry("original", 1)).unwrap();
    let admitted = table.scope_snapshot(public).unwrap();
    let private = table.fork_world_execution_scope(public, &admitted).unwrap();
    let old = table.bind_in(private, entry("z", 2)).unwrap();
    let a = table.bind_in(private, entry("a", 3)).unwrap();
    let z = table.bind_in(private, entry("z", 4)).unwrap();
    let completed = table.scope_snapshot(private).unwrap();
    for (ids, expected) in [
        (
            vec![a, inherited],
            BindingPromotionError::MissingOrForeignBinding,
        ),
        (vec![a, old], BindingPromotionError::NotCurrentInSource),
        (vec![a, a], BindingPromotionError::DuplicateName),
    ] {
        assert_eq!(
            table
                .freeze_world_bindings(&admitted, &completed, &ids)
                .unwrap_err(),
            expected
        );
    }
    let sibling = table.fork_scope(public).unwrap();
    let other = table.scope_snapshot(sibling).unwrap();
    assert!(matches!(
        table.freeze_world_bindings(&other, &completed, &[z, a]),
        Err(BindingPromotionError::ConflictingSourceOrigin)
    ));
    let frozen = table
        .freeze_world_bindings(&admitted, &completed, &[z, a])
        .unwrap();
    assert_eq!(frozen.winners(), [("a".to_owned(), a), ("z".to_owned(), z)]);
    let intervening = table.bind_in(public, entry("intervening", 5)).unwrap();
    let prepared = table
        .prepare_world_publication(&frozen, WorldDeclarationChanges::Unchanged)
        .unwrap();
    table.reserve_promotion(prepared).unwrap().commit();
    for (name, id) in frozen.winners() {
        assert_eq!(table.resolve_in(public, name).unwrap().id, *id);
        assert!(table.resolve_in(sibling, name).is_none());
    }
    assert_eq!(
        table.resolve_in(public, "intervening").unwrap().id,
        intervening
    );
    table.retire_scope(private).unwrap();
    assert!(
        matches!(table.prepare_world_publication(&frozen, WorldDeclarationChanges::Unchanged),
        Err(BindingPromotionError::DeadScope(scope)) if scope == private)
    );
    assert_indexes(&table);
}
