//! Retained Core keeps its original canonical stamp. A physical delivery
//! identifies the published rows, while the consuming graph owns their links.

use super::*;
use crate::recovery_artifacts::CertifiedRecoveryProduct;

/// The fixed-width canonical seal already binds producer, profile, source,
/// interface, package sidecar, Core and type requirements. Local dependencies
/// can therefore name one another directly, including around a cycle.
pub(super) fn delivery_version(
    canonical: &CertifiedModuleInterface,
    native_sha256: &[u8; 32],
) -> ModuleVersion {
    let mut digest = Sha256::new();
    digest.update(b"Tidepool retained HOME delivery v2\0");
    digest.update(canonical.certificate_sha256());
    digest.update(native_sha256);
    ModuleVersion(digest.finalize().into())
}

/// Search only for an already authenticated copy of the current issuance.
/// Equal delivered bytes may occur with different inputs. All resolved
/// observations must agree before the holder can lend its group arenas.
pub(super) fn matching_original<'a>(
    row: &MatchedModule<'_>,
    canonical: &CertifiedModuleInterface,
    available: &'a [CertifiedRecoveryProduct],
    sources: &HomeSourceMetadata,
    packages: &BTreeMap<(String, String), PackageInterfaceWitness>,
    operation: &InventoryOperation,
) -> CertResult<Option<&'a CertifiedRecoveryProduct>> {
    let mut matched: Option<&CertifiedRecoveryProduct> = None;
    for product in available {
        if product.owner() != &row.owner
            || product.module_interface().certificate_bytes() != canonical.certificate_bytes()
            || product.execution_source().is_some()
            || product.source_admission().is_some()
        {
            continue;
        }
        let native = product.original_native();
        if !native.matches_original(product)
            || product.module_interface().facts() != canonical.facts()
            || product.interface_bytes() != row.interface
            || product.product_bytes() != row.product_bytes
            || product.package_imports_bytes() != row.package_bytes
            || native.coverage != row.coverage
            || native.interface_requirements != row.receipt.interface_requirements
        {
            return Err(CertificationError::Mismatch("shared original native bytes"));
        }
        if !matches_groups(native, &row.groups, sources, packages, operation)? {
            continue;
        }
        if let Some(previous) = matched {
            if !previous.same_durable_artifact(product) {
                let id = |p| {
                    crate::artifact_inventory::ArtifactEntry::original_artifact_id(
                        canonical.producer_sha256(),
                        p,
                    )
                };
                return Err(CertificationError::OriginalSelectionConflict(Box::new(
                    OriginalSelectionConflict {
                        selected: row.owner.clone(),
                        artifacts: vec![id(previous), id(product)],
                    },
                )));
            }
        } else {
            matched = Some(product);
        }
    }
    Ok(matched)
}

pub(super) fn matches_groups(
    original: &OriginalNativeWitness,
    groups: &[MatchedGroup<'_>],
    sources: &HomeSourceMetadata,
    packages: &BTreeMap<(String, String), PackageInterfaceWitness>,
    operation: &InventoryOperation,
) -> CertResult<bool> {
    if original.groups.len() != groups.len() {
        return Err(CertificationError::Mismatch("shared original group census"));
    }
    for (previous, current) in original.groups.iter().zip(groups) {
        if previous.group() != current.group {
            return Err(CertificationError::Mismatch("shared original home groups"));
        }
        if previous.imports() != current.imports.as_slice()
            || previous.site_metadata != current.witness.site_metadata
        {
            return Ok(false);
        }
        // A source coordinate omits the interface and native seals. A package
        // coordinate omits the captured path. Compare their complete owners.
        for import in &current.imports {
            match import {
                ReceiptImportOwner::Source {
                    unit,
                    module,
                    module_version,
                    original_ordinal,
                    binder,
                } => {
                    let owner = sources.owner(
                        unit,
                        module,
                        module_version.as_ref(),
                        *original_ordinal,
                        binder,
                        operation,
                    )?;
                    if !original.sources.contains(owner) {
                        return Ok(false);
                    }
                }
                ReceiptImportOwner::Package { unit, module, .. } => {
                    let key = (unit.clone(), module.clone());
                    let witness = packages
                        .get(&key)
                        .ok_or(CertificationError::Mismatch("package interface witness"))?;
                    if original.packages.get(&key) != Some(witness) {
                        return Ok(false);
                    }
                }
                ReceiptImportOwner::OriginalBinding { .. }
                | ReceiptImportOwner::Retained { .. } => {}
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod properties;
