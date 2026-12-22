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

fn alias_entry(
    table: &BindingTable,
    name: &str,
    generation: u64,
    source: SessionVarId,
) -> BindingEntry {
    let mut alias = entry(name, generation);
    alias.value.handle = table.get(source).unwrap().value.handle;
    alias
}

fn assert_indexes(table: &BindingTable) {
    let mut owned = HashMap::<ScopeId, HashSet<SessionVarId>>::new();
    let mut modules = HashMap::<SessionModule, usize>::new();
    for entry in table.live.values() {
        owned.entry(entry.scope).or_default().insert(entry.id);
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
fn alias_chains_and_overlap_follow_current_names_and_frozen_leases() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let frozen = tree.mint_isolated();
    let mut table = BindingTable::new();
    let source = table.bind_in(scope, entry("source", 1)).unwrap();
    let first = table
        .bind_alias_in(scope, alias_entry(&table, "first", 2, source), source)
        .unwrap()
        .0;
    let second = table
        .bind_alias_in(scope, alias_entry(&table, "second", 3, first), first)
        .unwrap()
        .0;
    let overlap = table
        .bind_alias_in(scope, alias_entry(&table, "overlap", 4, source), source)
        .unwrap()
        .0;
    table.seed_detached_scope(&tree, scope, frozen);
    assert_eq!(
        table.scope_reachable_binding_ids(&tree, frozen),
        vec![source, first, second, overlap],
    );

    table.remove_current_in(scope, "first");
    assert!(table.collect_observations().is_empty());
    assert!(
        table.get(first).is_some(),
        "dependent alias and frozen view retain first"
    );
    table.remove_current_in(scope, "second");
    table.remove_current_in(scope, "overlap");
    assert!(table.collect_observations().is_empty());
    assert_eq!(table.scope_reachable_binding_ids(&tree, frozen).len(), 4);
    tree.retire(frozen);
    assert!(table.drain_scope(frozen).is_empty());
    let released = table.collect_observations();
    assert_eq!(released.len(), 3);
    assert!(released.iter().all(|entry| entry.id != source));
    assert_eq!(table.resolve_in(&tree, scope, "source").unwrap().id, source);
    tree.retire(scope);
    assert_eq!(table.drain_scope(scope).len(), 1);
    assert!(table.is_empty());
}

#[test]
fn host_owner_commit_snapshots_follow_leased_and_retired_bindings() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let mut table = BindingTable::new();
    let (first, bound) = table
        .bind_in_with_scope_snapshot(&tree, scope, entry("first", 1))
        .unwrap();
    assert_eq!(*bound, table.scope_snapshot(&tree, scope).unwrap());
    let retained = tree.mint_isolated();
    table.seed_detached_scope(&tree, scope, retained);
    assert_eq!(table.lease_count(first), 1);
    let (cleanup, leased) = table
        .retire_owner_with_scope_snapshot(&tree, scope, first)
        .unwrap();
    assert!(cleanup.is_none());
    assert!(table.get(first).is_some());
    assert_eq!(*leased, table.scope_snapshot(&tree, scope).unwrap());

    let second = table.bind_in(scope, entry("second", 2)).unwrap();
    table.bind_in(scope, entry("observer", 3)).unwrap();
    let (cleanup, observed) = table
        .retire_owner_with_scope_snapshot(&tree, scope, second)
        .unwrap();
    assert_eq!(cleanup.unwrap().id, second);
    assert!(table.get(second).is_none());
    assert_eq!(*observed, table.scope_snapshot(&tree, scope).unwrap());
    assert_indexes(&table);
}

