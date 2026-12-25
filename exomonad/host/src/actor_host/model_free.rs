//! The real resident driver without native providers, used by recipe checks and tests.

use super::*;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

// Cold semantic acceptance includes toolset compilation and native attachment.
// This bounded installation watchdog follows the hosted startup allowance;
// performance gates retain their own budgets.
const ROOT_POLICY_INSTALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);
const FAILED_START_FOREST_SHUTDOWN_TIMEOUT: std::time::Duration =
    std::time::Duration::from_secs(35);
const ABORT_JOIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub(super) struct ModelFreeSession {
    pub session_root: Arc<tempfile::TempDir>,
    pub host_incarnation: Arc<HostIncarnationLease>,
    pub worktrees: WorktreeManager,
    pub bindings: Arc<Mutex<BindingTable>>,
    pub authority: ActorWorktreeAuthority,
    pub actor: exomonad_actor::LocalActorRef,
    pub forest: Arc<ResidentForest<ExomonadHandlerStack, CapturedOutput>>,
    pub _program: Arc<tidepool_runtime::session::CompiledTurn>,
    /// The same [`exomonad_actor::ChildSessionFactory`] installed on `forest`
    /// — retained for direct factory tests as well as opt-in launch tests.
    pub _child_session_factory:
        exomonad_actor::ChildSessionFactory<ExomonadHandlerStack, CapturedOutput>,
    pub hosted: tokio::task::JoinHandle<()>,
    pub deployments: tokio::sync::mpsc::Receiver<LocalResidentDeployment>,
    pub root_installation: exomonad_actor::LocalResidentInstallation,
}

enum SessionPurpose {
    Recipe(Arc<tempfile::TempDir>),
    #[cfg(test)]
    Campaign,
}

struct ClaimedRoot {
    session_root: Arc<tempfile::TempDir>,
    session_directory: tidepool_atomic_write::DirectoryAnchor,
    host_incarnation: Arc<HostIncarnationLease>,
}

impl ModelFreeSession {
    /// Every recipe incarnation starts with the same assertion vocabulary.
    /// A reader exposes Reflect while retaining the typed absence of a provider.
    pub(super) async fn start_recipe(
        config: &ActorHostConfig,
        root: Arc<tempfile::TempDir>,
    ) -> Result<Self> {
        Self::start_configured(
            config,
            std::convert::identity,
            Some(Arc::new(|_, _| {
                Box::pin(async { Err(exomonad_actor::ConversationUnavailable::Unbound) })
            })),
            None,
            SessionPurpose::Recipe(root),
            |forest, _, _| Ok(forest),
        )
        .await
    }

    #[cfg(test)]
    pub(super) async fn start_with_model_factory(
        config: &ActorHostConfig,
        transform: impl FnOnce(Arc<dyn WorkspaceAdmission>) -> Arc<dyn WorkspaceAdmission>,
        conversation: Option<exomonad_actor::ConversationReader>,
        model_factory: Option<Arc<dyn exomonad_actor::CellModelFactory>>,
    ) -> Result<Self> {
        Self::start_configured(
            config,
            transform,
            conversation,
            model_factory,
            SessionPurpose::Campaign,
            |forest, _, _| Ok(forest),
        )
        .await
    }

    /// Qualify the existing optional dedicated-machine factory with the same
    /// compiled bootstrap as the root. Default model-free hosts share a machine.
    #[cfg(test)]
    pub(super) async fn start_with_child_sessions(
        config: &ActorHostConfig,
        transform: impl FnOnce(Arc<dyn WorkspaceAdmission>) -> Arc<dyn WorkspaceAdmission>,
        conversation: Option<exomonad_actor::ConversationReader>,
        model_factory: Option<Arc<dyn exomonad_actor::CellModelFactory>>,
    ) -> Result<Self> {
        Self::start_configured(
            config,
            transform,
            conversation,
            model_factory,
            SessionPurpose::Campaign,
            |forest, program, _| Ok(forest.with_child_bootstrap_program(program)),
        )
        .await
    }

