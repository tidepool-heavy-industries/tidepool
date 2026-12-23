//! Executable references paired with exact acquisition and occurrence grants.
//! The pure component describes code; this owner records which issued occurrence
//! permits each ordered use. Neither identity nor byte custody substitutes a grant.

use crate::{
    artifact_inventory::{ArtifactBinding, ArtifactId, ArtifactView, NativeGroupBinding},
    certified_products::{CertifiedPackageCodeProduct, PackageLinks, PendingCertifiedGroup},
    CompileError,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
mod restore;
pub(crate) use restore::restore_acquired_native_closures;
mod occurrence;
#[cfg(test)]
pub(crate) use occurrence::assert_actual_target_conflict_diagnostics;
#[cfg(test)]
pub(crate) use occurrence::conflict_observation_tests::{
    first_ordered_difference_and_length_evidence_are_exact,
    retained_identity_difference_is_observed_without_rendering_names,
};
use occurrence::CheckedNativeSlot;
pub(crate) use occurrence::{NativeAcquiredOccurrence, NativeOccurrencePlan, NativePackageChoice};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tidepool_repr::{
    execution_schema::{
        CertifiedGroupCode, HomeCertificate, HomeCodeOwner, InventoryOperation, PreparedProgram,
        ValueId,
    },
    native_code::{
        NativeCodeBody, NativeCodeImport, NativeCodeLocation, NativeCodeRef,
        NativeRetainedRequirement,
    },
};

impl crate::recovery_artifacts::CertifiedRecoveryProduct {
    /// Canonical source identity survives projection, extension and recovery.
    /// It never selects an occurrence or grants a right to execute one.
    pub fn home_code_owner(&self) -> HomeCodeOwner {
        let original = self.module_interface();
        HomeCodeOwner {
            unit: original.unit().to_owned(),
            module: original.module().to_owned(),
            certificate: HomeCertificate(original.certificate_sha256()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum NativeOccurrenceId {
    Home(NativeGroupBinding),
    Package { stage_id: [u8; 32], occurrence: u32 },
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum NativeGrantSelector {
    Code(NativeOccurrenceId),
    Retained { binding: ArtifactBinding },
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativePackageOccurrenceFacts {
    pub occurrence: u32,
    pub product: ArtifactId,
    pub children: Vec<u32>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativePackageReceiptFacts {
    pub stage_id: [u8; 32],
    pub occurrences: Vec<NativePackageOccurrenceFacts>,
}
/// Authenticated selected receipt rows retain their exact acquired products.
/// This owner grants no operation or fresh capture authority.
#[derive(Debug)]
pub(crate) struct NativePackageReceipt {
    facts: Arc<NativePackageReceiptFacts>,
    rows: BTreeMap<u32, Arc<AcquiredPackageRow>>,
}
#[derive(Debug)]
struct AcquiredPackageRow {
    index: usize,
    product: Arc<CertifiedPackageCodeProduct>,
    values: Arc<[ValueId]>,
}
#[derive(Clone, Debug)]
pub(crate) struct AcquiredPackageOccurrence {
    receipt: Arc<NativePackageReceipt>,
    occurrence: u32,
}
/// A selected row retains its actual acquisition and immutable receipt facts;
/// unrelated products in the receipt are not retained by executable code.
#[derive(Clone, Debug)]
struct AcquiredPackageGrant {
    receipt: Arc<NativePackageReceiptFacts>,
    row: Arc<AcquiredPackageRow>,
}
impl AcquiredPackageGrant {
    fn row(&self) -> &NativePackageOccurrenceFacts {
        &self.receipt.occurrences[self.row.index]
    }
    fn stage_id(&self) -> &[u8; 32] {
        &self.receipt.stage_id
    }
    fn index(&self) -> u32 {
        self.row().occurrence
    }
    fn product(&self) -> &Arc<CertifiedPackageCodeProduct> {
        &self.row.product
    }
    fn occurrence(&self) -> NativeOccurrenceId {
        NativeOccurrenceId::Package {
            stage_id: *self.stage_id(),
            occurrence: self.index(),
        }
    }
}
impl AcquiredPackageOccurrence {
    fn row(&self) -> &NativePackageOccurrenceFacts {
        self.receipt
            .row(self.occurrence)
            .expect("acquired package row")
    }
    pub(crate) fn occurrence(&self) -> NativeOccurrenceId {
        NativeOccurrenceId::Package {
            stage_id: self.receipt.facts.stage_id,
            occurrence: self.occurrence,
        }
    }
    fn product(&self) -> &Arc<CertifiedPackageCodeProduct> {
        &self.receipt.rows[&self.occurrence].product
    }
    fn into_grant(self) -> AcquiredPackageGrant {
        AcquiredPackageGrant {
            receipt: Arc::clone(&self.receipt.facts),
            row: Arc::clone(&self.receipt.rows[&self.occurrence]),
        }
    }
    fn children(&self) -> impl ExactSizeIterator<Item = (Self, ValueId)> + '_ {
        self.row()
            .children
            .iter()
            .zip(self.receipt.rows[&self.occurrence].values.iter())
            .map(|(occurrence, value)| {
                (
                    Self {
                        receipt: Arc::clone(&self.receipt),
                        occurrence: *occurrence,
                    },
                    *value,
                )
            })
    }
}
impl NativePackageReceipt {
    fn acquire_rows(
        facts: Arc<NativePackageReceiptFacts>,
        products: &BTreeMap<u32, Arc<CertifiedPackageCodeProduct>>,
        operation: &InventoryOperation,
    ) -> Result<Arc<Self>, CompileError> {
        operation
            .reserve::<(u32, Arc<AcquiredPackageRow>)>(facts.occurrences.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        operation
            .reserve::<AcquiredPackageRow>(facts.occurrences.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        if facts
            .occurrences
            .windows(2)
            .any(|pair| pair[0].occurrence >= pair[1].occurrence)
        {
            return Err(refusal("noncanonical package receipt occurrence order"));
        }
        let mut rows = facts
            .occurrences
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let product = products
                    .get(&row.occurrence)
                    .filter(|product| product.artifact_id() == row.product)
                    .ok_or_else(|| {
                        refusal("selected package product has no exact acquired reference")
                    })?;
                if row.children.len() != product.code().globals().len() {
                    return Err(refusal(
                        "package receipt changed its exact ordered slot count",
                    ));
                }
                Ok((
                    row.occurrence,
                    Arc::new(AcquiredPackageRow {
                        index,
                        product: Arc::clone(product),
                        values: Arc::from([]),
                    }),
                ))
            })
            .collect::<Result<BTreeMap<_, _>, CompileError>>()?;
        if facts
            .occurrences
            .iter()
            .any(|row| row.children.iter().any(|child| !rows.contains_key(child)))
        {
            return Err(refusal("package receipt omits a selected child occurrence"));
        }
        for row in &facts.occurrences {
            crate::host_work::checkpoint()?;
            operation
                .reserve::<ValueId>(row.children.len())
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            let mut values = Vec::new();
            for (slot, child) in row.children.iter().enumerate() {
                operation
                    .charge(1)
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
                values.push(resolve_package_import(
                    &rows[&row.occurrence].product,
                    slot,
                    &rows[child].product,
                )?);
            }
            Arc::get_mut(rows.get_mut(&row.occurrence).expect("acquired package row"))
                .expect("package receipt has not lent rows")
                .values = values.into();
        }
        Ok(Arc::new(Self { facts, rows }))
    }
    fn row(&self, occurrence: u32) -> Option<&NativePackageOccurrenceFacts> {
        self.rows
            .get(&occurrence)
            .map(|row| &self.facts.occurrences[row.index])
    }
    pub(crate) fn occurrence(
        self: &Arc<Self>,
        occurrence: u32,
    ) -> Option<AcquiredPackageOccurrence> {
        self.rows
            .contains_key(&occurrence)
            .then(|| AcquiredPackageOccurrence {
                receipt: Arc::clone(self),
                occurrence,
            })
    }
    fn acquire_recorded(
        facts: Arc<NativePackageReceiptFacts>,
        products: &BTreeMap<ArtifactId, Arc<CertifiedPackageCodeProduct>>,
        operation: &InventoryOperation,
    ) -> Result<Arc<Self>, CompileError> {
        operation
            .reserve::<(u32, Arc<CertifiedPackageCodeProduct>)>(facts.occurrences.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let selected = facts
            .occurrences
            .iter()
            .map(|row| {
                let product = products
                    .get(&row.product)
                    .ok_or_else(|| refusal("recorded package acquisition is absent"))?;
                Ok((row.occurrence, Arc::clone(product)))
            })
            .collect::<Result<BTreeMap<_, _>, CompileError>>()?;
        Self::acquire_rows(facts, &selected, operation)
    }
    pub(crate) fn issue(
        manifest: Arc<PackageLinks>,
        products: &BTreeMap<u32, Arc<CertifiedPackageCodeProduct>>,
        operation: &InventoryOperation,
    ) -> Result<Arc<Self>, CompileError> {
        let mut occurrences = Vec::new();
        for (index, product) in products {
            crate::host_work::checkpoint()?;
            operation
                .reserve::<NativePackageOccurrenceFacts>(1)
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            let row = manifest
                .occurrences()
                .get(*index as usize)
                .filter(|row| row.id() == *index)
                .ok_or_else(|| refusal("selected package occurrence is absent"))?;
            if row.envelope_sha256() != product.envelope_sha256()
                || row.unit() != product.code().owner().unit
                || row.module() != product.code().owner().module
                || row.defining_interface_sha256() != product.defining_interface().sha256()
                || row.defining_version_sha256() != &product.code().owner().defining_version_sha256
            {
                return Err(refusal(
                    "selected occurrence changed its authenticated package product",
                ));
            }
            if row
                .imports()
                .iter()
                .any(|link| !products.contains_key(&link.occurrence()))
            {
                return Err(refusal("selected receipt omits an exact package child"));
            }
            occurrences.push(NativePackageOccurrenceFacts {
                occurrence: *index,
                product: product.artifact_id(),
                children: row.imports().iter().map(|link| link.occurrence()).collect(),
            });
        }
        Self::acquire_rows(
            Arc::new(NativePackageReceiptFacts {
                stage_id: *manifest.stage_id(),
                occurrences,
            }),
            products,
            operation,
        )
    }
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOccurrenceFacts {
    pub occurrence: NativeOccurrenceId,
    pub code: NativeCodeLocation,
    pub imports: Arc<[NativeGrantSelector]>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeAcquiredClosureFacts {
    pub version: u32,
    pub occurrences: Vec<NativeOccurrenceFacts>,
    pub package_receipts: Vec<Arc<NativePackageReceiptFacts>>,
}
/// Receiving-target provenance is not persisted acquisition authority.
#[derive(Clone, Debug)]
pub(crate) enum TargetHomeSource {
    CurrentStage(Arc<PendingCertifiedGroup>),
    PriorProgramStage(Arc<PendingCertifiedGroup>),
    HistoricalInput,
}
pub(crate) type NativeTargetSources = BTreeMap<NativeGroupBinding, TargetHomeSource>;

/// A retained slot on code compiled in this cell, verified by its linked target.
#[derive(Clone, Copy, Debug)]
pub struct CellStageSlotWitness<'a> {
    target: &'a LinkedNativeTarget,
    origin: CellStageSlotOrigin,
    source: CellStageSlotSource<'a>,
    global_index: u32,
    binding: ArtifactBinding,
    leaf: &'a NativeRetainedRequirement,
}
#[derive(Clone, Copy, Debug)]
enum CellStageSlotSource<'a> {
    Home(
        &'a AcquiredNativeCode,
        NativeGroupBinding,
        &'a Arc<PendingCertifiedGroup>,
    ),
    Private(&'a PrivateSlotOwner),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CellStageSlotOrigin {
    Current,
    PriorProgram,
}
impl<'a> CellStageSlotWitness<'a> {
    pub(crate) fn target(&self) -> &'a LinkedNativeTarget {
        self.target
    }
    pub(crate) fn origin(&self) -> CellStageSlotOrigin {
        self.origin
    }
    #[cfg(test)]
    pub(crate) fn owner(&self) -> Option<&'a AcquiredNativeCode> {
        match self.source {
            CellStageSlotSource::Home(owner, ..) => Some(owner),
            CellStageSlotSource::Private(_) => None,
        }
    }
    pub fn demander(&self) -> Option<NativeGroupBinding> {
        self.home_group().map(|(binding, _)| binding)
    }
    pub(crate) fn home_group(
        &self,
    ) -> Option<(NativeGroupBinding, &'a Arc<PendingCertifiedGroup>)> {
        match self.source {
            CellStageSlotSource::Home(_, binding, group) => Some((binding, group)),
            CellStageSlotSource::Private(_) => None,
        }
    }
    pub fn matches_retained_checked_value(
        &self,
        row: &crate::checked_cell::CheckedValueArtifact,
    ) -> Result<bool, CompileError> {
        match self.source {
            CellStageSlotSource::Home(owner, ..) => {
                owner.matches_retained_checked_value(self.global_index, self.binding, row)
            }
            CellStageSlotSource::Private(slot) => {
                Ok(slot.0.as_ref() == row.type_product().leaf_entry().as_ref())
            }
        }
    }
    pub fn global_index(&self) -> u32 {
        self.global_index
    }
    pub fn binding(&self) -> ArtifactBinding {
        self.binding
    }
    pub fn leaf(&self) -> &'a NativeRetainedRequirement {
        self.leaf
    }
}
/// A retained slot inherited from a settled cell, verified by its linked target.
#[derive(Clone, Copy, Debug)]
pub struct HistoricalSlotWitness<'a> {
    owner: &'a AcquiredNativeCode,
    demander: NativeGroupBinding,
    global_index: u32,
    binding: ArtifactBinding,
    leaf: &'a NativeRetainedRequirement,
}
impl<'a> HistoricalSlotWitness<'a> {
    pub fn owner(&self) -> &'a AcquiredNativeCode {
        self.owner
    }
    pub fn demander(&self) -> NativeGroupBinding {
        self.demander
    }
    pub fn global_index(&self) -> u32 {
        self.global_index
    }
    pub fn binding(&self) -> ArtifactBinding {
        self.binding
    }
    pub fn leaf(&self) -> &'a NativeRetainedRequirement {
        self.leaf
    }
}
#[derive(Clone, Copy, Debug)]
pub enum VerifiedRetainedSlotDemander<'a> {
    CurrentStage(CellStageSlotWitness<'a>),
    PriorProgramStage(CellStageSlotWitness<'a>),
    HistoricalInput(HistoricalSlotWitness<'a>),
}

/// A selected occurrence and its exact ordered selectors survive projection
/// together. This member owns no ancestor closure or target source map.
#[derive(Debug)]
struct ClosureMember {
    node: Arc<NativeAcquiredOccurrence>,
    selectors: Arc<[NativeGrantSelector]>,
}
impl std::ops::Deref for ClosureMember {
    type Target = NativeAcquiredOccurrence;

    fn deref(&self) -> &Self::Target {
        &self.node
    }
}
impl AsRef<NativeAcquiredOccurrence> for ClosureMember {
    fn as_ref(&self) -> &NativeAcquiredOccurrence {
        &self.node
    }
}

/// Only traversal of an issued owner supplies an inherited member. Keep the
/// owner alive until the incoming graph has checked its boundary edges.
pub(crate) struct NativeClosureCandidate {
    node: Arc<NativeAcquiredOccurrence>,
    inherited: Option<(Arc<AcquiredNativeClosure>, Arc<[NativeGrantSelector]>)>,
}

impl NativeClosureCandidate {
    pub(crate) fn current(node: NativeAcquiredOccurrence) -> Self {
        Self {
            node: Arc::new(node),
            inherited: None,
        }
    }

    pub(crate) fn node(&self) -> &NativeAcquiredOccurrence {
        &self.node
    }
}

/// A closed subset of one package receipt, with no reference back to a
/// generating target, its source map or its unselected HOME groups.
#[derive(Debug)]
struct PackageSlice {
    roots: BTreeSet<NativeOccurrenceId>,
    members: BTreeMap<NativeOccurrenceId, ClosureMember>,
    facts: Vec<NativeOccurrenceFacts>,
    receipt: Arc<NativePackageReceiptFacts>,
    slots: usize,
}

#[derive(Debug, Default)]
pub(crate) struct InheritedPackages(BTreeMap<[u8; 32], Arc<PackageSlice>>);

impl InheritedPackages {
    /// Compare exact boundary sets, independently for each historical stage.
    /// Competing owners and current receipt rows still need the ordinary
    /// occurrence-by-occurrence conflict checks.
    pub(crate) fn select<'a>(
        incoming: impl Iterator<Item = &'a AcquiredNativeCode>,
        current: [u8; 32],
    ) -> Self {
        let mut stages = BTreeMap::new();
        for root in incoming {
            let NativeOccurrenceId::Package { stage_id, .. } = root.occurrence else {
                unreachable!()
            };
            if stage_id == current {
                continue;
            }
            let slice = root.owner.occurrences.packages.0.get(&stage_id);
            let entry = stages.entry(stage_id).or_insert((slice, BTreeSet::new()));
            if !matches!((entry.0, slice), (Some(a), Some(b)) if Arc::ptr_eq(a,b)) {
                entry.0 = None;
            }
            entry.1.insert(root.occurrence);
        }
        Self(
            stages
                .into_iter()
                .filter_map(|(stage, (slice, roots))| {
                    let slice = slice?;
                    (slice.roots == roots).then(|| (stage, Arc::clone(slice)))
                })
                .collect(),
        )
    }

    pub(crate) fn len(&self) -> usize {
        self.0.values().map(|slice| slice.members.len()).sum()
    }

    pub(crate) fn contains(&self, id: &NativeOccurrenceId) -> bool {
        self.get(id).is_some()
    }

    fn get(&self, id: &NativeOccurrenceId) -> Option<&ClosureMember> {
        let NativeOccurrenceId::Package { stage_id, .. } = id else {
            return None;
        };
        self.0.get(stage_id)?.members.get(id)
    }
}

#[derive(Debug)]
struct ClosureMembers {
    local: BTreeMap<NativeOccurrenceId, ClosureMember>,
    packages: InheritedPackages,
}

impl ClosureMembers {
    fn get(&self, id: &NativeOccurrenceId) -> Option<&ClosureMember> {
        self.local.get(id).or_else(|| self.packages.get(id))
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.local.len() + self.packages.len()
    }

    fn values(&self) -> impl Iterator<Item = &ClosureMember> {
        self.iter().map(|(_, node)| node)
    }

    fn iter(&self) -> impl Iterator<Item = (&NativeOccurrenceId, &ClosureMember)> {
        self.local
            .iter()
            .chain(self.packages.0.values().flat_map(|p| p.members.iter()))
    }

    /// Package dependencies stay within one stage. Keep exactly the cone
    /// below support HOME groups, excluding the generated entry's imports.
    fn split_support(
        &mut self,
        stage_id: [u8; 32],
        roots: BTreeSet<NativeOccurrenceId>,
        receipt: &Arc<NativePackageReceiptFacts>,
        prior: Option<&Arc<PackageSlice>>,
    ) -> Result<(), CompileError> {
        // Two items of one stage may have to corroborate overlapping
        // receipt rows. Preserve one owner for later stages only if every
        // selected member actually came from that same slice.
        if let Some(slice) = prior.filter(|slice| slice.roots == roots) {
            if slice.members.iter().all(|(id, issued)| {
                self.local.get(id).is_some_and(|actual| {
                    Arc::ptr_eq(&actual.node, &issued.node)
                        && Arc::ptr_eq(&actual.selectors, &issued.selectors)
                })
            }) {
                for id in slice.members.keys() {
                    self.local.remove(id);
                }
                self.packages.0.insert(stage_id, Arc::clone(slice));
                return Ok(());
            }
        }
        let mut pending = roots.iter().copied().collect::<Vec<_>>();
        let mut members = BTreeMap::new();
        let mut slots = 0;
        while let Some(id) = pending.pop() {
            crate::host_work::checkpoint()?;
            if let Some(node) = self.local.remove(&id) {
                pending.extend(node.children());
                slots += node.slots().len();
                members.insert(id, node);
            }
        }
        let receipt = if members.len() == receipt.occurrences.len() {
            Arc::clone(receipt)
        } else {
            Arc::new(NativePackageReceiptFacts {
                stage_id,
                occurrences: members
                    .values()
                    .map(|node| node.package_grant().unwrap().row().clone())
                    .collect(),
            })
        };
        let facts = members.values().map(ClosureMember::fact).collect();
        self.packages.0.insert(
            stage_id,
            Arc::new(PackageSlice {
                roots,
                members,
                facts,
                receipt,
                slots,
            }),
        );
        Ok(())
    }
}

impl std::ops::Index<&NativeOccurrenceId> for ClosureMembers {
    type Output = ClosureMember;
    fn index(&self, id: &NativeOccurrenceId) -> &Self::Output {
        self.get(id)
            .expect("selected occurrence belongs to this owner")
    }
}

impl ClosureMember {
    fn fact(&self) -> NativeOccurrenceFacts {
        NativeOccurrenceFacts {
            occurrence: self.occurrence(),
            code: self.code().location(),
            imports: Arc::clone(&self.selectors),
        }
    }
}

enum ClosureDemand {
    Recorded,
    Target(
        Vec<NativeOccurrenceId>,
        Option<NativeGroupBinding>,
        InheritedPackages,
    ),
}

#[derive(Debug)]
pub struct AcquiredNativeClosure {
    occurrences: ClosureMembers,
    artifacts: ArtifactView,
    recorded: Arc<NativeAcquiredClosureFacts>,
    record_bytes: Arc<[u8]>,
    identity: [u8; 32],
}
impl AcquiredNativeClosure {
    pub(crate) fn from_occurrences(
        occurrences: Vec<NativeAcquiredOccurrence>,
        artifacts: crate::artifact_inventory::OrderedCustodyAssembly,
        operation: &InventoryOperation,
    ) -> Result<Arc<Self>, CompileError> {
        operation
            .reserve::<NativeAcquiredOccurrence>(occurrences.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let mut rows = BTreeMap::new();
        for node in occurrences {
            crate::host_work::checkpoint()?;
            if rows
                .insert(node.occurrence(), NativeClosureCandidate::current(node))
                .is_some()
            {
                return Err(refusal("duplicate exact acquired occurrence"));
            }
        }
        // Recovery authenticates every recorded row as current input.
        Self::assemble(ClosureDemand::Recorded, &rows, artifacts, operation)
            .map(|(closure, _)| closure)
    }

    /// Traverse only target roots and the selected HOME groups. Current
    /// manifest rows corroborating a held head alone confer no demand.
    pub(crate) fn from_selection(
        roots: Vec<NativeOccurrenceId>,
        entry: Option<NativeGroupBinding>,
        packages: InheritedPackages,
        candidates: &BTreeMap<NativeOccurrenceId, impl std::borrow::Borrow<NativeClosureCandidate>>,
        artifacts: crate::artifact_inventory::OrderedCustodyAssembly,
        operation: &InventoryOperation,
    ) -> Result<(Arc<Self>, u64), CompileError> {
        Self::assemble(
            ClosureDemand::Target(roots, entry, packages),
            candidates,
            artifacts,
            operation,
        )
    }

    fn assemble(
        demand: ClosureDemand,
        candidates: &BTreeMap<NativeOccurrenceId, impl std::borrow::Borrow<NativeClosureCandidate>>,
        mut artifacts: crate::artifact_inventory::OrderedCustodyAssembly,
        operation: &InventoryOperation,
    ) -> Result<(Arc<Self>, u64), CompileError> {
        use crate::host_work::{HostWorkBatch, HostWorkCounter::*};
        let mut work = HostWorkBatch::new([
            NativeClosureDemandNodeVisit,
            NativeClosureDemandEdgeVisit,
            NativeClosureConstructionNodeVisit,
            NativeClosureConstructionEdgeVisit,
            NativeClosureReuseNode,
            NativeClosureReuseEdge,
        ]);
        let candidate = |id: &NativeOccurrenceId| {
            candidates
                .get(id)
                .map(std::borrow::Borrow::<NativeClosureCandidate>::borrow)
                .filter(|row| row.node.occurrence() == *id)
                .ok_or_else(|| refusal("acquired child occurrence is absent"))
        };
        let mut nodes = BTreeMap::new();
        // Restore checks every row once. Target demand follows edges and
        // reserves space only for selected rows, including held members.
        let follow = matches!(demand, ClosureDemand::Target(..));
        let (mut pending, entry, packages) = match demand {
            ClosureDemand::Recorded => (
                candidates
                    .values()
                    .rev()
                    .map(std::borrow::Borrow::<NativeClosureCandidate>::borrow)
                    .collect::<Vec<_>>(),
                None,
                InheritedPackages::default(),
            ),
            ClosureDemand::Target(roots, entry, packages) => (
                roots.iter().map(candidate).collect::<Result<Vec<_>, _>>()?,
                entry,
                packages,
            ),
        };
        while let Some(row) = pending.pop() {
            crate::host_work::checkpoint()?;
            let node = row.node();
            let std::collections::btree_map::Entry::Vacant(entry) = nodes.entry(node.occurrence())
            else {
                continue;
            };
            if follow {
                operation
                    .reserve::<NativeAcquiredOccurrence>(1)
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            }
            work.add(NativeClosureDemandNodeVisit, 1);
            let slots = node.slots().len();
            operation
                .charge(slots)
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            work.add(NativeClosureDemandEdgeVisit, slots as u64);
            if let Some((issuer, _)) = &row.inherited {
                work.add(NativeClosureReuseNode, 1);
                for id in node.children() {
                    crate::host_work::checkpoint()?;
                    if let Some(child) = packages.get(&id) {
                        if !Arc::ptr_eq(&child.node, &issuer.occurrences[&id].node) {
                            return Err(refusal("inherited package changed its exact owner"));
                        }
                        work.add(NativeClosureReuseEdge, 1);
                        continue;
                    }
                    let child = candidate(&id)?;
                    if child
                        .inherited
                        .as_ref()
                        .is_some_and(|(other, _)| Arc::ptr_eq(issuer, other))
                    {
                        // Both endpoints are the actual members of this immutable
                        // closure. Its issuance already checked this ordered edge.
                        work.add(NativeClosureReuseEdge, 1);
                    } else {
                        work.add(NativeClosureConstructionEdgeVisit, 1);
                        if child.node.code() != issuer.occurrences[&id].code() {
                            return Err(refusal("acquired child changed its linked code"));
                        }
                    }
                    pending.push(child);
                }
            } else {
                for (edge, slot) in node.code().imports().zip(node.slots()) {
                    work.add(NativeClosureConstructionEdgeVisit, 1);
                    crate::host_work::checkpoint()?;
                    if let (
                        NativeCodeImport::Code { code, .. },
                        CheckedNativeSlot::Code { occurrence, .. },
                    ) = (edge, slot)
                    {
                        if let Some(child) = packages.get(occurrence) {
                            if child.code() != &code {
                                return Err(refusal("acquired child changed its linked code"));
                            }
                            continue;
                        }
                        let child = candidate(occurrence)?;
                        if child.node.code() != &code {
                            return Err(refusal("acquired child changed its linked code"));
                        }
                        if follow {
                            pending.push(child);
                        }
                    }
                }
            }
            operation
                .reserve::<NativeGrantSelector>(node.slots().len())
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            let selectors = match &row.inherited {
                Some((_, issued)) => Arc::clone(issued),
                None => {
                    work.add(
                        NativeClosureConstructionEdgeVisit,
                        node.slots().len() as u64,
                    );
                    node.selectors()
                }
            };
            entry.insert(ClosureMember {
                node: Arc::clone(&row.node),
                selectors,
            });
        }
        let count = nodes.len() + packages.len();
        for slice in packages.0.values() {
            operation
                .reserve::<NativeAcquiredOccurrence>(slice.members.len())
                .and_then(|_| operation.charge(slice.slots))
                .and_then(|_| operation.reserve::<NativeGrantSelector>(slice.slots))
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        }
        operation
            .reserve::<NativeOccurrenceFacts>(count)
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let mut receipts = BTreeMap::<[u8; 32], BTreeMap<u32, NativePackageOccurrenceFacts>>::new();
        let mut occurrence_facts = Vec::with_capacity(count);
        let mut support = BTreeMap::<[u8; 32], BTreeSet<NativeOccurrenceId>>::new();
        let mut linked_home = 0;
        for node in nodes.values() {
            work.add(NativeClosureConstructionNodeVisit, 1);
            crate::host_work::checkpoint()?;
            if let Some(grant) = node.home_grant() {
                linked_home += 1;
                for child in node.children() {
                    if let NativeOccurrenceId::Package { stage_id, .. } = child {
                        if packages.0.contains_key(&stage_id)
                            || !entry.is_some_and(|root| root.binding == grant.binding().binding)
                        {
                            support.entry(stage_id).or_default().insert(child);
                        }
                    }
                }
                artifacts = artifacts.push(grant.artifacts())?;
            }
            if let Some(grant) = node.package_grant() {
                let fact = grant.row();
                if let Some(previous) = receipts
                    .entry(*grant.stage_id())
                    .or_default()
                    .insert(grant.index(), fact.clone())
                {
                    if previous != *fact {
                        return Err(refusal("package occurrence receipt collision"));
                    }
                }
            }
            occurrence_facts.push(node.fact());
        }
        let mut receipts = receipts
            .into_iter()
            .map(|(stage_id, rows)| {
                (
                    stage_id,
                    Arc::new(NativePackageReceiptFacts {
                        stage_id,
                        occurrences: rows.into_values().collect(),
                    }),
                )
            })
            .collect::<BTreeMap<_, _>>();
        // Preserve the canonical sorted v1 record. Each adopted stage is
        // disjoint from the local history and cannot supply any extra roots.
        for (&stage_id, slice) in &packages.0 {
            crate::host_work::checkpoint()?;
            if support.remove(&stage_id).as_ref() != Some(&slice.roots)
                || receipts
                    .insert(stage_id, Arc::clone(&slice.receipt))
                    .is_some()
            {
                return Err(refusal(
                    "inherited package boundary changed during projection",
                ));
            }
            let at = occurrence_facts
                .partition_point(|fact| fact.occurrence < slice.facts[0].occurrence);
            occurrence_facts.splice(at..at, slice.facts.iter().cloned());
            crate::host_work::record_host_work(NativeClosureWholeOwnerReuse, 1);
        }
        let mut occurrences = ClosureMembers {
            local: nodes,
            packages,
        };
        for (stage, roots) in support {
            let prior = candidate(roots.first().expect("selected support boundary"))?
                .inherited
                .as_ref()
                .and_then(|(owner, _)| owner.occurrences.packages.0.get(&stage));
            occurrences.split_support(stage, roots, &receipts[&stage], prior)?;
        }
        let artifacts = artifacts.finish()?;
        let recorded = Arc::new(NativeAcquiredClosureFacts {
            version: 1,
            occurrences: occurrence_facts,
            package_receipts: receipts.into_values().collect(),
        });
        let bytes = encode_record(recorded.as_ref(), operation)?;
        let mut hash = Sha256::new();
        hash.update(b"Tidepool acquired native closure v1\0");
        hash.update(&bytes);
        Ok((
            Arc::new(Self {
                occurrences,
                artifacts,
                recorded,
                record_bytes: bytes.into(),
                identity: hash.finalize().into(),
            }),
            linked_home,
        ))
    }
    pub fn identity(&self) -> &[u8; 32] {
        &self.identity
    }
    pub fn recorded_facts(&self) -> &Arc<NativeAcquiredClosureFacts> {
        &self.recorded
    }
    pub fn record_bytes(&self) -> &Arc<[u8]> {
        &self.record_bytes
    }
    pub fn artifacts(&self) -> &ArtifactView {
        &self.artifacts
    }
    pub fn acquired(self: &Arc<Self>) -> impl ExactSizeIterator<Item = AcquiredNativeCode> + '_ {
        self.recorded
            .occurrences
            .iter()
            .map(|row| AcquiredNativeCode {
                owner: Arc::clone(self),
                occurrence: row.occurrence,
                sources: None,
            })
    }
    /// Keep canonical grant order. A held HOME may already own a whole
    /// package stage, but cannot cover additional target-only grants.
    pub(crate) fn completion_delta<'a>(
        self: &'a Arc<Self>,
        held: impl Fn(&NativeGroupBinding) -> Option<&'a AcquiredNativeCode> + 'a,
    ) -> impl Iterator<Item = AcquiredNativeCode> + 'a {
        let homes = self.occurrences.local.keys().map_while(|id| match id {
            NativeOccurrenceId::Home(binding) => Some(binding),
            _ => None,
        });
        let selected = homes.clone().copied().map(NativeOccurrenceId::Home);
        let fresh = self
            .recorded
            .package_receipts
            .iter()
            .filter(move |receipt| {
                let stage = &receipt.stage_id;
                let Some(slice) = self.occurrences.packages.0.get(stage) else {
                    return true;
                };
                slice.members.len() != receipt.occurrences.len()
                    || !homes.clone().filter_map(&held).any(|grant| {
                        grant
                            .owner
                            .occurrences
                            .packages
                            .0
                            .get(stage)
                            .is_some_and(|prior| Arc::ptr_eq(prior, slice))
                    })
            });
        selected
            .chain(fresh.flat_map(|receipt| {
                receipt
                    .occurrences
                    .iter()
                    .map(move |row| NativeOccurrenceId::Package {
                        stage_id: receipt.stage_id,
                        occurrence: row.occurrence,
                    })
            }))
            .map(|occurrence| AcquiredNativeCode {
                owner: Arc::clone(self),
                occurrence,
                sources: None,
            })
    }
    pub fn home(self: &Arc<Self>, binding: NativeGroupBinding) -> Option<AcquiredNativeCode> {
        self.get(NativeOccurrenceId::Home(binding))
    }
    pub(crate) fn get(
        self: &Arc<Self>,
        occurrence: NativeOccurrenceId,
    ) -> Option<AcquiredNativeCode> {
        self.occurrences
            .get(&occurrence)
            .map(|_| AcquiredNativeCode {
                owner: Arc::clone(self),
                occurrence,
                sources: None,
            })
    }
}
#[derive(Clone, Debug)]
pub struct AcquiredNativeCode {
    owner: Arc<AcquiredNativeClosure>,
    occurrence: NativeOccurrenceId,
    sources: Option<Arc<NativeTargetSources>>,
}
#[derive(Clone, Copy, Debug)]
pub enum NativeCodeGrant<'a> {
    Home {
        binding: NativeGroupBinding,
        product: &'a Arc<PendingCertifiedGroup>,
    },
    Package {
        product: &'a Arc<CertifiedPackageCodeProduct>,
        stage_id: &'a [u8; 32],
        occurrence: u32,
    },
}
#[derive(Clone, Debug)]
pub enum AcquiredNativeImport {
    Code {
        acquired: AcquiredNativeCode,
        value: ValueId,
    },
    Retained {
        requirement: NativeRetainedRequirement,
        binding: ArtifactBinding,
    },
}
impl AcquiredNativeCode {
    pub(crate) fn issued_home_row(
        &self,
    ) -> Option<&Arc<crate::certified_products::IssuedSelectedNativeGroup>> {
        self.node().home_grant().map(|grant| grant.issued_row())
    }
    fn node(&self) -> &NativeAcquiredOccurrence {
        &self.owner.occurrences[&self.occurrence]
    }
    pub fn code(&self) -> &NativeCodeRef {
        self.node().code()
    }
    pub fn occurrence(&self) -> NativeOccurrenceId {
        self.occurrence
    }
    pub fn closure(&self) -> &Arc<AcquiredNativeClosure> {
        &self.owner
    }
    pub fn grant(&self) -> NativeCodeGrant<'_> {
        self.node().grant()
    }

    /// Resolve an authored domain using this occurrence's acquired original.
    /// A shared component alone has no authority to select a caller's domain.
    pub fn home_code_owner(&self) -> Option<&HomeCodeOwner> {
        self.node().home_code_owner()
    }

    pub fn imports(&self) -> impl ExactSizeIterator<Item = AcquiredNativeImport> + '_ {
        self.node().slots().iter().map(|slot| match slot {
            CheckedNativeSlot::Code { occurrence, value } => AcquiredNativeImport::Code {
                acquired: Self {
                    owner: Arc::clone(&self.owner),
                    occurrence: *occurrence,
                    sources: self.sources.clone(),
                },
                value: *value,
            },
            CheckedNativeSlot::Retained {
                requirement,
                binding,
            } => AcquiredNativeImport::Retained {
                requirement: requirement.clone(),
                binding: *binding,
            },
        })
    }
    /// Compare immutable value facts selected by this exact acquired import.
    /// Runtime scope, produced-value receipt and lease checks remain separate.
    pub fn matches_retained_checked_value(
        &self,
        global_index: u32,
        binding: ArtifactBinding,
        row: &crate::checked_cell::CheckedValueArtifact,
    ) -> Result<bool, CompileError> {
        let index = usize::try_from(global_index)
            .map_err(|_| refusal("retained import index is out of range"))?;
        match self.node().slots().get(index) {
            Some(CheckedNativeSlot::Retained {
                binding: selected, ..
            }) if *selected == binding => {}
            _ => return Ok(false),
        }
        let selected = self
            .owner
            .artifacts
            .observed_payload(&binding.artifact)
            .ok_or_else(|| refusal("acquired retained import lost its immutable payload"))?;
        let actual = row.type_product().leaf_entry();
        Ok(selected.as_ref() == actual.as_ref())
    }

    pub(crate) fn reborrow(&self, sources: &Arc<NativeTargetSources>) -> Self {
        Self {
            owner: Arc::clone(&self.owner),
            occurrence: self.occurrence,
            sources: Some(Arc::clone(sources)),
        }
    }
}
/// Operation-local traversal of exact acquired owners. Each owner remains alive
/// while its allocation identity is recorded. Different roots in one owner may
/// contribute disjoint nodes; equal records in different owners are still visited.
#[derive(Default)]
pub(crate) struct AcquiredOccurrenceTraversal {
    owners: BTreeMap<usize, (Arc<AcquiredNativeClosure>, BTreeSet<NativeOccurrenceId>)>,
}