#[test]
fn host_owner_counter_refusal_preserves_aliases() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let mut table = BindingTable::new();
    let existing = table.bind_in(scope, entry("existing", 1)).unwrap();
    let alias = table
        .bind_alias_in(scope, alias_entry(&table, "alias", 2, existing), existing)
        .unwrap()
        .0;
    table.revision = u64::MAX;
    let before = table.scope_snapshot(&tree, scope).unwrap();
    let witness = table.scope_witness(&tree, scope);
    assert!(matches!(
        table.bind_in_with_scope_snapshot(&tree, scope, entry("refused", 3)),
        Err(BindingScopeMutationError::Selection(
            BindingPromotionError::MutationWitnessExhausted { advances: 2, .. }
        ))
    ));
    assert!(table.get(SessionVarId::from_extract(3)).is_none());
    assert!(matches!(
        table.retire_owner_with_scope_snapshot(&tree, scope, existing),
        Err(BindingPromotionError::MutationWitnessExhausted { advances: 1, .. })
    ));
    assert!(table.get(existing).is_some());
    assert!(table.observations.contains_key(&alias));
    assert_eq!(table.scope_witness(&tree, scope), witness);
    assert_eq!(table.scope_snapshot(&tree, scope).unwrap(), before);
    assert_indexes(&table);
}

#[test]
fn persistent_membership_roots_share_append_and_unchanged_capture_custody() {
    let mut tree = ScopeTree::new();
    let owner = tree.mint_isolated();
    let mut table = BindingTable::new();
    let first = table.bind_in(owner, entry("first", 1)).unwrap();
    let old = tree.mint_isolated();
    table.seed_detached_scope(&tree, owner, old);
    assert!(table.tips[&old]
        .retained
        .ptr_eq(&table.capturable_membership[&owner].retained));
    assert_eq!(table.lease_count(first), 1);
    let second = table.bind_in(owner, entry("second", 2)).unwrap();
    let latest = tree.mint_isolated();
    table.seed_detached_scope(&tree, owner, latest);
    assert_eq!(table.scope_reachable_binding_ids(&tree, old), vec![first]);
    assert_eq!(
        table.scope_reachable_binding_ids(&tree, latest),
        vec![first, second]
    );
    assert_eq!(
        table.lease_count(first),
        1,
        "append reuses exact existing physical custody"
    );
    assert_eq!(table.lease_count(second), 1);
    let unchanged = tree.mint_isolated();
    table.seed_detached_scope(&tree, owner, unchanged);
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
    let grandchild = tree.mint_isolated();
    table.seed_detached_scope(&tree, old, grandchild);
    assert!(table.tips[&grandchild]
        .retained
        .ptr_eq(&table.tips[&old].retained));
    assert_eq!(
        table.scope_reachable_binding_ids(&tree, grandchild),
        vec![first]
    );
    tree.retire(owner);
    assert!(table.drain_scope(owner).is_empty());
    for scope in [old, grandchild, latest] {
        tree.retire(scope);
        assert!(table.drain_scope(scope).is_empty());
    }
    tree.retire(unchanged);
    assert_eq!(table.drain_scope(unchanged).len(), 2);
    assert!(table.capturable_membership.is_empty());
    assert_indexes(&table);
}

#[test]
fn immutable_identity_reinsertion_is_idempotent_and_conflicts_are_atomic() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let foreign = tree.mint_isolated();
    let mut table = BindingTable::new();
    let id = table.bind_in(scope, entry("answer", 1)).unwrap();
    let revision = table.mutation_revision();
    let witness = table.scope_witness(&tree, scope);
    assert_eq!(table.bind_in(scope, entry("answer", 1)), Ok(id));
    assert_eq!(table.mutation_revision(), revision);
    assert_eq!(table.scope_witness(&tree, scope), witness);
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
            Err(BindingIdentityError { id })
        );
        assert_eq!(table.mutation_revision(), revision);
        assert_eq!(table.scope_witness(&tree, scope), witness);
        assert_eq!(table.resolve_in(&tree, scope, "answer").unwrap().id, id);
        assert!(table.resolve_in(&tree, foreign, "answer").is_none());
        assert_indexes(&table);
    }
    table.remove_current_in(scope, "answer");
    let hidden_revision = table.mutation_revision();
    table.bind_in(scope, entry("answer", 1)).unwrap();
    assert!(table.resolve_in(&tree, scope, "answer").is_none());
    assert_eq!(table.mutation_revision(), hidden_revision);
}