    #[cfg(test)]
    pub(super) async fn start_with_form_host(
        config: &ActorHostConfig,
        transform: impl FnOnce(Arc<dyn WorkspaceAdmission>) -> Arc<dyn WorkspaceAdmission>,
        host: Arc<dyn exomonad_actor::FormHost>,
    ) -> Result<Self> {
        Self::start_configured(
            config,
            transform,
            None,
            None,
            SessionPurpose::Campaign,
            |forest, _, _| Ok(forest.with_form_host(host)),
        )
        .await
    }

    async fn start_configured(
        config: &ActorHostConfig,
        transform: impl FnOnce(Arc<dyn WorkspaceAdmission>) -> Arc<dyn WorkspaceAdmission>,
        conversation: Option<exomonad_actor::ConversationReader>,
        model_factory: Option<Arc<dyn exomonad_actor::CellModelFactory>>,
        purpose: SessionPurpose,
        configure_forest: impl FnOnce(
            ResidentForest<ExomonadHandlerStack, CapturedOutput>,
            Arc<tidepool_runtime::session::CompiledTurn>,
            &Path,
        )
            -> Result<ResidentForest<ExomonadHandlerStack, CapturedOutput>>,
    ) -> Result<Self> {
        let session_root = match &purpose {
            SessionPurpose::Recipe(root) => Arc::clone(root),
            #[cfg(test)]
            SessionPurpose::Campaign => Arc::new(tempfile::tempdir()?),
        };
        Self::with_host_lease(session_root, APPLICATION_SHUTDOWN_TIMEOUT, |claimed| {
            Self::install_root(
                claimed,
                config,
                transform,
                conversation,
                model_factory,
                purpose,
                configure_forest,
            )
        })
        .await
    }

