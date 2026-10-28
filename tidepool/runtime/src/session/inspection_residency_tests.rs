use super::*;
use crate::session::persistent::checkpoint_scope_tests::publication_session;

#[derive(Clone)]
struct EmptyOutput;
impl OutputSink for EmptyOutput {
    fn drain(&self) -> Vec<String> {
        Vec::new()
    }
    fn snapshot(&self) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn world_binding_capture_refuses_visible_stubs_before_missing_rows() {
    use tidepool_toolchain::timing::{HostWorkCounter, HostWorkObservation};
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        EmptyOutput,
        publication_session(&recovery, root.path(), 422),
    );
    let residency = resident.acquire_session_residency();
    let session = &mut resident.state;
    let scope = session.mint_isolated_scope();
    let original_source = session.adopt_initial_notebook_scope(scope).unwrap();
    let settled = session
        .with_source_compiler_transaction(
            original_source.original_source().clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| {
                let legacy = crate::session::prepared::tests::rooted_publication_fixture(
                    session, "aLegacy", 1300,
                );
                let legacy_module = legacy.module;
                session.bind_in(scope, legacy)?;
                // Raw retained bytes are deliberately not a checked row.
                session.retain_fixture_value_interface(legacy_module, Arc::from([1, 2, 3]));
                session.mark_legacy_value_interface(legacy_module);
                let stub = crate::session::prepared::tests::rooted_publication_fixture(
                    session, "zStub", 1301,
                );
                let identity = stub.value.identity.clone();
                let id = stub.id;
                let module = stub.module;
                session.bind_in(scope, stub)?;
                session.mark_stub_generation(module.gen());
                Ok::<_, SessionError>((legacy_module, identity, id, module))
            },
        )
        .unwrap();
    assert_eq!(
        settled.close(),
        &crate::CompilerTransactionClose::NotStarted
    );
    let (legacy_module, identity, stub_id, stub_module) = settled.into_outcome().action.unwrap();
    let source = crate::session::GenerationArtifactReference::capture(b"binding source".to_vec());
    let observation = HostWorkObservation::new();
    let refused = observation.scope(|| {
        session.capture_inspection_world_in(
            scope,
            &source,
            original_source.original_source(),
            residency.clone(),
            |_| false,
        )
    });
    match refused {
        Err(SessionError::UnsupportedCompilerWorldBinding {
            binding,
            identity: actual,
            id,
            scope: actual_scope,
            module,
        }) => {
            assert_eq!(binding.0, "zStub");
            assert_eq!(actual, identity);
            assert_eq!(id, stub_id);
            assert_eq!(actual_scope, scope);
            assert_eq!(module, stub_module);
        }
        _ => panic!("a visible generic stub must refuse the complete namespace first"),
    }
    let work = observation.snapshot();
    assert_eq!(work.get(HostWorkCounter::ColdBootstrap), 1);
    assert!(work.get(HostWorkCounter::WorldKeyFactRead) > 0);
    for counter in HostWorkCounter::ALL {
        if !matches!(
            counter,
            HostWorkCounter::ColdBootstrap | HostWorkCounter::WorldKeyFactRead
        ) {
            assert_eq!(
                work.get(counter),
                0,
                "unsupported binding performed {counter:?}"
            );
        }
    }
    assert!(matches!(
        session.capture_inspection_world_in(scope, &source, original_source.original_source(), residency.clone(), |id| id == stub_id),
        Err(SessionError::MissingRetainedValueInterface(module)) if module == legacy_module
    ));
    let hidden = session
        .capture_inspection_world_in(
            scope,
            &source,
            original_source.original_source(),
            residency.clone(),
            |_| true,
        )
        .unwrap();
    assert!(
        hidden.needs_source_capture(),
        "hidden unsupported rows do not enter the binding namespace"
    );
}

