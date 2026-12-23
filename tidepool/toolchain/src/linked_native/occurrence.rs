//! Closed executable occurrences derived from their actual acquisition owners.

use super::*;
use crate::artifact_inventory::{
    NativeOccurrenceOrigin, NativeOccurrenceWitness, NativeSlotDifference, NativeSlotEvidence,
};
use crate::certified_products::{AcquiredHomeCodeGrant, SelectedNativeImport};
use tidepool_repr::native_code::{NativeCodeComponent, NativeCodePlan, NativeCodePlanImport};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum CheckedNativeSlot {
    Code {
        occurrence: NativeOccurrenceId,
        value: ValueId,
    },
    Retained {
        binding: ArtifactBinding,
        requirement: NativeRetainedRequirement,
    },
}
impl CheckedNativeSlot {
    fn evidence(&self) -> NativeSlotEvidence {
        match self {
            Self::Code { occurrence, value } => NativeSlotEvidence::Code {
                occurrence: *occurrence,
                value: value.0,
            },
            Self::Retained {
                binding,
                requirement,
            } => {
                // Hash only the first differing symbol, without retaining or
                // rendering authored names. Length prefixes preserve boundaries.
                let identity = requirement.identity();
                let mut hash = Sha256::new();
                hash.update(b"Tidepool native slot diagnostic identity v1\0");
                for field in [
                    &identity.unit,
                    &identity.module,
                    &identity.namespace,
                    &identity.occurrence,
                ] {
                    hash.update((field.len() as u64).to_le_bytes());
                    hash.update(field.as_bytes());
                }
                match &identity.record_parent {
                    None => hash.update([0]),
                    Some(parent) => {
                        hash.update([1]);
                        hash.update((parent.len() as u64).to_le_bytes());
                        hash.update(parent.as_bytes());
                    }
                }
                NativeSlotEvidence::Retained {
                    binding: *binding,
                    generation: requirement.generation(),
                    type_artifact: requirement.type_artifact().copied(),
                    identity_sha256: hash.finalize().into(),
                }
            }
        }
    }
    fn selector(&self) -> NativeGrantSelector {
        match self {
            Self::Code { occurrence, .. } => NativeGrantSelector::Code(*occurrence),
            Self::Retained { binding, .. } => NativeGrantSelector::Retained { binding: *binding },
        }
    }
}

/// Only the exact acquired carrier supplies the original certificate. Its
/// coverage may differ from another acquisition of the same immutable code.
#[derive(Clone, Debug)]
pub(super) struct HomeSelection {
    grant: AcquiredHomeCodeGrant,
    original: Arc<HomeCodeOwner>,
}
impl HomeSelection {
    pub(super) fn acquire(
        grant: AcquiredHomeCodeGrant,
        operation: &InventoryOperation,
    ) -> Result<Self, CompileError> {
        let binding = grant.binding();
        let row = grant
            .artifacts()
            .observed_payload(&binding.binding.artifact())
            .ok_or_else(|| refusal("HOME grant lacks its exact original payload"))?;
        let crate::artifact_inventory::ArtifactPayload::Original(product) = &row.payload else {
            return Err(refusal("HOME grant artifact is not an original"));
        };
        let group = grant.product().group();
        if product.owner() != grant.product().owner()
            || group.original_ordinal() != binding.original_ordinal
            || product
                .original_native()
                .group(binding.original_ordinal)
                .is_none_or(|issued| issued.group() != group)
        {
            return Err(refusal("HOME grant differs from its acquired fragment"));
        }
        let owner = product.module_interface();
        operation
            .reserve::<(HomeCodeOwner, [usize; 2])>(1)
            .and_then(|()| {
                operation.charge(owner.unit().len().saturating_add(owner.module().len()))
            })
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let original = Arc::new(product.home_code_owner());
        Ok(Self { grant, original })
    }