    async fn install_root(
        claimed: ClaimedRoot,
        config: &ActorHostConfig,
        transform: impl FnOnce(Arc<dyn WorkspaceAdmission>) -> Arc<dyn WorkspaceAdmission>,
        conversation: Option<exomonad_actor::ConversationReader>,
        model_factory: Option<Arc<dyn exomonad_actor::CellModelFactory>>,
        purpose: SessionPurpose,
        configure_forest: impl FnOnce(
            ResidentForest<ExomonadHandlerStack, CapturedOutput>,
            Arc<tidepool_runtime::session::CompiledTurn>,
            &Path,
        )
            -> Result<ResidentForest<ExomonadHandlerStack, CapturedOutput>>,
    ) -> Result<Self> {
        let ClaimedRoot {
            session_root,
            session_directory,
            host_incarnation,
        } = claimed;
        let capabilities = match &purpose {
            SessionPurpose::Recipe(_) => recipe_capabilities(
                config
                    .workspace_inputs
                    .as_ref()
                    .ok_or("a recipe needs a frozen workspace")?,
            )?,
            #[cfg(test)]
            SessionPurpose::Campaign => admitted_capabilities(config.workspace_inputs.as_ref())?,
        };
        let worktree_directory = config.run_directory.child("check-worktrees")?;
        let (worktrees, bindings) =
            actor_worktree_resources_at(&worktree_directory, &config.workspace)?;
        let bindings = Arc::new(Mutex::new(bindings));
        let authority = ActorWorktreeAuthority::new(
            runtime_namespace(session_root.path()),
            Arc::clone(&bindings),
        );
        let source_layers = super::source_service(
            config,
            session_root.path(),
            worktrees.clone(),
            crate::exomonad::source::SourceRootOwner::Temporary(Arc::clone(&session_root)),
        )?;
        let (
            root,
            super::CompiledRootMetadata {
                source,
                program,
                child_session_factory,
                ..
            },
        ) = exomonad_actor::CompilerPreparationOwner::new().prepare_resident_root(
            |settlement| {
                compile_root(
                    config,
                    &session_directory,
                    &worktree_directory,
                    worktrees.clone(),
                    authority.clone(),
                    tidepool_handlers::WebHandler::default(),
                    source_layers.as_ref(),
                    Arc::clone(&host_incarnation),
                    RootStart::ModelFree(capabilities),
                    settlement,
                )
            },
        )?;
        let source = match purpose {
            SessionPurpose::Recipe(_) => source.with_imports(
                "qualified Tidepool.Check (assertThat, assertEventually, assertEventuallyBy)",
            ),
            #[cfg(test)]
            SessionPurpose::Campaign => source,
        };
        let (forest, mut deployments, root_admission) = ResidentForest::from_prepared_root(
            source,
            root,
            Some(transform(fork_workspace_admission(
                worktrees.clone(),
                authority.clone(),
                bindings.clone(),
                runtime_namespace(session_root.path()),
            ))),
            exomonad_actor::Incarnation::FIRST,
        )
        .await?;
        let returned_child_session_factory = Arc::clone(&child_session_factory);
        let mut forest = forest
            .with_child_session_factory(child_session_factory)
            .with_handler_effect_support(
                exomonad_tool::InstalledEffectSupport::installed_effect_support,
            );
        // Bootstrap and optional host services are installed before admission,
        // so the actor derives its available effects from the actual instances.
        forest = configure_forest(forest, Arc::clone(&program), session_root.path())?;
        forest.set_jev_backend(super::jev_backend(config));
        if let Some(layers) = &source_layers {
            forest.set_source_layers(layers.clone());
        }
        if let Some(conversation) = conversation {
            forest = forest.with_conversation_reader(conversation);
        }
        if let Some(factory) = model_factory {
            forest = forest.with_cell_model_factory(factory);
        }
        let forest = Arc::new(forest);
        let (actor, hosted) = forest.admit_root(root_admission).await?;
        authority.install_grant(actor.identity().into(), ActorWorktreeGrant::Repository);
        if let Some(layers) = &source_layers {
            layers.bind_run(actor.identity().into());
        }
        let installation = match tokio::time::timeout(ROOT_POLICY_INSTALL_TIMEOUT, deployments.recv()).await {
            Ok(Some(LocalResidentDeployment::PolicyInstalled(installation)))
                if installation.actor.identity() == actor.identity() => Ok(*installation),
            Ok(Some(LocalResidentDeployment::PolicyInstalled(installation))) => Err(format!(
                "received root policy installation for unexpected actor {:?}, expected {:?}",
                installation.actor.identity(), actor.identity(),
            )),
            Ok(Some(LocalResidentDeployment::Retired { actor, terminal })) => Err(format!(
                "root {actor:?} retired before installing its application: {terminal:?}"
            )),
            Ok(Some(deployment)) => Err(format!(
                "received {} before root policy installation", deployment.kind(),
            )),
            Ok(None) => Err("deployment channel closed before root policy installation".into()),
            Err(_) => Err(format!(
                "timed out after {ROOT_POLICY_INSTALL_TIMEOUT:?} waiting for root policy installation"
            )),
        };
        let root_installation = match installation {
            Ok(installation) => installation,
            Err(cause) => return Err(failed_root_start_cleanup(forest, hosted, cause).await),
        };
        Ok(Self {
            session_root,
            host_incarnation,
            worktrees,
            bindings,
            authority,
            actor,
            forest,
            _program: program,
            _child_session_factory: returned_child_session_factory,
            hosted,
            deployments,
            root_installation,
        })
    }

    // The install future owns every host handle it creates. After a refusal,
    // drop that future before asking the lock owner to confirm physical release.
    async fn with_host_lease<F: std::future::Future<Output = Result<Self>>>(
        session_root: Arc<tempfile::TempDir>,
        budget: Duration,
        install: impl FnOnce(ClaimedRoot) -> F,
    ) -> Result<Self> {
        let session_directory =
            tidepool_atomic_write::DirectoryAnchor::open_existing(session_root.path())?;
        let host_incarnation = Arc::new(HostIncarnationLease::claim(&session_directory)?);
        let mut released = host_incarnation.release_observation();
        let claimed = ClaimedRoot {
            session_root: Arc::clone(&session_root),
            session_directory,
            host_incarnation,
        };
        let error = match install(claimed).await {
            Ok(session) => return Ok(session),
            Err(error) => error,
        };
        let Err(detail) = await_host_lease_release(&mut released, budget).await else {
            return Err(error);
        };
        match error.downcast::<UnconfirmedRootStart>() {
            Ok(mut failed) => {
                failed.cleanup.push_str("; ");
                failed.cleanup.push_str(&detail);
                Err(failed)
            }
            Err(cause) => Err(Box::new(UnconfirmedRootStart {
                cause,
                cleanup: detail,
            })),
        }
    }
}

