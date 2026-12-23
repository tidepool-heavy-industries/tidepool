use super::test_support::RuntimeCheckpointFixture;
use super::*;

fn capture(
    registry: &ActorAdmissionRegistry,
    runtime: &mut RuntimeCheckpointFixture,
) -> (CheckpointToken, ScopeId, ScopeId, ContextCheckpointBoundary) {
    let captured = runtime
        .session
        .capture_checkpoint_scope(ScopeId::ROOT)
        .unwrap();
    let original = captured.captured_scope();
    let retained_scope = captured.retained_capsule().scope();
    assert_ne!(
        original, retained_scope,
        "token disposal and admitted capsule have separate lifetimes"
    );
    let boundary = ContextCheckpointBoundary::external(
        "thread".into(),
        "request".into(),
        "unfinished-parent".into(),
    );
    let token = registry
        .capture_checkpoint(CheckpointCapture {
            metadata: CheckpointCaptureMetadata {
                session: runtime.id,
                name: "capture".into(),
                issuer: ActorRef::first(crate::ActorId(1)),
                issuer_capabilities: crate::ActorCapabilities::default(),
                issuer_model: None,
                issuer_reasoning: None,
                issuer_source_layer: crate::CheckpointSourceLayer::default(),
                boundary: boundary.clone(),
                issuer_persistence_policy: crate::ActorPersistencePolicy::Durable,
            },
            host_attachment: None,
            captured,
        })
        .expect("fixture checkpoint issuer is open");
    (token, original, retained_scope, boundary)
}

fn claim_capture(registry: &ActorAdmissionRegistry, token: &CheckpointToken) -> ClaimedCheckpoint {
    registry
        .claim_spawn(
            ActorRef::first(crate::ActorId(1)),
            SessionId(7),
            Some(token),
            None,
        )
        .unwrap()
        .checkpoint
        .unwrap()
}

#[test]
fn released_capture_preserves_two_admissions_until_last_lexical_share() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let (token, original, retained_scope, boundary) = capture(&registry, &mut runtime);
    registry
        .settle_checkpoint(&token, runtime.id, true)
        .unwrap();
    let first = claim_capture(&registry, &token);
    let second = claim_capture(&registry, &token);
    let metadata = first.lease().clone();
    assert_eq!(
        metadata.issuer_persistence_policy,
        crate::ActorPersistencePolicy::Durable
    );
    assert_eq!(
        second.lease().issuer_persistence_policy,
        crate::ActorPersistencePolicy::Durable
    );
    assert!(registry
        .settle_checkpoints(metadata.issuer, &boundary, false)
        .is_empty());
    registry.retire_actor(metadata.issuer);
    let cleanup = registry
        .release_checkpoint(&token, runtime.id)
        .unwrap()
        .unwrap();
    assert_eq!(cleanup.scope(), original);
    cleanup.retire_in(&mut runtime.session).unwrap();
    assert!(runtime.session.compile_view_in(original).is_none());
    assert!(
        registry.retains_session(runtime.id),
        "admitted native capsules retain the machine"
    );
    assert!(matches!(
        registry.preview_checkpoint(&token, runtime.id),
        Err(CheckpointRefusal::ReleasedCheckpoint)
    ));
    let first_child = runtime
        .session
        .fork_scope_from_lease(first.capsule())
        .unwrap();
    let second_child = runtime
        .session
        .fork_scope_from_lease(second.capsule())
        .unwrap();
    drop(first);
    runtime.session.outstanding_custody();
    assert!(runtime.session.compile_view_in(retained_scope).is_some());
    drop(second);
    runtime.session.outstanding_custody();
    assert!(runtime.session.compile_view_in(retained_scope).is_none());
    assert!(
        !registry.retains_session(runtime.id),
        "metadata clones carry no native capsule"
    );
    assert_eq!(metadata.scope, original);
    assert!(runtime.session.compile_view_in(first_child).is_some());
    assert!(runtime.session.compile_view_in(second_child).is_some());
    runtime.session.retire_scope(first_child);
    runtime.session.retire_scope(second_child);
}

#[test]
fn undelivered_capture_releases_its_runtime_capsule() {
    let registry = ActorAdmissionRegistry::new();
    let mut runtime = RuntimeCheckpointFixture::new(SessionId(7));
    let (token, original, retained_scope, boundary) = capture(&registry, &mut runtime);
    let cleanup = registry.settle_checkpoints(ActorRef::first(crate::ActorId(1)), &boundary, false);
    assert_eq!(cleanup.len(), 1);
    assert_eq!(cleanup[0].scope(), original);
    assert!(
        registry.retains_session(runtime.id),
        "failed capture keeps its unresolved disposal"
    );
    cleanup[0].retire_in(&mut runtime.session).unwrap();
    assert!(runtime.session.compile_view_in(retained_scope).is_none());
    assert!(!registry.retains_session(runtime.id));
    assert!(matches!(
        registry.checkpoint(&token, runtime.id),
        Err(CheckpointRefusal::CaptureFailed)
    ));
}

#[test]
fn retained_checkpoint_scope_refuses_another_runtime_owner() {
    let registry = ActorAdmissionRegistry::new();
    let mut source = RuntimeCheckpointFixture::new(SessionId(7));
    let (token, _, _, _) = capture(&registry, &mut source);
    registry.settle_checkpoint(&token, source.id, true).unwrap();
    let admitted = claim_capture(&registry, &token);
    let mut foreign = RuntimeCheckpointFixture::new(SessionId(7));
    assert!(foreign
        .session
        .fork_scope_from_lease(admitted.capsule())
        .is_err());
}