    pub(super) fn body(&self) -> Result<NativeCodeBody, CompileError> {
        Ok(NativeCodeBody::Home(CertifiedGroupCode::admit(
            Arc::clone(&self.original),
            self.grant.product().group().clone(),
        )?))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct HomeOccurrence {
    selection: HomeSelection,
    code: NativeCodeRef,
    slots: Arc<[CheckedNativeSlot]>,
}
#[derive(Clone, Debug)]
pub(crate) struct PackageOccurrence {
    grant: AcquiredPackageGrant,
    code: NativeCodeRef,
    slots: Arc<[CheckedNativeSlot]>,
}
#[derive(Clone, Debug)]
pub(crate) enum NativeAcquiredOccurrence {
    Home(HomeOccurrence),
    Package(PackageOccurrence),
}
impl NativeAcquiredOccurrence {
    #[cfg(test)]
    pub(super) fn with_test_package_code(mut self, code: NativeCodeRef) -> Self {
        let Self::Package(package) = &mut self else {
            panic!("package occurrence expected")
        };
        package.code = code;
        self
    }
    pub(crate) fn occurrence(&self) -> NativeOccurrenceId {
        match self {
            Self::Home(node) => NativeOccurrenceId::Home(node.selection.grant.binding()),
            Self::Package(node) => node.grant.occurrence(),
        }
    }
    pub(crate) fn code(&self) -> &NativeCodeRef {
        match self {
            Self::Home(node) => &node.code,
            Self::Package(node) => &node.code,
        }
    }
    pub(super) fn slots(&self) -> &[CheckedNativeSlot] {
        match self {
            Self::Home(node) => &node.slots,
            Self::Package(node) => &node.slots,
        }
    }
    pub(crate) fn children(&self) -> impl Iterator<Item = NativeOccurrenceId> + '_ {
        self.slots().iter().filter_map(|slot| match slot {
            CheckedNativeSlot::Code { occurrence, .. } => Some(*occurrence),
            CheckedNativeSlot::Retained { .. } => None,
        })
    }
    pub(super) fn selectors(&self) -> Arc<[NativeGrantSelector]> {
        self.slots()
            .iter()
            .map(CheckedNativeSlot::selector)
            .collect()
    }
    pub(crate) fn same_linkage(&self, other: &Self) -> bool {
        self.occurrence() == other.occurrence()
            && self.code() == other.code()
            && self.slots() == other.slots()
    }
    pub(crate) fn conflict_witness(
        &self,
        origin: NativeOccurrenceOrigin,
    ) -> NativeOccurrenceWitness {
        NativeOccurrenceWitness {
            origin,
            code: *self.code().id().as_bytes(),
            slots: self.slots().len() as u64,
        }
    }
    pub(crate) fn first_slot_difference(&self, other: &Self) -> NativeSlotDifference {
        first_slot_difference(self.slots(), other.slots())
    }
    pub(super) fn home_grant(&self) -> Option<&AcquiredHomeCodeGrant> {
        match self {
            Self::Home(node) => Some(&node.selection.grant),
            Self::Package(_) => None,
        }
    }
    pub(super) fn home_code_owner(&self) -> Option<&HomeCodeOwner> {
        match self {
            Self::Home(node) => Some(&node.selection.original),
            Self::Package(_) => None,
        }
    }
    pub(super) fn package_grant(&self) -> Option<&AcquiredPackageGrant> {
        match self {
            Self::Package(node) => Some(&node.grant),
            Self::Home(_) => None,
        }
    }
    pub(super) fn grant(&self) -> NativeCodeGrant<'_> {
        match self {
            Self::Home(node) => NativeCodeGrant::Home {
                binding: node.selection.grant.binding(),
                product: node.selection.grant.product(),
            },
            Self::Package(node) => NativeCodeGrant::Package {
                product: node.grant.product(),
                stage_id: node.grant.stage_id(),
                occurrence: node.grant.index(),
            },
        }
    }
}

fn first_slot_difference(
    existing: &[CheckedNativeSlot],
    incoming: &[CheckedNativeSlot],
) -> NativeSlotDifference {
    for (index, (old, new)) in existing.iter().zip(incoming).enumerate() {
        if old != new {
            return NativeSlotDifference::At {
                index: index as u64,
                existing: old.evidence(),
                incoming: new.evidence(),
            };
        }
    }
    let index = existing.len().min(incoming.len());
    match (existing.get(index), incoming.get(index)) {
        (None, Some(new)) => NativeSlotDifference::ExistingEnded {
            index: index as u64,
            incoming: new.evidence(),
        },
        (Some(old), None) => NativeSlotDifference::IncomingEnded {
            index: index as u64,
            existing: old.evidence(),
        },
        _ => NativeSlotDifference::Identical,
    }
}

