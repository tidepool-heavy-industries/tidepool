use super::*;
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use tidepool_repr::execution_schema::{HomeCertificate, HomeCodeOwner};

fn without_allocations(install: impl FnOnce()) {
    super::cost_tests::measure(install).1.assert_nonallocating();
}

fn entry(name: &str, generation: u64) -> BindingEntry {
    super::promotion_tests::entry(name, generation)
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

fn visible(table: &BindingTable, tree: &ScopeTree, scope: ScopeId) -> Vec<(String, SessionVarId)> {
    table
        .iter_current_in(tree, scope)
        .into_iter()
        .map(|(name, entry)| (name.0.clone(), entry.id))
        .collect()
}

fn declaration_owner(certificate: u8) -> HomeCodeOwner {
    HomeCodeOwner {
        unit: "unit".into(),
        module: "Declaration".into(),
        certificate: HomeCertificate([certificate; 32]),
    }
}

#[test]
fn declaration_custody_accepts_the_same_alias_closure_as_resolution() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let mut table = BindingTable::new();
    let source = table.bind_in(scope, entry("source", 1)).unwrap();
    let alias = table
        .bind_alias_in(scope, alias_entry(&table, "alias", 2, source), source)
        .unwrap()
        .0;
    assert!(table.retire_owner(source).unwrap().evicted.is_empty());
    assert_eq!(
        table.scope_reachable_binding_ids(&tree, scope),
        vec![source, alias]
    );
    let mut origin = table
        .prepare_source_owner_origin_in(&tree, scope, declaration_owner(1))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut origin,
            &[source.var()],
            &[],
            &[source],
        )
        .unwrap();
    table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap()
        .commit();
    assert_eq!(table.retire_owner(alias).unwrap().evicted.len(), 1);
    assert_eq!(
        table.scope_reachable_binding_ids(&tree, scope),
        vec![source]
    );
    tree.retire(scope);
    assert_eq!(table.drain_scope(scope).len(), 1);
    assert!(table.is_empty());
}

#[test]
fn retired_values_cannot_start_new_declaration_custody() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let mut table = BindingTable::new();
    let input = table.bind_in(scope, entry("input", 200)).unwrap();
    let retained = table.acquire_leases([input]);
    assert!(table.retire_owner(input).unwrap().evicted.is_empty());
    assert!(table.get(input).is_some());
    let mut origin = table
        .prepare_source_owner_origin_in(&tree, scope, declaration_owner(1))
        .unwrap();
    let before = table.scope_witness(&tree, scope);
    assert!(matches!(
        table.prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut origin,
            &[input.var()],
            &[],
            &[input],
        ),
        Err(BindingPromotionError::MissingOrForeignBinding)
    ));
    assert_eq!(table.scope_witness(&tree, scope), before);
    assert_eq!(table.release_leases(retained).len(), 1);
    assert_eq!(table.scope_witness(&tree, scope), before);
}

#[test]
fn declaration_hidden_custody_survives_guard_retirement_and_publication_without_names() {
    let mut tree = ScopeTree::new();
    let private = tree.mint_isolated();
    let public = tree.mint_isolated();
    let mut table = BindingTable::new();
    let dependency = table.bind_in(private, entry("dependency", 200)).unwrap();
    let input = table
        .bind_alias_in(
            private,
            alias_entry(&table, "hidden_input", 201, dependency),
            dependency,
        )
        .unwrap()
        .0;
    let guard = table.acquire_leases([input]);
    let before = table.scope_witness(&tree, private).unwrap();
    let owner = declaration_owner(1);
    let mut origin = table
        .prepare_source_owner_origin_in(&tree, private, owner.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            private,
            &mut origin,
            &[input.var()],
            &["hidden_input".into()],
            &[input],
        )
        .unwrap();
    let projected = table
        .prepared_declaration_projection(&tree, Some(&origin), &changes)
        .unwrap();
    assert!(projected
        .visible_changes()
        .all(|(_, entry)| entry.is_none()));
    assert_eq!(table.scope_witness(&tree, private), Some(before));
    assert_eq!(table.lease_count(input), 1);
    let (witness, snapshot) = projected.into_scope_facts().unwrap();
    let ready = table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.scope_witness(&tree, private), Some(witness));
    assert_eq!(table.scope_snapshot(&tree, private), Ok(snapshot));
    assert_eq!(table.lease_count(input), 2);
    assert_eq!(table.lease_count(dependency), 2);
    assert!(table.resolve_in(&tree, private, "hidden_input").is_none());
    assert!(table.retire_owner(input).unwrap().evicted.is_empty());
    assert!(table.release_leases(guard).is_empty());
    assert_eq!(table.lease_count(input), 1);
    assert_eq!(table.lease_count(dependency), 1);
    // Repeating an authored origin keeps the same frozen support and scoped
    // lease. Recommitting the origin still has its ordinary revision advance.
    let mut origin = table
        .prepare_source_owner_origin_in(&tree, private, owner.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            private,
            &mut origin,
            &[],
            &["missing_declaration".into()],
            &[input],
        )
        .unwrap();
    let before = table.scope_witness(&tree, private).unwrap();
    let projected = table
        .prepared_declaration_projection(&tree, Some(&origin), &changes)
        .unwrap()
        .scope_witness()
        .clone();
    assert_ne!(projected, before);
    let ready = table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.scope_witness(&tree, private), Some(projected));
    assert_eq!(table.lease_count(input), 1);
    let publication = table
        .prepare_authored_source_publication_in(&tree, private, public, &[], &[], &[owner])
        .unwrap();
    let ready = table.reserve_promotion(&tree, publication).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert!(table.iter_current_in(&tree, public).is_empty());
    assert_eq!(table.lease_count(input), 2);
    table.drain_scope(private);
    assert!(table.get(input).is_some());
    assert!(table.get(dependency).is_some());
    assert_eq!(table.lease_count(input), 1);
    let released = table.drain_scope(public);
    assert_eq!(released.len(), 2);
    assert!(table.get(input).is_none());
    assert!(table.get(dependency).is_none());
}

#[test]
fn declaration_custody_preparation_cancel_foreign_and_overflow_leave_roots_unchanged() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let foreign = tree.mint_isolated();
    let mut table = BindingTable::new();
    let id = table.bind_in(scope, entry("input", 210)).unwrap();
    let foreign_id = table.bind_in(foreign, entry("input", 211)).unwrap();
    let before = table.scope_witness(&tree, scope).unwrap();
    let mut origin = table
        .prepare_source_owner_origin_in(&tree, scope, declaration_owner(3))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut origin,
            &[],
            &[],
            &[id],
        )
        .unwrap();
    assert_eq!(table.lease_count(id), 0);
    drop(changes);
    assert_eq!(table.scope_witness(&tree, scope), Some(before.clone()));
    for ids in [vec![foreign_id], vec![SessionVarId::from_extract(999)]] {
        assert!(matches!(
            table.prepare_declaration_binding_changes_with_custody_in(
                &tree,
                scope,
                &mut origin,
                &[],
                &[],
                &ids,
            ),
            Err(BindingPromotionError::MissingOrForeignBinding)
        ));
    }
    assert_eq!(table.scope_witness(&tree, scope), Some(before.clone()));
    table.leases.insert(id, NonZeroUsize::MAX);
    assert!(matches!(
        table.prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut origin,
            &[],
            &[],
            &[id],
        ),
        Err(BindingPromotionError::LeaseCountExhausted)
    ));
    assert_eq!(table.lease_count(id), usize::MAX);
    assert_eq!(table.scope_witness(&tree, scope), Some(before));
    table.leases.remove(&id);
    table.revision = u64::MAX;
    let mut origin = table
        .prepare_source_owner_origin_in(&tree, scope, declaration_owner(3))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut origin,
            &[],
            &[],
            &[id],
        )
        .unwrap();
    assert!(matches!(
        table.prepared_declaration_projection(&tree, Some(&origin), &changes),
        Err(BindingPromotionError::MutationWitnessExhausted { advances: 2, .. })
    ));
    assert_eq!(table.lease_count(id), 0);
    drop(changes);
    assert!(table.get(id).is_some());
}

