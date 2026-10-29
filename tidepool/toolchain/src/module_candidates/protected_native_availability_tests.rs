//! Ordinary cache records cannot replace protected compiler inputs.

use super::*;

#[test]
fn protected_ordinary_record_remains_excluded_before_source_preflight() {
    let sources = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let record = super::tests::candidate_fixture(sources.path(), "ProtectedOrdinary");
    let key = (record.unit.clone(), record.module.clone());
    let context = ExactCandidateContext::new(BTreeSet::from([key]), BTreeSet::new());
    let selected = super::select_records_inner(
        b"endpoint",
        &[],
        scratch.path(),
        vec![(record, CandidateOrigin::Ordinary)],
        Some(&context),
    )
    .unwrap();
    assert!(selected.by_owner.is_empty());
    assert!(selected.contextual_native_availability.is_empty());
}