#[cfg(test)]
pub(super) fn assert_held_linkage(
    actual: &Arc<AcquiredNativeClosure>,
    packages: &BTreeMap<ArtifactId, Arc<CertifiedPackageCodeProduct>>,
) {
    use crate::host_work::{HostWorkCounter as C, HostWorkObservation};

    let operation = InventoryOperation::new(Default::default());
    let receipts = actual
        .recorded_facts()
        .package_receipts
        .iter()
        .map(|facts| {
            let issued =
                NativePackageReceipt::acquire_recorded(Arc::clone(facts), packages, &operation)
                    .unwrap();
            (facts.stage_id, issued)
        })
        .collect::<BTreeMap<_, _>>();
    let held = actual
        .acquired()
        .filter(|node| node.issued_home_row().is_some())
        .collect::<Vec<_>>();
    let plans = || {
        actual
            .occurrences
            .values()
            .map(|node| match node.occurrence() {
                NativeOccurrenceId::Home(_) => NativeOccurrencePlan::restore_home(
                    HomeSelection::acquire(node.home_grant().unwrap().clone(), &operation).unwrap(),
                    &node.selectors(),
                    &receipts,
                    &operation,
                )
                .unwrap(),
                NativeOccurrenceId::Package {
                    stage_id,
                    occurrence,
                } => NativeOccurrencePlan::package(
                    receipts[&stage_id].occurrence(occurrence).unwrap(),
                    &operation,
                )
                .unwrap(),
            })
            .collect::<Vec<_>>()
    };
    let cold = NativeOccurrencePlan::link(plans(), [], &operation).unwrap();
    let observation = HostWorkObservation::new();
    let linked = observation
        .scope(|| NativeOccurrencePlan::link(plans(), &held, &operation))
        .unwrap();
    let work = observation.snapshot();
    assert_eq!(work.get(C::NativeCodeLinkOccurrence), 0);
    assert_eq!(
        work.get(C::NativeCodeReuseHomeOccurrence),
        held.len() as u64
    );
    assert_eq!(
        work.get(C::NativeCodeReusePackageOccurrence),
        (actual.occurrences.len() - held.len()) as u64
    );
    assert_eq!(cold.len(), linked.len());
    for (before, after) in cold.iter().zip(linked) {
        assert!(before.same_linkage(&after));
        let old = &actual.occurrences[&after.occurrence()];
        assert!(Arc::ptr_eq(
            old.code().component(),
            after.code().component()
        ));
    }

    // Preserve the HOME slots and every package body. A different export
    // below a package root still has to reach the ordinary linker's checks.
    let mut altered = plans();
    let selected = altered
        .iter_mut()
        .filter(|plan| matches!(&plan.grant, PlannedGrant::Package(_)))
        .flat_map(|plan| plan.slots.iter_mut())
        .find_map(|slot| match slot {
            PlannedSlot::Local { value, .. } => Some(value),
            _ => None,
        })
        .expect("actual transitive package import");
    *selected = ValueId(u32::MAX);
    let work = HostWorkObservation::new();
    assert!(matches!(
        work.scope(|| NativeOccurrencePlan::link(altered, &held, &operation)),
        Err(CompileError::ExtractFailed(_))
    ));
    assert!(work.snapshot().get(C::NativeCodeLinkOccurrence) > 0);
}