#[test]
fn declaration_using_promoted_alias_does_not_capture_its_owners_observation() {
    let mut tree = ScopeTree::new();
    let owner = tree.mint_isolated();
    let receiver = tree.mint_isolated();
    let mut table = BindingTable::new();
    let value = entry("input", 220);
    let identity = value.value.identity.clone();
    let input = table.bind_in(owner, value).unwrap();
    let alias = table
        .bind_alias_in(owner, alias_entry(&table, "alias", 221, input), input)
        .unwrap()
        .0;
    assert!(table.retire_owner(input).unwrap().evicted.is_empty());
    table
        .promote_exact_bindings_in(owner, receiver, &[alias])
        .unwrap();
    let lookup = |table: &BindingTable, scope| {
        table
            .resolve_exact_prepared_in(&tree, scope, &identity, 220)
            .map(|entry| entry.id)
    };
    assert_eq!(lookup(&table, owner), Some(input));
    assert_eq!(lookup(&table, receiver), Some(input));
    assert_eq!(
        table.resolve_in(&tree, receiver, "alias").unwrap().id,
        alias
    );
    let before = table.scope_snapshot(&tree, owner).unwrap();
    let witness = table.scope_witness(&tree, owner).unwrap();
    let mut origin = table
        .prepare_source_owner_origin_in(&tree, receiver, declaration_owner(77))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            receiver,
            &mut origin,
            &[alias.var()],
            &[],
            &[alias],
        )
        .unwrap();
    let (predicted, snapshot) = table
        .prepared_declaration_projection(&tree, Some(&origin), &changes)
        .unwrap()
        .into_scope_facts()
        .unwrap();
    table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap()
        .commit();
    assert_eq!(lookup(&table, owner), Some(input));
    assert_eq!(table.scope_snapshot(&tree, owner), Ok(before));
    assert_eq!(table.scope_witness(&tree, owner), Some(witness));
    assert_eq!(table.scope_witness(&tree, receiver), Some(predicted));
    assert_eq!(table.scope_snapshot(&tree, receiver), Ok(snapshot));
    assert_eq!(lookup(&table, receiver), Some(input));
}

#[test]
fn promoted_alias_declaration_support_is_independent_of_later_owner_capture() {
    fn publish(capture_at_owner: bool, explicit_source: bool) -> Option<SessionVarId> {
        let mut tree = ScopeTree::new();
        let owner = tree.mint_isolated();
        let receiver = tree.mint_isolated();
        let reader = tree.mint_isolated();
        let mut table = BindingTable::new();
        let value = entry("input", 220);
        let identity = value.value.identity.clone();
        let input = table.bind_in(owner, value).unwrap();
        let alias = table
            .bind_alias_in(owner, alias_entry(&table, "alias", 221, input), input)
            .unwrap()
            .0;
        assert!(table.retire_owner(input).unwrap().evicted.is_empty());
        table
            .promote_exact_bindings_in(owner, receiver, &[alias])
            .unwrap();

        let before = table.scope_snapshot(&tree, receiver).unwrap();
        let witness = table.scope_witness(&tree, receiver).unwrap();
        if capture_at_owner {
            let changes = table
                .prepare_declaration_binding_changes_in(owner, &[alias.var()], &[])
                .unwrap();
            table
                .reserve_declaration(&tree, None, changes)
                .unwrap()
                .commit();
        }
        assert_eq!(table.scope_snapshot(&tree, receiver), Ok(before));
        assert_eq!(table.scope_witness(&tree, receiver), Some(witness));
        assert_eq!(
            table.resolve_in(&tree, receiver, "alias").unwrap().id,
            alias
        );
        assert_eq!(
            table.scope_reachable_binding_ids(&tree, receiver),
            vec![input, alias]
        );

        let declaration = declaration_owner(78);
        let mut origin = table
            .prepare_source_owner_origin_in(&tree, receiver, declaration.clone())
            .unwrap();
        let roots = if explicit_source {
            vec![input, alias]
        } else {
            vec![alias]
        };
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(
                &tree,
                receiver,
                &mut origin,
                &[alias.var()],
                &[],
                &roots,
            )
            .unwrap();
        table
            .reserve_declaration(&tree, Some(origin), changes)
            .unwrap()
            .commit();

        // Only the declaration carries support into the final scope.
        let publication = table
            .prepare_authored_source_publication_in(
                &tree,
                receiver,
                reader,
                &[],
                &[],
                &[declaration],
            )
            .unwrap();
        table
            .reserve_promotion(&tree, publication)
            .unwrap()
            .commit();
        for scope in [owner, receiver] {
            tree.retire(scope);
            assert!(table.drain_scope(scope).is_empty());
        }
        assert!(table.iter_current_in(&tree, reader).is_empty());
        assert!(table
            .scope_reachable_binding_ids(&tree, reader)
            .contains(&alias));
        assert!(table.get(input).is_some(), "the alias keeps storage alive");
        let resolved = table
            .resolve_exact_prepared_in(&tree, reader, &identity, 220)
            .map(|entry| entry.id);
        tree.retire(reader);
        assert_eq!(table.drain_scope(reader).len(), 2);
        assert!(table.is_empty());
        resolved
    }

    for capture_at_owner in [false, true] {
        assert_eq!(publish(capture_at_owner, false), None);
        assert_eq!(
            publish(capture_at_owner, true),
            Some(SessionVarId::from_extract(220))
        );
    }
}

#[test]
fn declaration_custody_accepts_exact_ancestor_frozen_and_promoted_support() {
    let mut tree = ScopeTree::new();
    let ancestor = tree.mint_isolated();
    let child = tree.mint_child(ancestor).unwrap();
    let frozen = tree.mint_isolated();
    let promoted = tree.mint_isolated();
    let mut table = BindingTable::new();
    let id = table.bind_in(ancestor, entry("input", 220)).unwrap();
    table.seed_scope(&tree, ancestor, frozen);
    table
        .promote_exact_bindings_in(ancestor, promoted, &[id])
        .unwrap();
    for scope in [child, frozen, promoted] {
        let mut origin = table
            .prepare_source_owner_origin_in(&tree, scope, declaration_owner(scope.0 as u8))
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(
                &tree,
                scope,
                &mut origin,
                &[],
                &[],
                &[id],
            )
            .unwrap();
        let (predicted, snapshot) = table
            .prepared_declaration_projection(&tree, Some(&origin), &changes)
            .unwrap()
            .into_scope_facts()
            .unwrap();
        let ready = table
            .reserve_declaration(&tree, Some(origin), changes)
            .unwrap();
        without_allocations(|| {
            ready.commit();
        });
        assert_eq!(table.scope_witness(&tree, scope), Some(predicted));
        assert_eq!(table.scope_snapshot(&tree, scope), Ok(snapshot));
    }
    assert!(table.drain_scope(ancestor).is_empty());
    assert!(table.get(id).is_some());
    table.drain_scope(child);
    table.drain_scope(frozen);
    assert_eq!(table.drain_scope(promoted).len(), 1);
    assert!(table.get(id).is_none());
}