impl AcquiredOccurrenceTraversal {
    /// Preserve depth-first first-observation order across calls. On refusal the
    /// caller discards the operation, including this partially visited state.
    pub(crate) fn visit(
        &mut self,
        root: &AcquiredNativeCode,
        observe: impl FnMut(NativeClosureCandidate) -> Result<(), CompileError>,
    ) -> Result<(), CompileError> {
        self.visit_until(root, None, observe)
    }

    pub(crate) fn visit_until(
        &mut self,
        root: &AcquiredNativeCode,
        mut package: Option<&mut dyn FnMut(AcquiredNativeCode)>,
        mut observe: impl FnMut(NativeClosureCandidate) -> Result<(), CompileError>,
    ) -> Result<(), CompileError> {
        use crate::host_work::{checkpoint, record_host_work, HostWorkCounter as C};
        checkpoint()?;
        record_host_work(C::NativeOccurrenceRootVisit, 1);
        let key = Arc::as_ptr(&root.owner) as usize;
        let (_, reached) = match self.owners.entry(key) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                record_host_work(C::NativeOccurrenceOwnerVisit, 1);
                entry.insert((Arc::clone(&root.owner), BTreeSet::new()))
            }
        };
        let mut pending = vec![root.occurrence];
        while let Some(occurrence) = pending.pop() {
            checkpoint()?;
            if let (Some(defer), NativeOccurrenceId::Package { .. }) = (&mut package, occurrence) {
                defer(AcquiredNativeCode {
                    owner: Arc::clone(&root.owner),
                    occurrence,
                    sources: None,
                });
                continue;
            }
            if !reached.insert(occurrence) {
                record_host_work(C::NativeOccurrenceDuplicateVisit, 1);
                continue;
            }
            if matches!(occurrence, NativeOccurrenceId::Package { .. }) {
                record_host_work(C::NativeClosureInheritedInteriorVisit, 1);
            }
            record_host_work(C::NativeOccurrenceNodeVisit, 1);
            let node = &root.owner.occurrences[&occurrence];
            for child in node.children() {
                record_host_work(C::NativeOccurrenceEdgeVisit, 1);
                pending.push(child);
            }
            observe(NativeClosureCandidate {
                node: Arc::clone(&node.node),
                inherited: Some((Arc::clone(&root.owner), Arc::clone(&node.selectors))),
            })?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub enum LinkedNativeTargetImport {
    Code {
        acquired: AcquiredNativeCode,
        value: ValueId,
    },
    RetainedCapture(LinkedEntryRetainedCapture),
}
/// A private slot belongs only to the target that issued it. It cannot
/// become a HOME acquisition or be selected by a later stage.
#[derive(Debug)]
pub struct PrivateSlotOwner(pub(crate) Arc<crate::artifact_inventory::ArtifactEntry>);
#[derive(Clone, Debug)]
pub enum RetainedSlotOwner {
    Home(AcquiredNativeCode),
    Private(Arc<PrivateSlotOwner>),
}
impl From<AcquiredNativeCode> for RetainedSlotOwner {
    fn from(value: AcquiredNativeCode) -> Self {
        Self::Home(value)
    }
}
impl RetainedSlotOwner {
    pub fn home(&self) -> Option<&AcquiredNativeCode> {
        match self {
            Self::Home(home) => Some(home),
            Self::Private(_) => None,
        }
    }
}

/// Direct target captures retain their actual typed-entry slot association.
#[derive(Clone, Debug)]
pub struct LinkedEntryRetainedOwner {
    pub(crate) owner: RetainedSlotOwner,
    pub(crate) global_index: u32,
    pub(crate) binding: ArtifactBinding,
}
impl LinkedEntryRetainedOwner {
    pub fn owner(&self) -> &RetainedSlotOwner {
        &self.owner
    }
    pub fn global_index(&self) -> u32 {
        self.global_index
    }
    pub fn binding(&self) -> ArtifactBinding {
        self.binding
    }
}
#[derive(Clone, Debug)]
pub struct LinkedEntryRetainedCapture {
    pub(crate) requirement: NativeRetainedRequirement,
    pub(crate) entry_owner: Option<LinkedEntryRetainedOwner>,
}
impl LinkedEntryRetainedCapture {
    pub fn requirement(&self) -> &NativeRetainedRequirement {
        &self.requirement
    }
    pub fn entry_owner(&self) -> Option<&LinkedEntryRetainedOwner> {
        self.entry_owner.as_ref()
    }
}
#[derive(Debug)]
pub struct LinkedNativeTarget {
    pub(crate) prepared: Arc<PreparedProgram>,
    pub(crate) imports: Arc<[LinkedNativeTargetImport]>,
    pub(crate) closure: Arc<AcquiredNativeClosure>,
    pub(crate) sources: Arc<NativeTargetSources>,
    pub(crate) entry_occurrence: Option<NativeOccurrenceId>,
}
impl LinkedNativeTarget {
    pub fn entry_occurrence(&self) -> Option<NativeOccurrenceId> {
        self.entry_occurrence
    }
    /// Every acquired declaration participates in dispatch admission, even
    /// when the group only proves a capture or is already installed.
    pub fn dependency_constructors(
        &self,
    ) -> impl Iterator<Item = &tidepool_repr::execution_schema::ConstructorDecl> {
        self.closure
            .occurrences
            .values()
            .flat_map(|node| node.code().body().definitions().constructors())
    }

    /// The ordered HOME prefix includes proof-only and already-installed
    /// members. Only these acquisitions carry retained slots or HOME sources.
    pub fn acquired_homes(
        &self,
    ) -> impl Iterator<Item = (NativeGroupBinding, AcquiredNativeCode)> + '_ {
        self.closure
            .occurrences
            .iter()
            .map_while(|(occurrence, _)| {
                let NativeOccurrenceId::Home(binding) = *occurrence else {
                    return None;
                };
                Some((
                    binding,
                    AcquiredNativeCode {
                        owner: Arc::clone(&self.closure),
                        occurrence: *occurrence,
                        sources: Some(Arc::clone(&self.sources)),
                    },
                ))
            })
    }
    pub fn get(&self, occurrence: NativeOccurrenceId) -> Option<AcquiredNativeCode> {
        self.closure
            .get(occurrence)
            .map(|code| code.reborrow(&self.sources))
    }
    pub fn verify_slot_owner<'a>(
        &'a self,
        owner: &'a RetainedSlotOwner,
        global_index: u32,
        binding: ArtifactBinding,
        leaf: &'a NativeRetainedRequirement,
    ) -> Result<VerifiedRetainedSlotDemander<'a>, CompileError> {
        match owner {
            RetainedSlotOwner::Home(acquired) => {
                self.verify_retained_slot(acquired, global_index, binding, leaf)
            }
            RetainedSlotOwner::Private(issuer) => {
                let Some(LinkedNativeTargetImport::RetainedCapture(capture)) =
                    self.imports.get(global_index as usize)
                else {
                    return Err(refusal("private retained slot is outside its target"));
                };
                let Some(LinkedEntryRetainedOwner {
                    owner: RetainedSlotOwner::Private(actual),
                    global_index: index,
                    binding: expected,
                }) = capture.entry_owner()
                else {
                    return Err(refusal("retained slot lacks its private entry"));
                };
                if capture.requirement() != leaf
                    || !Arc::ptr_eq(issuer, actual)
                    || *index != global_index
                    || *expected != binding
                {
                    return Err(refusal("private retained slot belongs to another entry"));
                }
                Ok(VerifiedRetainedSlotDemander::CurrentStage(
                    CellStageSlotWitness {
                        target: self,
                        origin: CellStageSlotOrigin::Current,
                        source: CellStageSlotSource::Private(issuer),
                        global_index,
                        binding,
                        leaf,
                    },
                ))
            }
        }
    }

    pub fn verify_retained_slot<'a>(
        &'a self,
        owner: &'a AcquiredNativeCode,
        global_index: u32,
        binding: ArtifactBinding,
        leaf: &'a NativeRetainedRequirement,
    ) -> Result<VerifiedRetainedSlotDemander<'a>, CompileError> {
        if !self.owns_acquired(owner) {
            return Err(refusal(
                "native source receipt belongs to another receiving target",
            ));
        }
        let NativeOccurrenceId::Home(demander) = owner.occurrence() else {
            return Err(refusal(
                "retained native requirement owner is not HOME code",
            ));
        };
        let NativeCodeGrant::Home {
            binding: grant_binding,
            product,
            ..
        } = owner.grant()
        else {
            return Err(refusal("native source receipt is not HOME code"));
        };
        if grant_binding != demander {
            return Err(refusal("native source receipt binding mismatch"));
        }
        let index = usize::try_from(global_index)
            .map_err(|_| refusal("retained import index is out of range"))?;
        match owner.imports().nth(index) {
            Some(AcquiredNativeImport::Retained {
                requirement,
                binding: expected,
            }) if expected == binding && &requirement == leaf => {}
            _ => {
                return Err(refusal(
                    "retained native requirement does not match owner slot",
                ))
            }
        }
        let cell_stage = |group: &'a Arc<PendingCertifiedGroup>, origin| {
            if !group.same_issuance(product) {
                return Err(refusal("native source receipt names another physical row"));
            }
            Ok(CellStageSlotWitness {
                target: self,
                origin,
                source: CellStageSlotSource::Home(owner, demander, group),
                global_index,
                binding,
                leaf,
            })
        };
        match self
            .sources
            .get(&demander)
            .ok_or_else(|| refusal("selected HOME occurrence lacks target source classification"))?
        {
            TargetHomeSource::CurrentStage(group) => {
                cell_stage(group, CellStageSlotOrigin::Current)
                    .map(VerifiedRetainedSlotDemander::CurrentStage)
            }
            TargetHomeSource::PriorProgramStage(group) => {
                cell_stage(group, CellStageSlotOrigin::PriorProgram)
                    .map(VerifiedRetainedSlotDemander::PriorProgramStage)
            }
            TargetHomeSource::HistoricalInput => Ok(VerifiedRetainedSlotDemander::HistoricalInput(
                HistoricalSlotWitness {
                    owner,
                    demander,
                    global_index,
                    binding,
                    leaf,
                },
            )),
        }
    }

    pub(crate) fn owns_acquired(&self, selected: &AcquiredNativeCode) -> bool {
        Arc::ptr_eq(&self.closure, &selected.owner)
            && selected
                .sources
                .as_ref()
                .is_some_and(|sources| Arc::ptr_eq(sources, &self.sources))
    }
    pub fn prepared(&self) -> &Arc<PreparedProgram> {
        &self.prepared
    }
    pub fn entry(&self) -> ValueId {
        self.prepared.entry()
    }
    pub fn imports(&self) -> &[LinkedNativeTargetImport] {
        &self.imports
    }
    pub fn acquired(&self) -> impl ExactSizeIterator<Item = AcquiredNativeCode> + '_ {
        self.closure
            .acquired()
            .map(|code| code.reborrow(&self.sources))
    }
    pub fn closure(&self) -> &Arc<AcquiredNativeClosure> {
        &self.closure
    }
    pub fn artifacts(&self) -> &ArtifactView {
        self.closure.artifacts()
    }
}
fn refusal(detail: &str) -> CompileError {
    CompileError::ExtractFailed(format!("native acquisition: {detail}"))
}

