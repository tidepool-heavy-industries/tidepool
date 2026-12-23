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

fn visible(table: &BindingTable, scope: ScopeId) -> Vec<(String, SessionVarId)> {
    table
        .iter_current_in(scope)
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
fn retired_values_cannot_start_new_declaration_custody() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let input = table.bind_in(scope, entry("input", 200)).unwrap();
    let retained = table.acquire_leases([input]);
    assert!(table.retire_owner(input).unwrap().evicted.is_none());
    assert!(table.get(input).is_some());
    let mut origin = table
        .prepare_source_owner_origin_in(scope, declaration_owner(1))
        .unwrap();
    let before = table.scope_witness(scope);
    assert!(matches!(
        table.prepare_declaration_binding_changes_with_custody_in(
            scope,
            &mut origin,
            &[],
            &[input],
        ),
        Err(BindingPromotionError::MissingOrForeignBinding)
    ));
    assert_eq!(table.scope_witness(scope), before);
    assert_eq!(table.release_leases(retained).unwrap().len(), 1);
    assert_eq!(table.scope_witness(scope), before);
}

#[test]
fn declaration_hidden_custody_survives_guard_retirement_and_publication_without_names() {
    let mut table = BindingTable::new();
    let private = table.mint_isolated();
    let public = table.mint_isolated();
    let dependency = table.bind_in(private, entry("dependency", 200)).unwrap();
    let input = table.bind_in(private, entry("hidden_input", 201)).unwrap();
    let guard = table.acquire_leases([input, dependency]);
    let before = table.scope_witness(private).unwrap();
    let owner = declaration_owner(1);
    let mut origin = table
        .prepare_source_owner_origin_in(private, owner.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            private,
            &mut origin,
            &["hidden_input".into()],
            &[input, dependency],
        )
        .unwrap();
    let projected = table
        .prepared_declaration_projection(Some(&origin), &changes)
        .unwrap();
    assert!(projected
        .visible_changes()
        .all(|(_, entry)| entry.is_none()));
    assert_eq!(table.scope_witness(private), Some(before));
    assert_eq!(table.lease_count(input), 1);
    let (witness, snapshot) = projected.into_scope_facts().unwrap();
    let ready = table.reserve_declaration(Some(origin), changes).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.scope_witness(private), Some(witness));
    assert_eq!(table.scope_snapshot(private), Ok(snapshot));
    assert_eq!(table.lease_count(input), 2);
    assert_eq!(table.lease_count(dependency), 2);
    assert!(table.resolve_in(private, "hidden_input").is_none());
    assert!(table.retire_owner(input).unwrap().evicted.is_none());
    assert!(table.release_leases(guard).unwrap().is_empty());
    assert_eq!(table.lease_count(input), 1);
    assert_eq!(table.lease_count(dependency), 1);
    // Repeating an authored origin keeps the same frozen support and scoped
    // lease. Recommitting the origin still has its ordinary revision advance.
    let mut origin = table
        .prepare_source_owner_origin_in(private, owner.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            private,
            &mut origin,
            &["missing_declaration".into()],
            &[input, dependency],
        )
        .unwrap();
    let before = table.scope_witness(private).unwrap();
    let projected = table
        .prepared_declaration_projection(Some(&origin), &changes)
        .unwrap()
        .scope_witness()
        .clone();
    assert_ne!(projected, before);
    let ready = table.reserve_declaration(Some(origin), changes).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.scope_witness(private), Some(projected));
    assert_eq!(table.lease_count(input), 1);
    let publication = table
        .prepare_authored_source_publication_in(private, public, &[], &[], &[owner])
        .unwrap();
    let ready = table.reserve_promotion(publication).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert!(table.iter_current_in(public).is_empty());
    assert_eq!(table.lease_count(input), 2);
    table.retire_scope(private).unwrap();
    assert!(table.get(input).is_some());
    assert!(table.get(dependency).is_some());
    assert_eq!(table.lease_count(input), 1);
    let released = table.retire_scope(public).unwrap().bindings;
    assert_eq!(released.len(), 2);
    assert!(table.get(input).is_none());
    assert!(table.get(dependency).is_none());
}

#[test]
fn declaration_custody_preparation_cancel_foreign_and_overflow_leave_roots_unchanged() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let foreign = table.mint_isolated();
    let id = table.bind_in(scope, entry("input", 210)).unwrap();
    let foreign_id = table.bind_in(foreign, entry("input", 211)).unwrap();
    let before = table.scope_witness(scope).unwrap();
    let mut origin = table
        .prepare_source_owner_origin_in(scope, declaration_owner(3))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(scope, &mut origin, &[], &[id])
        .unwrap();
    assert_eq!(table.lease_count(id), 0);
    drop(changes);
    assert_eq!(table.scope_witness(scope), Some(before.clone()));
    for ids in [vec![foreign_id], vec![SessionVarId::from_extract(999)]] {
        assert!(matches!(
            table.prepare_declaration_binding_changes_with_custody_in(
                scope,
                &mut origin,
                &[],
                &ids,
            ),
            Err(BindingPromotionError::MissingOrForeignBinding)
        ));
    }
    assert_eq!(table.scope_witness(scope), Some(before.clone()));
    table.leases.insert(id, NonZeroUsize::MAX);
    assert!(matches!(
        table.prepare_declaration_binding_changes_with_custody_in(scope, &mut origin, &[], &[id],),
        Err(BindingPromotionError::LeaseCountExhausted)
    ));
    assert_eq!(table.lease_count(id), usize::MAX);
    assert_eq!(table.scope_witness(scope), Some(before));
    table.leases.remove(&id);
    table.revision = u64::MAX;
    let mut origin = table
        .prepare_source_owner_origin_in(scope, declaration_owner(3))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(scope, &mut origin, &[], &[id])
        .unwrap();
    assert!(matches!(
        table.prepared_declaration_projection(Some(&origin), &changes),
        Err(BindingPromotionError::MutationWitnessExhausted { advances: 2, .. })
    ));
    assert_eq!(table.lease_count(id), 0);
    drop(changes);
    assert!(table.get(id).is_some());
}