async fn failed_root_start_cleanup(
    forest: Arc<ResidentForest<ExomonadHandlerStack, CapturedOutput>>,
    mut hosted: tokio::task::JoinHandle<()>,
    cause: String,
) -> Box<dyn std::error::Error> {
    let mut details = Vec::new();
    match tokio::time::timeout(FAILED_START_FOREST_SHUTDOWN_TIMEOUT, forest.shutdown()).await {
        Ok(outcomes) if outcomes.is_empty() => {
            details.push("no root shutdown receipt after admission".into());
        }
        Ok(outcomes) => {
            for outcome in outcomes.into_iter().filter(|outcome| !outcome.is_confirmed()) {
                details.push(format!("forest cleanup unconfirmed: {outcome:?}"));
            }
        }
        Err(_) => details.push(format!(
            "forest shutdown exceeded {FAILED_START_FOREST_SHUTDOWN_TIMEOUT:?}; completion is unconfirmed"
        )),
    }

    if let Err(error) = abort_hosted(&mut hosted).await {
        details.push(error);
    }
    if details.is_empty() {
        return runtime_error(cause);
    }
    Box::new(UnconfirmedRootStart {
        cause: runtime_error(cause),
        cleanup: details.join("; "),
    })
}

/// Startup can fail independently of the previous swarm's shutdown.
#[derive(Debug, thiserror::Error)]
#[error("{cause}; startup cleanup unconfirmed: {cleanup}")]
pub(super) struct UnconfirmedRootStart {
    #[source]
    cause: Box<dyn std::error::Error>,
    pub(super) cleanup: String,
}

pub(super) async fn abort_hosted(
    hosted: &mut tokio::task::JoinHandle<()>,
) -> std::result::Result<(), String> {
    hosted.abort();
    match tokio::time::timeout(ABORT_JOIN_TIMEOUT, hosted).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) if error.is_cancelled() => Ok(()),
        Ok(Err(error)) => Err(format!("joining hosted root after abort: {error}")),
        Err(_) => Err(format!(
            "hosted root abort join exceeded {ABORT_JOIN_TIMEOUT:?}; completion is unconfirmed"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn failed_install_distinguishes_a_released_host_from_a_retained_owner() {
        for (retain, forest_failed) in [(false, false), (false, true), (true, false), (true, true)]
        {
            let storage = Arc::new(tempfile::tempdir().unwrap());
            let mut held = None;
            let error = ModelFreeSession::with_host_lease(
                Arc::clone(&storage),
                Duration::ZERO,
                |claimed| {
                    if retain {
                        held = Some(Arc::clone(&claimed.host_incarnation));
                    }
                    async move {
                        // Simulate a last owner in the failed installation itself.
                        let _owner = claimed;
                        let refusal = runtime_error("root installation refused");
                        if forest_failed {
                            return Err(Box::new(UnconfirmedRootStart {
                                cause: refusal,
                                cleanup: "forest did not settle".into(),
                            })
                                as Box<dyn std::error::Error>);
                        }
                        Err(refusal)
                    }
                },
            )
            .await
            .err()
            .expect("installation must refuse");
            assert!(error.to_string().contains("root installation refused"));
            let failure = error.downcast_ref::<UnconfirmedRootStart>();
            assert_eq!(failure.is_some(), retain || forest_failed, "{error}");
            if let Some(failure) = failure {
                assert_eq!(
                    failure.cleanup.contains("physical host lease"),
                    retain,
                    "{error}"
                );
                assert_eq!(
                    failure.cleanup.contains("forest did not settle"),
                    forest_failed
                );
            }
            drop(held);
            let directory =
                tidepool_atomic_write::DirectoryAnchor::open_existing(storage.path()).unwrap();
            assert!(HostIncarnationLease::claim(&directory).is_ok());
        }
    }
}
