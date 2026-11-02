//! Bounded observations of a refused native occurrence merge. These scalar
//! records carry no code, source, acquisition witness or executable permission.

use super::{ArtifactBinding, NativeGroupBinding};
use crate::linked_native::NativeOccurrenceId;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcquiredHomeConflictReason {
    Binding,
    PhysicalIssuance,
    SelectedRow,
    LinkedCode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcquiredHomeProductOrigin {
    Fresh,
    Cached,
    RetainedCore,
}

/// Fixed observations of one already acquired HOME occurrence, without its
/// code, selected imports, source or physical acquisition owner.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcquiredHomeWitness {
    pub binding: NativeGroupBinding,
    pub origin: AcquiredHomeProductOrigin,
    pub module_version: [u8; 32],
    pub interface_sha256: [u8; 32],
    pub product_sha256: [u8; 32],
    pub code: [u8; 32],
    pub closure: [u8; 32],
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcquiredHomeComparison {
    pub same_origin: bool,
    pub same_owner: bool,
    pub same_group_allocation: bool,
    pub same_pending_imports_allocation: bool,
    pub same_site_metadata: bool,
    pub groups_equal: bool,
    pub pending_imports_equal: bool,
    pub existing_selected_row: bool,
    pub incoming_selected_row: bool,
    pub same_selected_issuance: Option<bool>,
    pub selected_imports_equal: Option<bool>,
    pub original_imports_equal: Option<bool>,
}

/// Diagnostic facts from the failed comparison, never a replacement issuer.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcquiredHomeConflict {
    pub reason: AcquiredHomeConflictReason,
    pub existing: AcquiredHomeWitness,
    pub incoming: AcquiredHomeWitness,
    pub comparison: AcquiredHomeComparison,
}

impl AcquiredHomeConflict {
    pub fn compact_evidence(&self) -> serde_json::Value {
        use serde_json::json;
        fn witness(value: &AcquiredHomeWitness) -> serde_json::Value {
            json!({
                "artifact":Hex(&value.binding.binding.artifact().0).to_string(),
                "selection":Hex(&value.binding.binding.selection().0).to_string(),
                "ordinal":value.binding.original_ordinal, "origin":value.origin,
                "module_version":Hex(&value.module_version).to_string(),
                "interface_sha256":Hex(&value.interface_sha256).to_string(),
                "product_sha256":Hex(&value.product_sha256).to_string(),
                "code":Hex(&value.code).to_string(), "closure":Hex(&value.closure).to_string(),
            })
        }
        json!({"reason":self.reason, "existing":witness(&self.existing),
            "incoming":witness(&self.incoming), "comparison":self.comparison})
    }
}

