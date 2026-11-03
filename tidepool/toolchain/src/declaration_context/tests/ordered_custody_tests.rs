use super::*;
use crate::artifact_inventory::OrderedCustodyAssembly;

#[test]
fn ordered_custody_a_b_a_preserves_last_physical_issuer_and_releases_losers() {
    let (a, producer) = metadata_fixture();
    let (b, other_producer) = metadata_fixture();
    assert_eq!(producer, other_producer);
    let scratch = tempfile::tempdir().unwrap();
    let mut a_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let first = a
        .prepare_compilation(&scratch.path().join("a"), &producer)
        .unwrap()
        .materialize(&mut a_resources)
        .unwrap();
    let mut b_resources = tidepool_extract_cmd::CompilerInputResources::default();
    let second = b
        .prepare_compilation(&scratch.path().join("b"), &producer)
        .unwrap()
        .materialize(&mut b_resources)
        .unwrap();
    let a_view = first.compiler_inputs().artifacts().clone();
    let b_view = second.compiler_inputs().artifacts().clone();
    let metadata = &first.transport_metadata;
    let a_rows = first.materialization.selected_rows(metadata);
    let b_rows = second
        .materialization
        .selected_rows(&second.transport_metadata);
    assert!(!a_rows.is_empty());
    assert_eq!(
        a_rows.keys().collect::<Vec<_>>(),
        b_rows.keys().collect::<Vec<_>>()
    );
    for (id, row) in &a_rows {
        assert!(
            !std::ptr::eq(*row, b_rows[id]),
            "independent actual writers must differ"
        );
    }
    let expected = a_rows
        .iter()
        .map(|(id, row)| (*id, *row as *const RetainedArtifactRow as usize))
        .collect::<BTreeMap<_, _>>();
    let a_lifetimes = a_rows
        .values()
        .map(|row| Arc::downgrade(&row._directory))
        .collect::<Vec<_>>();
    let b_lifetimes = b_rows
        .values()
        .map(|row| Arc::downgrade(&row._directory))
        .collect::<Vec<_>>();
    drop(a_rows);
    drop(b_rows);
    let receiver = a_view.inventory().empty_view();
    let actual = OrderedCustodyAssembly::begin(&receiver)
        .unwrap()
        .push(&a_view)
        .unwrap()
        .push(&b_view)
        .unwrap()
        .push(&a_view)
        .unwrap()
        .finish()
        .unwrap();
    assert!(actual.namespace().is_empty());
    assert!(actual.selected_native_groups().is_empty());
    let mut observed = false;
    let result = actual.retain_materialization(metadata, |owners| {
        observed = true;
        let facts = RetainedArtifactMaterialization::select_custody_facts(
            &owners,
            &metadata.retained.artifacts,
            &BTreeSet::new(),
        )
        .unwrap();
        let actual = facts
            .rows
            .iter()
            .map(|(id, row)| (*id, Arc::as_ptr(row) as usize))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            actual, expected,
            "A then B then A must end with actual A row owners"
        );
        // Inspection stops before writing or installing a new materialization.
        Err(CompileError::Io(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "inspection complete",
        )))
    });
    assert!(observed);
    assert!(
        matches!(result, Err(CompileError::Io(error)) if error.kind() == std::io::ErrorKind::Interrupted)
    );
    drop(first);
    drop(second);
    drop(a_resources);
    drop(b_resources);
    drop(a_view);
    drop(b_view);
    drop(a);
    drop(b);
    assert!(
        b_lifetimes.iter().all(|owner| owner.upgrade().is_none()),
        "overwritten B backing must release"
    );
    assert!(a_lifetimes.iter().all(|owner| owner.upgrade().is_some()));
    drop(actual);
    assert!(
        a_lifetimes.iter().all(|owner| owner.upgrade().is_none()),
        "last consumer releases selected A backing"
    );
}