pub(crate) fn resolve_package_export(
    product: &crate::certified_products::CertifiedPackageCodeProduct,
    global: &tidepool_repr::execution_schema::GlobalDecl,
    importer: tidepool_repr::execution_schema::DefinitionsView<'_>,
    interface: &[u8; 32],
) -> Result<tidepool_repr::execution_schema::ValueId, CompileError> {
    let code = product.code();
    if global.identity.unit != code.owner().unit
        || global.identity.module != code.owner().module
        || interface != product.defining_interface().sha256()
    {
        return Err(refusal(
            "selected package defining interface differs from its exact obligation",
        ));
    }
    let value = code
        .exported_values()
        .find_map(|(identity, value)| (identity == &global.identity).then_some(value))
        .ok_or_else(|| refusal("selected package does not export the demanded identity"))?;
    let contract = code
        .definitions()
        .export_contract(value)?
        .ok_or_else(|| refusal("selected package export has no contract"))?;
    let signature = global
        .entry_signature
        .map(|id| {
            importer
                .signatures()
                .get(id.0 as usize)
                .ok_or_else(|| refusal("package slot signature is out of range"))
        })
        .transpose()?;
    if contract.rep != global.rep
        || signature.is_some_and(|required| contract.entry_signature != Some(required))
        || global.required_evaluated && !contract.evaluated
        || global.required_generation.is_some()
    {
        return Err(refusal(
            "selected package export contract differs from the importer",
        ));
    }
    Ok(value)
}
pub(crate) fn resolve_package_import(
    product: &crate::certified_products::CertifiedPackageCodeProduct,
    slot: usize,
    child: &crate::certified_products::CertifiedPackageCodeProduct,
) -> Result<tidepool_repr::execution_schema::ValueId, CompileError> {
    let code = product.code();
    let owner = code.owner();
    let child_owner = child.code().owner();
    let global = code
        .globals()
        .get(slot)
        .ok_or_else(|| refusal("package ordered slot is absent"))?;
    let witness = product
        .import_interface_witnesses()
        .get(slot)
        .ok_or_else(|| refusal("package slot lacks its certified interface"))?;
    if owner.compiler_sha256 != child_owner.compiler_sha256
        || owner.profile_sha256 != child_owner.profile_sha256
        || witness.unit() != global.identity.unit
        || witness.module() != global.identity.module
    {
        return Err(refusal(
            "selected package child differs from its certified compiler/interface contract",
        ));
    }
    resolve_package_export(child, global, code.definitions(), witness.sha256())
}