#[test]
fn witnesses_follow_owner_mutations_without_invalidating_frozen_siblings() {
    let mut tree = ScopeTree::new();
    let parent = tree.mint_isolated();
    let child = tree.mint_isolated();
    let sibling = tree.mint_isolated();
    let mut table = BindingTable::new();
    let first = table.bind_in(parent, entry("answer", 1)).unwrap();
    table.seed_detached_scope(&tree, parent, child);
    let frozen = table.scope_witness(&tree, child);
    let parent_before = table.scope_witness(&tree, parent);
    table.bind_in(parent, entry("answer", 2)).unwrap();
    assert_ne!(table.scope_witness(&tree, parent), parent_before);
    assert_eq!(table.scope_witness(&tree, child), frozen);
    table.bind_in(sibling, entry("answer", 3)).unwrap();
    assert_eq!(table.scope_witness(&tree, child), frozen);
    let leased_revision = table.mutation_revision();
    let shares = table.acquire_leases([first]);
    table.release_leases(shares);
    assert_eq!(table.mutation_revision(), leased_revision);
    let child_before = table.scope_witness(&tree, child);
    table.remove_current_in(child, "answer");
    assert_ne!(table.scope_witness(&tree, child), child_before);
    let hidden = table.scope_witness(&tree, child);
    table.remove_current_in(child, "answer");
    assert_eq!(table.scope_witness(&tree, child), hidden);
    let alias = alias_entry(&table, "page", 4, first);
    table.bind_alias_in(parent, alias, first).unwrap();
    let dependency_before = table.scope_witness(&tree, child);
    assert!(table.retain_scope_dependencies(&tree, parent, child));
    assert_ne!(table.scope_witness(&tree, child), dependency_before);
    let before_retirement = table.scope_witness(&tree, child);
    table.drain_scope(parent);
    assert_eq!(table.scope_witness(&tree, child), before_retirement);
    assert!(table.get(first).is_some());
    assert_indexes(&table);
    table.drain_scope(child);
    assert!(table.get(first).is_none());
    assert_indexes(&table);
}

#[test]
fn publication_validates_the_same_first_invalid_head_at_preflight_and_install() {
    use BindingPromotionError::{DuplicateName, MissingOrForeignBinding, NotCurrentInSource};
    let mut tree = ScopeTree::new();
    let source = tree.mint_isolated();
    let target = tree.mint_isolated();
    let mut table = BindingTable::new();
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
                table.validate_exact_publication_in(&tree, source, target, &ids, &[]),
                expected,
                "{ids:?}"
            );
            assert_eq!(
                table
                    .prepare_exact_publication_in(&tree, source, target, &ids, &[])
                    .map(drop),
                expected,
                "{ids:?}"
            );
        }
    }
    tree.retire(target);
    assert_eq!(
        table.validate_exact_publication_in(&tree, source, target, &[x], &[]),
        Err(MissingOrForeignBinding)
    );
}

#[test]
fn observation_promotion_and_final_release_keep_witnesses_and_indexes_complete() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let target = tree.mint_isolated();
    let mut table = BindingTable::new();
    let source = table.bind_in(scope, entry("source", 1)).unwrap();
    let before = table.scope_witness(&tree, scope);
    let id = table
        .bind_alias_in(scope, alias_entry(&table, "observation", 2, source), source)
        .unwrap()
        .0;
    assert_ne!(table.scope_witness(&tree, scope), before);
    let before = table.scope_witness(&tree, scope);
    table.preserve_observations(&[id.var()]);
    assert_ne!(table.scope_witness(&tree, scope), before);
    let before = table.scope_witness(&tree, target);
    let revision = table.mutation_revision();
    assert!(table
        .promote_exact_bindings_in(scope, target, &[SessionVarId::from_extract(99)])
        .is_err());
    assert_eq!(table.mutation_revision(), revision);
    table
        .promote_exact_bindings_in(scope, target, &[id])
        .unwrap();
    assert_ne!(table.scope_witness(&tree, target), before);
    table.drain_scope(scope);
    assert!(table.get(id).is_some());
    assert_indexes(&table);
    table.drain_scope(target);
    assert!(table.get(id).is_none());
    assert_indexes(&table);
}

