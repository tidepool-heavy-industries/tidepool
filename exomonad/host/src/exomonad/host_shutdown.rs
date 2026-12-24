//! Host-issued shutdown evidence, independent of process-manager success.
use std::path::{Path, PathBuf};

use exomonad_actor::{ActorRef, CleanupComponentOutcome, ForestRootShutdown};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Component {
    Confirmed,
    Unsupported,
    Unconfirmed { detail: String },
}
impl From<&CleanupComponentOutcome> for Component {
    fn from(value: &CleanupComponentOutcome) -> Self {
        match value {
            CleanupComponentOutcome::Confirmed => Self::Confirmed,
            CleanupComponentOutcome::Unsupported => Self::Unsupported,
            CleanupComponentOutcome::Unconfirmed(detail) => Self::Unconfirmed {
                detail: detail.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ForestCleanup {
    RunResources {
        cleanup: Component,
    },
    Settled {
        actor: ActorRef,
        hook: Component,
        realm: Component,
        children: Component,
    },
    Failed {
        actor: ActorRef,
        detail: String,
    },
    TimedOut {
        actor: ActorRef,
    },
}
impl ForestCleanup {
    fn actor(&self) -> Option<ActorRef> {
        match self {
            Self::RunResources { .. } => None,
            Self::Settled { actor, .. } | Self::Failed { actor, .. } | Self::TimedOut { actor } => {
                Some(*actor)
            }
        }
    }

    fn is_confirmed(&self) -> bool {
        match self {
            Self::RunResources { cleanup } => cleanup == &Component::Confirmed,
            Self::Settled {
                hook,
                realm,
                children,
                ..
            } => [hook, realm, children]
                .into_iter()
                .all(|part| part == &Component::Confirmed),
            Self::Failed { .. } | Self::TimedOut { .. } => false,
        }
    }
}
impl From<&ForestRootShutdown> for ForestCleanup {
    fn from(value: &ForestRootShutdown) -> Self {
        match value {
            ForestRootShutdown::RunResources(cleanup) => Self::RunResources {
                cleanup: cleanup.into(),
            },
            ForestRootShutdown::Settled(shutdown) => Self::Settled {
                actor: shutdown.cleanup.actor(),
                hook: shutdown.cleanup.hook().into(),
                realm: shutdown.cleanup.realm().into(),
                children: shutdown.cleanup.children().into(),
            },
            ForestRootShutdown::Failed { actor, cause } => Self::Failed {
                actor: *actor,
                detail: cause.to_string(),
            },
            ForestRootShutdown::TimedOut { actor } => Self::TimedOut { actor: *actor },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DrainCleanup {
    pub forest: Vec<ForestCleanup>,
    pub applications: Component,
    pub settlement: Component,
}
impl DrainCleanup {
    pub fn is_confirmed(&self) -> bool {
        self.applications == Component::Confirmed
            && self.settlement == Component::Confirmed
            && self.forest.iter().all(ForestCleanup::is_confirmed)
    }
}

/// A retained error continues to own its resources until the process exits.
#[derive(Debug)]
pub(crate) enum HostCompletion {
    Failed {
        stage: FailedHostStage,
        cleanup: DrainCleanup,
        cause: super::HostCommandError,
    },
    Completed {
        cleanup: DrainCleanup,
    },
    IntentionalDrain {
        cleanup: DrainCleanup,
        retained: Option<Box<dyn std::error::Error>>,
    },
}

#[derive(Debug)]
pub(crate) enum FailedHostStage {
    RootPreparation,
    HostRun,
}

#[derive(Debug)]
pub(crate) enum PublicationStage {
    TerminalStatus,
    Receipt,
}
impl std::fmt::Display for PublicationStage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::TerminalStatus => "terminal status",
            Self::Receipt => "shutdown receipt",
        })
    }
}

#[derive(Debug, thiserror::Error)]
#[error("host shutdown {stage} publication failed: {source}; cleanup: {cleanup:?}; retained outcome: {retained:?}")]
pub(crate) struct PublicationFailure {
    pub stage: PublicationStage,
    #[source]
    pub source: Box<dyn std::error::Error>,
    pub cleanup: DrainCleanup,
    // Keep resource-bearing error owners until the process reporting boundary.
    pub retained: Option<Box<dyn std::error::Error>>,
}
impl HostCompletion {
    pub(crate) fn after_run(
        intentional_stop: bool,
        cleanup: DrainCleanup,
        result: Result<(), Box<dyn std::error::Error>>,
    ) -> Self {
        if intentional_stop {
            return Self::IntentionalDrain {
                cleanup,
                retained: result.err(),
            };
        }
        match result {
            Ok(()) => Self::Completed { cleanup },
            Err(cause) => Self::Failed {
                stage: FailedHostStage::HostRun,
                cleanup,
                cause: super::HostCommandError::other(cause),
            },
        }
    }

    /// In-process observers consume cleanup, rather than process-manager policy.
    #[cfg(test)]
    pub fn into_cleanup_result(self) -> Result<(), Box<dyn std::error::Error>> {
        match self {
            Self::Failed { cause, .. } => Err(cause.into()),
            Self::Completed { cleanup } if cleanup.is_confirmed() => Ok(()),
            Self::Completed { .. } => {
                Err(std::io::Error::other("natural host cleanup remains unconfirmed").into())
            }
            Self::IntentionalDrain {
                cleanup,
                retained: None,
            } if cleanup.is_confirmed() => Ok(()),
            Self::IntentionalDrain { retained: None, .. } => {
                Err(std::io::Error::other("host drain cleanup remains unconfirmed").into())
            }
            Self::IntentionalDrain {
                retained: Some(error),
                ..
            } => Err(error),
        }
    }
}

/// Issued only after an immutable shutdown receipt is durably published.
/// This process-exit observation grants no resource retirement authority.
#[derive(Debug, Serialize)]
pub struct PublishedReceipt(PathBuf);
impl PublishedReceipt {
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub(crate) fn display(&self) -> std::path::Display<'_> {
        self.0.display()
    }
}
impl AsRef<Path> for PublishedReceipt {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u32,
    run: String,
    host_generation: u64,
    termination: Termination,
    cleanup: DrainCleanup,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Termination {
    RootPreparationFailed,
    HostRunFailed,
    IntentionalDrainFailed,
    IntentionalDrain,
    NaturalCompletion,
}

impl Receipt {
    fn validate_forest(&self) -> std::io::Result<()> {
        let forest = self.cleanup.forest.as_slice();
        let valid = match self.termination {
            Termination::RootPreparationFailed => forest.is_empty(),
            Termination::IntentionalDrain
            | Termination::IntentionalDrainFailed
            | Termination::HostRunFailed
            | Termination::NaturalCompletion => {
                // The resident forest settles each root, then its run resources.
                // A failed finish_run can append one refusal after a confirmed drain.
                let first_resource = forest
                    .iter()
                    .position(|row| row.actor().is_none())
                    .unwrap_or(forest.len());
                let (actors, resources) = forest.split_at(first_resource);
                let mut seen = std::collections::HashSet::new();
                actors
                    .iter()
                    .filter_map(ForestCleanup::actor)
                    .all(|actor| seen.insert(actor))
                    && match resources {
                        [ForestCleanup::RunResources { .. }] => true,
                        [ForestCleanup::RunResources {
                            cleanup: Component::Confirmed,
                        }, ForestCleanup::RunResources {
                            cleanup: Component::Unconfirmed { .. },
                        }] => actors.iter().all(ForestCleanup::is_confirmed),
                        _ => false,
                    }
            }
        };
        if valid {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "shutdown forest evidence is inconsistent with its termination",
            ))
        }
    }
}

fn path(root: &Path, generation: u64) -> PathBuf {
    root.join("host-shutdown")
        .join(format!("{generation}.json"))
}

pub(crate) fn publish_intentional(
    root: &Path,
    run: &str,
    generation: u64,
    cleanup: DrainCleanup,
    failed: bool,
) -> std::io::Result<PublishedReceipt> {
    publish_receipt(
        root,
        run,
        generation,
        if failed {
            Termination::IntentionalDrainFailed
        } else {
            Termination::IntentionalDrain
        },
        cleanup,
    )
    .map(PublishedReceipt)
}

pub(crate) fn publish_natural(
    root: &Path,
    run: &str,
    generation: u64,
    cleanup: DrainCleanup,
) -> std::io::Result<PathBuf> {
    publish_receipt(
        root,
        run,
        generation,
        Termination::NaturalCompletion,
        cleanup,
    )
}

pub(crate) fn publish_receipt(
    root: &Path,
    run: &str,
    generation: u64,
    termination: Termination,
    cleanup: DrainCleanup,
) -> std::io::Result<PathBuf> {
    if generation == 0
        || crate::actor_host::HostIncarnationLease::last_issued(root)?.map(|value| value.0)
            != Some(generation)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "host shutdown requires its exact issued generation",
        ));
    }
    let directory =
        tidepool_atomic_write::DirectoryAnchor::open_existing(root)?.child("host-shutdown")?;
    let receipt = Receipt {
        schema: 1,
        run: run.into(),
        host_generation: generation,
        termination,
        cleanup,
    };
    receipt.validate_forest()?;
    let target = directory.path().join(format!("{generation}.json"));
    if !tidepool_atomic_write::write_durable_new(&target, &serde_json::to_vec(&receipt)?)? {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "host shutdown receipt already exists",
        ));
    }
    Ok(target)
}