#[cfg(test)]
pub(crate) fn assert_actual_target_conflict_diagnostics(target: &LinkedNativeTarget) {
    let existing = target
        .closure()
        .occurrences
        .values()
        .find(|node| {
            matches!(node.as_ref(), NativeAcquiredOccurrence::Home(_))
                && node.slots().iter().any(|slot| {
                    matches!(
                        slot,
                        CheckedNativeSlot::Code {
                            occurrence: NativeOccurrenceId::Package { .. },
                            ..
                        }
                    )
                })
        })
        .expect("the actual package-bearing fixture has a HOME code slot")
        .as_ref()
        .clone();
    let NativeCodeGrant::Home { binding, .. } = existing.grant() else {
        panic!("actual HOME grant")
    };
    let mut changed = existing.clone();
    let NativeAcquiredOccurrence::Home(home) = &mut changed else {
        unreachable!()
    };
    let mut slots = home.slots.to_vec();
    let Some((index, CheckedNativeSlot::Code { occurrence, value })) =
        slots.iter_mut().enumerate().find(|(_, slot)| {
            matches!(
                slot,
                CheckedNativeSlot::Code {
                    occurrence: NativeOccurrenceId::Package { .. },
                    ..
                }
            )
        })
    else {
        unreachable!()
    };
    let original_occurrence = *occurrence;
    let NativeOccurrenceId::Package {
        occurrence: package_index,
        ..
    } = occurrence
    else {
        unreachable!()
    };
    *package_index ^= 1;
    let first_difference = NativeSlotDifference::At {
        index: index as u64,
        existing: NativeSlotEvidence::Code {
            occurrence: original_occurrence,
            value: value.0,
        },
        incoming: NativeSlotEvidence::Code {
            occurrence: *occurrence,
            value: value.0,
        },
    };
    home.slots = slots.into();
    let NativeOccurrenceId::Package { stage_id, .. } = original_occurrence else {
        unreachable!()
    };
    let package = target
        .closure()
        .get(original_occurrence)
        .expect("actual issued package child");
    let NativeCodeGrant::Package { product, .. } = package.grant() else {
        unreachable!()
    };
    // Corrupt only a copied ordered observation at the real refusal seam.
    // No changed grant escapes this assertion or enters an acquired closure.
    crate::artifact_inventory::assert_occurrence_merge_diagnostics(
        existing.clone(),
        changed,
        binding,
        *target.closure().identity(),
        stage_id,
        product.code().owner().compiler_sha256,
        product.code().owner().profile_sha256,
        first_difference,
    );
}

#[cfg(test)]
pub(crate) mod conflict_observation_tests {
    use super::*;
    use crate::artifact_inventory::ArtifactSelectionId;

    pub(crate) fn first_ordered_difference_and_length_evidence_are_exact() {
        let occurrence = NativeOccurrenceId::Package {
            stage_id: [7; 32],
            occurrence: 29,
        };
        let old = CheckedNativeSlot::Code {
            occurrence,
            value: ValueId(31),
        };
        let new = CheckedNativeSlot::Code {
            occurrence,
            value: ValueId(37),
        };
        assert_eq!(
            first_slot_difference(&[old.clone(), old.clone()], &[old.clone(), new.clone()]),
            NativeSlotDifference::At {
                index: 1,
                existing: old.evidence(),
                incoming: new.evidence()
            }
        );
        assert_eq!(
            first_slot_difference(&[old.clone()], &[old.clone(), new.clone()]),
            NativeSlotDifference::ExistingEnded {
                index: 1,
                incoming: new.evidence()
            }
        );
        assert_eq!(
            first_slot_difference(&[old.clone(), new.clone()], &[old.clone()]),
            NativeSlotDifference::IncomingEnded {
                index: 1,
                existing: new.evidence()
            }
        );
        assert_eq!(
            first_slot_difference(&[old.clone()], &[old]),
            NativeSlotDifference::Identical
        );
    }

    pub(crate) fn retained_identity_difference_is_observed_without_rendering_names() {
        let binding = ArtifactBinding {
            artifact: ArtifactId([11; 32]),
            selection: ArtifactSelectionId([13; 32]),
        };
        let slot = |name: &str| CheckedNativeSlot::Retained {
            binding,
            requirement: NativeRetainedRequirement::new(
                tidepool_repr::execution_schema::SymbolIdentity {
                    unit: "main".into(),
                    module: "PrivateSource".into(),
                    namespace: "value".into(),
                    occurrence: name.into(),
                    record_parent: None,
                },
                17,
                Some([19; 32]),
            ),
        };
        let old = slot("private_existing_name");
        let new = slot("private_incoming_name");
        let difference = first_slot_difference(&[old], &[new]);
        let NativeSlotDifference::At {
            index: 0,
            existing,
            incoming,
        } = &difference
        else {
            panic!("first retained difference")
        };
        assert_ne!(existing, incoming);
        let encoded = serde_json::to_string(&difference).unwrap();
        assert!(
            !encoded.contains("private_existing_name")
                && !encoded.contains("private_incoming_name")
                && !encoded.contains("PrivateSource")
        );
    }
}