#[test]
fn exhausted_revisions_disable_witnesses_without_reusing_an_identity() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let mut table = BindingTable::new();
    table.revision = u64::MAX;
    let id = table.bind_in(scope, entry("answer", 1)).unwrap();
    assert_eq!(table.mutation_revision(), None);
    assert_eq!(table.scope_witness(&tree, scope), None);
    assert_eq!(table.bind_in(scope, entry("answer", 1)), Ok(id));
    assert_eq!(table.mutation_revision(), None);
    assert_indexes(&table);
}

#[test]
fn frozen_exact_ids_cannot_gain_later_ancestor_dependencies_or_sibling_aliases() {
    let mut tree = ScopeTree::new();
    let parent = tree.mint_isolated();
    let child = tree.mint_isolated();
    let sibling = tree.mint_isolated();
    let mut table = BindingTable::new();
    let parent_id = table.bind_in(parent, entry("parent", 1)).unwrap();
    let sibling_entry = entry("sibling", 2);
    let sibling_id = sibling_entry.id;
    let sibling_identity = sibling_entry.value.identity.clone();
    table.bind_in(sibling, sibling_entry).unwrap();
    table.seed_detached_scope(&tree, parent, child);
    let witness = table.scope_witness(&tree, child);
    assert_eq!(table.scope_witness(&tree, child), witness);
    assert_eq!(
        table.scope_reachable_binding_ids(&tree, child),
        vec![parent_id]
    );
    assert!(!table
        .scope_reachable_binding_ids(&tree, parent)
        .contains(&sibling_id));
    let mut alias = entry("foreign_alias", 3);
    alias.module = SessionModule::val(Generation(1));
    alias.value.identity = sibling_identity.clone();
    table.bind_in(sibling, alias).unwrap();
    assert!(table
        .resolve_exact_prepared_in(&tree, child, &sibling_identity, 1)
        .is_none());
    assert_eq!(table.scope_witness(&tree, child), witness);
    let grandchild = tree.mint_isolated();
    table.seed_detached_scope(&tree, child, grandchild);
    assert_eq!(
        table.scope_reachable_binding_ids(&tree, grandchild),
        vec![parent_id]
    );
    let target = tree.mint_isolated();
    let empty_parent = tree.mint_isolated();
    table.seed_detached_scope(&tree, empty_parent, target);
    assert!(table.retain_scope_dependencies(&tree, child, target));
    assert_eq!(
        table.scope_reachable_binding_ids(&tree, target),
        vec![parent_id]
    );
}

#[test]
fn unseeded_witness_tracks_ancestor_frames_and_last_removal() {
    let mut tree = ScopeTree::new();
    let parent = tree.mint_isolated();
    let child = tree.mint_child(parent).unwrap();
    let mut table = BindingTable::new();
    let before = table.scope_witness(&tree, child);
    let id = table.bind_in(parent, entry("parent", 1)).unwrap();
    let named = table.scope_witness(&tree, child);
    assert_ne!(named, before);
    table.remove_live(id).unwrap();
    assert_ne!(table.scope_witness(&tree, child), named);
    assert_indexes(&table);
}

fn assert_projected_names(table: &BindingTable, tree: &ScopeTree, scope: ScopeId) {
    let expected = table
        .iter_current_in(tree, scope)
        .into_iter()
        .filter(|(_, entry)| !table.scope_local_aliases.contains(&entry.id))
        .map(|(name, entry)| (name.clone(), entry.id))
        .collect::<HashMap<_, _>>();
    let actual = table
        .capturable_names
        .get(&scope)
        .into_iter()
        .flat_map(|names| names.iter())
        .map(|(name, id)| (name.clone(), *id))
        .collect::<HashMap<_, _>>();
    assert_eq!(actual, expected);
}