pub(crate) fn read(
    root: &Path,
    run: &str,
    generation: u64,
) -> std::io::Result<(PathBuf, DrainCleanup)> {
    let target = path(root, generation);
    let receipt: Receipt = serde_json::from_slice(&std::fs::read(&target)?)?;
    if receipt.schema != 1
        || receipt.run != run
        || receipt.host_generation != generation
        || generation == 0
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "host shutdown receipt identity differs",
        ));
    }
    receipt.validate_forest()?;
    Ok((target, receipt.cleanup))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exomonad::*;

    fn clean() -> DrainCleanup {
        DrainCleanup {
            forest: vec![ForestCleanup::RunResources {
                cleanup: Component::Confirmed,
            }],
            applications: Component::Confirmed,
            settlement: Component::Confirmed,
        }
    }

    fn host_options(root: &Path, run: &str) -> AdmittedHost {
        AdmittedHost {
            workspace: root.into(),
            session: "shutdown-test".into(),
            run_id: run.into(),
            run_root: root.into(),
            status_path: root.join("status.json"),
            agent: ExomonadAgentDefaults::deepseek_default(),
            run_resources: None,
        }
    }

    fn issue_host(root: &Path) -> crate::actor_host::HostIncarnationLease {
        crate::actor_host::HostIncarnationLease::claim(
            &tidepool_atomic_write::DirectoryAnchor::open_existing(root).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn exact_shutdown_receipts_are_immutable_and_retained_is_not_clean() {
        let root = tempfile::tempdir().unwrap();
        let first = issue_host(root.path());
        let mut retained = clean();
        retained.forest.push(ForestCleanup::RunResources {
            cleanup: Component::Unconfirmed {
                detail: "compiler close cancelled".into(),
            },
        });
        assert!(!retained.is_confirmed());
        let path = publish_intentional(root.path(), "run-a", 1, retained, true).unwrap();
        let original = std::fs::read(&path).unwrap();
        assert!(!read(root.path(), "run-a", 1).unwrap().1.is_confirmed());
        assert!(read(root.path(), "run-b", 1).is_err());
        assert!(read(root.path(), "run-a", 2).is_err());
        assert!(publish_intentional(root.path(), "run-a", 2, clean(), false).is_err());
        assert_eq!(
            publish_intentional(root.path(), "run-a", 1, clean(), false)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(path).unwrap(), original);
        drop(first);
        let second = issue_host(root.path());
        assert_eq!(second.incarnation().0, 2);
        settle_host_completion(
            Ok(HostCompletion::Completed { cleanup: clean() }),
            &host_options(root.path(), "run-a"),
            2,
        )
        .expect("natural host completion retains ordinary success");
        let natural = super::path(root.path(), 2);
        assert!(read(root.path(), "run-a", 2).unwrap().1.is_confirmed());
        let natural: serde_json::Value =
            serde_json::from_slice(&std::fs::read(natural).unwrap()).unwrap();
        assert_eq!(natural["termination"], "natural_completion");
    }

    #[test]
    fn preparation_cleanup_preserves_admission_refusal_and_compiler_failure_exit_policy() {
        for (cause, exit) in [
            (
                HostCommandError::from(boot_stage_refusal("startup ownership", "journal changed")),
                HOST_BOOT_REFUSAL_EXIT,
            ),
            (HostCommandError::other("compiler failed"), 1),
        ] {
            let root = tempfile::tempdir().unwrap();
            let host = issue_host(root.path());
            let generation = host.incarnation().0;
            let options = host_options(root.path(), "root-preparation");
            let message = cause.to_string();
            let completion = HostCompletion::Failed {
                stage: FailedHostStage::RootPreparation,
                cleanup: DrainCleanup {
                    forest: Vec::new(),
                    ..clean()
                },
                cause,
            };
            drop(host);
            let error = settle_host_completion(Ok(completion), &options, generation).unwrap_err();
            assert_eq!(error.exit_code(), exit);
            let status = read_retained_run_status(&options.status_path)
                .unwrap()
                .unwrap();
            assert_eq!(status.phase, RunPhase::Failed { error: message });
            let (path, cleanup) = read(root.path(), &options.run_id, generation).unwrap();
            assert!(cleanup.is_confirmed());
            let wire: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(wire["termination"], "root_preparation_failed");
        }
    }

    #[test]
    fn failed_application_run_preserves_lifecycle_failure_and_confirmed_shutdown_receipt() {
        for (intentional, expected_reason) in [
            (true, "intentional_drain_failed"),
            (false, "host_run_failed"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let host = issue_host(root.path());
            let generation = host.incarnation().0;
            let options = host_options(root.path(), "driver-failure");
            let cause = Box::new(std::io::Error::other("actor driver refused the round"));
            let original = std::ptr::from_ref(cause.as_ref());
            let completion = HostCompletion::after_run(intentional, clean(), Err(cause));
            drop(host);
            let error = settle_host_completion(Ok(completion), &options, generation)
                .expect_err("driver failure remains attached to the matching process outcome");
            let error = match error {
                HostCommandError::IntentionalDrain {
                    retained: Some(error),
                    ..
                } if intentional => error,
                HostCommandError::Other(error) if !intentional => error,
                other => panic!("wrong process outcome: {other:?}"),
            };
            assert!(std::ptr::eq(
                original,
                error.downcast_ref::<std::io::Error>().unwrap()
            ));
            let status = read_retained_run_status(&options.status_path)
                .unwrap()
                .unwrap();
            assert_eq!(
                status.phase,
                RunPhase::Failed {
                    error: "actor driver refused the round".into()
                }
            );
            let (path, cleanup) = read(root.path(), &options.run_id, generation).unwrap();
            assert!(cleanup.is_confirmed());
            let wire: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(wire["termination"], expected_reason);
        }
    }

    #[test]
    fn shutdown_receipts_validate_the_forest_for_the_recorded_termination() {
        let root = tempfile::tempdir().unwrap();
        let _host = issue_host(root.path());
        let valid = clean();
        let path = publish_natural(root.path(), "forest-control", 1, valid).unwrap();
        let original: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let resources =
            serde_json::json!({"outcome":"run_resources", "cleanup":{"outcome":"confirmed"}});
        let refused = serde_json::json!({"outcome":"run_resources", "cleanup":{"outcome":"unconfirmed", "detail":"directory refused retirement"}});
        let actor = serde_json::json!({"outcome":"timed_out", "actor":{"id":42,"incarnation":1}});
        let confirmed = serde_json::json!({"outcome":"confirmed"});
        let settled = |id| {
            serde_json::json!({
                "outcome":"settled", "actor":{"id":id,"incarnation":1},
                "hook":confirmed,"realm":confirmed,"children":confirmed,
            })
        };
        for (reason, forest, expected) in [
            ("intentional_drain", vec![], None),
            (
                "intentional_drain",
                vec![settled(42), settled(42), resources.clone()],
                None,
            ),
            (
                "intentional_drain",
                vec![settled(42), actor.clone(), resources.clone()],
                None,
            ),
            (
                "intentional_drain",
                vec![settled(42), settled(43), resources.clone()],
                Some(true),
            ),
            ("natural_completion", vec![actor.clone()], None),
            (
                "host_run_failed",
                vec![resources.clone(), resources.clone()],
                None,
            ),
            (
                "host_run_failed",
                vec![resources.clone(), actor.clone()],
                None,
            ),
            (
                "host_run_failed",
                vec![actor.clone(), resources.clone(), refused.clone()],
                None,
            ),
            ("root_preparation_failed", vec![resources.clone()], None),
            ("root_preparation_failed", vec![], Some(true)),
            ("host_run_failed", vec![refused.clone()], Some(false)),
            (
                "intentional_drain",
                vec![actor, refused.clone()],
                Some(false),
            ),
            (
                "intentional_drain",
                vec![resources.clone(), refused],
                Some(false),
            ),
            ("intentional_drain", vec![resources], Some(true)),
        ] {
            let mut wire = original.clone();
            wire["termination"] = reason.into();
            wire["cleanup"]["forest"] = serde_json::Value::Array(forest);
            std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
            let observation = read(root.path(), "forest-control", 1);
            match expected {
                Some(confirmed) => {
                    assert_eq!(observation.unwrap().1.is_confirmed(), confirmed, "{wire}")
                }
                None => assert_eq!(
                    observation
                        .expect_err("inconsistent forest evidence")
                        .kind(),
                    std::io::ErrorKind::InvalidData,
                    "{wire}"
                ),
            }
        }
    }

    #[test]
    fn missing_malformed_and_foreign_shutdown_receipts_refuse() {
        let root = tempfile::tempdir().unwrap();
        assert!(read(root.path(), "run", 1).is_err());
        let _host = issue_host(root.path());
        let path = publish_intentional(root.path(), "run", 1, clean(), false).unwrap();
        for mutation in [
            serde_json::json!({}),
            serde_json::json!({"schema":2,"run":"run","host_generation":1,"termination":"intentional_drain","cleanup":clean()}),
            serde_json::json!({"schema":1,"run":"run","host_generation":2,"termination":"intentional_drain","cleanup":clean()}),
        ] {
            std::fs::write(&path, serde_json::to_vec(&mutation).unwrap()).unwrap();
            assert!(read(root.path(), "run", 1).is_err());
        }
        let blocked = tempfile::tempdir().unwrap();
        let _blocked_host = issue_host(blocked.path());
        std::fs::write(blocked.path().join("host-shutdown"), b"occupied").unwrap();
        let mut cleanup = clean();
        cleanup.settlement = Component::Unconfirmed {
            detail: "original retained cleanup".into(),
        };
        let failure = settle_host_completion(
            Ok(HostCompletion::IntentionalDrain {
                cleanup,
                retained: Some(std::io::Error::other("original retained cleanup").into()),
            }),
            &host_options(blocked.path(), "run"),
            1,
        )
        .expect_err("failed receipt publication cannot select expected exit");
        assert_eq!(failure.exit_code(), 1);
        let HostCommandError::Other(failure) = failure else {
            panic!("publication failure lost its owner")
        };
        let failure = failure
            .downcast_ref::<PublicationFailure>()
            .expect("typed publication failure");
        assert!(matches!(failure.stage, PublicationStage::Receipt));
        assert!(failure.retained.is_some());
        assert!(!failure.cleanup.is_confirmed());
    }

    #[test]
    fn cleanup_aggregation_keeps_retained_host_and_independent_compiler_result() {
        use crate::exomonad::{RunCleanupLedger, RunCleanupStage};
        let mut observations = RunCleanupLedger::default();
        observations.record(RunCleanupStage::HostStop, Ok(()));
        observations.record(RunCleanupStage::HostRelease, Ok(()));
        observations.record(
            RunCleanupStage::HostCleanup,
            Err(std::io::Error::other("actor retained").into()),
        );
        observations.record(RunCleanupStage::CompilerRetirement, Ok(()));
        observations.record(
            RunCleanupStage::TmuxRemoval,
            Err(std::io::Error::other("tmux failure").into()),
        );
        observations.host_shutdown_receipt = Some("/exact-host-receipt".into());
        let failure = observations.finish(Path::new("/exact-owner")).unwrap_err();
        let rendered = failure.to_string();
        assert!(rendered.contains("host cleanup receipt: actor retained"));
        assert!(rendered.contains("additionally tmux removal: tmux failure"));
        assert!(rendered.contains("host shutdown receipt: /exact-host-receipt"));
        assert!(rendered.contains("compiler owner evidence: /exact-owner"));
        assert_eq!(failure.stage, RunCleanupStage::HostCleanup);
        assert!(failure
            .confirmed_stages
            .contains(&RunCleanupStage::CompilerRetirement));
        assert_eq!(failure.additional_failures.len(), 1);
        assert_eq!(
            failure.additional_failures[0].stage,
            RunCleanupStage::TmuxRemoval
        );
        let error = crate::exomonad::HostCommandError::from(failure);
        assert_eq!(error.exit_code(), 1);
    }

    const TEST_ROOT: &str = "TIDEPOOL_SHUTDOWN_TEST_ROOT";
    const TEST_RUN: &str = "TIDEPOOL_SHUTDOWN_TEST_RUN";
    const DRAIN_HELPER: &str =
        "exomonad::host_shutdown::tests::process_helpers::retained_draining_host";

    #[tokio::test]
    async fn unconfirmed_compiler_retirement_retains_its_tmux_controller() {
        let root = tempfile::tempdir().unwrap();
        let run = uuid::Uuid::new_v4().to_string();
        let service = compiler_service::CompilerService::issue(root.path()).unwrap();
        let session = format!("retained-compiler-{run}");
        let tmux = exomonad_node::TmuxSession::new(session.clone()).unwrap();
        tmux.create(&exomonad_node::TmuxLaunch {
            window_name: "Compiler".into(),
            cwd: root.path().into(),
            program: std::env::var("TIDEPOOL_TEST_SLEEP").expect("declared sleep"),
            args: vec!["30".into()],
            environment: Default::default(),
            unset_environment: Default::default(),
        })
        .await
        .unwrap();
        let coordinates = RunLaunchCoordinates {
            version: RUN_LAUNCH_VERSION,
            run_id: run,
            workspace: root.path().into(),
            session,
            agent: ExomonadAgentDefaults::deepseek_default(),
            run_resources: None,
        };
        let result = stop_run_resources(root.path(), &coordinates, &service, None).await;
        let controller_survived = tmux.exists().await.unwrap();
        if controller_survived {
            tmux.kill().await.unwrap();
        }
        let failure = result.expect_err("missing compiler retirement evidence must refuse");
        assert_eq!(failure.stage, RunCleanupStage::CompilerRetirement);
        assert!(
            controller_survived,
            "unconfirmed compiler controller was destroyed"
        );
        assert!(!failure
            .confirmed_stages
            .contains(&RunCleanupStage::TmuxRemoval));
    }

    /// A lease-free pre-claim host is still a running host. The manager's
    /// refusal must gate compiler cleanup independently of lease observation.
    #[tokio::test]
    async fn refused_host_stop_with_free_lease_retains_compiler_and_controllers() {
        use exomonad_node::{
            systemd_slice::{HostFailurePolicy, SystemdSlice},
            ProcessInvocation,
        };
        use std::process::{Command, Stdio};
        let parent: SystemdSlice = "tidepool-completion-build.slice"
            .to_owned()
            .try_into()
            .unwrap();
        parent
            .current_membership()
            .expect("declared delegated CLI family");
        let root = tempfile::tempdir().unwrap();
        let run = uuid::Uuid::new_v4().to_string();
        let service = compiler_service::CompilerService::issue(root.path()).unwrap();
        let host_unit = format!("exomonad-host-{run}.service");
        let mut invocation = parent.supervised_service(
            &host_unit,
            ProcessInvocation {
                program: std::env::var("TIDEPOOL_TEST_SLEEP").expect("declared sleep"),
                args: vec!["30".into()],
            },
            &Default::default(),
            &Default::default(),
            &Default::default(),
            HostFailurePolicy::Stop,
        );
        let boundary = invocation.args.iter().position(|arg| arg == "--").unwrap();
        invocation.args.splice(
            boundary..boundary,
            [
                "--property=RefuseManualStop=yes".into(),
                "--property=RuntimeMaxSec=15s".into(),
            ],
        );
        let mut launcher = Command::new(invocation.program)
            .args(invocation.args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let active = || {
            let output = Command::new("systemctl")
                .args([
                    "--user",
                    "show",
                    &host_unit,
                    "--property=ActiveState",
                    "--value",
                ])
                .output()
                .unwrap();
            output.status.success() && output.stdout == b"active\n"
        };
        let started = tokio::time::timeout(Duration::from_secs(5), async {
            while !active() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .is_ok();
        let coordinates = RunLaunchCoordinates {
            version: RUN_LAUNCH_VERSION,
            run_id: run,
            workspace: root.path().into(),
            session: format!("preclaim-{}", uuid::Uuid::new_v4()),
            agent: ExomonadAgentDefaults::deepseek_default(),
            run_resources: None,
        };
        let result = if started {
            Some(stop_run_resources(root.path(), &coordinates, &service, None).await)
        } else {
            None
        };
        let still_active = active();
        // Only the fixture's own bounded RuntimeMaxSec ends this deliberately
        // un-stoppable service. Its process status is not compiler retirement.
        let terminal = launcher.wait().unwrap();
        let reset = Command::new("systemctl")
            .args(["--user", "reset-failed", &host_unit])
            .output()
            .unwrap();
        assert!(started, "fixture failed to activate");
        assert!(
            still_active,
            "runtime budget expired before stop refusal was observed"
        );
        assert!(
            !terminal.success(),
            "fixture exceeded its independent runtime budget"
        );
        assert!(
            reset.status.success(),
            "{}",
            String::from_utf8_lossy(&reset.stderr)
        );
        let failure = result.unwrap().expect_err("host stop must refuse");
        assert_eq!(failure.stage, RunCleanupStage::HostStop);
        assert!(failure.additional_failures.is_empty(), "{failure:?}");
        assert!(failure
            .confirmed_stages
            .contains(&RunCleanupStage::HostRelease));
        for stage in [
            RunCleanupStage::CompilerRetirement,
            RunCleanupStage::TmuxRemoval,
            RunCleanupStage::RunSliceRetirement,
        ] {
            assert!(!failure.confirmed_stages.contains(&stage), "{failure:?}");
        }
        assert!(failure
            .source
            .to_string()
            .contains("could not stop supervised host unit"));
        eprintln!(
            "refused_host_stop {}",
            serde_json::json!({
                "run":coordinates.run_id, "unit":host_unit,
                "active_before_stop":started, "active_after_refusal":still_active,
                "fixture_launcher_exit":terminal.code(), "failure":failure.to_string(),
                "confirmed":failure.confirmed_stages,
                "additional_failures":failure.additional_failures,
            })
        );
    }

    mod process_helpers {
        use super::*;
        #[test]
        #[ignore = "exact parent-issued systemd shutdown fixture"]
        fn retained_draining_host() {
            let root = PathBuf::from(std::env::var_os(TEST_ROOT).unwrap());
            let run = std::env::var(TEST_RUN).unwrap();
            let anchor = tidepool_atomic_write::DirectoryAnchor::open_existing(&root).unwrap();
            let lease = crate::actor_host::HostIncarnationLease::claim(&anchor).unwrap();
            let generation = lease.incarnation().0;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let mut signal =
                        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                            .unwrap();
                    std::fs::write(root.join("host-ready"), generation.to_string()).unwrap();
                    signal.recv().await.expect("parent sends intentional stop");
                });
            let mut cleanup = clean();
            cleanup.forest.push(ForestCleanup::RunResources {
                cleanup: Component::Unconfirmed {
                    detail: "controlled actor cleanup retained after intentional drain".into(),
                },
            });
            cleanup.settlement = Component::Unconfirmed {
                detail: "controlled actor cleanup retained".into(),
            };
            let completion = HostCompletion::IntentionalDrain {
                cleanup,
                retained: Some(std::io::Error::other("controlled actor cleanup retained").into()),
            };
            let expected =
                settle_host_completion(Ok(completion), &host_options(&root, &run), generation)
                    .expect_err("intentional drain has dedicated process outcome");
            drop(lease);
            std::process::exit(expected.exit_code());
        }
    }

    /// Exercise actual systemd failure coupling and an actual rooted compiler
    /// service owner. Only the actor's retained-cleanup result is controlled.
    #[tokio::test]
    async fn intentional_retained_drain_preserves_actual_compiler_until_canonical_retirement() {
        use exomonad_node::{
            systemd_slice::{HostFailurePolicy, RunResourceProfile, SystemdSlice},
            ProcessInvocation,
        };
        use std::collections::BTreeMap;
        use std::process::{Child, Command, Stdio};
        let parent: SystemdSlice = "tidepool-completion-build.slice"
            .to_owned()
            .try_into()
            .unwrap();
        parent
            .current_membership()
            .expect("declared delegated CLI family");
        tidepool_testing::eval_harness::require_extract();
        let mut files = tempfile::Builder::new()
            .prefix("tpsd-")
            .tempdir_in("/tmp")
            .unwrap();
        files.disable_cleanup(std::env::var_os("TIDEPOOL_TEST_ARTIFACT_ROOT").is_some());
        let root = files.path();
        let run = uuid::Uuid::new_v4().to_string();
        let budget = RunResourceProfile::Diagnostic
            .select(&parent, &run, root)
            .unwrap()
            .unwrap();
        budget.admit().await.unwrap();
        let service = compiler_service::CompilerService::issue(root).unwrap();
        let compiler_unit = format!("exomonad-compiler-{run}.scope");
        let host_unit = format!("exomonad-host-{run}.service");
        // Failure cleanup is containment only, never a compiler retirement claim.
        struct Containment {
            units: Vec<String>,
            children: Vec<Child>,
        }
        impl Drop for Containment {
            fn drop(&mut self) {
                for unit in &self.units {
                    let _ = Command::new("systemctl")
                        .args(["--user", "stop", unit])
                        .output();
                }
                for child in &mut self.children {
                    let _ = child.wait();
                }
            }
        }
        let mut containment = Containment {
            units: vec![
                host_unit.clone(),
                compiler_unit.clone(),
                budget.slice().as_str().to_owned(),
            ],
            children: vec![],
        };
        let selected_environment = runtime_inputs::environment_names()
            .filter_map(|name| std::env::var(name).ok().map(|value| (name.into(), value)))
            .collect();
        let launch = compiler_daemon_launch(
            root,
            &root.join("compiler.sock"),
            service.owner(),
            tidepool_toolchain::toolchain::locate_extract()
                .unwrap()
                .path
                .display()
                .to_string(),
            &run,
            &root.join("compiler.log"),
            &CompilerConfig::default(),
            &selected_environment,
        )
        .unwrap();
        let mut invocation = budget.compiler_scope(ProcessInvocation {
            program: launch.program,
            args: launch.args,
        });
        let boundary = invocation.args.iter().position(|arg| arg == "--").unwrap();
        invocation
            .args
            .insert(boundary, "--property=RuntimeMaxSec=240s".into());
        let compiler_log = std::fs::File::create(root.join("compiler-launch.log")).unwrap();
        let mut compiler_command = Command::new(invocation.program);
        compiler_command
            .args(invocation.args)
            .envs(&launch.environment)
            .stdout(Stdio::from(compiler_log.try_clone().unwrap()))
            .stderr(Stdio::from(compiler_log));
        for name in &launch.unset_environment {
            compiler_command.env_remove(name);
        }
        containment.children.push(compiler_command.spawn().unwrap());
        let deployment =
            tidepool_toolchain::toolchain::CompilerDeploymentConfiguration::from_env().unwrap();
        service.wait_ready(&deployment).await.unwrap();
        let before =
            tidepool_extract_cmd::read_owned_compiler_service_report(service.owner()).unwrap();
        assert!(before.is_ready());
        let environment = BTreeMap::from([
            (TEST_ROOT.into(), root.display().to_string()),
            (TEST_RUN.into(), run.clone()),
        ]);
        let mut invocation = budget.failure_coupled_host(budget.slice().supervised_service(
            &host_unit,
            ProcessInvocation {
                program: std::env::current_exe().unwrap().display().to_string(),
                args: vec![
                    "--exact".into(),
                    DRAIN_HELPER.into(),
                    "--ignored".into(),
                    "--nocapture".into(),
                ],
            },
            &environment,
            &Default::default(),
            &Default::default(),
            HostFailurePolicy::Stop,
        ));
        let boundary = invocation.args.iter().position(|arg| arg == "--").unwrap();
        invocation
            .args
            .insert(boundary, "--property=RuntimeMaxSec=240s".into());
        let host_log = std::fs::File::create(root.join("host-launch.log")).unwrap();
        containment.children.push(
            Command::new(invocation.program)
                .args(invocation.args)
                .envs(&environment)
                .stdout(Stdio::from(host_log.try_clone().unwrap()))
                .stderr(Stdio::from(host_log))
                .spawn()
                .unwrap(),
        );
        tokio::time::timeout(Duration::from_secs(30), async {
            while !root.join("host-ready").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        let coordinates = RunLaunchCoordinates {
            version: RUN_LAUNCH_VERSION,
            run_id: run.clone(),
            workspace: root.into(),
            session: format!("shutdown-{run}"),
            agent: ExomonadAgentDefaults::deepseek_default(),
            run_resources: Some(budget),
        };
        // Optional diagnostic publication must not preempt authenticated cleanup.
        std::fs::write(root.join("run-resource-observations"), b"occupied").unwrap();
        let failure = stop_admitted_run_outcome(root, &coordinates)
            .await
            .expect_err("retained actor and diagnostic failures must remain failed");
        let HostCommandError::Cleanup(failure) = failure else {
            panic!("unexpected stop failure: {failure:?}")
        };
        assert_eq!(failure.stage, RunCleanupStage::ResourceObservation);
        for stage in [
            RunCleanupStage::HostStop,
            RunCleanupStage::HostRelease,
            RunCleanupStage::CompilerRetirement,
            RunCleanupStage::TmuxRemoval,
            RunCleanupStage::RunSliceRetirement,
        ] {
            assert!(
                failure.confirmed_stages.contains(&stage),
                "independent stage was skipped: {stage:?}; {failure:?}"
            );
        }
        assert_eq!(failure.additional_failures.len(), 1, "{failure:?}");
        assert_eq!(
            failure.additional_failures[0].stage,
            RunCleanupStage::HostCleanup
        );
        let terminal =
            tidepool_extract_cmd::read_owned_compiler_service_report(service.owner()).unwrap();
        assert!(before.same_service_as(&terminal));
        assert!(terminal.is_retired_successfully());
        // The owned --wait launcher preserves manager success even after the
        // transient service is collected. Collection's default fields do not
        // observe the terminated host's actual exit status.
        let host_launcher = containment.children.last_mut().unwrap().wait().unwrap();
        assert!(
            host_launcher.success(),
            "expected host drain was classified as a process failure: {host_launcher}"
        );
        let manager = Command::new("systemctl")
            .args([
                "--user",
                "show",
                &host_unit,
                "-p",
                "LoadState",
                "-p",
                "Result",
                "-p",
                "ExecMainStatus",
            ])
            .output()
            .unwrap();
        let observed = String::from_utf8(manager.stdout).unwrap();
        if observed.contains("LoadState=loaded") {
            assert!(observed.contains("Result=success"), "{observed}");
            assert!(observed.contains("ExecMainStatus=79"), "{observed}");
        } else {
            assert!(
                observed.contains("LoadState=not-found"),
                "unexpected manager observation: {observed}"
            );
        }
        eprintln!(
            "retained_drain_actual_compiler {}",
            serde_json::json!({"run":run,"root":root,"manager_after_retirement":observed,"host_manager_wait_exit":host_launcher.code(),"failure":failure.to_string(),"confirmed":failure.confirmed_stages,"host_receipt":failure.host_shutdown_receipt,"compiler_retired":true})
        );
    }
}