impl fmt::Display for AcquiredHomeConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let encoded = serde_json::to_string(&self.compact_evidence()).map_err(|_| fmt::Error)?;
        write!(f, "acquired HOME conflict {encoded}")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeOccurrenceConflictSite {
    HeldPackageDependency,
    SelectedHomeHistory,
    PackageReceipt,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeOccurrenceOrigin {
    HeldHome {
        root: NativeGroupBinding,
        closure: [u8; 32],
    },
    HeldPackageSlot {
        home: NativeGroupBinding,
        slot: u32,
        package: NativeOccurrenceId,
        closure: [u8; 32],
    },
    CurrentHome {
        root: NativeGroupBinding,
    },
    CurrentPackage {
        occurrence: u32,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOccurrenceWitness {
    pub origin: NativeOccurrenceOrigin,
    pub code: [u8; 32],
    pub slots: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeSlotEvidence {
    Code {
        occurrence: NativeOccurrenceId,
        value: u32,
    },
    Retained {
        binding: ArtifactBinding,
        generation: u64,
        type_artifact: Option<[u8; 32]>,
        identity_sha256: [u8; 32],
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeSlotDifference {
    Identical,
    At {
        index: u64,
        existing: NativeSlotEvidence,
        incoming: NativeSlotEvidence,
    },
    ExistingEnded {
        index: u64,
        incoming: NativeSlotEvidence,
    },
    IncomingEnded {
        index: u64,
        existing: NativeSlotEvidence,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOccurrenceConflict {
    pub site: NativeOccurrenceConflictSite,
    pub occurrence: NativeOccurrenceId,
    pub manifest_stage: [u8; 32],
    pub producer: [u8; 32],
    pub profile: [u8; 32],
    pub existing: NativeOccurrenceWitness,
    pub incoming: NativeOccurrenceWitness,
    pub first_slot_difference: NativeSlotDifference,
}

/// Owner-produced compact metadata, with no decoder or public constructor.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(transparent)]
pub struct NativeOccurrenceConflictEvidence(serde_json::Value);

impl NativeOccurrenceConflict {
    pub fn compact_evidence(&self) -> NativeOccurrenceConflictEvidence {
        use serde_json::json;
        fn home(
            fields: &mut serde_json::Map<String, serde_json::Value>,
            prefix: &str,
            binding: NativeGroupBinding,
        ) {
            fields.insert(
                format!("{prefix}artifact"),
                json!(Hex(&binding.binding.artifact().0).to_string()),
            );
            fields.insert(
                format!("{prefix}selection"),
                json!(Hex(&binding.binding.selection().0).to_string()),
            );
            fields.insert(format!("{prefix}ordinal"), json!(binding.original_ordinal));
        }
        fn occurrence(
            fields: &mut serde_json::Map<String, serde_json::Value>,
            prefix: &str,
            id: NativeOccurrenceId,
        ) {
            match id {
                NativeOccurrenceId::Home(binding) => {
                    fields.insert(format!("{prefix}kind"), json!("home"));
                    home(fields, prefix, binding);
                }
                NativeOccurrenceId::Package {
                    stage_id,
                    occurrence,
                } => {
                    fields.insert(format!("{prefix}kind"), json!("package"));
                    fields.insert(format!("{prefix}stage"), json!(Hex(&stage_id).to_string()));
                    fields.insert(format!("{prefix}occurrence"), json!(occurrence));
                }
            }
        }
        fn witness(value: &NativeOccurrenceWitness) -> serde_json::Value {
            let mut fields = serde_json::Map::new();
            let kind = match &value.origin {
                NativeOccurrenceOrigin::HeldHome { root, closure } => {
                    home(&mut fields, "root_", *root);
                    fields.insert("closure".into(), json!(Hex(closure).to_string()));
                    "held_home"
                }
                NativeOccurrenceOrigin::HeldPackageSlot {
                    home: binding,
                    slot,
                    package,
                    closure,
                } => {
                    home(&mut fields, "home_", *binding);
                    occurrence(&mut fields, "package_", *package);
                    fields.insert("slot".into(), json!(slot));
                    fields.insert("closure".into(), json!(Hex(closure).to_string()));
                    "held_package_slot"
                }
                NativeOccurrenceOrigin::CurrentHome { root } => {
                    home(&mut fields, "root_", *root);
                    "current_home"
                }
                NativeOccurrenceOrigin::CurrentPackage { occurrence } => {
                    fields.insert("occurrence".into(), json!(occurrence));
                    "current_package"
                }
            };
            fields.insert("origin".into(), json!(kind));
            fields.insert("code".into(), json!(Hex(&value.code).to_string()));
            fields.insert("slots".into(), json!(value.slots));
            serde_json::Value::Object(fields)
        }
        fn slot(value: &NativeSlotEvidence) -> serde_json::Value {
            let mut fields = serde_json::Map::new();
            match value {
                NativeSlotEvidence::Code {
                    occurrence: id,
                    value,
                } => {
                    fields.insert("kind".into(), json!("code"));
                    occurrence(&mut fields, "occurrence_", *id);
                    fields.insert("value".into(), json!(value));
                }
                NativeSlotEvidence::Retained {
                    binding,
                    generation,
                    type_artifact,
                    identity_sha256,
                } => {
                    fields.insert("kind".into(), json!("retained"));
                    fields.insert(
                        "artifact".into(),
                        json!(Hex(&binding.artifact.0).to_string()),
                    );
                    fields.insert(
                        "selection".into(),
                        json!(Hex(&binding.selection.0).to_string()),
                    );
                    fields.insert("generation".into(), json!(generation));
                    fields.insert(
                        "type_artifact".into(),
                        json!(type_artifact.as_ref().map(|bytes| Hex(bytes).to_string())),
                    );
                    fields.insert(
                        "identity_sha256".into(),
                        json!(Hex(identity_sha256).to_string()),
                    );
                }
            }
            serde_json::Value::Object(fields)
        }
        let mut selected = serde_json::Map::new();
        occurrence(&mut selected, "", self.occurrence);
        let difference = match &self.first_slot_difference {
            NativeSlotDifference::Identical => json!({"kind":"identical"}),
            NativeSlotDifference::At {
                index,
                existing,
                incoming,
            } => {
                json!({"kind":"at", "index":index, "existing":slot(existing), "incoming":slot(incoming)})
            }
            NativeSlotDifference::ExistingEnded { index, incoming } => {
                json!({"kind":"existing_ended", "index":index, "incoming":slot(incoming)})
            }
            NativeSlotDifference::IncomingEnded { index, existing } => {
                json!({"kind":"incoming_ended", "index":index, "existing":slot(existing)})
            }
        };
        NativeOccurrenceConflictEvidence(json!({
            "site":self.site, "occurrence":selected,
            "manifest_stage":Hex(&self.manifest_stage).to_string(),
            "producer":Hex(&self.producer).to_string(), "profile":Hex(&self.profile).to_string(),
            "existing":witness(&self.existing), "incoming":witness(&self.incoming),
            "first_slot_difference":difference,
        }))
    }
}

struct Hex<'a>(&'a [u8; 32]);
impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Display for NativeOccurrenceConflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let encoded = serde_json::to_string(&self.compact_evidence()).map_err(|_| fmt::Error)?;
        write!(f, "native occurrence conflict {encoded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifact_inventory::{
        admission_failure, ArtifactId, ArtifactInventoryFailure, ArtifactSelectionId,
        NativeGroupIssuer,
    };

    #[test]
    fn first_ordered_difference_and_length_evidence_are_exact() {
        crate::linked_native::first_ordered_difference_and_length_evidence_are_exact();
    }

    #[test]
    fn retained_identity_difference_is_observed_without_rendering_names() {
        crate::linked_native::retained_identity_difference_is_observed_without_rendering_names();
    }

    fn maximal_conflict() -> NativeOccurrenceConflict {
        let binding = ArtifactBinding {
            artifact: ArtifactId([255; 32]),
            selection: ArtifactSelectionId([255; 32]),
        };
        let home = NativeGroupBinding {
            binding: NativeGroupIssuer::from_observation(binding.artifact, binding.selection),
            original_ordinal: u32::MAX,
        };
        let package = NativeOccurrenceId::Package {
            stage_id: [255; 32],
            occurrence: u32::MAX,
        };
        let witness = NativeOccurrenceWitness {
            origin: NativeOccurrenceOrigin::HeldPackageSlot {
                home,
                slot: u32::MAX,
                package,
                closure: [255; 32],
            },
            code: [255; 32],
            slots: u64::MAX,
        };
        let retained = NativeSlotEvidence::Retained {
            binding,
            generation: u64::MAX,
            type_artifact: Some([255; 32]),
            identity_sha256: [255; 32],
        };
        NativeOccurrenceConflict {
            site: NativeOccurrenceConflictSite::SelectedHomeHistory,
            occurrence: NativeOccurrenceId::Home(home),
            manifest_stage: [255; 32],
            producer: [255; 32],
            profile: [255; 32],
            existing: witness.clone(),
            incoming: witness,
            first_slot_difference: NativeSlotDifference::At {
                index: u64::MAX,
                existing: retained.clone(),
                incoming: retained,
            },
        }
    }

    #[test]
    fn bounded_conflict_survives_classification_and_metadata_retention() {
        let conflict = maximal_conflict();
        let encoded = serde_json::to_vec(&conflict).unwrap();
        let compact = serde_json::to_value(conflict.compact_evidence()).unwrap();
        fn depth(value: &serde_json::Value) -> usize {
            match value {
                serde_json::Value::Object(fields) => {
                    1 + fields.values().map(depth).max().unwrap_or(0)
                }
                serde_json::Value::Array(values) => 1 + values.iter().map(depth).max().unwrap_or(0),
                _ => 0,
            }
        }
        let compact_bytes = serde_json::to_vec(&compact).unwrap().len();
        println!(
            "compact occurrence conflict bytes={compact_bytes} depth={}",
            depth(&compact)
        );
        assert!(compact_bytes <= 4096 && depth(&compact) <= 3);
        assert_eq!(
            compact["existing"]["home_artifact"],
            Hex(&[255; 32]).to_string()
        );
        assert_eq!(
            compact["first_slot_difference"]["existing"]["identity_sha256"],
            Hex(&[255; 32]).to_string()
        );
        println!(
            "maximal fixed occurrence conflict bytes={} rendered_bytes={}",
            encoded.len(),
            conflict.to_string().len()
        );
        assert!(
            encoded.len() <= 8192,
            "fixed conflict core is {} bytes",
            encoded.len()
        );
        assert!(conflict.to_string().len() <= 8192);
        let failure = ArtifactInventoryFailure::NativeOccurrenceConflict {
            conflict: Box::new(conflict.clone()),
        };
        let error = admission_failure(failure.clone());
        let diagnostic = crate::failclass::classify_compile(&error);
        assert_eq!(
            diagnostic.class,
            crate::failclass::FailureClass::VersionSkew
        );
        assert_eq!(diagnostic.phase, crate::failclass::Phase::Compile);
        assert!(matches!(diagnostic.cause,
            Some(crate::failclass::CompileFailureCause::ArtifactInventory { failure: observed, native_refusal: None })
            if observed == failure));
        let crate::CompileError::ArtifactInventory(error) = error else {
            panic!("typed inventory error")
        };
        let root = tempfile::tempdir().unwrap();
        error.retain_owner_conflict(root.path()).unwrap();
        let directory = root.path().join("owner-conflict");
        let saved = std::fs::read(directory.join("index.json")).unwrap();
        let restored: NativeOccurrenceConflict = serde_json::from_slice(&saved).unwrap();
        assert_eq!(restored, conflict);
        assert_eq!(
            std::fs::read_dir(directory).unwrap().count(),
            1,
            "no code or source dump"
        );
    }

    #[test]
    fn acquired_home_conflict_preserves_typed_reason_and_bounded_metadata() {
        let NativeOccurrenceId::Home(binding) = maximal_conflict().occurrence else {
            unreachable!()
        };
        let witness = AcquiredHomeWitness {
            binding,
            origin: AcquiredHomeProductOrigin::RetainedCore,
            module_version: [255; 32],
            interface_sha256: [255; 32],
            product_sha256: [255; 32],
            code: [255; 32],
            closure: [255; 32],
        };
        for reason in [
            AcquiredHomeConflictReason::Binding,
            AcquiredHomeConflictReason::PhysicalIssuance,
            AcquiredHomeConflictReason::SelectedRow,
            AcquiredHomeConflictReason::LinkedCode,
        ] {
            let conflict = AcquiredHomeConflict {
                reason,
                existing: witness.clone(),
                incoming: witness.clone(),
                comparison: AcquiredHomeComparison {
                    same_origin: true,
                    same_owner: true,
                    same_group_allocation: false,
                    same_pending_imports_allocation: false,
                    same_site_metadata: true,
                    groups_equal: true,
                    pending_imports_equal: true,
                    existing_selected_row: true,
                    incoming_selected_row: true,
                    same_selected_issuance: Some(false),
                    selected_imports_equal: Some(true),
                    original_imports_equal: Some(true),
                },
            };
            assert!(serde_json::to_vec(&conflict).unwrap().len() <= 8192);
            assert!(conflict.to_string().len() <= 4096);
            let compact = conflict.compact_evidence();
            assert_eq!(compact["existing"]["artifact"], Hex(&[255; 32]).to_string());
            assert_eq!(
                compact["incoming"]["selection"],
                Hex(&[255; 32]).to_string()
            );
            assert_eq!(compact["existing"]["ordinal"], u32::MAX);
            let failure = ArtifactInventoryFailure::AcquiredHomeConflict {
                conflict: Box::new(conflict.clone()),
            };
            let error = admission_failure(failure.clone());
            let diagnostic = crate::failclass::classify_compile(&error);
            let cause = diagnostic.cause.as_ref().unwrap();
            let decoded: crate::failclass::CompileFailureCause =
                serde_json::from_slice(&serde_json::to_vec(cause).unwrap()).unwrap();
            assert_eq!(&decoded, cause);
            assert_eq!(
                diagnostic.class,
                crate::failclass::FailureClass::VersionSkew
            );
            assert!(matches!(diagnostic.cause,
                Some(crate::failclass::CompileFailureCause::ArtifactInventory { failure: observed, native_refusal: None })
                if observed == failure));
            let crate::CompileError::ArtifactInventory(error) = error else {
                unreachable!()
            };
            let root = tempfile::tempdir().unwrap();
            error.retain_owner_conflict(root.path()).unwrap();
            let directory = root.path().join("owner-conflict");
            let restored: AcquiredHomeConflict =
                serde_json::from_slice(&std::fs::read(directory.join("index.json")).unwrap())
                    .unwrap();
            assert_eq!(restored, conflict);
            assert_eq!(std::fs::read_dir(directory).unwrap().count(), 1);
        }
    }
}
