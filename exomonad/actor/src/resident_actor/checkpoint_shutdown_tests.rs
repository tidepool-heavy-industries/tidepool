//! Checkpoint retirement keeps the actor shutdown deadline and retry evidence.

use super::*;
use crate::ContextCheckpointBoundary;
use crate::{
    ActorCapabilities, ActorPersistencePolicy, ActorPlacement, CheckpointRefusal,
    CheckpointSourceLayer, CleanupComponentOutcome,
};
use std::time::Duration;
use tidepool_codegen::scope::ScopeId;
use tidepool_repr::SessionId;
use tidepool_runtime::session::{ModuleEnv, SessionLib};

#[tokio::test(start_paused = true)]
async fn nonempty_checkpoint_shutdown_retains_uncertainty_and_retry_authority() {
    let mut owner = invocation_work::tests::Fixture::start().await;
    let root = tempfile::tempdir().unwrap();
    let id = SessionId(0xE205);
    let library = SessionLib::open(id, root.path(), ModuleEnv::standalone_default()).unwrap();
    let mut session = ResidentSession::unbootstrapped(
        frunk::HNil,
        tidepool_mcp::CapturedOutput::new(),
        tidepool_runtime::DEFAULT_NURSERY_SIZE,
        Some(library),
    );
    let actor_scope = session.mint_isolated_scope();
    let machines = Arc::new(ActorMachineRegistry::new());
    machines.insert_idle(id, Box::new(session));
    owner.environment.runner = ResidentActorRunner::new(
        machines.clone(),
        owner.environment.runner.preparation_source(),
    );
    let descriptor = ActorDescriptor::new(
        "checkpoint-shutdown",
        ActorPlacement {
            session: id,
            lexical_scope: actor_scope,
            resource_scope: RealmId::fresh(),
        },
    );
    let mut behavior = ResidentKernelBehavior::with_boot(
        descriptor,
        owner.environment.clone(),
        ResidentBoot::Workbench,
        Vec::new(),
    );
    let actor = owner.actor.identity();
    let mut source = behavior.context(actor);
    source.placement.lexical_scope = ScopeId::ROOT;
    let registry = behavior.environment.actor_admissions.clone();
    let mut captures = Vec::new();
    for name in ["pending", "released"] {
        let token = behavior
            .environment
            .runner
            .capture_checkpoint(
                source.clone(),
                registry.clone(),
                crate::CheckpointCaptureMetadata {
                    session: id,
                    name: name.into(),
                    issuer: actor,
                    issuer_capabilities: ActorCapabilities::default(),
                    issuer_model: None,
                    issuer_reasoning: None,
                    issuer_source_layer: CheckpointSourceLayer::default(),
                    boundary: ContextCheckpointBoundary::external(
                        "checkpoint-shutdown".into(),
                        name.into(),
                        "native-capture".into(),
                    ),
                    issuer_persistence_policy: ActorPersistencePolicy::Ephemeral,
                },
            )
            .await
            .unwrap();
        let scope = registry.checkpoint(&token, id).unwrap().scope;
        captures.push((token, scope));
    }
    let (pending, pending_scope) = &captures[0];
    let (released, released_scope) = &captures[1];
    registry.settle_checkpoint(released, id, true).unwrap();
    assert_eq!(
        registry
            .release_checkpoint(released, id)
            .unwrap()
            .unwrap()
            .scope(),
        *released_scope
    );
    let checkout = machines.checkout_run(id).unwrap();
    let terminal = ActorTerminal {
        kind: ActorExitKind::Cancelled,
        summary: "held checkpoint owner".into(),
        diagnostic: None,
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    let (hook, realm) = tokio::time::timeout(
        Duration::from_secs(2),
        behavior.shutdown_components(&owner.kernel, &terminal, deadline),
    )
    .await
    .expect("checkpoint checkout must share the shutdown deadline");
    assert_eq!(hook, CleanupComponentOutcome::Confirmed);
    assert!(matches!(realm, CleanupComponentOutcome::Unconfirmed(_)));
    assert!(matches!(
        registry.checkpoint(pending, id),
        Err(CheckpointRefusal::CaptureFailed)
    ));
    assert_eq!(
        registry
            .failed_checkpoint_cleanup(actor)
            .iter()
            .map(|request| (request.session(), request.scope()))
            .collect::<Vec<_>>(),
        vec![(id, *pending_scope)]
    );
    assert_eq!(
        registry
            .pending_checkpoint_releases(id)
            .iter()
            .map(|request| request.scope())
            .collect::<Vec<_>>(),
        vec![*released_scope]
    );
    tokio::time::timeout(
        Duration::from_secs(1),
        behavior.stopped(&owner.kernel, &terminal),
    )
    .await
    .expect("stopped must not reopen an unbounded checkpoint checkout");
    checkout.restore_suspended(Vec::new());

    let (hook, realm) = behavior
        .shutdown_components(
            &owner.kernel,
            &terminal,
            tokio::time::Instant::now() + Duration::from_secs(1),
        )
        .await;
    assert_eq!(hook, CleanupComponentOutcome::Confirmed);
    assert_eq!(realm, CleanupComponentOutcome::Confirmed);
    assert!(registry.pending_checkpoint_releases(id).is_empty());
    assert_eq!(registry.release_checkpoint(released, id).unwrap(), None);
    let mut checkout = machines.checkout_run(id).unwrap();
    assert!(checkout.machine().compile_view_in(*pending_scope).is_none());
    assert!(checkout
        .machine()
        .compile_view_in(*released_scope)
        .is_none());
    assert!(checkout.machine().compile_view_in(ScopeId::ROOT).is_some());
    checkout.restore_suspended(Vec::new());
    drop(behavior);
    owner.finish().await;
}