/// Preserve operational budget refusals through compiler admission classification.
pub(crate) fn linked_code_error(
    error: tidepool_repr::native_code::NativeCodeError,
) -> CompileError {
    match error {
        tidepool_repr::native_code::NativeCodeError::Budget(error) => {
            CompileError::CompilerEvidence(Box::new(error.into()))
        }
        error => refusal(&format!("native linked code rejected: {error}")),
    }
}

fn encode_record(
    recorded: &NativeAcquiredClosureFacts,
    operation: &InventoryOperation,
) -> Result<Vec<u8>, CompileError> {
    struct Writer<'a> {
        operation: &'a InventoryOperation,
        bytes: Vec<u8>,
        budget_error: Option<tidepool_repr::execution_schema::ParseError>,
    }
    impl std::io::Write for Writer<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if let Err(error) = self.operation.charge(bytes.len()) {
                self.budget_error = Some(error);
                return Err(std::io::Error::other(
                    "native acquisition record budget exhausted",
                ));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Writer {
        operation,
        bytes: Vec::new(),
        budget_error: None,
    };
    let result = ciborium::ser::into_writer(recorded, &mut writer);
    if let Some(error) = writer.budget_error {
        return Err(CompileError::CompilerEvidence(Box::new(error.into())));
    }
    result.map_err(|error| refusal(&format!("acquired closure encoding: {error}")))?;
    Ok(writer.bytes)
}

#[cfg(test)]
pub(crate) mod tests;
