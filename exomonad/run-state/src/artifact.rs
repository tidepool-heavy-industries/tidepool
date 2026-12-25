use exomonad_actor::ActorRef;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "certainty", rename_all = "snake_case")]
pub enum Evidence<T> {
    Observed { value: T, source: String },
    Inferred { value: T, reason: String },
    Unknown { reason: String },
}

/// One read-only operator observation of a build artifact. Backing entries
/// are physical regular files in retained layers. Overlay metadata may make
/// an entry a whiteout; this does not prove artifact content or which copy
/// the merged view presented.
#[derive(Debug, Serialize)]
pub struct ArtifactProvenance {
    pub run_id: String,
    pub actor: ActorRef,
    pub logical_path: String,
    pub availability: ArtifactAvailability,
}

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ArtifactAvailability {
    BackingEntries {
        entries: Vec<ArtifactLayer>,
        visible_source: Evidence<String>,
    },
    Missing,
    /// No build view remains with this actor owner; backing storage may still
    /// be retained elsewhere and its release is not inferred.
    Retired,
    RefusedPath,
    Unknown {
        reason: String,
    },
}

#[derive(Debug, Serialize)]
pub struct ArtifactLayer {
    /// Backing layer order is bottom to top, with the writable upper last.
    pub order: usize,
    pub host_path: String,
    pub current_upper: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use exomonad_actor::ActorId;

    #[test]
    fn artifact_receipt_keeps_backing_entries_distinct_from_visible_source() {
        let receipt = ArtifactProvenance {
            run_id: "run-1".into(),
            actor: ActorRef::first(ActorId(3)),
            logical_path: "/tmp/exomonad-actor-workspace/.exomonad/build/cargo/evidence.json"
                .into(),
            availability: ArtifactAvailability::BackingEntries {
                entries: vec![ArtifactLayer {
                    order: 0,
                    host_path: "/private/lower/evidence.json".into(),
                    current_upper: false,
                }],
                visible_source: Evidence::Unknown {
                    reason: "overlay visibility not inspected".into(),
                },
            },
        };
        let value = serde_json::to_value(receipt).unwrap();
        assert_eq!(value["run_id"], "run-1");
        assert_eq!(value["availability"]["state"], "backing_entries");
        assert_eq!(value["availability"]["entries"][0]["current_upper"], false);
        assert_eq!(
            value["availability"]["visible_source"]["certainty"],
            "unknown"
        );
    }
}