#[test]
fn cold_world_acquisition_checks_original_before_capturing_source() {
    use crate::session::inspection::{
        finish_admitted_compiler_world, run_admitted_compiler_world, WorldInspectionError,
    };
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        EmptyOutput,
        publication_session(&recovery, root.path(), 419),
    );
    let residency = resident.acquire_session_residency();
    let session = &mut resident.state;
    let scope = session.mint_isolated_scope();
    let original = session.adopt_initial_notebook_scope(scope).unwrap();
    let other_scope = session.mint_isolated_scope();
    let foreign = session.adopt_initial_notebook_scope(other_scope).unwrap();
    let source = crate::session::GenerationArtifactReference::capture(b"captured source".to_vec());
    let admitted = session
        .capture_inspection_world_in(
            scope,
            &source,
            original.original_source(),
            residency.clone(),
            |_| false,
        )
        .unwrap();
    let captured = std::cell::Cell::new(false);
    let settled = foreign
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                run_admitted_compiler_world(owner, admitted, || {
                    captured.set(true);
                    Ok(None)
                })
            },
        )
        .unwrap();
    assert!(
        !captured.get(),
        "foreign source must refuse before source capture"
    );
    assert!(matches!(
        finish_admitted_compiler_world(settled),
        Err(WorldInspectionError::Runtime(
            crate::RuntimeError::SourceAdmission(
                crate::session::SourceAdmissionError::ForeignTransaction
            )
        ))
    ));
    let admitted = session
        .capture_inspection_world_in(
            scope,
            &source,
            original.original_source(),
            residency.clone(),
            |_| false,
        )
        .unwrap();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| {
                run_admitted_compiler_world(owner, admitted, || {
                    captured.set(true);
                    Ok(None)
                })
            },
        )
        .unwrap();
    assert!(
        captured.get(),
        "the rightful owner reaches its source capture"
    );
    assert!(matches!(
        finish_admitted_compiler_world(settled),
        Err(WorldInspectionError::UnsupportedSource)
    ));
    assert!(session
        .lib()
        .tips
        .get(&scope)
        .is_none_or(|tip| tip.inspection_world.is_none()));
}

#[test]
#[ignore = "requires the dedicated rooted compiler-world lifetime group"]
fn completed_world_holds_exact_source_custody_until_install_and_abandonment() {
    use crate::session::inspection::{finish_admitted_compiler_world, run_admitted_compiler_world};
    use tidepool_toolchain::compiler_world::{CapturedCompilerSourceRoot, CapturedCompilerSources};
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        EmptyOutput,
        publication_session(&recovery, root.path(), 418),
    );
    let residency = resident.acquire_session_residency();
    let session = &mut resident.state;
    let original = session.mint_notebook_scope_with_lease(None).unwrap();
    let original_scope = original.scope();
    let target_scope = session.mint_isolated_scope();
    let target = session
        .prepared_lexical_scope_lease_with_source(target_scope, Some(original.clone()))
        .unwrap();
    assert!(!Arc::ptr_eq(&original, &target));
    assert!(target
        .prerequisites()
        .iter()
        .any(|lease| Arc::ptr_eq(lease, &original)));

    let source_owner = Arc::new(tempfile::tempdir().unwrap());
    let body = include_bytes!("fixtures/world-lifetime.hs");
    let path = PathBuf::from("WorldLifetime.hs");
    std::fs::write(source_owner.path().join(&path), body).unwrap();
    let manifest = tidepool_toolchain::cache::SourceRootManifest::from_file_digests([(
        path.clone(),
        blake3::hash(body).to_hex().to_string(),
    )])
    .unwrap();
    let revision = tidepool_toolchain::cache::source_manifests_identity(
        b"runtime-world-lifetime-test",
        &[manifest.clone()],
    );
    let reference = crate::session::GenerationArtifactReference::capture(
        serde_json::to_vec(&(source_owner.path(), revision)).unwrap(),
    );
    let sources = Arc::new(
        CapturedCompilerSources::from_captured_roots(
            vec![CapturedCompilerSourceRoot {
                manifest,
                bodies: [(path, Arc::<[u8]>::from(body.as_slice()))]
                    .into_iter()
                    .collect(),
            }],
            Arc::from(reference.bytes()),
            source_owner,
        )
        .unwrap(),
    );
    let admitted = session
        .capture_inspection_world_in(
            target_scope,
            &reference,
            original.original_source(),
            residency.clone(),
            |_| false,
        )
        .unwrap();
    let settled = original
        .with_source_compiler_transaction(
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |owner, _| run_admitted_compiler_world(owner, admitted, || Ok(Some(sources))),
        )
        .unwrap();
    assert!(
        matches!(settled.close(), crate::CompilerTransactionClose::Clean),
        "actual World acquisition close {:?}, primary {:?}",
        settled.close(),
        settled.action().as_ref().err()
    );
    let completed = finish_admitted_compiler_world(settled).unwrap();
    let observation = completed.association.clone();
    let world = completed.world().clone();
    drop(original);
    drop(target);
    session.reap_admission_leases();
    assert!(session.scope_tree().is_live(original_scope));
    assert!(session.scope_tree().is_live(target_scope));
    assert!(session.install_compiler_world_association_if_current(
        &completed.association,
        &completed.custody,
        &completed.cancellation,
        &reference,
        &completed.custody.original_source
    ));

    // Observation is not fresh admission: earned custody can still be
    // validated while its source is Fenced, and new work must refuse.
    let fence = completed
        .custody
        .original_source
        .source_admission()
        .fence()
        .unwrap();
    assert!(observation.base.observed_leases().is_ok());
    assert!(observation.base.acquire_custody(residency.clone()).is_err());
    fence.reopen(&completed.custody.original_source).unwrap();

    // A real native root makes the final scope release observable. This
    // owner-state fixture does not claim a checked notebook-cell success.
    let original = completed.custody.original_source.clone();
    let settled = session
        .with_source_compiler_transaction(
            original.clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| {
                let entry = crate::session::prepared::tests::rooted_publication_fixture(
                    session, "held", 1408,
                );
                let id = entry.id;
                let handle = entry.value.handle;
                session.bind_in(target_scope, entry).unwrap();
                (id, handle)
            },
        )
        .unwrap();
    let (id, handle) = settled.into_outcome().action;
    drop(original);
    assert!(session.bindings().get(id).is_some());
    assert!(session
        .prepared()
        .unwrap()
        .prepared_handle_of(handle.raw())
        .is_some());
    drop(completed);
    session.reap_admission_leases();
    assert!(!session.scope_tree().is_live(target_scope));
    assert!(!session.scope_tree().is_live(original_scope));
    assert!(session.bindings().get(id).is_none());
    assert!(session
        .prepared()
        .unwrap()
        .prepared_handle_of(handle.raw())
        .is_none());
    assert!(observation.base.observed_leases().is_err());
    assert!(observation.base.acquire_custody(residency.clone()).is_err());
    assert_eq!(world.logical_id(), observation.world.logical_id());
    drop(residency);
    assert_eq!(
        resident.outstanding_custody(),
        0,
        "installed association retains no work lease"
    );
}