#[test]
fn declaration_republication_keeps_only_selected_promoted_bindings() {
    for select_both in [false, true] {
        let mut table = BindingTable::new();
        let owner = table.mint_isolated();
        let receiver = table.mint_isolated();
        let reader = table.mint_isolated();
        let a = entry("a", 220);
        let mut b = entry("b", 221);
        b.value.handle = a.value.handle;
        let a_identity = a.value.identity.clone();
        let b_identity = b.value.identity.clone();
        let a = table.bind_in(owner, a).unwrap();
        let b = table.bind_in(owner, b).unwrap();
        // The first value remains physically available in both histories.
        let lease = table.acquire_leases([a]);
        table
            .promote_exact_bindings_in(owner, receiver, &[a, b])
            .unwrap();
        assert_eq!(table.scope_reachable_binding_ids(receiver), vec![a, b]);
        let owner_before = table.scope_snapshot(owner).unwrap();
        let owner_witness = table.scope_witness(owner);
        let declaration = declaration_owner(78);
        let mut origin = table
            .prepare_source_owner_origin_in(receiver, declaration.clone())
            .unwrap();
        let selected = if select_both { vec![a, b] } else { vec![b] };
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(
                receiver,
                &mut origin,
                &[],
                &selected,
            )
            .unwrap();
        table
            .reserve_declaration(Some(origin), changes)
            .unwrap()
            .commit();
        assert_eq!(table.scope_snapshot(owner), Ok(owner_before));
        assert_eq!(table.scope_witness(owner), owner_witness);
        // The reader receives only the declaration, without value name writes.
        let publication = table
            .prepare_authored_source_publication_in(receiver, reader, &[], &[], &[declaration])
            .unwrap();
        table.reserve_promotion(publication).unwrap().commit();
        for scope in [owner, receiver] {
            assert!(table.retire_scope(scope).unwrap().bindings.is_empty());
        }
        assert!(table.iter_current_in(reader).is_empty());
        assert_eq!(table.scope_reachable_binding_ids(reader), selected);
        assert!(table.get(a).is_some());
        assert_eq!(
            table
                .resolve_exact_prepared_in(reader, &b_identity, 221)
                .unwrap()
                .id,
            b
        );
        assert_eq!(
            table
                .resolve_exact_prepared_in(reader, &a_identity, 220)
                .map(|entry| entry.id),
            select_both.then_some(a)
        );
        let witness = table.scope_witness(reader);
        let evicted = table.release_leases(lease).unwrap();
        assert_eq!(evicted.len(), usize::from(!select_both));
        assert_eq!(table.get(a).is_some(), select_both);
        assert_eq!(table.scope_witness(reader), witness);

        assert_eq!(
            table
                .retire_scope(reader)
                .unwrap()
                .bindings
                .into_iter()
                .map(|entry| entry.id)
                .collect::<Vec<_>>(),
            selected
        );
        assert!(table.is_empty());
    }
}

#[test]
fn declaration_custody_accepts_exact_frozen_and_promoted_support() {
    let mut table = BindingTable::new();
    let ancestor = table.mint_isolated();
    let promoted = table.mint_isolated();
    let id = table.bind_in(ancestor, entry("input", 220)).unwrap();
    let frozen = table.fork_scope(ancestor).unwrap();
    table
        .promote_exact_bindings_in(ancestor, promoted, &[id])
        .unwrap();
    for scope in [frozen, promoted] {
        let mut origin = table
            .prepare_source_owner_origin_in(scope, declaration_owner(scope.0 as u8))
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(scope, &mut origin, &[], &[id])
            .unwrap();
        let (predicted, snapshot) = table
            .prepared_declaration_projection(Some(&origin), &changes)
            .unwrap()
            .into_scope_facts()
            .unwrap();
        let ready = table.reserve_declaration(Some(origin), changes).unwrap();
        without_allocations(|| {
            ready.commit();
        });
        assert_eq!(table.scope_witness(scope), Some(predicted));
        assert_eq!(table.scope_snapshot(scope), Ok(snapshot));
    }
    assert!(table.retire_scope(ancestor).unwrap().bindings.is_empty());
    assert!(table.get(id).is_some());
    table.retire_scope(frozen).unwrap();
    assert_eq!(table.retire_scope(promoted).unwrap().bindings.len(), 1);
    assert!(table.get(id).is_none());
}

#[test]
fn declaration_frozen_support_pairs_and_cannot_be_overwritten() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let target = table.mint_isolated();
    let first = table.bind_in(scope, entry("first", 240)).unwrap();
    let second = table.bind_in(scope, entry("second", 241)).unwrap();
    let owner = declaration_owner(10);
    let mut x = table
        .prepare_source_owner_origin_in(scope, owner.clone())
        .unwrap();
    let mut y = table
        .prepare_source_owner_origin_in(scope, owner.clone())
        .unwrap();
    let dx = table
        .prepare_declaration_binding_changes_with_custody_in(scope, &mut x, &[], &[first])
        .unwrap();
    let dy = table
        .prepare_declaration_binding_changes_with_custody_in(scope, &mut y, &[], &[second])
        .unwrap();
    let original = x.binding_support().unwrap().clone();
    for (origin, delta) in [(&x, &dy), (&y, &dx)] {
        without_allocations(|| {
            assert!(matches!(
                table.prepared_declaration_projection(Some(origin), delta),
                Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
            ))
        });
    }
    let repeated = table
        .prepare_declaration_binding_changes_with_custody_in(scope, &mut x, &[], &[first])
        .unwrap();
    assert!(Arc::ptr_eq(&original, repeated.support.as_ref().unwrap()));
    assert!(matches!(
        table.prepare_declaration_binding_changes_with_custody_in(scope, &mut x, &[], &[second]),
        Err(BindingPromotionError::ConflictingSourceOrigin)
    ));
    assert!(Arc::ptr_eq(&original, x.binding_support().unwrap()));
    assert_eq!(table.lease_count(first), 0);
    assert_eq!(table.lease_count(second), 0);
    let ready = table.reserve_declaration(Some(x), dx).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert!(matches!(
        table.prepare_authored_source_publication_in(
            scope,
            target,
            &[],
            &[],
            &[declaration_owner(255)]
        ),
        Err(BindingPromotionError::MissingSourceDomain)
    ));
    let mut same = table.prepare_source_owner_origin_in(scope, owner).unwrap();
    let delta = table
        .prepare_declaration_binding_changes_with_custody_in(scope, &mut same, &[], &[first])
        .unwrap();
    assert!(Arc::ptr_eq(&original, delta.support.as_ref().unwrap()));
    assert!(Arc::ptr_eq(&original, same.binding_support().unwrap()));
    drop((same, delta, repeated, y, dy));
    assert_eq!(table.lease_count(first), 1);
    assert_eq!(table.lease_count(second), 0);
}