#[test]
fn persistent_name_roots_keep_alias_masks_hiding_and_reader_winners_exact() {
    let mut tree = ScopeTree::new();
    let parent = tree.mint_isolated();
    let child = tree.mint_isolated();
    let mut table = BindingTable::new();
    let original = table.bind_in(parent, entry("answer", 1)).unwrap();
    table.seed_detached_scope(&tree, parent, child);
    assert!(table.tips[&child]
        .visible
        .ptr_eq(&table.capturable_names[&parent]));
    let unchanged = tree.mint_isolated();
    table.seed_detached_scope(&tree, child, unchanged);
    assert!(table.tips[&unchanged]
        .visible
        .ptr_eq(&table.tips[&child].visible));

    let source = table.bind_in(child, entry("source", 3)).unwrap();
    let mut alias = entry("answer", 4);
    alias.value = table.get(source).unwrap().value.clone();
    let alias = table.bind_alias_in(child, alias, source).unwrap().0;
    assert_eq!(table.resolve_in(&tree, child, "answer").unwrap().id, alias);
    assert_projected_names(&table, &tree, child);
    let masked = tree.mint_isolated();
    table.seed_detached_scope(&tree, child, masked);
    assert!(table.resolve_in(&tree, masked, "answer").is_none());
    assert_eq!(
        table.resolve_in(&tree, unchanged, "answer").unwrap().id,
        original
    );

    table.remove_current_in(child, "answer");
    assert!(table.resolve_in(&tree, child, "answer").is_none());
    assert_projected_names(&table, &tree, child);
    let hidden = tree.mint_isolated();
    table.seed_detached_scope(&tree, child, hidden);
    assert!(table.resolve_in(&tree, hidden, "answer").is_none());
    let newer = table.bind_in(child, entry("answer", 5)).unwrap();
    assert_projected_names(&table, &tree, child);
    let latest = tree.mint_isolated();
    table.seed_detached_scope(&tree, child, latest);
    assert_eq!(table.resolve_in(&tree, latest, "answer").unwrap().id, newer);
    assert!(table.resolve_in(&tree, masked, "answer").is_none());
    assert!(table.resolve_in(&tree, hidden, "answer").is_none());
    assert!(
        table.retire_owner(newer).is_none(),
        "latest reader keeps its exact owner"
    );
    assert_projected_names(&table, &tree, child);
    let restored = tree.mint_isolated();
    table.seed_detached_scope(&tree, child, restored);
    assert_eq!(
        table.resolve_in(&tree, restored, "answer").unwrap().id,
        original
    );
    assert_eq!(table.resolve_in(&tree, latest, "answer").unwrap().id, newer);
    for scope in [parent, child, unchanged, masked, hidden, latest, restored] {
        tree.retire(scope);
        table.drain_scope(scope);
    }
    assert!(table.is_empty());
    assert!(table.capturable_names.is_empty());
}

