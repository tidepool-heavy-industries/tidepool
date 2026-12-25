//! The versioned status and artifact records exchanged by the host and run readers.

mod artifact;
pub mod inference_selection;
pub mod trace;

pub use artifact::{ArtifactAvailability, ArtifactLayer, ArtifactProvenance, Evidence};
pub use inference_selection::AgentInferenceDefaults;

use exomonad_actor::{ActorRef, ActorTerminal};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const STATUS_VERSION: u32 = 5;

/// The selected root is observed before browser attachment filtering. Absence
/// of a terminal is only absence of an observation, never proof of liveness.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RootActorObservation {
    pub actor: ActorRef,
    pub terminal: Option<ActorTerminal>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostActorObservation {
    pub root: RootActorObservation,
    pub actors: Vec<harness::server::HostActorProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStatus {
    pub version: u32,
    #[serde(default)]
    pub host_generation: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unavailable_actors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    /// Confirmed conversation transfers. Readiness and continuity of live
    /// Haskell bindings are separate observations.
    pub recovered_actors: Vec<RecoveredActorObservation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Latest host-owned observation, retained after host exit.
    pub actors: Option<Vec<harness::server::HostActorProjection>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<RunRootObservation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost_state: Vec<String>,
    #[serde(default)]
    pub resource_service: ResourceServiceObservation,
    #[serde(default)]
    pub run_storage: BoundedStorageObservation,
    pub run_id: String,
    pub workspace: PathBuf,
    pub session: String,
    pub agent: AgentInferenceDefaults,
    pub phase: RunPhase,
}

/// Readiness is admitted for this exact selection; replacement resets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRootObservation {
    pub actor: ActorRef,
    pub terminal: Option<exomonad_actor::ActorTerminal>,
    pub readiness: RootReadiness,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootReadiness {
    Awaiting,
    Interactive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveredActorObservation {
    pub predecessor: ActorRef,
    pub actor: ActorRef,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceServiceObservation {
    /// `None` means no observation was attempted for this status record.
    pub healthy: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<exomonad_node::command_resources::CommandResourceObservation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundedStorageObservation {
    pub bytes: u64,
    pub entries: u64,
    pub unreadable: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RunPhase {
    Starting,
    Recovering {
        stage: RecoveryStage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        restored_source: Option<String>,
    },
    AwaitingBinding {
        root_actor: ActorRef,
    },
    Ready {
        root_actor: ActorRef,
        root_thread: String,
    },
    EmbeddedReady {
        root_actor: ActorRef,
        browser_address: std::net::SocketAddr,
    },
    Failed {
        error: String,
    },
    Exited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryStage {
    ReopeningSource,
    StoppingPredecessors,
    ReconcilingResources,
    RestoringActors,
}

pub fn decode_run_status(bytes: &[u8]) -> Result<RunStatus, Box<dyn std::error::Error>> {
    let status: RunStatus = serde_json::from_slice(bytes)?;
    if status.version != STATUS_VERSION {
        return Err(std::io::Error::other(format!(
            "unsupported Exomonad run status version {} (expected {STATUS_VERSION})",
            status.version
        ))
        .into());
    }
    Ok(status)
}

impl RunStatus {
    pub fn new(
        run_id: &str,
        workspace: &Path,
        session: &str,
        agent: AgentInferenceDefaults,
        phase: RunPhase,
    ) -> Self {
        Self {
            version: STATUS_VERSION,
            host_generation: 0,
            unavailable_actors: Vec::new(),
            recovered_actors: Vec::new(),
            actors: None,
            root: None,
            lost_state: Vec::new(),
            resource_service: ResourceServiceObservation::default(),
            run_storage: BoundedStorageObservation::default(),
            run_id: run_id.into(),
            workspace: workspace.into(),
            session: session.into(),
            agent,
            phase,
        }
    }

    pub fn at_generation(mut self, generation: u64) -> Self {
        self.host_generation = generation;
        self
    }

    pub fn replace_actor_observations(
        &mut self,
        host_generation: u64,
        observation: HostActorObservation,
    ) -> bool {
        if self.host_generation != host_generation {
            return false;
        }
        let before_root = self.root.clone();
        let before_phase = self.phase.clone();
        let actors_changed = self.actors.as_ref() != Some(&observation.actors);
        let incoming = observation.root;
        let same_root = self
            .root
            .as_ref()
            .is_some_and(|root| root.actor == incoming.actor);
        if !same_root {
            let phase_root = match self.phase {
                RunPhase::Ready { root_actor, .. }
                | RunPhase::EmbeddedReady { root_actor, .. }
                | RunPhase::AwaitingBinding { root_actor } => Some(root_actor),
                _ => None,
            };
            let previous_ready = self.root.is_none()
                && matches!(self.phase,
                RunPhase::Ready { root_actor, .. } | RunPhase::EmbeddedReady { root_actor, .. }
                if root_actor == incoming.actor);
            if self
                .root
                .as_ref()
                .map(|root| root.actor)
                .or(phase_root)
                .is_some_and(|previous| previous != incoming.actor)
            {
                self.phase = RunPhase::Starting;
            }
            self.root = Some(RunRootObservation {
                actor: incoming.actor,
                terminal: incoming.terminal,
                readiness: if previous_ready {
                    RootReadiness::Interactive
                } else {
                    RootReadiness::Awaiting
                },
            });
        } else if let Some(root) = &mut self.root {
            if root.terminal.is_none() {
                root.terminal = incoming.terminal;
            }
        }
        if let Some(root) = &self.root {
            if let Some(terminal) = &root.terminal {
                if root.readiness == RootReadiness::Awaiting
                    || matches!(
                        terminal.kind,
                        exomonad_actor::ActorExitKind::Failed
                            | exomonad_actor::ActorExitKind::Interrupted
                    )
                {
                    self.phase = RunPhase::Failed {
                        error: terminal.summary.clone(),
                    };
                }
            }
        }
        self.actors = Some(observation.actors);
        actors_changed || before_root != self.root || before_phase != self.phase
    }

    pub fn admit_embedded_ready(&mut self, root: ActorRef, address: std::net::SocketAddr) -> bool {
        let Some(observed) = &mut self.root else {
            return false;
        };
        if observed.actor != root
            || observed.terminal.is_some()
            || matches!(self.phase, RunPhase::Failed { .. } | RunPhase::Exited)
        {
            return false;
        }
        observed.readiness = RootReadiness::Interactive;
        self.phase = RunPhase::EmbeddedReady {
            root_actor: root,
            browser_address: address,
        };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_status_round_trips_as_a_closed_sum() {
        let root_actor = ActorRef::first(exomonad_actor::ActorId(9));
        for phase in [
            RunPhase::AwaitingBinding { root_actor },
            RunPhase::Ready {
                root_actor,
                root_thread: "thread".into(),
            },
        ] {
            let status = RunStatus::new(
                "run-1",
                Path::new("/tmp/work"),
                "exomonad-work",
                AgentInferenceDefaults::deepseek_default(),
                phase,
            );
            let encoded = serde_json::to_vec(&status).unwrap();
            assert_eq!(status.version, STATUS_VERSION);
            assert_eq!(decode_run_status(&encoded).unwrap(), status);
        }

        let current = RunStatus::new(
            "run-1",
            Path::new("/tmp/work"),
            "exomonad-work",
            AgentInferenceDefaults::deepseek_default(),
            RunPhase::AwaitingBinding { root_actor },
        );
        let mut value = serde_json::to_value(&current).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("recovered_actors");
        object.remove("lost_state");
        object.remove("resource_service");
        object.remove("root");
        let decoded = decode_run_status(&serde_json::to_vec(&value).unwrap()).unwrap();
        assert_eq!(decoded, current);
        assert_eq!(decoded.resource_service.healthy, None);
        for version in [0, 3, 4, 6] {
            value["version"] = version.into();
            let bytes = serde_json::to_vec(&value).unwrap();
            assert!(decode_run_status(&bytes)
                .unwrap_err()
                .to_string()
                .contains(&format!(
                    "unsupported Exomonad run status version {version}"
                )));
        }
    }
}