#[test]
fn declaration_frozen_support_pairs_and_cannot_be_overwritten() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let target = tree.mint_isolated();
    let mut table = BindingTable::new();
    let first = table.bind_in(scope, entry("first", 240)).unwrap();
    let second = table.bind_in(scope, entry("second", 241)).unwrap();
    let owner = declaration_owner(10);
    let mut x = table
        .prepare_source_owner_origin_in(&tree, scope, owner.clone())
        .unwrap();
    let mut y = table
        .prepare_source_owner_origin_in(&tree, scope, owner.clone())
        .unwrap();
    let dx = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut x,
            &[],
            &[],
            &[first],
        )
        .unwrap();
    let dy = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut y,
            &[],
            &[],
            &[second],
        )
        .unwrap();
    let original = x.binding_support().unwrap().clone();
    for (origin, delta) in [(&x, &dy), (&y, &dx)] {
        without_allocations(|| {
            assert!(matches!(
                table.prepared_declaration_projection(&tree, Some(origin), delta),
                Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
            ))
        });
    }
    let repeated = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut x,
            &[],
            &[],
            &[first],
        )
        .unwrap();
    assert!(Arc::ptr_eq(&original, repeated.support.as_ref().unwrap()));
    assert!(matches!(
        table.prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut x,
            &[],
            &[],
            &[second]
        ),
        Err(BindingPromotionError::ConflictingSourceOrigin)
    ));
    assert!(Arc::ptr_eq(&original, x.binding_support().unwrap()));
    assert_eq!(table.lease_count(first), 0);
    assert_eq!(table.lease_count(second), 0);
    let ready = table.reserve_declaration(&tree, Some(x), dx).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert!(matches!(
        table.prepare_authored_source_publication_in(
            &tree,
            scope,
            target,
            &[],
            &[],
            &[declaration_owner(255)]
        ),
        Err(BindingPromotionError::MissingSourceDomain)
    ));
    let mut same = table
        .prepare_source_owner_origin_in(&tree, scope, owner)
        .unwrap();
    let delta = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            scope,
            &mut same,
            &[],
            &[],
            &[first],
        )
        .unwrap();
    assert!(Arc::ptr_eq(&original, delta.support.as_ref().unwrap()));
    assert!(Arc::ptr_eq(&original, same.binding_support().unwrap()));
    drop((same, delta, repeated, y, dy));
    assert_eq!(table.lease_count(first), 1);
    assert_eq!(table.lease_count(second), 0);
}