/// Only package slots require a linkage choice. Source and retained HOME slots
/// come directly from the selected HOME grant's ordered row.
pub(crate) enum NativePackageChoice {
    Receipt(AcquiredPackageOccurrence),
    Held(AcquiredNativeCode),
}
enum PlannedGrant {
    Home(HomeSelection),
    Package(AcquiredPackageOccurrence),
}
enum PlannedSlot {
    Local {
        occurrence: NativeOccurrenceId,
        value: ValueId,
    },
    Held {
        acquired: AcquiredNativeCode,
        value: ValueId,
    },
    Retained {
        binding: ArtifactBinding,
        requirement: NativeRetainedRequirement,
    },
}
impl PlannedSlot {
    fn checked(&self) -> CheckedNativeSlot {
        match self {
            Self::Local { occurrence, value } => CheckedNativeSlot::Code {
                occurrence: *occurrence,
                value: *value,
            },
            Self::Held { acquired, value } => CheckedNativeSlot::Code {
                occurrence: acquired.occurrence(),
                value: *value,
            },
            Self::Retained {
                binding,
                requirement,
            } => CheckedNativeSlot::Retained {
                binding: *binding,
                requirement: requirement.clone(),
            },
        }
    }
    fn code_import(
        &self,
        local: &BTreeMap<NativeOccurrenceId, usize>,
        reused: &BTreeMap<NativeOccurrenceId, NativeCodeRef>,
    ) -> Result<NativeCodePlanImport, CompileError> {
        Ok(match self {
            Self::Local { occurrence, value } => match reused.get(occurrence) {
                Some(code) => NativeCodePlanImport::External {
                    code: code.clone(),
                    value: *value,
                },
                None => NativeCodePlanImport::Local {
                    occurrence: *local
                        .get(occurrence)
                        .ok_or_else(|| refusal("selected occurrence child is absent"))?,
                    value: *value,
                },
            },
            Self::Held { acquired, value } => NativeCodePlanImport::External {
                code: acquired.code().clone(),
                value: *value,
            },
            Self::Retained { requirement, .. } => {
                NativeCodePlanImport::Retained(requirement.clone())
            }
        })
    }
}

/// Pending owner-derived linkage, not an acquired executable occurrence.
pub(crate) struct NativeOccurrencePlan {
    grant: PlannedGrant,
    slots: Vec<PlannedSlot>,
}
impl NativeOccurrencePlan {
    pub(crate) fn home(
        grant: AcquiredHomeCodeGrant,
        packages: BTreeMap<usize, NativePackageChoice>,
        operation: &InventoryOperation,
    ) -> Result<Self, CompileError> {
        Self::home_selected(
            HomeSelection::acquire(grant, operation)?,
            packages,
            operation,
        )
    }

