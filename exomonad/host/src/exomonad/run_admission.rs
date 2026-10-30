//! Source and journal admission shared by CLI launches and hosted embeddings.
//!
//! This is input admission, not actor or provider readiness. Runtime-product
//! validation and launch-coordinate publication remain with the outer launcher.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use super::{workspace::FrozenWorkspace, ExomonadAgentDefaults};
use crate::actor_host::ActorHostConfig;
use tidepool_atomic_write::DirectoryAnchor;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(crate) struct RunSourceAdmission {
    run_id: String,
    workspace: PathBuf,
    directory: DirectoryAnchor,
    frozen: FrozenWorkspace,
    active_source: String,
}

/// Actual services and process coordinates supplied by the embedding owner.
/// Authored source, prompts and provider settings come from the frozen project.
pub(crate) struct HostRuntimeBindings {
    pub systemd_slice: Option<exomonad_node::systemd_slice::SystemdSlice>,
    pub command_resources: Option<Arc<exomonad_node::command_resources::CommandResourceClient>>,
    pub executable: PathBuf,
    pub session: String,
    pub pane_environment: BTreeMap<String, String>,
    pub jev: Option<exomonad_actor::JevBackendHandle>,
    pub inference_auth: Option<crate::actor_host::run_auth::RunAuth>,
}

impl RunSourceAdmission {
    pub(crate) async fn fresh(
        directory: DirectoryAnchor,
        workspace: PathBuf,
        run_id: String,
    ) -> Result<Self> {
        let frozen = FrozenWorkspace::capture(&workspace, directory.path())?;
        Self::admit_selection(directory, workspace, run_id, frozen).await
    }

    /// Finish fresh admission after the capture owner has selected its inputs.
    /// Reopen that exact selection; never substitute the current authored files.
    pub(crate) async fn admit_captured(
        directory: DirectoryAnchor,
        workspace: PathBuf,
        run_id: String,
    ) -> Result<Self> {
        let frozen = FrozenWorkspace::reopen(directory.path())?;
        Self::admit_selection(directory, workspace, run_id, frozen).await
    }

    async fn admit_selection(
        directory: DirectoryAnchor,
        workspace: PathBuf,
        run_id: String,
        frozen: FrozenWorkspace,
    ) -> Result<Self> {
        frozen.config()?;
        let active_source = super::source::SourceLayer::new(directory.path())
            .ensure_active(&frozen)?
            .identity;
        crate::actor_host::admit_run_journals(&directory, &workspace, &run_id).await?;
        Ok(Self {
            run_id,
            workspace,
            directory,
            frozen,
            active_source,
        })
    }

    pub(crate) fn reopen(
        directory: DirectoryAnchor,
        workspace: PathBuf,
        run_id: String,
    ) -> Result<Self> {
        let frozen = FrozenWorkspace::reopen(directory.path())?;
        frozen.config()?;
        let active_source = super::source::SourceLayer::new(directory.path())
            .reopen_active()?
            .identity;
        // Observation does not claim a journal writer or recreate missing history.
        let actor_journal = directory.resolve("actor-lifecycle.v2.jsonl")?;
        exomonad_actor::ActorRecoveryJournal::read_observed_required(&actor_journal)?;
        std::fs::File::open(super::exomonad_journal_path(&workspace, &run_id))?;
        Ok(Self {
            run_id,
            workspace,
            directory,
            frozen,
            active_source,
        })
    }

    pub(crate) fn active_source(&self) -> &str {
        &self.active_source
    }

    pub(crate) fn frozen(&self) -> &FrozenWorkspace {
        &self.frozen
    }

    pub(crate) fn into_host_config(
        self,
        selected: ExomonadAgentDefaults,
        bindings: HostRuntimeBindings,
    ) -> Result<ActorHostConfig> {
        bindings.bind(
            self.frozen,
            self.run_id,
            self.workspace,
            self.directory,
            selected,
        )
    }
}

impl HostRuntimeBindings {
    /// Configuration projection shared by durable hosts and component embeddings.
    /// It supplies no actor readiness or journal authority.
    pub(crate) fn bind(
        self,
        frozen: FrozenWorkspace,
        run_id: String,
        workspace: PathBuf,
        directory: DirectoryAnchor,
        selected: ExomonadAgentDefaults,
    ) -> Result<ActorHostConfig> {
        let selected = super::validate_agent_defaults(selected, "admitted launch selection")?;
        let configuration = frozen.config()?;
        if let Some(embedded) = &configuration.launch.embedded {
            if embedded.provider != selected.model.backend() {
                return Err("admitted model and frozen provider select different backends".into());
            }
        }
        Ok(ActorHostConfig {
            run_id,
            systemd_slice: self.systemd_slice,
            source_exclude: configuration.launch.source_exclude,
            source_import: configuration.launch.source,
            command_resources: self.command_resources,
            exomonad_executable: self.executable,
            workspace,
            haskell_root: frozen.runtime_actors().to_path_buf(),
            root_binding_path: directory.path().join("root-binding.json"),
            run_directory: directory,
            embedded: configuration.launch.embedded,
            inference_auth: self.inference_auth,
            tmux_session: self.session,
            model: selected.model,
            reasoning: selected.reasoning,
            workspace_inputs: Some(frozen),
            pane_environment: self.pane_environment,
            jev: self.jev,
        })
    }
}