#[test]
fn authored_promotion_exposes_only_issued_support_and_separate_writes_for_native_preflight() {
    let mut tree = ScopeTree::new();
    let source = tree.mint_isolated();
    let target = tree.mint_isolated();
    let mut table = BindingTable::new();
    let selected = table
        .bind_in(source, entry("hidden_selected", 270))
        .unwrap();
    let compiler_only = table.bind_in(source, entry("compiler_only", 271)).unwrap();
    let ordinary = table.bind_in(source, entry("ordinary", 272)).unwrap();
    let owner = declaration_owner(17);
    let mut origin = table
        .prepare_source_owner_origin_in(&tree, source, owner.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            source,
            &mut origin,
            &[],
            &["hidden_selected".into()],
            &[selected],
        )
        .unwrap();
    table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap()
        .commit();
    let prepared = table
        .prepare_authored_source_publication_in(&tree, source, target, &[ordinary], &[], &[owner])
        .unwrap();
    let projection = table
        .prepared_promotion_projection(&tree, &prepared)
        .unwrap();
    let retained = projection
        .retained_bindings()
        .map(|entry| entry.map(|entry| entry.id))
        .collect::<Result<HashSet<_>, _>>()
        .unwrap();
    assert_eq!(retained, HashSet::from([selected, ordinary]));
    assert!(!retained.contains(&compiler_only));
    assert_eq!(
        projection
            .visible_changes()
            .map(|(name, _)| name.0.as_str())
            .collect::<Vec<_>>(),
        vec!["ordinary"]
    );
    // A drained source invalidates the entire promotion before the native
    // preflight can mistake missing entries for an empty inventory.
    table.drain_scope(source);
    assert!(matches!(
        table.prepared_promotion_projection(&tree, &prepared),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(matches!(
        table.reserve_promotion(&tree, prepared),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(table.iter_current_in(&tree, target).is_empty());
}

#[test]
fn declaration_all_prospective_owners_require_same_issuance_even_for_equal_support() {
    for with_root in [false, true] {
        let mut tree = ScopeTree::new();
        let scope = tree.mint_child(ScopeId::ROOT).unwrap();
        let child = tree.mint_isolated();
        let mut table = BindingTable::new();
        let id = table.bind_in(scope, entry("root", 260)).unwrap();
        let roots = if with_root {
            table
                .promote_exact_bindings_in(scope, scope, &[id])
                .unwrap();
            vec![id]
        } else {
            Vec::new()
        };
        let owner = declaration_owner(15);
        let mut x = table
            .prepare_source_owner_origin_in(&tree, scope, owner.clone())
            .unwrap();
        let mut y = table
            .prepare_source_owner_origin_in(&tree, scope, owner)
            .unwrap();
        let dx = table
            .prepare_declaration_binding_changes_with_custody_in(
                &tree,
                scope,
                &mut x,
                &[],
                &[],
                &roots,
            )
            .unwrap();
        let dy = table
            .prepare_declaration_binding_changes_with_custody_in(
                &tree,
                scope,
                &mut y,
                &[],
                &[],
                &roots,
            )
            .unwrap();
        assert!(dx.custody.is_none() && dy.custody.is_none());
        assert_eq!(x.binding_support(), y.binding_support());
        assert!(!Arc::ptr_eq(
            x.binding_support().unwrap(),
            y.binding_support().unwrap()
        ));
        let before = table.scope_snapshot(&tree, scope).unwrap();
        let revision = table.revision;
        let leases = table.lease_count(id);
        let next_tip = table.next_tip;
        for (origin, changes) in [(&x, &dy), (&y, &dx)] {
            without_allocations(|| {
                assert!(matches!(
                    table.prepared_declaration_projection(&tree, Some(origin), changes),
                    Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
                ));
                assert!(matches!(
                    table.prepared_scope_snapshot_in(&tree, scope, Some(origin), Some(changes)),
                    Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
                ));
            });
        }
        without_allocations(|| {
            assert!(matches!(
                table.prepared_scope_snapshot_in(&tree, scope, None, Some(&dx)),
                Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
            ));
            assert!(matches!(
                table.prepared_scope_snapshot_in(&tree, scope, Some(&x), None),
                Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
            ));
        });
        assert_eq!(table.scope_snapshot(&tree, scope).unwrap(), before);
        assert_eq!(table.revision, revision);
        assert_eq!(table.lease_count(id), leases);
        assert_eq!(table.next_tip, next_tip);
        assert!(table.tip_id(child).is_none());
        // A correctly paired empty or already-promoted preparation remains
        // supported at every entry, including unseeded ancestor lookup.
        let expected = table
            .prepared_scope_snapshot_in(&tree, scope, Some(&x), Some(&dx))
            .unwrap();
        let expected_visible = visible(&table, &tree, scope);
        let ready = table.reserve_declaration(&tree, Some(x), dx).unwrap();
        without_allocations(|| {
            ready.commit();
        });
        assert_eq!(table.scope_snapshot(&tree, scope).unwrap(), expected);
        table.seed_detached_scope(&tree, scope, child);
        assert_eq!(visible(&table, &tree, child), expected_visible);
    }
}

#[test]
fn declaration_prospective_owners_refuse_foreign_or_stale_bare_preparations() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let mut table = BindingTable::new();
    let mut foreign = BindingTable::new();
    let origin = foreign
        .prepare_source_owner_origin_in(&tree, scope, declaration_owner(16))
        .unwrap();
    let changes = foreign
        .prepare_declaration_binding_changes_in(scope, &[], &[])
        .unwrap();
    without_allocations(|| {
        assert!(matches!(
            table.prepared_scope_snapshot_in(&tree, scope, Some(&origin), Some(&changes)),
            Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
        ));
    });
    let origin = table
        .prepare_source_owner_origin_in(&tree, scope, declaration_owner(16))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(scope, &[], &[])
        .unwrap();
    table.bind_in(scope, entry("new", 261)).unwrap();
    without_allocations(|| {
        assert!(matches!(
            table.prepared_scope_snapshot_in(&tree, scope, Some(&origin), Some(&changes)),
            Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
        ));
    });
    assert_eq!(table.lease_count(SessionVarId::from_extract(261)), 0);
}

#[test]
fn declaration_frozen_support_forks_exact_ids_and_excludes_unaccepted_owners() {
    fn check_domains(
        table: &BindingTable,
        tree: &ScopeTree,
        scope: ScopeId,
        owner: &tidepool_repr::execution_schema::HomeCodeOwner,
    ) {
        let native = table.native_domain_selection_in(tree, scope).unwrap();
        let home = table.source_domain_selection_in(tree, scope).unwrap();
        let view = &table.source_selection[&scope];
        assert_eq!(native.current(), view.current);
        for (caller, record) in view.domains.iter() {
            for (owner, origin) in record.authored.iter() {
                assert_eq!(
                    native.domain_for_owner(*caller, owner).unwrap(),
                    origin.domain
                );
                assert_eq!(
                    native.domain_for_owner(*caller, owner).unwrap(),
                    home.domain_for_owner(*caller, owner).unwrap()
                );
            }
            assert_eq!(
                native
                    .domain_for_owner(*caller, &declaration_owner(99))
                    .unwrap(),
                *caller
            );
        }
        assert_ne!(
            native.domain_for_owner(native.current(), owner).unwrap(),
            native.current()
        );
        // An unrelated scope is not an admitted caller domain in this view.
        let foreign = table
            .native_domain_selection_in(tree, ScopeId::ROOT)
            .unwrap()
            .current();
        assert!(
            matches!(native.domain_for_owner(foreign, owner), Err(crate::prepared_program::DemandError::MissingDomain(actual)) if actual == foreign)
        );
    }
    let mut tree = ScopeTree::new();
    let source = tree.mint_isolated();
    let public = tree.mint_isolated();
    let child = tree.mint_isolated();
    let later_public = tree.mint_isolated();
    let mut table = BindingTable::new();
    let selected = table.bind_in(source, entry("selected", 250)).unwrap();
    let unrelated = table.bind_in(source, entry("unrelated", 251)).unwrap();
    let owner = declaration_owner(11);
    let mut issued = None;
    for (owner, id) in [
        (owner.clone(), selected),
        (declaration_owner(12), unrelated),
    ] {
        let mut origin = table
            .prepare_source_owner_origin_in(&tree, source, owner)
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(
                &tree,
                source,
                &mut origin,
                &[],
                &[],
                &[id],
            )
            .unwrap();
        if id == selected {
            issued = origin.binding_support().cloned();
        }
        table
            .reserve_declaration(&tree, Some(origin), changes)
            .unwrap()
            .commit();
    }
    let publication = table
        .prepare_authored_source_publication_in(&tree, source, public, &[], &[], &[owner.clone()])
        .unwrap();
    let (predicted_witness, predicted) = table
        .prepared_promotion_projection(&tree, &publication)
        .unwrap()
        .into_scope_facts()
        .unwrap();
    table
        .reserve_promotion(&tree, publication)
        .unwrap()
        .commit();
    assert_eq!(table.scope_witness(&tree, public), Some(predicted_witness));
    assert_eq!(table.scope_snapshot(&tree, public).unwrap(), predicted);
    check_domains(&table, &tree, public, &owner);
    assert_eq!(table.lease_count(unrelated), 1);
    table.drain_scope(source);
    assert!(table.get(unrelated).is_none());
    assert!(table.get(selected).is_some());
    table.seed_scope(&tree, public, child);
    check_domains(&table, &tree, child, &owner);
    let view = &table.source_selection[&child];
    let inherited = &view.domains[&view.current].authored[&owner];
    assert!(Arc::ptr_eq(
        issued.as_ref().unwrap(),
        inherited.support.as_ref().unwrap()
    ));
    assert_ne!(
        inherited.domain,
        table.source_selection[&public].domains[&table.source_selection[&public].current].authored
            [&owner]
            .domain
    );
    table.drain_scope(public);
    let publication = table
        .prepare_authored_source_publication_in(
            &tree,
            child,
            later_public,
            &[],
            &[],
            &[owner.clone()],
        )
        .unwrap();
    table
        .reserve_promotion(&tree, publication)
        .unwrap()
        .commit();
    table.drain_scope(child);
    check_domains(&table, &tree, later_public, &owner);
    assert_eq!(table.get(selected).unwrap().id, selected);
    assert_eq!(table.drain_scope(later_public).len(), 1);
    assert!(table.get(selected).is_none());
}

#[test]
fn declaration_missing_support_is_distinct_from_issued_empty_support() {
    let mut tree = ScopeTree::new();
    let source = tree.mint_isolated();
    let target = tree.mint_isolated();
    let mut table = BindingTable::new();
    let missing = declaration_owner(13);
    let origin = table
        .prepare_source_owner_origin_in(&tree, source, missing.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(source, &[], &[])
        .unwrap();
    table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap()
        .commit();
    assert!(matches!(
        table.prepare_authored_source_publication_in(&tree, source, target, &[], &[], &[missing]),
        Err(BindingPromotionError::MissingAuthoredBindingSupport)
    ));
    let empty = declaration_owner(14);
    let mut origin = table
        .prepare_source_owner_origin_in(&tree, source, empty.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            &tree,
            source,
            &mut origin,
            &[],
            &[],
            &[],
        )
        .unwrap();
    assert!(origin.binding_support().unwrap().roots.is_empty());
    assert!(table
        .prepared_declaration_projection(&tree, Some(&origin), &changes)
        .is_ok());
    table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap()
        .commit();
    let prepared = table
        .prepare_authored_source_publication_in(&tree, source, target, &[], &[], &[empty])
        .unwrap();
    let ready = table.reserve_promotion(&tree, prepared).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert!(table.iter_current_in(&tree, target).is_empty());
}

#[test]
fn prepared_declaration_projection_matches_committed_observation_and_name_histories() {
    // Include target, ancestor and unrelated owners. Only changes inside
    // the lookup chain can affect the projected witness.
    for seeded in [false, true] {
        for captured in 0u8..16 {
            for with_origin in [false, true] {
                let mut tree = ScopeTree::new();
                let target = tree.mint_child(ScopeId::ROOT).unwrap();
                let outside = tree.mint_isolated();
                let mut table = BindingTable::new();
                let ancestor = table.bind_in(ScopeId::ROOT, entry("answer", 1)).unwrap();
                if seeded {
                    table.seed_scope(&tree, ScopeId::ROOT, target);
                }
                let local = table.bind_in(target, entry("answer", 2)).unwrap();
                let alias = table
                    .bind_alias_in(target, alias_entry(&table, "alias", 3, local), local)
                    .unwrap()
                    .0;
                let unrelated = table.bind_in(outside, entry("unrelated", 4)).unwrap();
                let ids = [ancestor, local, alias, unrelated];
                let captures = ids
                    .iter()
                    .enumerate()
                    .filter(|(slot, _)| captured & (1 << slot) != 0)
                    .map(|(_, id)| id.var())
                    .collect::<Vec<_>>();
                // Repeated no-op, local removal/ancestor fallback, alias
                // withdrawal, already-hidden name, and a different origin.
                for (step, removals) in [
                    vec!["missing", "missing"],
                    vec!["answer", "alias", "answer"],
                    vec!["answer"],
                    vec![],
                ]
                .into_iter()
                .enumerate()
                {
                    let removals = removals.into_iter().map(str::to_owned).collect::<Vec<_>>();
                    let before = table.scope_snapshot(&tree, target).unwrap();
                    let before_witness = table.scope_witness(&tree, target).unwrap();
                    let before_revision = table.mutation_revision();
                    let origin = with_origin.then(|| {
                        table
                            .prepare_source_owner_origin_in(
                                &tree,
                                target,
                                declaration_owner(step as u8),
                            )
                            .unwrap()
                    });
                    let changes = table
                        .prepare_declaration_binding_changes_in(target, &captures, &removals)
                        .unwrap();
                    let projection = table
                        .prepared_declaration_projection(&tree, origin.as_ref(), &changes)
                        .unwrap();
                    assert_eq!(projection.target_scope(), target);
                    let selections = projection
                        .visible_changes()
                        .map(|(name, entry)| {
                            (name.0.clone(), entry.map(|entry| (entry.id, entry.scope)))
                        })
                        .collect::<BTreeMap<_, _>>();
                    assert_eq!(
                        selections.keys().cloned().collect::<BTreeSet<_>>(),
                        removals.iter().cloned().collect()
                    );
                    let (predicted, projected_snapshot) = projection.into_scope_facts().unwrap();
                    assert_eq!(table.scope_snapshot(&tree, target).unwrap(), before);
                    assert_eq!(table.scope_witness(&tree, target).unwrap(), before_witness);
                    assert_eq!(table.mutation_revision(), before_revision);
                    let ready = table.reserve_declaration(&tree, origin, changes).unwrap();
                    without_allocations(|| {
                        ready.commit();
                    });
                    assert_eq!(table.scope_witness(&tree, target), Some(predicted));
                    assert_eq!(table.scope_snapshot(&tree, target), Ok(projected_snapshot));
                    for (name, selected) in selections {
                        assert_eq!(
                            table
                                .resolve_in(&tree, target, &name)
                                .map(|entry| (entry.id, entry.scope)),
                            selected
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn prepared_declaration_projection_refuses_foreign_stale_and_retired_before_mutation() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let other_scope = tree.mint_isolated();
    let mut table = BindingTable::new();
    let mut foreign = BindingTable::new();
    let changes = table
        .prepare_declaration_binding_changes_in(scope, &[], &[])
        .unwrap();
    let foreign_changes = foreign
        .prepare_declaration_binding_changes_in(scope, &[], &[])
        .unwrap();
    let foreign_origin = foreign
        .prepare_source_owner_origin_in(&tree, scope, declaration_owner(0))
        .unwrap();
    let wrong_scope_origin = table
        .prepare_source_owner_origin_in(&tree, other_scope, declaration_owner(0))
        .unwrap();
    assert_eq!(table.revision, foreign.revision);
    for (origin, delta) in [
        (None, &foreign_changes),
        (Some(&foreign_origin), &changes),
        (Some(&wrong_scope_origin), &changes),
    ] {
        without_allocations(|| {
            assert!(matches!(
                table.prepared_declaration_projection(&tree, origin, delta),
                Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
            ))
        });
    }
    let before = table.scope_snapshot(&tree, scope).unwrap();
    tree.retire(scope);
    assert!(matches!(
        table.prepared_declaration_projection(&tree, None, &changes),
        Err(BindingPromotionError::UnverifiableSourceSelection)
    ));
    assert_eq!(table.revision, 1);
    assert!(table.live.is_empty());
    let origin = table
        .prepare_source_owner_origin_in(&tree, other_scope, declaration_owner(0))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(other_scope, &[], &[])
        .unwrap();
    table.bind_in(other_scope, entry("changed", 1)).unwrap();
    let current = table.scope_snapshot(&tree, other_scope).unwrap();
    without_allocations(|| {
        assert!(matches!(
            table.prepared_declaration_projection(&tree, Some(&origin), &changes),
            Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
        ))
    });
    assert_eq!(table.scope_snapshot(&tree, other_scope).unwrap(), current);
    // The refusal did not publish either prepared origin.
    assert_eq!(table.source_selection.get(&scope), None);
    assert!(before.observation_dependencies.is_empty());
}

#[test]
fn prepared_declaration_projection_refuses_revision_exhaustion_before_commit() {
    for revision in [0, u64::MAX - 2, u64::MAX - 1, u64::MAX] {
        let tree = ScopeTree::new();
        let scope = ScopeId::ROOT;
        let mut table = BindingTable::new();
        let source = table.bind_in(scope, entry("source", 1)).unwrap();
        let id = table
            .bind_alias_in(scope, alias_entry(&table, "value", 2, source), source)
            .unwrap()
            .0;
        let mut origin = table
            .prepare_source_owner_origin_in(&tree, scope, declaration_owner(0))
            .unwrap();
        table.revision = revision;
        // Set the opaque baseline at the tested exhaustion boundary; genuine
        // origin preparation already refuses a previously exhausted table.
        origin.baseline.revision = revision;
        let changes = table
            .prepare_declaration_binding_changes_in(scope, &[id.var()], &["value".into()])
            .unwrap();
        let before = table.scope_witness(&tree, scope);
        assert!(
            matches!(table.prepared_declaration_projection(&tree, Some(&origin), &changes),
            Err(BindingPromotionError::MutationWitnessExhausted { revision: observed, advances: 3 }) if observed == revision)
        );
        assert_eq!(table.scope_witness(&tree, scope), before);
        assert_eq!(table.resolve_in(&tree, scope, "value").unwrap().id, id);
        assert!(table.aliases.observation(id).is_some());
        assert_eq!(table.revision, revision);
    }
    let tree = ScopeTree::new();
    let mut table = BindingTable::new();
    table.revision = u64::MAX - 1;
    let origin = table
        .prepare_source_owner_origin_in(&tree, ScopeId::ROOT, declaration_owner(0))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(ScopeId::ROOT, &[], &[])
        .unwrap();
    let predicted = table
        .prepared_declaration_projection(&tree, Some(&origin), &changes)
        .unwrap()
        .scope_witness()
        .clone();
    let ready = table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.scope_witness(&tree, ScopeId::ROOT), Some(predicted));
    assert_eq!(table.revision, u64::MAX);
}

#[test]
fn declaration_prepare_cancel_and_commit_preserve_exact_observation_history() {
    let mut tree = ScopeTree::new();
    let root = ScopeId::ROOT;
    let child = tree.mint_child(root).unwrap();
    let mut table = BindingTable::new();
    let old = table.bind_in(root, entry("answer", 1)).unwrap();
    table.seed_scope(&tree, root, child);
    let source = table.bind_in(child, entry("source", 4)).unwrap();
    let first = table
        .bind_alias_in(child, alias_entry(&table, "first", 2, source), source)
        .unwrap()
        .0;
    let second = table
        .bind_alias_in(child, alias_entry(&table, "answer", 3, first), first)
        .unwrap()
        .0;
    let owner = HomeCodeOwner {
        unit: "unit".into(),
        module: "Home".into(),
        certificate: HomeCertificate([1; 32]),
    };
    let before = table.scope_snapshot(&tree, child).unwrap();
    let before_visible = visible(&table, &tree, child);
    let before_revision = table.mutation_revision();
    let origin = table
        .prepare_source_owner_origin_in(&tree, child, owner.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(
            child,
            &[first.var()],
            &["answer".into(), "answer".into()],
        )
        .unwrap();
    assert_eq!(before, table.scope_snapshot(&tree, child).unwrap());
    assert_eq!(before_visible, visible(&table, &tree, child));
    assert_eq!(before_revision, table.mutation_revision());
    drop((origin, changes));
    assert_eq!(table.aliases.observation(first), Some(source));
    assert_eq!(table.aliases.observation(second), Some(first));
    assert_eq!(before, table.scope_snapshot(&tree, child).unwrap());
    let origin = table
        .prepare_source_owner_origin_in(&tree, child, owner)
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(child, &[first.var()], &["answer".into()])
        .unwrap();
    let prospective = table
        .prepared_scope_snapshot_in(&tree, child, Some(&origin), Some(&changes))
        .unwrap();
    let prospective_visible = vec![("first".to_owned(), first), ("source".to_owned(), source)];
    let ready = table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(prospective, table.scope_snapshot(&tree, child).unwrap());
    assert_eq!(prospective_visible, visible(&table, &tree, child));
    assert!(table.resolve_in(&tree, child, "answer").is_none());
    assert_eq!(table.resolve_in(&tree, root, "answer").unwrap().id, old);
    assert!(table.aliases.observation(first).is_none());
    assert_eq!(table.aliases.observation(second), Some(first));
    assert!(table.retire_owner(source).unwrap().evicted.is_empty());
    assert!(
        table.get(source).is_some(),
        "captured alias still shares storage"
    );
    assert!(table.live.contains_key(&first) && table.live.contains_key(&second));
}

#[test]
fn promotion_shadowing_keeps_hidden_dependency_custody_without_install_allocations() {
    let mut tree = ScopeTree::new();
    let source = tree.mint_isolated();
    let target = tree.mint_isolated();
    let mut table = BindingTable::new();
    let root = table.bind_in(source, entry("root", 1)).unwrap();
    let alias = table
        .bind_alias_in(source, alias_entry(&table, "answer", 2, root), root)
        .unwrap()
        .0;
    let before = table.scope_snapshot(&tree, target).unwrap();
    let promotion = table
        .prepare_exact_binding_promotion_in(source, target, &[alias])
        .unwrap();
    let promotion = table
        .prepare_binding_publication_removals(promotion, &["answer".into()])
        .unwrap();
    assert_eq!(before, table.scope_snapshot(&tree, target).unwrap());
    assert_eq!(table.lease_count(root), 0);
    drop(promotion);
    assert_eq!(table.lease_count(alias), 0);
    let promotion = table
        .prepare_exact_binding_promotion_in(source, target, &[alias])
        .unwrap();
    let promotion = table
        .prepare_binding_publication_removals(promotion, &["answer".into()])
        .unwrap();
    let ready = table.reserve_promotion(&tree, promotion).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert!(table.resolve_in(&tree, target, "answer").is_none());
    assert_eq!(table.lease_count(root), 1);
    assert_eq!(table.lease_count(alias), 1);
    assert!(table.drain_scope(source).is_empty());
    assert_eq!(
        table.scope_reachable_binding_ids(&tree, target),
        vec![root, alias]
    );
}

#[test]
fn exact_visibility_query_tracks_frozen_and_promoted_identities() {
    let mut tree = ScopeTree::new();
    let owner = tree.mint_isolated();
    let frozen = tree.mint_isolated();
    let public = tree.mint_isolated();
    let sibling = tree.mint_isolated();
    let mut table = BindingTable::new();
    let original = table.bind_in(owner, entry("x", 701)).unwrap();
    table.seed_scope(&tree, owner, frozen);
    table
        .promote_exact_bindings_in(owner, public, &[original])
        .unwrap();
    let other = table.bind_in(sibling, entry("x", 702)).unwrap();
    assert_eq!(
        table.is_binding_visible_in(&tree, frozen, original),
        Ok(true)
    );
    assert_eq!(
        table.is_binding_visible_in(&tree, public, original),
        Ok(true)
    );
    assert_eq!(
        table.is_binding_visible_in(&tree, sibling, original),
        Ok(false)
    );
    assert_eq!(table.is_binding_visible_in(&tree, sibling, other), Ok(true));
    let alias_binding = alias_entry(&table, "alias", 703, original);
    let alias = alias_binding.id;
    table.bind_alias_in(owner, alias_binding, original).unwrap();
    table.remove_current_in(owner, "x");
    assert_eq!(
        table.is_binding_visible_in(&tree, owner, original),
        Ok(false)
    );
    assert_eq!(table.is_binding_visible_in(&tree, owner, alias), Ok(true));
    assert_eq!(
        table.is_binding_visible_in(&tree, frozen, original),
        Ok(true)
    );
    assert_eq!(
        table.is_binding_visible_in(&tree, public, original),
        Ok(true)
    );
    let changed_name = entry("forged_alias", 701);
    assert!(table.bind_in(owner, changed_name).is_err());
    assert_eq!(
        table.is_binding_visible_in(&tree, sibling, original),
        Ok(false)
    );
}

#[test]
fn prepared_projection_preserves_ancestor_after_local_removal() {
    let mut tree = ScopeTree::new();
    let target = tree.mint_child(ScopeId::ROOT).unwrap();
    let source = tree.mint_isolated();
    let mut table = BindingTable::new();
    let ancestor = table.bind_in(ScopeId::ROOT, entry("ancestor", 7)).unwrap();
    let token = table
        .prepare_exact_binding_promotion_in(source, target, &[])
        .unwrap();
    let token = table
        .prepare_binding_publication_removals(token, &["ancestor".into()])
        .unwrap();
    let projection = table.prepared_promotion_projection(&tree, &token).unwrap();
    let changes = projection
        .visible_changes()
        .map(|(name, entry)| (name.0.clone(), entry.map(|entry| entry.id)))
        .collect::<Vec<_>>();
    assert_eq!(changes, vec![("ancestor".into(), Some(ancestor))]);
    let ready = table.reserve_promotion(&tree, token).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(
        table.resolve_in(&tree, target, "ancestor").unwrap().id,
        ancestor
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn prepared_promotion_witness_matches_committed_history(
        seeded in any::<bool>(),
        history in prop::collection::vec((0u8..16, 0u8..16, any::<bool>()), 0..32),
    ) {
        let mut tree = ScopeTree::new();
        let target = tree.mint_child(ScopeId::ROOT).unwrap();
        let mut table = BindingTable::new();
        let _ancestor = table.bind_in(ScopeId::ROOT, entry("ancestor", 7)).unwrap();
        if seeded {
            table.seed_scope(&tree, ScopeId::ROOT, target);
        }
        // Every history covers append, shadow, several names, removals and
        // an empty name delta; the suffix shrinks independently.
        let prefix = [(1, 0, true), (1, 0, true), (6, 1, true), (0, 0, true), (0, 12, true)];
        let names = ["name0", "name1", "name2", "ancestor"];
        for (step, (writes, removals, commit)) in prefix.into_iter().chain(history).enumerate() {
            let source = tree.mint_isolated();
            let mut ids = Vec::new();
            for (slot, name) in names.iter().enumerate() {
                if writes & (1u8 << slot) != 0 {
                    ids.push(table.bind_in(source, entry(name, 1000 + (step * 4 + slot) as u64)).unwrap());
                }
            }
            let removals = names.iter().enumerate()
                .filter(|(slot, _)| removals & (1u8 << *slot) != 0)
                .map(|(_, name)| (*name).to_owned())
                .collect::<Vec<_>>();
            let before = table.scope_witness(&tree, target).unwrap();
            let token = table.prepare_exact_binding_promotion_in(source, target, &ids).unwrap();
            let token = table.prepare_binding_publication_removals(token, &removals).unwrap();
            let projection = table.prepared_promotion_projection(&tree, &token).unwrap();
            prop_assert_eq!(projection.target_scope(), target);
            let projected_changes = projection.visible_changes()
                .map(|(name, entry)| (name.0.clone(), entry.map(|entry| entry.id)))
                .collect::<BTreeMap<_, _>>();
            let (predicted, predicted_snapshot) = projection.into_scope_facts().unwrap();
            let expected_touched = ids.iter().map(|id| table.get(*id).unwrap().name.0.clone())
                .chain(removals.iter().cloned()).collect::<BTreeSet<_>>();
            prop_assert_eq!(projected_changes.keys().cloned().collect::<BTreeSet<_>>(), expected_touched);
            let mut expected_visible = visible(&table, &tree, target).into_iter().collect::<BTreeMap<_, _>>();
            for (name, entry) in projected_changes {
                if let Some(id) = entry { expected_visible.insert(name, id); }
                else { expected_visible.remove(&name); }
            }
            prop_assert_eq!(table.scope_witness(&tree, target), Some(before.clone()));
            if commit {
                let ready = table.reserve_promotion(&tree,token).unwrap();
without_allocations(|| {ready.commit();});
                prop_assert_eq!(table.scope_witness(&tree, target), Some(predicted));
                prop_assert_eq!(table.scope_snapshot(&tree, target).unwrap(), predicted_snapshot);
                prop_assert_eq!(visible(&table, &tree, target).into_iter().collect::<BTreeMap<_, _>>(), expected_visible);
            } else {
                drop(token);
                prop_assert_eq!(table.scope_witness(&tree, target), Some(before));
            }
        }
    }

    #[test]
    fn prepared_promotion_histories_match_visible_model(
        history in prop::collection::vec((0u8..4, any::<bool>(), any::<bool>()), 1..48)
    ) {
        let mut tree = ScopeTree::new();
        let target = tree.mint_isolated();
        let mut table = BindingTable::new();
        let mut model = HashMap::new();
        for (step, (slot, commit, remove)) in history.into_iter().enumerate() {
            let source = tree.mint_isolated();
            let name = format!("name{slot}");
            let id = table.bind_in(source, entry(&name, step as u64 + 1)).unwrap();
            let before = visible(&table, &tree, target);
            let snapshot = table.scope_snapshot(&tree, target).unwrap();
            let revision = table.mutation_revision();
            let token = table.prepare_exact_binding_promotion_in(source, target, &[id]).unwrap();
            let removals = if remove { vec![name.clone()] } else { Vec::new() };
            let token = table.prepare_binding_publication_removals(token, &removals).unwrap();
            prop_assert_eq!(visible(&table, &tree, target), before);
            prop_assert_eq!(table.scope_snapshot(&tree, target).unwrap(), snapshot);
            prop_assert_eq!(table.mutation_revision(), revision);
            if commit {
                let ready = table.reserve_promotion(&tree,token).unwrap();
without_allocations(|| {ready.commit();});
                if remove { model.remove(&name); } else { model.insert(name.clone(), id); }
                prop_assert_eq!(table.lease_count(id), 1);
            } else {
                drop(token);
                prop_assert_eq!(table.lease_count(id), 0);
            }
            let mut expected: Vec<_> = model.iter().map(|(name, id)| (name.clone(), *id)).collect();
            expected.sort_by(|a, b| a.0.cmp(&b.0));
            prop_assert_eq!(visible(&table, &tree, target), expected);
        }
    }
}

#[test]
fn prepared_promotion_witness_refuses_exhaustion_before_mutation() {
    for revision in [0, u64::MAX - 1] {
        let mut tree = ScopeTree::new();
        let source = tree.mint_isolated();
        let target = tree.mint_isolated();
        let mut table = BindingTable::new();
        let first = table.bind_in(source, entry("first", 1)).unwrap();
        let second = table.bind_in(source, entry("second", 2)).unwrap();
        table.revision = revision;
        let token = table
            .prepare_exact_binding_promotion_in(source, target, &[first, second])
            .unwrap();
        let token = table
            .prepare_binding_publication_removals(token, &["first".to_owned()])
            .unwrap();
        let before = table.scope_witness(&tree, target);
        let before_visible = visible(&table, &tree, target);
        assert!(matches!(
            table.prepared_promotion_projection(&tree, &token),
            Err(BindingPromotionError::MutationWitnessExhausted { revision: observed, advances })
                if observed == revision && advances == 2
        ));
        assert_eq!(table.scope_witness(&tree, target), before);
        assert_eq!(visible(&table, &tree, target), before_visible);
        assert_eq!(table.revision, revision);
    }

    let mut tree = ScopeTree::new();
    let source = tree.mint_isolated();
    let target = tree.mint_isolated();
    let mut table = BindingTable::new();
    let id = table.bind_in(source, entry("last", 3)).unwrap();
    table.revision = u64::MAX - 1;
    let token = table
        .prepare_exact_binding_promotion_in(source, target, &[id])
        .unwrap();
    let (predicted, _) = table
        .prepared_promotion_projection(&tree, &token)
        .unwrap()
        .into_scope_facts()
        .unwrap();
    let ready = table.reserve_promotion(&tree, token).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.mutation_revision(), Some(u64::MAX));
    assert_eq!(table.scope_witness(&tree, target), Some(predicted));
}

#[test]
fn cancelled_promotion_then_name_removal_does_not_grow_revision_index() {
    let mut tree = ScopeTree::new();
    let target = tree.mint_isolated();
    let mut table = BindingTable::new();
    for generation in 1..=2 {
        let source = tree.mint_isolated();
        let id = table.bind_in(source, entry("answer", generation)).unwrap();
        let prepared = table
            .prepare_exact_binding_promotion_in(source, target, &[id])
            .unwrap();
        let prepared = table
            .prepare_binding_publication_removals(prepared, &["answer".into()])
            .unwrap();
        if generation == 1 {
            drop(prepared);
        } else {
            let ready = table.reserve_promotion(&tree, prepared).unwrap();
            without_allocations(|| {
                ready.commit();
            });
        }
    }
    assert!(visible(&table, &tree, target).is_empty());
}

#[test]
fn detached_capture_after_adoption_preserves_hidden_dependencies() {
    let mut tree = ScopeTree::new();
    let parent = tree.mint_isolated();
    let older = tree.mint_isolated();
    let child = tree.mint_isolated();
    let mut table = BindingTable::new();
    let hidden = table.bind_in(parent, entry("answer", 1)).unwrap();
    let dependency = table.bind_in(parent, entry("dependency", 2)).unwrap();
    let observation = table
        .bind_alias_in(
            parent,
            alias_entry(&table, "observation", 3, dependency),
            dependency,
        )
        .unwrap()
        .0;
    table.seed_detached_scope(&tree, parent, older);
    assert!(table.tips[&older].retained.contains(&dependency));
    let owner = HomeCodeOwner {
        unit: "unit".into(),
        module: "Future".into(),
        certificate: HomeCertificate([4; 32]),
    };
    let before = table.scope_snapshot(&tree, parent).unwrap();
    let counts = [hidden, dependency, observation].map(|id| table.lease_count(id));
    let next_tip = table.next_tip;
    let origin = table
        .prepare_source_owner_origin_in(&tree, parent, owner.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(parent, &[observation.var()], &["answer".into()])
        .unwrap();
    assert_eq!(before, table.scope_snapshot(&tree, parent).unwrap());
    assert_eq!(
        counts,
        [hidden, dependency, observation].map(|id| table.lease_count(id))
    );
    assert_eq!(next_tip, table.next_tip);
    assert!(table.tip_id(child).is_none());
    let ready = table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap();
    without_allocations(|| {
        ready.commit();
    });
    table.seed_detached_scope(&tree, parent, child);
    assert!(table.resolve_in(&tree, child, "answer").is_none());
    assert!(table.resolve_in(&tree, child, "observation").is_none());
    assert!(table.tips[&child].retained.contains(&observation));
    assert!(table.tips[&child].retained.contains(&hidden));
    assert!(table.tips[&child].retained.contains(&dependency));
    let selection = table.source_domain_selection_in(&tree, child).unwrap();
    assert_eq!(
        selection
            .domain_for_owner(table.source_selection[&child].current, &owner)
            .unwrap(),
        table.source_selection[&child].current
    );
    assert_ne!(
        table.source_selection[&child].current,
        table.source_selection[&parent].current
    );
    table.drain_scope(older);
    assert!(table.lease_count(dependency) > 0);
    assert!(table.drain_scope(parent).is_empty());
    assert_eq!(table.drain_scope(child).len(), 3);
    assert!(table.get(dependency).is_none());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn declaration_histories_keep_cancellation_and_repeated_capture_custody_exact(
        history in prop::collection::vec((0u8..4, any::<bool>(), any::<bool>()), 1..32)
    ) {
        let mut tree = ScopeTree::new();
        let parent = tree.mint_isolated();
        let mut table = BindingTable::new();
        let mut captured = Vec::new();
        let mut ids = Vec::new();
        for (step, (slot, commit, remove)) in history.into_iter().enumerate() {
            let name = format!("name{slot}");
            let id = table.bind_in(parent, entry(&name, step as u64 + 1)).unwrap();
            ids.push(id);
            let owner = HomeCodeOwner {
                unit: "unit".into(), module: format!("Home{step}"), certificate: HomeCertificate([step as u8; 32]),
            };
            let child = tree.mint_isolated();
            let origin = table.prepare_source_owner_origin_in(&tree, parent, owner).unwrap();
            let removals = if remove { vec![name] } else { Vec::new() };
            let changes = table.prepare_declaration_binding_changes_in(parent, &[], &removals).unwrap();
            let before = table.scope_snapshot(&tree, parent).unwrap();
            let counts: Vec<_> = ids.iter().map(|id| table.lease_count(*id)).collect();
            let next_tip = table.next_tip;
            prop_assert_eq!(table.scope_snapshot(&tree, parent).unwrap(), before);
            prop_assert_eq!(ids.iter().map(|id| table.lease_count(*id)).collect::<Vec<_>>(), counts);
            prop_assert_eq!(table.next_tip, next_tip);
            if commit {
                let mut prospective = visible(&table, &tree, parent);
                prospective.retain(|(n, _)| !removals.contains(n));
                let ready = table.reserve_declaration(&tree, Some(origin), changes).unwrap();
without_allocations(|| {ready.commit();});
                table.seed_detached_scope(&tree, parent, child);
                prop_assert_eq!(visible(&table, &tree, child), prospective);
                captured.push(child);
                for id in &ids { prop_assert_eq!(table.lease_count(*id), 1); }
                let duplicate = tree.mint_isolated();
                table.seed_detached_scope(&tree, parent, duplicate);
                prop_assert!(Arc::ptr_eq(&table.tips[&child].leases, &table.tips[&duplicate].leases));
                for id in &ids { prop_assert_eq!(table.lease_count(*id), 1); }
                captured.push(duplicate);
            } else {
                drop((origin, changes));
                prop_assert_eq!(table.lease_count(id), 0);
            }
        }
        table.drain_scope(parent);
        for child in captured { table.drain_scope(child); }
        prop_assert!(table.is_empty());
    }
}

#[test]
fn capture_counter_preflight_refuses_exhaustion_without_mutation() {
    let tree = ScopeTree::new();
    let scope = ScopeId::ROOT;
    let mut table = BindingTable::new();
    for generation in 1..=10 {
        table.validate_capture_capacity(1).unwrap();
        let before_revision = table.mutation_revision().unwrap();
        table
            .bind_in(scope, entry(&format!("capture{generation}"), generation))
            .unwrap();
        assert_eq!(table.mutation_revision().unwrap() - before_revision, 1);
    }
    assert!(visible(&table, &tree, scope)
        .iter()
        .any(|(name, _)| name == "capture1"));
    assert!(visible(&table, &tree, scope)
        .iter()
        .any(|(name, _)| name == "capture10"));
    let before = visible(&table, &tree, scope);
    table.revision = u64::MAX;
    assert!(matches!(
        table.validate_capture_capacity(1),
        Err(BindingPromotionError::MutationWitnessExhausted {
            revision: u64::MAX,
            ..
        })
    ));
    assert_eq!(visible(&table, &tree, scope), before);
}

#[test]
fn declaration_install_reservation_tracks_independent_value_leases() {
    let mut tree = ScopeTree::new();
    let scope = tree.mint_isolated();
    let mut table = BindingTable::new();
    let value = table.bind_in(scope, entry("x", 21)).unwrap();
    let prepare = |table: &mut BindingTable| {
        let mut origin = table
            .prepare_source_owner_origin_in(&tree, scope, declaration_owner(9))
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(
                &tree,
                scope,
                &mut origin,
                &[],
                &[],
                &[value],
            )
            .unwrap();
        (origin, changes)
    };
    let (origin, changes) = prepare(&mut table);
    let witness = table.scope_witness(&tree, scope);
    let retained = table.acquire_leases([value]);
    assert_eq!(table.scope_witness(&tree, scope), witness);
    let ready = table
        .reserve_declaration(&tree, Some(origin), changes)
        .unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.lease_count(value), 2);
    assert!(table.release_leases(retained).is_empty());
    assert_eq!(table.lease_count(value), 1);
    assert_eq!(table.drain_scope(scope).len(), 1);
    assert!(table.is_empty());
}

#[test]
fn reserve_promotion_requires_the_issuing_table_and_live_scopes() {
    let mut tree = ScopeTree::new();
    let source = tree.mint_isolated();
    let target = tree.mint_isolated();
    let mut issuer = BindingTable::new();
    let mut other = BindingTable::new();
    let requested = issuer.bind_in(source, entry("x", 22)).unwrap();
    assert_eq!(other.bind_in(source, entry("x", 22)).unwrap(), requested);
    assert_eq!(issuer.mutation_revision(), other.mutation_revision());

    let prepare = |table: &mut BindingTable| {
        table
            .prepare_exact_binding_promotion_in(source, target, &[requested])
            .unwrap()
    };
    let plan = prepare(&mut issuer);
    assert!(matches!(
        other.reserve_promotion(&tree, plan),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));

    let plan = prepare(&mut issuer);
    issuer.leases.insert(requested, NonZeroUsize::MAX);
    assert!(matches!(
        issuer.reserve_promotion(&tree, plan),
        Err(BindingPromotionError::LeaseCountExhausted)
    ));
    assert_eq!(issuer.lease_count(requested), usize::MAX);
    issuer.leases.remove(&requested);

    let plan = prepare(&mut issuer);
    let grant = issuer.acquire_leases([requested]);
    let reserved = issuer.reserve_promotion(&tree, plan).unwrap();
    drop(reserved);
    assert_eq!(issuer.lease_count(requested), 1);
    let plan = prepare(&mut issuer);
    assert!(issuer.release_leases(grant).is_empty());
    let ready = issuer.reserve_promotion(&tree, plan).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(issuer.lease_count(requested), 1);
    assert!(issuer.drain_scope(source).is_empty());
    assert_eq!(issuer.drain_scope(target).len(), 1);
    assert!(issuer.is_empty());

    let plan = prepare(&mut other);
    tree.retire(source);
    assert!(matches!(
        other.reserve_promotion(&tree, plan),
        Err(BindingPromotionError::MissingOrForeignBinding)
    ));
    assert!(other.resolve_in(&tree, target, "x").is_none());
    assert_eq!(other.lease_count(requested), 0);
}