#[test]
fn world_observation_refuses_changed_or_foreign_base() {
    let root = tempfile::tempdir().unwrap();
    let recovery = crate::session::recovery_test_fixture::RecoveryFixture::create(root.path());
    let mut resident = ResidentSession::from_persistent_for_test(
        frunk::HNil,
        EmptyOutput,
        publication_session(&recovery, root.path(), 420),
    );
    let residency = resident.acquire_session_residency();
    let session = &mut resident.state;
    let scope = session.mint_isolated_scope();
    let original_source = session.adopt_initial_notebook_scope(scope).unwrap();
    let source = crate::session::GenerationArtifactReference::capture(b"source A".to_vec());
    let admitted = session
        .capture_inspection_world_in(
            scope,
            &source,
            original_source.original_source(),
            residency.clone(),
            |_| false,
        )
        .unwrap();
    assert!(admitted.needs_source_capture());
    assert!(session.inspection_world_base_is_current(
        &admitted.base,
        &source,
        original_source.original_source()
    ));
    let other_source = crate::session::GenerationArtifactReference::capture(b"source B".to_vec());
    assert!(!session.inspection_world_base_is_current(
        &admitted.base,
        &other_source,
        original_source.original_source()
    ));
    let other = publication_session(&recovery, root.path(), 421);
    assert!(!other.inspection_world_base_is_current(
        &admitted.base,
        &source,
        original_source.original_source()
    ));
    let tip = session.lib().scope_tip(scope);
    let settled = session
        .with_source_compiler_transaction(
            original_source.original_source().clone(),
            tidepool_toolchain::artifacts::CompileWorkload::Foreground,
            crate::CompilerTransactionCancellation::new(),
            None,
            |_| {},
            |session, _| {
                let entry = crate::session::prepared::tests::rooted_publication_fixture(
                    session, "changed", 999,
                );
                session.bind_in(scope, entry)
            },
        )
        .unwrap();
    assert_eq!(
        settled.close(),
        &crate::CompilerTransactionClose::NotStarted
    );
    settled.into_outcome().action.unwrap();
    assert_eq!(session.lib().scope_tip(scope), tip);
    assert!(!session.inspection_world_base_is_current(
        &admitted.base,
        &source,
        original_source.original_source()
    ));
    let fresh = session
        .capture_inspection_world_in(
            scope,
            &source,
            original_source.original_source(),
            residency.clone(),
            |_| true,
        )
        .unwrap();
    assert!(session.inspection_world_base_is_current(
        &fresh.base,
        &source,
        original_source.original_source()
    ));
    session.retire_scope(scope);
    assert!(!session.inspection_world_base_is_current(
        &fresh.base,
        &source,
        original_source.original_source()
    ));
}