    fn home_selected(
        selected: HomeSelection,
        mut packages: BTreeMap<usize, NativePackageChoice>,
        operation: &InventoryOperation,
    ) -> Result<Self, CompileError> {
        let grant = &selected.grant;
        let definitions = grant.product().group().definitions();
        if definitions.globals().len() != grant.imports().len() {
            return Err(refusal(
                "HOME grant slot count differs from its definitions",
            ));
        }
        operation
            .reserve::<PlannedSlot>(grant.imports().len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let mut slots = Vec::new();
        for (slot, import) in grant.imports().iter().enumerate() {
            crate::host_work::checkpoint()?;
            operation
                .charge(1)
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            slots.push(match import {
                SelectedNativeImport::Source { binding, value } => PlannedSlot::Local {
                    occurrence: NativeOccurrenceId::Home(*binding),
                    value: *value,
                },
                SelectedNativeImport::Retained {
                    binding,
                    identity,
                    generation,
                } => PlannedSlot::Retained {
                    binding: *binding,
                    requirement: NativeRetainedRequirement::new(
                        identity.clone(),
                        *generation,
                        Some(binding.artifact.0),
                    ),
                },
                SelectedNativeImport::Package {
                    identity,
                    interface_digest,
                } => {
                    let global = &definitions.globals()[slot];
                    if identity != &global.identity {
                        return Err(refusal("HOME package slot differs from its global"));
                    }
                    match packages
                        .remove(&slot)
                        .ok_or_else(|| refusal("HOME package slot lacks its acquired choice"))?
                    {
                        NativePackageChoice::Receipt(package) => PlannedSlot::Local {
                            value: resolve_package_export(
                                package.product(),
                                global,
                                definitions,
                                interface_digest,
                            )?,
                            occurrence: package.occurrence(),
                        },
                        NativePackageChoice::Held(acquired) => {
                            let NativeCodeGrant::Package { product, .. } = acquired.grant() else {
                                return Err(refusal(
                                    "HOME package slot has a nonpackage acquisition",
                                ));
                            };
                            let value = resolve_package_export(
                                product,
                                global,
                                definitions,
                                interface_digest,
                            )?;
                            PlannedSlot::Held { acquired, value }
                        }
                    }
                }
            });
        }
        if !packages.is_empty() {
            return Err(refusal("HOME has package choices outside its issued slots"));
        }
        Ok(Self {
            grant: PlannedGrant::Home(selected),
            slots,
        })
    }

    pub(crate) fn package(
        grant: AcquiredPackageOccurrence,
        operation: &InventoryOperation,
    ) -> Result<Self, CompileError> {
        operation
            .reserve::<PlannedSlot>(grant.children().len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let slots = grant
            .children()
            .map(|(child, value)| {
                operation
                    .charge(1)
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
                Ok(PlannedSlot::Local {
                    occurrence: child.occurrence(),
                    value,
                })
            })
            .collect::<Result<Vec<_>, CompileError>>()?;
        Ok(Self {
            grant: PlannedGrant::Package(grant),
            slots,
        })
    }

    fn occurrence(&self) -> NativeOccurrenceId {
        match &self.grant {
            PlannedGrant::Home(home) => NativeOccurrenceId::Home(home.grant.binding()),
            PlannedGrant::Package(grant) => grant.occurrence(),
        }
    }
    fn body(&self) -> Result<NativeCodeBody, CompileError> {
        Ok(match &self.grant {
            PlannedGrant::Home(home) => home.body()?,
            PlannedGrant::Package(grant) => NativeCodeBody::Package(grant.product().code().clone()),
        })
    }
    fn close(
        self,
        code: NativeCodeRef,
        operation: &InventoryOperation,
    ) -> Result<NativeAcquiredOccurrence, CompileError> {
        operation
            .reserve::<CheckedNativeSlot>(self.slots.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let slots = self.slots.iter().map(PlannedSlot::checked).collect();
        Ok(match self.grant {
            PlannedGrant::Home(selection) => NativeAcquiredOccurrence::Home(HomeOccurrence {
                selection,
                code,
                slots,
            }),
            PlannedGrant::Package(grant) => NativeAcquiredOccurrence::Package(PackageOccurrence {
                grant: grant.into_grant(),
                code,
                slots,
            }),
        })
    }

    /// Match whole closed subgraphs, starting only at an issued HOME binding.
    /// Package coordinates may change between manifests. A one-to-one mapping
    /// to held members preserves SCC boundaries even through recursive imports.
    /// Ambiguous aliases or any mismatch go through the ordinary linker and
    /// its final held-head comparison. Only immutable code crosses this cut.
    fn held_code<'a>(
        plans: &[Self],
        local: &BTreeMap<NativeOccurrenceId, usize>,
        held: impl IntoIterator<Item = &'a AcquiredNativeCode>,
        operation: &InventoryOperation,
    ) -> Result<BTreeMap<NativeOccurrenceId, NativeCodeRef>, CompileError> {
        let budget = |error: tidepool_repr::execution_schema::ParseError| {
            CompileError::CompilerEvidence(Box::new(error.into()))
        };
        type Visit<'held> = (
            NativeOccurrenceId,
            &'held AcquiredNativeClosure,
            &'held NativeAcquiredOccurrence,
        );
        let mut matched = BTreeMap::<NativeOccurrenceId, NativeCodeRef>::new();
        let mut members = BTreeSet::new();
        let mut pending = Vec::new();
        for root in held {
            operation.reserve::<Visit<'_>>(1).map_err(budget)?;
            pending.push((root.occurrence(), root.closure().as_ref(), root.node()));
        }
        while let Some((id, owner, old)) = pending.pop() {
            crate::host_work::checkpoint()?;
            operation.charge(1).map_err(budget)?;
            if let Some(code) = matched.get(&id) {
                if code != old.code() {
                    return Ok(BTreeMap::new());
                }
                continue;
            }
            let plan = &plans[*local
                .get(&id)
                .ok_or_else(|| refusal("selected occurrence child is absent"))?];
            let agrees = match (&plan.grant, old) {
                (PlannedGrant::Home(home), NativeAcquiredOccurrence::Home(prior)) => {
                    home.grant.binding() == prior.selection.grant.binding()
                        && home.original == prior.selection.original
                        && home
                            .grant
                            .issued_row()
                            .same_selected_issuance(prior.selection.grant.issued_row())
                }
                (PlannedGrant::Package(package), NativeAcquiredOccurrence::Package(prior)) => {
                    package.product().code() == prior.grant.product().code()
                }
                _ => false,
            };
            if !agrees || plan.slots.len() != old.slots().len() {
                return Ok(BTreeMap::new());
            }
            operation
                .reserve::<(NativeCodeLocation, [usize; 3])>(1)
                .map_err(budget)?;
            if !members.insert(old.code().location()) {
                return Ok(BTreeMap::new());
            }
            operation
                .reserve::<(NativeOccurrenceId, NativeCodeRef, [usize; 3])>(1)
                .map_err(budget)?;
            matched.insert(id, old.code().clone());
            for (slot, previous) in plan.slots.iter().zip(old.slots()) {
                operation.charge(1).map_err(budget)?;
                match (slot, previous) {
                    (
                        PlannedSlot::Local { occurrence, value },
                        CheckedNativeSlot::Code {
                            occurrence: child,
                            value: expected,
                        },
                    ) if value == expected => {
                        operation.reserve::<Visit<'_>>(1).map_err(budget)?;
                        pending.push((*occurrence, owner, owner.occurrences[child].as_ref()));
                    }
                    (
                        PlannedSlot::Held { acquired, value },
                        CheckedNativeSlot::Code {
                            occurrence: child,
                            value: expected,
                        },
                    ) if value == expected
                        && acquired.occurrence() == *child
                        && acquired.code() == owner.occurrences[child].code() => {}
                    (
                        PlannedSlot::Retained {
                            binding,
                            requirement,
                        },
                        CheckedNativeSlot::Retained {
                            binding: prior,
                            requirement: expected,
                        },
                    ) if binding == prior && requirement == expected => {}
                    _ => return Ok(BTreeMap::new()),
                }
            }
        }
        Ok(matched)
    }

    pub(crate) fn link<'a>(
        plans: Vec<Self>,
        held: impl IntoIterator<Item = &'a AcquiredNativeCode>,
        operation: &InventoryOperation,
    ) -> Result<Vec<NativeAcquiredOccurrence>, CompileError> {
        operation
            .reserve::<(NativeOccurrenceId, usize)>(plans.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        operation
            .reserve::<NativeAcquiredOccurrence>(plans.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let mut local = BTreeMap::new();
        for (index, plan) in plans.iter().enumerate() {
            if local.insert(plan.occurrence(), index).is_some() {
                return Err(refusal("duplicate planned acquired occurrence"));
            }
        }
        let reused = Self::held_code(&plans, &local, held, operation)?;
        let unmatched = plans.len() - reused.len();
        operation
            .reserve::<NativeCodePlan>(unmatched)
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        operation
            .reserve::<usize>(unmatched)
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let mut code_plans = Vec::with_capacity(unmatched);
        if !reused.is_empty() {
            let mut next = 0;
            for plan in &plans {
                let id = plan.occurrence();
                if !reused.contains_key(&id) {
                    local.insert(id, next);
                    next += 1;
                }
            }
        }
        for plan in &plans {
            if reused.contains_key(&plan.occurrence()) {
                continue;
            }
            operation
                .reserve::<NativeCodePlanImport>(plan.slots.len())
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            code_plans.push(NativeCodePlan {
                body: plan.body()?,
                imports: plan
                    .slots
                    .iter()
                    .map(|slot| slot.code_import(&local, &reused))
                    .collect::<Result<Vec<_>, CompileError>>()?,
            });
        }
        use crate::host_work::{HostWorkBatch, HostWorkCounter as C};
        let mut work = HostWorkBatch::new([
            C::NativeCodeLinkOccurrence,
            C::NativeCodeReuseHomeOccurrence,
            C::NativeCodeReusePackageOccurrence,
        ]);
        let mut linked = if code_plans.is_empty() {
            Vec::new()
        } else {
            let roots = (0..code_plans.len()).collect::<Vec<_>>();
            work.add(C::NativeCodeLinkOccurrence, roots.len() as u64);
            NativeCodeComponent::link(&code_plans, &roots, operation).map_err(linked_code_error)?
        }
        .into_iter();
        plans
            .into_iter()
            .map(|plan| {
                let id = plan.occurrence();
                let code = match reused.get(&id) {
                    Some(code) => {
                        work.add(
                            match id {
                                NativeOccurrenceId::Home(_) => C::NativeCodeReuseHomeOccurrence,
                                NativeOccurrenceId::Package { .. } => {
                                    C::NativeCodeReusePackageOccurrence
                                }
                            },
                            1,
                        );
                        code.clone()
                    }
                    None => linked
                        .next()
                        .ok_or_else(|| refusal("missing linked occurrence"))?,
                };
                plan.close(code, operation)
            })
            .collect()
    }

    /// Recorded selectors are DATA. Reconstruct owner-derived slots, then check
    /// their exact code projection before issuing the same closed live variants.
    pub(super) fn restore_home(
        selected: HomeSelection,
        selectors: &[NativeGrantSelector],
        receipts: &BTreeMap<[u8; 32], Arc<NativePackageReceipt>>,
        operation: &InventoryOperation,
    ) -> Result<Self, CompileError> {
        let grant = &selected.grant;
        if selectors.len() != grant.imports().len() {
            return Err(refusal("recorded HOME slot count differs"));
        }
        operation
            .reserve::<(usize, NativePackageChoice)>(grant.imports().len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let mut packages = BTreeMap::new();
        for (slot, import) in grant.imports().iter().enumerate() {
            if matches!(import, SelectedNativeImport::Package { .. }) {
                let NativeGrantSelector::Code(NativeOccurrenceId::Package {
                    stage_id,
                    occurrence,
                }) = &selectors[slot]
                else {
                    return Err(refusal("recorded HOME package slot changed kind"));
                };
                let package = receipts
                    .get(stage_id)
                    .and_then(|receipt| receipt.occurrence(*occurrence))
                    .ok_or_else(|| refusal("recorded HOME package acquisition is absent"))?;
                packages.insert(slot, NativePackageChoice::Receipt(package));
            }
        }
        Self::home_selected(selected, packages, operation)
    }

    pub(super) fn restore(
        self,
        code: NativeCodeRef,
        selectors: &[NativeGrantSelector],
        codes: &BTreeMap<NativeOccurrenceId, NativeCodeRef>,
        operation: &InventoryOperation,
    ) -> Result<NativeAcquiredOccurrence, CompileError> {
        if code.body() != &self.body()?
            || code.imports().len() != self.slots.len()
            || selectors.len() != self.slots.len()
        {
            return Err(refusal(
                "recorded code differs from its acquired occurrence",
            ));
        }
        for ((slot, edge), recorded) in self.slots.iter().zip(code.imports()).zip(selectors) {
            crate::host_work::checkpoint()?;
            operation
                .charge(1)
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            if &slot.checked().selector() != recorded {
                return Err(refusal(
                    "recorded slot differs from its exact acquired selector",
                ));
            }
            let valid = match (slot, edge) {
                (
                    PlannedSlot::Local { occurrence, value },
                    NativeCodeImport::Code {
                        code,
                        value: actual,
                    },
                ) => {
                    codes
                        .get(occurrence)
                        .is_some_and(|expected| expected == &code)
                        && value == &actual
                }
                (PlannedSlot::Retained { requirement, .. }, NativeCodeImport::Retained(actual)) => {
                    requirement == &actual
                }
                _ => false,
            };
            if !valid {
                return Err(refusal(
                    "recorded code import differs from its acquired slot",
                ));
            }
        }
        self.close(code, operation)
    }
}
