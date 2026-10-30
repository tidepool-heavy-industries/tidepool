use super::*;
use tidepool_runtime::session::{ModuleEnv, SessionLib};

pub(super) type Forest = ResidentForest<frunk::HNil, tidepool_mcp::CapturedOutput>;

/// Own the real empty resident forest and its host-side resources. Tests choose
/// their actor behaviors and explicitly shut down the forest before returning.
pub(super) struct TestForest {
    pub(super) forest: Arc<Forest>,
    // Keep publication available for the entire test, even when it does not
    // inspect deployments. Dropping this receiver changes retirement admission.
    deployments: mpsc::Receiver<LocalResidentDeployment>,
    _session_root: tempfile::TempDir,
}

impl TestForest {
    pub(super) async fn recv_deployment(&mut self) -> Option<LocalResidentDeployment> {
        self.deployments.recv().await
    }

    pub(super) fn try_recv_deployment(
        &mut self,
    ) -> Result<LocalResidentDeployment, mpsc::error::TryRecvError> {
        self.deployments.try_recv()
    }

    pub(super) async fn new() -> Self {
        let session_root = tempfile::tempdir().expect("session root");
        let session_id = tidepool_runtime::session::fresh_session_id();
        let library = SessionLib::open(
            session_id,
            session_root.path(),
            ModuleEnv::standalone_default(),
        )
        .expect("ephemeral declaration owner");
        let machine = ResidentSession::unbootstrapped(
            frunk::HNil,
            tidepool_mcp::CapturedOutput::new(),
            tidepool_runtime::DEFAULT_NURSERY_SIZE,
            Some(library),
        );
        let (forest, deployments) = Forest::new(
            ActorWorkbenchSource::new("", Vec::new()),
            session_id,
            machine,
            None,
            crate::Incarnation::FIRST,
        )
        .await
        .expect("actual resident forest owner");
        Self {
            forest: Arc::new(forest),
            deployments,
            _session_root: session_root,
        }
    }
}

/// Supply the actual captured source owner to native actor fixtures with helper roots.
pub(super) fn captured_boot_source(
    source: &ActorWorkbenchSource,
    root: Arc<tempfile::TempDir>,
) -> (
    crate::CheckpointSourceLayer,
    crate::ActorSourceLayerResolver,
) {
    let (selected, owner) =
        crate::resident_workbench::request_tests::generation_source_fixture(source, root);
    let layers = Arc::new(CaptureBootSource {
        selected: selected.clone(),
        owner,
    });
    (selected, layers)
}

/// Retain the existing source issuer's captured graph through boot and child
/// admission. This adapter issues no source and delegates exact validation.
struct CaptureBootSource {
    selected: crate::CheckpointSourceLayer,
    owner: crate::ActorSourceLayerResolver,
}

impl crate::ActorSourceLayers for CaptureBootSource {
    fn inspection_services(self: Arc<Self>) -> crate::SourceInspectionServices {
        self.owner.clone().inspection_services()
    }
    fn validate_source_authority(
        &self,
        source: &crate::CheckpointSourceLayer,
    ) -> Result<(), String> {
        self.owner.validate_source_authority(source)
    }
    fn freeze_checkpoint_layer(
        &self,
        _: tidepool_repr::PrincipalId,
    ) -> Result<crate::CheckpointSourceLayer, String> {
        Ok(self.selected.clone())
    }
    fn freeze_toolset_layer(
        &self,
        _: tidepool_repr::PrincipalId,
    ) -> Result<crate::CheckpointSourceLayer, String> {
        Ok(self.selected.clone())
    }
    fn toolset_layer_from(
        &self,
        source: &crate::CheckpointSourceLayer,
    ) -> Result<crate::CheckpointSourceLayer, String> {
        self.owner.toolset_layer_from(source)
    }
    fn admit_checkpoint_layer(
        &self,
        source: &crate::CheckpointSourceLayer,
        _: tidepool_repr::PrincipalId,
        _: &str,
    ) -> Result<Vec<std::path::PathBuf>, String> {
        self.owner.admit_retained_layer(source)
    }
    fn stage_reload(
        self: Arc<Self>,
        actor: tidepool_repr::PrincipalId,
        source: &crate::CheckpointSourceLayer,
        preserve: &[String],
    ) -> Result<Box<dyn crate::StagedActorSourceReload>, crate::SourceLayerReload> {
        self.owner.clone().stage_reload(actor, source, preserve)
    }
}