#[test]
fn persistent_names_follow_promotion_alias_replacement_and_legacy_ancestry() {
    let mut tree = ScopeTree::new();
    let parent = tree.mint_isolated();
    let legacy = tree.mint_child(parent).unwrap();
    let target = tree.mint_isolated();
    let source = tree.mint_isolated();
    let mut table = BindingTable::new();
    table.bind_in(parent, entry("answer", 10)).unwrap();
    let legacy_id = table.bind_in(legacy, entry("answer", 2)).unwrap();
    let before = tree.mint_isolated();
    let preexisting = table.bind_in(before, entry("before_seed", 12)).unwrap();
    table.seed_detached_scope(&tree, legacy, before);
    assert_eq!(
        table.resolve_in(&tree, before, "answer").unwrap().id,
        legacy_id
    );
    assert_eq!(
        table.resolve_in(&tree, before, "before_seed").unwrap().id,
        preexisting
    );
    assert_projected_names(&table, &tree, before);
    let extra = table
        .bind_in(parent, entry("ancestor_progress", 11))
        .unwrap();
    let after = tree.mint_isolated();
    table.seed_detached_scope(&tree, legacy, after);
    assert!(table
        .resolve_in(&tree, before, "ancestor_progress")
        .is_none());
    assert_eq!(
        table
            .resolve_in(&tree, after, "ancestor_progress")
            .unwrap()
            .id,
        extra
    );
    assert_eq!(
        table.resolve_in(&tree, after, "answer").unwrap().id,
        legacy_id
    );

    table.seed_detached_scope(&tree, parent, target);
    let newer = table.bind_in(target, entry("answer", 99)).unwrap();
    let old_reader = tree.mint_isolated();
    table.seed_detached_scope(&tree, target, old_reader);
    let promoted = table.bind_in(source, entry("answer", 5)).unwrap();
    table
        .promote_exact_bindings_in(source, target, &[promoted])
        .unwrap();
    assert_projected_names(&table, &tree, target);
    let promoted_reader = tree.mint_isolated();
    table.seed_detached_scope(&tree, target, promoted_reader);
    assert_eq!(
        table.resolve_in(&tree, old_reader, "answer").unwrap().id,
        newer
    );
    assert_eq!(
        table
            .resolve_in(&tree, promoted_reader, "answer")
            .unwrap()
            .id,
        promoted
    );

    let first = table
        .bind_alias_in(
            target,
            alias_entry(&table, "observation", 100, newer),
            newer,
        )
        .unwrap()
        .0;
    let observed = tree.mint_isolated();
    table.seed_detached_scope(&tree, target, observed);
    let second = table
        .bind_alias_in(
            target,
            alias_entry(&table, "observation", 101, newer),
            newer,
        )
        .unwrap()
        .0;
    assert_projected_names(&table, &tree, target);
    let expired = tree.mint_isolated();
    table.seed_detached_scope(&tree, target, expired);
    assert!(table.resolve_in(&tree, observed, "observation").is_none());
    assert!(table.resolve_in(&tree, expired, "observation").is_none());
    assert!(table
        .scope_reachable_binding_ids(&tree, observed)
        .contains(&first));
    assert!(table
        .scope_reachable_binding_ids(&tree, expired)
        .contains(&second));
    for scope in [
        legacy,
        parent,
        target,
        source,
        before,
        after,
        old_reader,
        promoted_reader,
        observed,
        expired,
    ] {
        tree.retire(scope);
        table.drain_scope(scope);
    }
    assert!(table.is_empty());
    assert!(table.capturable_names.is_empty());
}

#[test]
fn dependency_revalidation_refuses_removed_and_hidden_names_with_retained_roots() {
    for inherited in [false, true] {
        let mut tree = ScopeTree::new();
        let parent = tree.mint_isolated();
        let scope = tree.mint_isolated();
        let mut table = BindingTable::new();
        let owner = if inherited { parent } else { scope };
        let retained = table.bind_in(owner, entry("retained", 211)).unwrap();
        if inherited {
            table.seed_detached_scope(&tree, parent, scope);
        }
        table.bind_in(scope, entry("observation", 212)).unwrap();
        let issued = table.scope_snapshot(&tree, scope).unwrap();
        let cache = table.scope_witness(&tree, scope).unwrap();
        assert_eq!(
            table.resolve_in(&tree, scope, "retained").unwrap().id,
            retained
        );
        table.remove_current_in(scope, "retained");
        assert!(table.resolve_in(&tree, scope, "retained").is_none());
        let observed = table.scope_snapshot(&tree, scope).unwrap();
        assert_eq!(
            issued, observed,
            "name visibility is separate from retained roots"
        );
        // Local frame refusal precedes even a failing semantic observation.
        assert!(!cache
            .matches_revalidated_dependency_snapshot(
                &table.scope_witness(&tree, scope).unwrap(),
                &issued,
                || Err::<BindingScopeSnapshot, _>(
                    BindingPromotionError::MissingOrForeignSourceInstance
                ),
            )
            .unwrap());
    }
}