#[test]
fn authored_promotion_exposes_only_issued_support_and_separate_writes_for_native_preflight() {
    let mut table = BindingTable::new();
    let source = table.mint_isolated();
    let target = table.mint_isolated();
    let selected = table
        .bind_in(source, entry("hidden_selected", 270))
        .unwrap();
    let compiler_only = table.bind_in(source, entry("compiler_only", 271)).unwrap();
    let ordinary = table.bind_in(source, entry("ordinary", 272)).unwrap();
    let owner = declaration_owner(17);
    let mut origin = table
        .prepare_source_owner_origin_in(source, owner.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            source,
            &mut origin,
            &["hidden_selected".into()],
            &[selected],
        )
        .unwrap();
    table
        .reserve_declaration(Some(origin), changes)
        .unwrap()
        .commit();
    let prepared = table
        .prepare_authored_source_publication_in(source, target, &[ordinary], &[], &[owner])
        .unwrap();
    let projection = table.prepared_promotion_projection(&prepared).unwrap();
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
    table.retire_scope(source).unwrap();
    assert!(matches!(
        table.prepared_promotion_projection(&prepared),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(matches!(
        table.reserve_promotion(prepared),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(table.iter_current_in(target).is_empty());
}

#[test]
fn declaration_all_prospective_owners_require_same_issuance_even_for_equal_support() {
    for with_root in [false, true] {
        let mut table = BindingTable::new();
        let scope = table.fork_scope(ScopeId::ROOT).unwrap();
        let before_scopes = table.scope_count();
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
            .prepare_source_owner_origin_in(scope, owner.clone())
            .unwrap();
        let mut y = table.prepare_source_owner_origin_in(scope, owner).unwrap();
        let dx = table
            .prepare_declaration_binding_changes_with_custody_in(scope, &mut x, &[], &roots)
            .unwrap();
        let dy = table
            .prepare_declaration_binding_changes_with_custody_in(scope, &mut y, &[], &roots)
            .unwrap();
        assert!(dx.custody.is_none() && dy.custody.is_none());
        assert_eq!(x.binding_support(), y.binding_support());
        assert!(!Arc::ptr_eq(
            x.binding_support().unwrap(),
            y.binding_support().unwrap()
        ));
        let before = table.scope_snapshot(scope).unwrap();
        let revision = table.revision;
        let leases = table.lease_count(id);
        let next_tip = table.next_tip;
        for (origin, changes) in [(&x, &dy), (&y, &dx)] {
            without_allocations(|| {
                assert!(matches!(
                    table.prepared_declaration_projection(Some(origin), changes),
                    Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
                ));
            });
        }
        let bare = table
            .prepare_declaration_binding_changes_in(scope, &[])
            .unwrap();
        without_allocations(|| {
            assert!(matches!(
                table.prepared_declaration_projection(None, &dx),
                Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
            ));
            assert!(matches!(
                table.prepared_declaration_projection(Some(&x), &bare),
                Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
            ));
        });
        assert_eq!(table.scope_snapshot(scope).unwrap(), before);
        assert_eq!(table.revision, revision);
        assert_eq!(table.lease_count(id), leases);
        assert_eq!(table.next_tip, next_tip);
        assert_eq!(table.scope_count(), before_scopes);
        // A correctly paired empty or already-promoted preparation remains
        // supported through projection, commit and capture.
        let (_, expected) = table
            .prepared_declaration_projection(Some(&x), &dx)
            .unwrap()
            .into_scope_facts()
            .unwrap();
        let expected_visible = visible(&table, scope);
        let ready = table.reserve_declaration(Some(x), dx).unwrap();
        without_allocations(|| {
            ready.commit();
        });
        assert_eq!(table.scope_snapshot(scope).unwrap(), expected);
        let child = table.fork_scope(scope).unwrap();
        assert_eq!(visible(&table, child), expected_visible);
    }
}

#[test]
fn declaration_prospective_owners_refuse_foreign_or_stale_bare_preparations() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let mut foreign = BindingTable::new();
    assert_eq!(foreign.mint_isolated(), scope);
    let origin = foreign
        .prepare_source_owner_origin_in(scope, declaration_owner(16))
        .unwrap();
    let changes = foreign
        .prepare_declaration_binding_changes_in(scope, &[])
        .unwrap();
    without_allocations(|| {
        assert!(matches!(
            table.prepared_declaration_projection(Some(&origin), &changes),
            Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
        ));
    });
    let origin = table
        .prepare_source_owner_origin_in(scope, declaration_owner(16))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(scope, &[])
        .unwrap();
    table.bind_in(scope, entry("new", 261)).unwrap();
    without_allocations(|| {
        assert!(matches!(
            table.prepared_declaration_projection(Some(&origin), &changes),
            Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
        ));
    });
    assert_eq!(table.lease_count(SessionVarId::from_extract(261)), 0);
}

#[test]
fn declaration_frozen_support_forks_exact_ids_and_excludes_unaccepted_owners() {
    fn check_domains(
        table: &BindingTable,
        scope: ScopeId,
        owner: &tidepool_repr::execution_schema::HomeCodeOwner,
    ) {
        let native = table.native_domain_selection_in(scope).unwrap();
        let home = table.source_domain_selection_in(scope).unwrap();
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
            .native_domain_selection_in(ScopeId::ROOT)
            .unwrap()
            .current();
        assert!(
            matches!(native.domain_for_owner(foreign, owner), Err(crate::prepared_program::DemandError::MissingDomain(actual)) if actual == foreign)
        );
    }
    let mut table = BindingTable::new();
    let source = table.mint_isolated();
    let public = table.mint_isolated();
    let later_public = table.mint_isolated();
    let selected = table.bind_in(source, entry("selected", 250)).unwrap();
    let unrelated = table.bind_in(source, entry("unrelated", 251)).unwrap();
    let owner = declaration_owner(11);
    let mut issued = None;
    for (owner, id) in [
        (owner.clone(), selected),
        (declaration_owner(12), unrelated),
    ] {
        let mut origin = table.prepare_source_owner_origin_in(source, owner).unwrap();
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(source, &mut origin, &[], &[id])
            .unwrap();
        if id == selected {
            issued = origin.binding_support().cloned();
        }
        table
            .reserve_declaration(Some(origin), changes)
            .unwrap()
            .commit();
    }
    let publication = table
        .prepare_authored_source_publication_in(source, public, &[], &[], &[owner.clone()])
        .unwrap();
    let (predicted_witness, predicted) = table
        .prepared_promotion_projection(&publication)
        .unwrap()
        .into_scope_facts()
        .unwrap();
    table.reserve_promotion(publication).unwrap().commit();
    assert_eq!(table.scope_witness(public), Some(predicted_witness));
    assert_eq!(table.scope_snapshot(public).unwrap(), predicted);
    check_domains(&table, public, &owner);
    assert_eq!(table.lease_count(unrelated), 1);
    table.retire_scope(source).unwrap();
    assert!(table.get(unrelated).is_none());
    assert!(table.get(selected).is_some());
    let child = table.fork_scope(public).unwrap();
    check_domains(&table, child, &owner);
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
    table.retire_scope(public).unwrap();
    let publication = table
        .prepare_authored_source_publication_in(child, later_public, &[], &[], &[owner.clone()])
        .unwrap();
    table.reserve_promotion(publication).unwrap().commit();
    table.retire_scope(child).unwrap();
    check_domains(&table, later_public, &owner);
    assert_eq!(table.get(selected).unwrap().id, selected);
    assert_eq!(table.retire_scope(later_public).unwrap().bindings.len(), 1);
    assert!(table.get(selected).is_none());
}

#[test]
fn declaration_missing_support_is_distinct_from_issued_empty_support() {
    let mut table = BindingTable::new();
    let source = table.mint_isolated();
    let target = table.mint_isolated();
    let missing = declaration_owner(13);
    let origin = table
        .prepare_source_owner_origin_in(source, missing.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(source, &[])
        .unwrap();
    table
        .reserve_declaration(Some(origin), changes)
        .unwrap()
        .commit();
    assert!(matches!(
        table.prepare_authored_source_publication_in(source, target, &[], &[], &[missing]),
        Err(BindingPromotionError::MissingAuthoredBindingSupport)
    ));
    let empty = declaration_owner(14);
    let mut origin = table
        .prepare_source_owner_origin_in(source, empty.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(source, &mut origin, &[], &[])
        .unwrap();
    assert!(origin.binding_support().unwrap().roots.is_empty());
    assert!(table
        .prepared_declaration_projection(Some(&origin), &changes)
        .is_ok());
    table
        .reserve_declaration(Some(origin), changes)
        .unwrap()
        .commit();
    let prepared = table
        .prepare_authored_source_publication_in(source, target, &[], &[], &[empty])
        .unwrap();
    let ready = table.reserve_promotion(prepared).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert!(table.iter_current_in(target).is_empty());
}

#[test]
fn prepared_declaration_projection_matches_committed_name_histories() {
    // Only changes to the receiving scope affect its witness.
    for inherited in [false, true] {
        for with_origin in [false, true] {
            let mut table = BindingTable::new();
            let outside = table.mint_isolated();
            table.bind_in(ScopeId::ROOT, entry("answer", 1)).unwrap();
            let target = if inherited {
                table.fork_scope(ScopeId::ROOT).unwrap()
            } else {
                table.mint_isolated()
            };
            table.bind_in(target, entry("answer", 2)).unwrap();
            table.bind_in(target, entry("second", 3)).unwrap();
            let unrelated = table.bind_in(outside, entry("unrelated", 4)).unwrap();
            for (step, removals) in [
                vec!["missing", "missing"],
                vec!["answer", "second", "answer"],
                vec!["answer"],
                vec![],
            ]
            .into_iter()
            .enumerate()
            {
                let removals = removals.into_iter().map(str::to_owned).collect::<Vec<_>>();
                let before = table.scope_snapshot(target).unwrap();
                let before_witness = table.scope_witness(target).unwrap();
                let before_revision = table.mutation_revision();
                let origin = with_origin.then(|| {
                    table
                        .prepare_source_owner_origin_in(target, declaration_owner(step as u8))
                        .unwrap()
                });
                let changes = table
                    .prepare_declaration_binding_changes_in(target, &removals)
                    .unwrap();
                let projection = table
                    .prepared_declaration_projection(origin.as_ref(), &changes)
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
                assert!(!projected_snapshot.dependencies.contains(&unrelated));
                assert_eq!(table.scope_snapshot(target).unwrap(), before);
                assert_eq!(table.scope_witness(target).unwrap(), before_witness);
                assert_eq!(table.mutation_revision(), before_revision);
                let ready = table.reserve_declaration(origin, changes).unwrap();
                without_allocations(|| {
                    ready.commit();
                });
                assert_eq!(table.scope_witness(target), Some(predicted));
                assert_eq!(table.scope_snapshot(target), Ok(projected_snapshot));
                for (name, selected) in selections {
                    assert_eq!(
                        table
                            .resolve_in(target, &name)
                            .map(|entry| (entry.id, entry.scope)),
                        selected
                    );
                }
            }
        }
    }
}

#[test]
fn prepared_declaration_projection_refuses_foreign_stale_and_retired_before_mutation() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let other_scope = table.mint_isolated();
    let mut foreign = BindingTable::new();
    assert_eq!(foreign.mint_isolated(), scope);
    let changes = table
        .prepare_declaration_binding_changes_in(scope, &[])
        .unwrap();
    let foreign_changes = foreign
        .prepare_declaration_binding_changes_in(scope, &[])
        .unwrap();
    let foreign_origin = foreign
        .prepare_source_owner_origin_in(scope, declaration_owner(0))
        .unwrap();
    let wrong_scope_origin = table
        .prepare_source_owner_origin_in(other_scope, declaration_owner(0))
        .unwrap();
    assert_eq!(table.revision, foreign.revision);
    for (origin, delta) in [
        (None, &foreign_changes),
        (Some(&foreign_origin), &changes),
        (Some(&wrong_scope_origin), &changes),
    ] {
        without_allocations(|| {
            assert!(matches!(
                table.prepared_declaration_projection(origin, delta),
                Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
            ))
        });
    }
    let before = table.scope_snapshot(scope).unwrap();
    table.retire_scope(scope).unwrap();
    let retired_revision = table.revision;
    assert!(matches!(
        table.prepared_declaration_projection(None, &changes),
        Err(BindingPromotionError::UnverifiableSourceSelection)
    ));
    assert_eq!(table.revision, retired_revision);
    assert!(table.live.is_empty());
    let origin = table
        .prepare_source_owner_origin_in(other_scope, declaration_owner(0))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(other_scope, &[])
        .unwrap();
    table.bind_in(other_scope, entry("changed", 1)).unwrap();
    let current = table.scope_snapshot(other_scope).unwrap();
    without_allocations(|| {
        assert!(matches!(
            table.prepared_declaration_projection(Some(&origin), &changes),
            Err(BindingPromotionError::StaleOrForeignDeclarationPreparation)
        ))
    });
    assert_eq!(table.scope_snapshot(other_scope).unwrap(), current);
    // The refusal did not publish either prepared origin.
    assert_eq!(table.source_selection.get(&scope), None);
    assert!(before.dependencies.is_empty());
}

#[test]
fn prepared_declaration_projection_refuses_revision_exhaustion_before_commit() {
    for revision in [u64::MAX - 2, u64::MAX - 1, u64::MAX] {
        let scope = ScopeId::ROOT;
        let mut table = BindingTable::new();
        let id = table.bind_in(scope, entry("value", 2)).unwrap();
        table.revision = revision;
        let mut origin = table
            .prepare_source_owner_origin_in(scope, declaration_owner(0))
            .unwrap();
        // The origin, new custody and name removal each advance the witness.
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(
                scope,
                &mut origin,
                &["value".into()],
                &[id],
            )
            .unwrap();
        let before = table.scope_witness(scope);
        assert!(
            matches!(table.prepared_declaration_projection(Some(&origin), &changes),
            Err(BindingPromotionError::MutationWitnessExhausted { revision: observed, advances: 3 }) if observed == revision)
        );
        assert_eq!(table.scope_witness(scope), before);
        assert_eq!(table.resolve_in(scope, "value").unwrap().id, id);
        assert_eq!(table.lease_count(id), 0);
        assert_eq!(table.revision, revision);
    }
    let mut table = BindingTable::new();
    table.revision = u64::MAX - 1;
    let origin = table
        .prepare_source_owner_origin_in(ScopeId::ROOT, declaration_owner(0))
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_in(ScopeId::ROOT, &[])
        .unwrap();
    let predicted = table
        .prepared_declaration_projection(Some(&origin), &changes)
        .unwrap()
        .scope_witness()
        .clone();
    let ready = table.reserve_declaration(Some(origin), changes).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.scope_witness(ScopeId::ROOT), Some(predicted));
    assert_eq!(table.revision, u64::MAX);
}

#[test]
fn promotion_shadowing_keeps_hidden_dependency_custody_without_install_allocations() {
    let mut table = BindingTable::new();
    let source = table.mint_isolated();
    let target = table.mint_isolated();
    let root = table.bind_in(source, entry("root", 1)).unwrap();
    let answer = table.bind_in(source, entry("answer", 2)).unwrap();
    let before = table.scope_snapshot(target).unwrap();
    let promotion = table
        .prepare_exact_publication_in(source, target, &[answer], &[])
        .unwrap();
    let promotion = table
        .prepare_binding_publication_removals(promotion, &["answer".into()])
        .unwrap();
    assert_eq!(before, table.scope_snapshot(target).unwrap());
    assert_eq!(table.lease_count(root), 0);
    drop(promotion);
    assert_eq!(table.lease_count(answer), 0);
    let promotion = table
        .prepare_exact_publication_in(source, target, &[answer], &[])
        .unwrap();
    let promotion = table
        .prepare_binding_publication_removals(promotion, &["answer".into()])
        .unwrap();
    let ready = table.reserve_promotion(promotion).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert!(table.resolve_in(target, "answer").is_none());
    assert_eq!(table.lease_count(root), 0);
    assert_eq!(table.lease_count(answer), 1);
    let evicted = table.retire_scope(source).unwrap().bindings;
    assert_eq!(evicted.len(), 1);
    assert_eq!(evicted[0].id, root);
    assert_eq!(table.scope_reachable_binding_ids(target), vec![answer]);
    assert_eq!(table.retire_scope(target).unwrap().bindings.len(), 1);
    assert!(table.is_empty());
}

#[test]
fn exact_visibility_query_tracks_frozen_and_promoted_identities() {
    let mut table = BindingTable::new();
    let owner = table.mint_isolated();
    let public = table.mint_isolated();
    let sibling = table.mint_isolated();
    let original = table.bind_in(owner, entry("x", 701)).unwrap();
    let frozen = table.fork_scope(owner).unwrap();
    table
        .promote_exact_bindings_in(owner, public, &[original])
        .unwrap();
    let other = table.bind_in(sibling, entry("x", 702)).unwrap();
    assert_eq!(table.is_binding_visible_in(frozen, original), Ok(true));
    assert_eq!(table.is_binding_visible_in(public, original), Ok(true));
    assert_eq!(table.is_binding_visible_in(sibling, original), Ok(false));
    assert_eq!(table.is_binding_visible_in(sibling, other), Ok(true));
    let mut peer = entry("peer", 703);
    peer.value.handle = table.get(original).unwrap().value.handle;
    let peer = table.bind_in(owner, peer).unwrap();
    table.remove_current_in(owner, "x");
    assert_eq!(table.is_binding_visible_in(owner, original), Ok(false));
    assert_eq!(table.is_binding_visible_in(owner, peer), Ok(true));
    assert_eq!(table.is_binding_visible_in(frozen, original), Ok(true));
    assert_eq!(table.is_binding_visible_in(public, original), Ok(true));
    let changed_name = entry("changed_name", 701);
    assert!(table.bind_in(owner, changed_name).is_err());
    assert_eq!(table.is_binding_visible_in(sibling, original), Ok(false));
}

#[test]
fn prepared_projection_preserves_ancestor_after_local_removal() {
    let mut table = BindingTable::new();
    let source = table.mint_isolated();
    let ancestor = table.bind_in(ScopeId::ROOT, entry("ancestor", 7)).unwrap();
    let target = table.fork_scope(ScopeId::ROOT).unwrap();
    table.bind_in(target, entry("ancestor", 8)).unwrap();
    let token = table
        .prepare_exact_publication_in(source, target, &[], &[])
        .unwrap();
    let token = table
        .prepare_binding_publication_removals(token, &["ancestor".into()])
        .unwrap();
    let projection = table.prepared_promotion_projection(&token).unwrap();
    let changes = projection
        .visible_changes()
        .map(|(name, entry)| (name.0.clone(), entry.map(|entry| entry.id)))
        .collect::<Vec<_>>();
    assert_eq!(changes, vec![("ancestor".into(), None)]);
    let ready = table.reserve_promotion(token).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert!(table.resolve_in(target, "ancestor").is_none());
    assert_eq!(
        table.resolve_in(ScopeId::ROOT, "ancestor").unwrap().id,
        ancestor
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn prepared_promotion_witness_matches_committed_history(
        inherited in any::<bool>(),
        history in prop::collection::vec((0u8..16, 0u8..16, any::<bool>()), 0..32),
    ) {
        let mut table = BindingTable::new();
        let ancestor = table.bind_in(ScopeId::ROOT, entry("ancestor", 7)).unwrap();
        let target = if inherited {
            table.fork_scope(ScopeId::ROOT).unwrap()
        } else {
            table.mint_isolated()
        };
        let mut visible_model = BTreeMap::new();
        if inherited {
            visible_model.insert("ancestor".to_owned(), ancestor);
        }
        // Every history covers append, shadow, several names, removals and
        // an empty name delta; the suffix shrinks independently.
        let prefix = [(9, 8, false), (1, 0, true), (1, 0, true), (6, 1, true), (0, 0, true), (0, 12, true)];
        let names = ["name0", "name1", "name2", "ancestor"];
        for (step, (writes, removals, commit)) in prefix.into_iter().chain(history).enumerate() {
            let source = table.mint_isolated();
            let mut ids = Vec::new();
            let mut expected_changes = BTreeMap::new();
            for (slot, name) in names.iter().enumerate() {
                if writes & (1u8 << slot) != 0 {
                    let id = table.bind_in(source, entry(name, 1000 + (step * 4 + slot) as u64)).unwrap();
                    ids.push(id);
                    expected_changes.insert((*name).to_owned(), Some(id));
                }
            }
            let removals = names.iter().enumerate()
                .filter(|(slot, _)| removals & (1u8 << *slot) != 0)
                .map(|(_, name)| (*name).to_owned())
                .collect::<Vec<_>>();
            for name in &removals {
                expected_changes.insert(name.clone(), None);
            }
            let before = table.scope_witness(target).unwrap();
            let token = table.prepare_exact_publication_in(source, target, &ids, &[]).unwrap();
            let token = table.prepare_binding_publication_removals(token, &removals).unwrap();
            let projection = table.prepared_promotion_projection(&token).unwrap();
            prop_assert_eq!(projection.target_scope(), target);
            let projected_changes = projection.visible_changes()
                .map(|(name, entry)| (name.0.clone(), entry.map(|entry| entry.id)))
                .collect::<Vec<_>>();
            prop_assert_eq!(projected_changes.len(), expected_changes.len());
            prop_assert_eq!(projected_changes.into_iter().collect::<BTreeMap<_, _>>(), expected_changes.clone());
            let (predicted, predicted_snapshot) = projection.into_scope_facts().unwrap();
            prop_assert_eq!(table.scope_witness(target), Some(before.clone()));
            let mut projected_model = visible_model.clone();
            for (name, winner) in expected_changes {
                if let Some(id) = winner {
                    projected_model.insert(name, id);
                } else {
                    projected_model.remove(&name);
                }
            }
            let projected_names = predicted_snapshot.visible_bindings()
                .map(|(name, id)| (name.0.clone(), id))
                .collect::<BTreeMap<_, _>>();
            prop_assert_eq!(&projected_names, &projected_model);
            if commit {
                let ready = table.reserve_promotion(token).unwrap();
                without_allocations(|| { ready.commit(); });
                prop_assert_eq!(table.scope_witness(target), Some(predicted));
                prop_assert_eq!(table.scope_snapshot(target).unwrap(), predicted_snapshot);
                visible_model = projected_model;
            } else {
                drop(token);
                prop_assert_eq!(table.scope_witness(target), Some(before));
            }
            let actual = visible(&table, target).into_iter().collect::<BTreeMap<_, _>>();
            prop_assert_eq!(&actual, &visible_model);
        }
    }

    #[test]
    fn prepared_promotion_histories_match_visible_model(
        history in prop::collection::vec((0u8..4, any::<bool>(), any::<bool>()), 1..48)
    ) {
        let mut table = BindingTable::new();
        let target = table.mint_isolated();
        let mut model = HashMap::new();
        for (step, (slot, commit, remove)) in history.into_iter().enumerate() {
            let source = table.mint_isolated();
            let name = format!("name{slot}");
            let id = table.bind_in(source, entry(&name, step as u64 + 1)).unwrap();
            let before = visible(&table, target);
            let snapshot = table.scope_snapshot(target).unwrap();
            let revision = table.mutation_revision();
            let token = table.prepare_exact_publication_in(source, target, &[id], &[]).unwrap();
            let removals = if remove { vec![name.clone()] } else { Vec::new() };
            let token = table.prepare_binding_publication_removals(token, &removals).unwrap();
            prop_assert_eq!(visible(&table, target), before);
            prop_assert_eq!(table.scope_snapshot(target).unwrap(), snapshot);
            prop_assert_eq!(table.mutation_revision(), revision);
            if commit {
                let ready = table.reserve_promotion(token).unwrap();
without_allocations(|| {ready.commit();});
                if remove { model.remove(&name); } else { model.insert(name.clone(), id); }
                prop_assert_eq!(table.lease_count(id), 1);
            } else {
                drop(token);
                prop_assert_eq!(table.lease_count(id), 0);
            }
            let mut expected: Vec<_> = model.iter().map(|(name, id)| (name.clone(), *id)).collect();
            expected.sort_by(|a, b| a.0.cmp(&b.0));
            prop_assert_eq!(visible(&table, target), expected);
        }
    }
}

#[test]
fn prepared_promotion_witness_refuses_exhaustion_before_mutation() {
    for revision in [0, u64::MAX - 1] {
        let mut table = BindingTable::new();
        let source = table.mint_isolated();
        let target = table.mint_isolated();
        let first = table.bind_in(source, entry("first", 1)).unwrap();
        let second = table.bind_in(source, entry("second", 2)).unwrap();
        table.revision = revision;
        let token = table
            .prepare_exact_publication_in(source, target, &[first, second], &[])
            .unwrap();
        let token = table
            .prepare_binding_publication_removals(token, &["first".to_owned()])
            .unwrap();
        let before = table.scope_witness(target);
        let before_visible = visible(&table, target);
        assert!(matches!(
            table.prepared_promotion_projection(&token),
            Err(BindingPromotionError::MutationWitnessExhausted { revision: observed, advances })
                if observed == revision && advances == 2
        ));
        assert_eq!(table.scope_witness(target), before);
        assert_eq!(visible(&table, target), before_visible);
        assert_eq!(table.revision, revision);
    }

    let mut table = BindingTable::new();
    let source = table.mint_isolated();
    let target = table.mint_isolated();
    let id = table.bind_in(source, entry("last", 3)).unwrap();
    table.revision = u64::MAX - 1;
    let token = table
        .prepare_exact_publication_in(source, target, &[id], &[])
        .unwrap();
    let (predicted, _) = table
        .prepared_promotion_projection(&token)
        .unwrap()
        .into_scope_facts()
        .unwrap();
    let ready = table.reserve_promotion(token).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.mutation_revision(), Some(u64::MAX));
    assert_eq!(table.scope_witness(target), Some(predicted));
}

#[test]
fn cancelled_promotion_then_name_removal_does_not_grow_revision_index() {
    let mut table = BindingTable::new();
    let target = table.mint_isolated();
    for generation in 1..=2 {
        let source = table.mint_isolated();
        let id = table.bind_in(source, entry("answer", generation)).unwrap();
        let prepared = table
            .prepare_exact_publication_in(source, target, &[id], &[])
            .unwrap();
        let prepared = table
            .prepare_binding_publication_removals(prepared, &["answer".into()])
            .unwrap();
        if generation == 1 {
            drop(prepared);
        } else {
            let ready = table.reserve_promotion(prepared).unwrap();
            without_allocations(|| {
                ready.commit();
            });
        }
    }
    assert!(visible(&table, target).is_empty());
}

#[test]
fn detached_capture_after_adoption_preserves_hidden_dependencies() {
    let mut table = BindingTable::new();
    let parent = table.mint_isolated();
    let hidden = table.bind_in(parent, entry("answer", 1)).unwrap();
    let dependency = table.bind_in(parent, entry("dependency", 2)).unwrap();
    let older = table.fork_scope(parent).unwrap();
    assert!(table.tips[&older].retained.contains(&dependency));
    let owner = HomeCodeOwner {
        unit: "unit".into(),
        module: "Future".into(),
        certificate: HomeCertificate([4; 32]),
    };
    let before = table.scope_snapshot(parent).unwrap();
    let counts = [hidden, dependency].map(|id| table.lease_count(id));
    let next_tip = table.next_tip;
    let before_scopes = table.scope_count();
    let mut origin = table
        .prepare_source_owner_origin_in(parent, owner.clone())
        .unwrap();
    let changes = table
        .prepare_declaration_binding_changes_with_custody_in(
            parent,
            &mut origin,
            &["answer".into()],
            &[hidden],
        )
        .unwrap();
    assert_eq!(before, table.scope_snapshot(parent).unwrap());
    assert_eq!(counts, [hidden, dependency].map(|id| table.lease_count(id)));
    assert_eq!(next_tip, table.next_tip);
    assert_eq!(table.scope_count(), before_scopes);
    let ready = table.reserve_declaration(Some(origin), changes).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    let child = table.fork_scope(parent).unwrap();
    assert!(table.resolve_in(child, "answer").is_none());
    assert_eq!(table.resolve_in(older, "answer").unwrap().id, hidden);
    assert!(table.tips[&child].retained.contains(&hidden));
    assert!(table.tips[&child].retained.contains(&dependency));
    let selection = table.source_domain_selection_in(child).unwrap();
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
    table.retire_scope(older).unwrap();
    assert!(table.lease_count(dependency) > 0);
    assert!(table.retire_scope(parent).unwrap().bindings.is_empty());
    assert_eq!(table.retire_scope(child).unwrap().bindings.len(), 2);
    assert!(table.get(dependency).is_none());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]
    #[test]
    fn declaration_histories_keep_cancellation_and_repeated_capture_custody_exact(
        history in prop::collection::vec((0u8..4, any::<bool>(), any::<bool>()), 1..32)
    ) {
        let mut table = BindingTable::new();
        let parent = table.mint_isolated();
        let mut captured = Vec::new();
        let mut ids = Vec::new();
        for (step, (slot, commit, remove)) in history.into_iter().enumerate() {
            let name = format!("name{slot}");
            let id = table.bind_in(parent, entry(&name, step as u64 + 1)).unwrap();
            ids.push(id);
            let owner = HomeCodeOwner {
                unit: "unit".into(), module: format!("Home{step}"), certificate: HomeCertificate([step as u8; 32]),
            };
            let origin = table.prepare_source_owner_origin_in(parent, owner).unwrap();
            let removals = if remove { vec![name] } else { Vec::new() };
            let changes = table.prepare_declaration_binding_changes_in(parent, &removals).unwrap();
            let before = table.scope_snapshot(parent).unwrap();
            let counts: Vec<_> = ids.iter().map(|id| table.lease_count(*id)).collect();
            let next_tip = table.next_tip;
            prop_assert_eq!(table.scope_snapshot(parent).unwrap(), before);
            prop_assert_eq!(ids.iter().map(|id| table.lease_count(*id)).collect::<Vec<_>>(), counts);
            prop_assert_eq!(table.next_tip, next_tip);
            if commit {
                let mut prospective = visible(&table, parent);
                prospective.retain(|(n, _)| !removals.contains(n));
                let ready = table.reserve_declaration(Some(origin), changes).unwrap();
                without_allocations(|| { ready.commit(); });
                let child = table.fork_scope(parent).unwrap();
                prop_assert_eq!(visible(&table, child), prospective);
                captured.push(child);
                for id in &ids { prop_assert_eq!(table.lease_count(*id), 1); }
                let duplicate = table.fork_scope(parent).unwrap();
                prop_assert!(Arc::ptr_eq(&table.tips[&child].leases, &table.tips[&duplicate].leases));
                for id in &ids { prop_assert_eq!(table.lease_count(*id), 1); }
                captured.push(duplicate);
            } else {
                drop((origin, changes));
                prop_assert_eq!(table.lease_count(id), 0);
            }
        }
        table.retire_scope(parent).unwrap();
        for child in captured { table.retire_scope(child).unwrap().bindings; }
        prop_assert!(table.is_empty());
    }
}

#[test]
fn capture_counter_preflight_refuses_exhaustion_without_mutation() {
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
    assert!(visible(&table, scope)
        .iter()
        .any(|(name, _)| name == "capture1"));
    assert!(visible(&table, scope)
        .iter()
        .any(|(name, _)| name == "capture10"));
    let before = visible(&table, scope);
    table.revision = u64::MAX;
    assert!(matches!(
        table.validate_capture_capacity(1),
        Err(BindingPromotionError::MutationWitnessExhausted {
            revision: u64::MAX,
            ..
        })
    ));
    assert_eq!(visible(&table, scope), before);
}

#[test]
fn declaration_install_reservation_tracks_independent_value_leases() {
    let mut table = BindingTable::new();
    let scope = table.mint_isolated();
    let value = table.bind_in(scope, entry("x", 21)).unwrap();
    let prepare = |table: &mut BindingTable| {
        let mut origin = table
            .prepare_source_owner_origin_in(scope, declaration_owner(9))
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(scope, &mut origin, &[], &[value])
            .unwrap();
        (origin, changes)
    };
    let (origin, changes) = prepare(&mut table);
    let witness = table.scope_witness(scope);
    let retained = table.acquire_leases([value]);
    assert_eq!(table.scope_witness(scope), witness);
    let ready = table.reserve_declaration(Some(origin), changes).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(table.lease_count(value), 2);
    assert!(table.release_leases(retained).unwrap().is_empty());
    assert_eq!(table.lease_count(value), 1);
    assert_eq!(table.retire_scope(scope).unwrap().bindings.len(), 1);
    assert!(table.is_empty());
}

#[test]
fn reserve_promotion_requires_the_issuing_table_and_live_scopes() {
    let mut issuer = BindingTable::new();
    let source = issuer.mint_isolated();
    let target = issuer.mint_isolated();
    let mut other = BindingTable::new();
    assert_eq!(other.mint_isolated(), source);
    assert_eq!(other.mint_isolated(), target);
    let requested = issuer.bind_in(source, entry("x", 22)).unwrap();
    assert_eq!(other.bind_in(source, entry("x", 22)).unwrap(), requested);
    assert_eq!(issuer.mutation_revision(), other.mutation_revision());

    let prepare = |table: &mut BindingTable| {
        table
            .prepare_exact_publication_in(source, target, &[requested], &[])
            .unwrap()
    };
    let plan = prepare(&mut issuer);
    assert!(matches!(
        other.reserve_promotion(plan),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));

    let plan = prepare(&mut issuer);
    issuer.leases.insert(requested, NonZeroUsize::MAX);
    assert!(matches!(
        issuer.reserve_promotion(plan),
        Err(BindingPromotionError::LeaseCountExhausted)
    ));
    assert_eq!(issuer.lease_count(requested), usize::MAX);
    issuer.leases.remove(&requested);

    let plan = prepare(&mut issuer);
    let grant = issuer.acquire_leases([requested]);
    let reserved = issuer.reserve_promotion(plan).unwrap();
    drop(reserved);
    assert_eq!(issuer.lease_count(requested), 1);
    let plan = prepare(&mut issuer);
    assert!(issuer.release_leases(grant).unwrap().is_empty());
    let ready = issuer.reserve_promotion(plan).unwrap();
    without_allocations(|| {
        ready.commit();
    });
    assert_eq!(issuer.lease_count(requested), 1);
    assert!(issuer.retire_scope(source).unwrap().bindings.is_empty());
    assert_eq!(issuer.retire_scope(target).unwrap().bindings.len(), 1);
    assert!(issuer.is_empty());

    let plan = prepare(&mut other);
    other.retire_scope(source).unwrap();
    assert!(matches!(
        other.prepared_promotion_projection(&plan),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(matches!(
        other.reserve_promotion(plan),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(other.resolve_in(target, "x").is_none());
    assert_eq!(other.lease_count(requested), 0);
}
