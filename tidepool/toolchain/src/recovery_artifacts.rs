//! Materialization of exact compiler artifacts. Disposable request inputs are
//! verified without durability work; recovery manifests use fsynced run-owned
//! closures independently of the regenerable compile cache.

mod fragments;
#[cfg(test)]
pub(crate) use fragments::FragmentFixture;
pub use fragments::FragmentKey;
use fragments::{Batch, Reader};

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tidepool_repr::execution_schema::{CachedHomeOwner, ModuleProductCoverage, ParseError};

/// Compiler requests own disposable inputs; recovery publications must survive
/// a crash. Both modes verify the same immutable bytes and path ownership.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MaterializationMode {
    Scratch,
    Durable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryArtifactRef {
    pub module_interface: RecoveryModuleInterfaceRef,
    pub module_version: [u8; 32],
    pub product_sha256: [u8; 32],
    #[serde(
        serialize_with = "RecoveryFragments::serialize",
        deserialize_with = "RecoveryFragments::deserialize_shared"
    )]
    fragments: Arc<RecoveryFragments>,
    pub product_bytes: u64,
    header_sha256: [u8; 32],
    pub certification_sha256: [u8; 32],
    pub certification_bytes: u64,
    pub package_interfaces: Vec<crate::certified_products::RecoveryPackageInterfaceRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_source: Option<RecoveryExecutionSourceRef>,
}

impl RecoveryArtifactRef {
    pub fn interface(&self) -> &RecoveryJoinRef {
        &self.module_interface.interface
    }
}

/// Placement is independent of the immutable manifest. Each key identifies an
/// exact row while the receipt seals coverage and the order of the groups.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
enum RecoveryFragments {
    Complete(Vec<RecoveryFragment>),
    Selected(Vec<RecoveryFragment>),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryFragment {
    body_sha256: [u8; 32],
    witness_sha256: [u8; 32],
}

fn header_path(digest: &[u8; 32]) -> PathBuf {
    PathBuf::from("artifacts").join(format!("{}.tphead", hex(digest)))
}

impl RecoveryFragments {
    fn deserialize_shared<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<Self>, D::Error> {
        let fragments = Self::deserialize(deserializer)?;
        if matches!(&fragments, Self::Selected(rows) if rows.is_empty()) {
            return Err(serde::de::Error::custom(
                "selected HOME receipt has no fragments",
            ));
        }
        Ok(Arc::new(fragments))
    }

    fn parts(&self) -> (ModuleProductCoverage, &[RecoveryFragment]) {
        match self {
            Self::Complete(rows) => (ModuleProductCoverage::Complete, rows),
            Self::Selected(rows) => (ModuleProductCoverage::Selected, rows),
        }
    }

    fn prepare<'a>(
        batch: &mut Batch<'a>,
        product: &'a CertifiedRecoveryProduct,
        witnesses: Vec<Vec<u8>>,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Self, RecoveryArtifactError> {
        let bodies = validation
            .inventory
            .framing_groups(product.product_bytes())
            .map_err(framing_error)?;
        let digests = product.original_native().fragment_digests();
        if bodies.len() != witnesses.len() || bodies.len() != digests.len() {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        validation
            .inventory
            .reserve::<RecoveryFragment>(bodies.len())
            .map_err(accounting_charge_error)?;
        batch.reserve(bodies.len(), validation)?;
        let mut fragments = Vec::with_capacity(bodies.len());
        for ((body, witness), &body_sha256) in bodies.into_iter().zip(witnesses).zip(digests) {
            crate::host_work::checkpoint()?;
            let fragment = RecoveryFragment {
                body_sha256,
                witness_sha256: validation.digest(&witness),
            };
            batch.add(&fragment, body, witness);
            fragments.push(fragment);
        }
        Ok(if product.original_native().is_complete() {
            Self::Complete(fragments)
        } else {
            Self::Selected(fragments)
        })
    }
}

impl RecoveryArtifactRef {
    pub(crate) fn header_path(&self) -> PathBuf {
        header_path(&self.header_sha256)
    }

    #[cfg(test)]
    pub(crate) fn replace_certificate_fixture(
        &mut self,
        root: &Path,
        mode: MaterializationMode,
        bytes: &[u8],
    ) {
        let parts = crate::certified_products::split_fragment_receipt(
            bytes,
            &PackageInterfaceValidation::default().inventory,
        )
        .unwrap();
        self.certification_sha256 = Sha256::digest(bytes).into();
        self.certification_bytes = bytes.len() as u64;
        self.header_sha256 = Sha256::digest(&parts.header).into();
        fs::write(root.join(self.header_path()), parts.header).unwrap();
        let (RecoveryFragments::Complete(rows) | RecoveryFragments::Selected(rows)) =
            Arc::make_mut(&mut self.fragments);
        assert_eq!(rows.len(), parts.groups.len());
        for (fragment, witness) in rows.iter_mut().zip(parts.groups) {
            fragment.witness_sha256 = Sha256::digest(&witness).into();
            FragmentFixture::new(root, mode, FragmentKey::Witness(fragment.witness_sha256))
                .replace(&witness);
        }
    }

    #[cfg(test)]
    pub(crate) fn fragment_fixtures(&self, root: &Path) -> Vec<[FragmentFixture; 2]> {
        self.fragment_fixtures_in(root, MaterializationMode::Durable)
    }

    #[cfg(test)]
    pub(crate) fn fragment_fixtures_in(
        &self,
        root: &Path,
        mode: MaterializationMode,
    ) -> Vec<[FragmentFixture; 2]> {
        self.fragments
            .parts()
            .1
            .iter()
            .map(|group| {
                [
                    FragmentFixture::new(root, mode, FragmentKey::Body(group.body_sha256)),
                    FragmentFixture::new(root, mode, FragmentKey::Witness(group.witness_sha256)),
                ]
            })
            .collect()
    }

    fn recover_certificate(
        &self,
        fragments: &mut Reader<'_>,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Vec<u8>, RecoveryArtifactError> {
        let header_path = resolve_owned(fragments.root, &self.header_path())?;
        let mut remaining = CERTIFICATION_LIMIT.min(self.certification_bytes);
        let header = read_checked(&header_path, &self.header_sha256, remaining, validation)?;
        remaining -= header.len() as u64;
        let (_, rows) = self.fragments.parts();
        validation
            .inventory
            .reserve::<Vec<u8>>(rows.len())
            .map_err(accounting_charge_error)?;
        let mut groups = Vec::with_capacity(rows.len());
        for fragment in rows {
            let witness = fragments.read(
                FragmentKey::Witness(fragment.witness_sha256),
                remaining,
                validation,
            )?;
            remaining -= witness.len() as u64;
            groups.push(witness);
        }
        let bytes = crate::certified_products::join_fragment_receipt(
            &header,
            &groups,
            &validation.inventory,
        )
        .map_err(|error| {
            recovery_validation_error(
                error,
                RecoveryArtifactError::InvalidCertifiedOwners(header_path.clone()),
            )
        })?;
        if bytes.len() as u64 != self.certification_bytes
            || validation.digest(&bytes) != self.certification_sha256
        {
            return Err(RecoveryArtifactError::CertifiedOwnersDigestMismatch(
                header_path,
            ));
        }
        Ok(bytes)
    }

    fn recover_product(
        &self,
        fragments: &mut Reader<'_>,
        interface: &[u8],
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Vec<u8>, RecoveryArtifactError> {
        let anchor = self.interface();
        let (coverage, rows) = self.fragments.parts();
        let operation = Arc::clone(&validation.inventory);
        let mut frame = operation
            .framing_writer(
                coverage,
                &anchor.unit,
                &anchor.module,
                interface,
                rows.len(),
            )
            .map_err(framing_error)?;
        let mut remaining = self
            .product_bytes
            .min(operation.limits().max_module_bytes as u64);
        for fragment in rows {
            let body = fragments.read(
                FragmentKey::Body(fragment.body_sha256),
                remaining,
                validation,
            )?;
            remaining -= body.len() as u64;
            frame.append(&body).map_err(framing_error)?;
        }
        let bytes = frame.finish().map_err(framing_error)?;
        if bytes.len() as u64 != self.product_bytes
            || validation.digest(&bytes) != self.product_sha256
        {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        Ok(bytes)
    }
}

fn framing_error(error: ParseError) -> RecoveryArtifactError {
    recovery_validation_error(
        crate::certified_products::CertificationError::Product(error),
        RecoveryArtifactError::InvalidReference,
    )
}

/// Captured canonical interface and separately sealed compiler Core companion.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryModuleInterfaceRef {
    pub interface: RecoveryJoinRef,
    pub certificate_path: PathBuf,
    pub certificate_sha256: [u8; 32],
    pub core: Option<RecoveryCoreRef>,
    pub package_interfaces: Vec<crate::certified_products::RecoveryPackageInterfaceRef>,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryCoreRef {
    pub path: PathBuf,
    pub sha256: [u8; 32],
    pub bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryExecutionSourceRef {
    pub bytes: u64,
    pub path: PathBuf,
    pub sha256: [u8; 32],
}

/// A source-less public Join owns only an interface. Its implementation
/// modules remain independent `RecoveryArtifactRef` product pairs.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct RecoveryJoinRef {
    pub interface_bytes: u64,
    pub package_imports_bytes: u64,
    pub toolchain_identity_sha256: [u8; 32],
    pub unit: String,
    pub module: String,
    pub skinny_iface_sha256: [u8; 32],
    pub interface_path: PathBuf,
    pub package_imports_path: PathBuf,
    pub package_imports_sha256: [u8; 32],
}

impl RecoveryJoinRef {
    fn validate_paths(&self) -> Result<(), RecoveryArtifactError> {
        if self.toolchain_identity_sha256 == [0; 32]
            || self.unit.is_empty()
            || self.module.is_empty()
            || self.interface_path != canonical_interface_path(&self.skinny_iface_sha256)
            || self.package_imports_path != package_reference_path(&self.package_imports_sha256)
        {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        Ok(())
    }
}

/// A complete authenticated original. Pending bytes remain in `OriginalDraft`.
#[derive(Clone, Debug)]
pub struct CertifiedRecoveryProduct {
    facts: Arc<OriginalFacts>,
    admission: OriginalAdmission,
    module_interface: crate::certified_products::CertifiedModuleInterface,
}

/// Admission is provenance of this acquired input, not immutable artifact identity.
#[derive(Clone, Debug)]
enum OriginalAdmission {
    Recovered,
    Fresh(crate::certified_products::OriginalSourceAdmission),
}

/// Pending certification is private to the product issuers and cannot be admitted.
#[derive(Clone, Debug)]
pub(crate) struct OriginalDraft {
    bytes: Arc<OriginalBytes>,
    // Synthetic compiler inputs have the same separate acquisition step
    // as real outputs. They never form part of the serialized HOME receipt.
    #[cfg(test)]
    pub(crate) fixture_inputs: std::collections::BTreeMap<
        (String, String),
        crate::certified_products::PackageInterfaceWitness,
    >,
    source_admission: Option<crate::certified_products::OriginalSourceAdmission>,
    module_interface: Option<crate::certified_products::CertifiedModuleInterface>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OriginalBytes {
    owner: CachedHomeOwner,
    interface_bytes: Arc<[u8]>,
    product_bytes: Arc<[u8]>,
    package_imports_bytes: Arc<[u8]>,
    certification_bytes: Arc<[u8]>,
    execution_source: Option<Arc<crate::execution_source::CertifiedExecutionSourceGraph>>,
}

/// An authenticated original is adopted as one owner, including witness anchors.
#[derive(Debug)]
pub(crate) struct OriginalFacts {
    bytes: Arc<OriginalBytes>,
    canonical: Arc<crate::certified_products::CanonicalFacts>,
    native: Arc<crate::certified_products::OriginalNativeWitness>,
}
impl PartialEq for OriginalFacts {
    fn eq(&self, other: &Self) -> bool {
        self.bytes.owner == other.bytes.owner
            && self.bytes.product_bytes == other.bytes.product_bytes
            && self.bytes.certification_bytes == other.bytes.certification_bytes
            && self.bytes.execution_source == other.bytes.execution_source
            && (Arc::ptr_eq(&self.canonical, &other.canonical) || self.canonical == other.canonical)
    }
}
impl Eq for OriginalFacts {}
impl OriginalFacts {
    pub(crate) fn record_metadata_differences(
        &self,
        other: &Self,
        fields: &mut Vec<crate::artifact_inventory::ArtifactMetadataField>,
    ) {
        use crate::artifact_inventory::ArtifactMetadataField as Field;
        for (different, field) in [
            (self.bytes.owner != other.bytes.owner, Field::OriginalOwner),
            (
                self.bytes.product_bytes != other.bytes.product_bytes,
                Field::OriginalProduct,
            ),
            (
                self.bytes.certification_bytes != other.bytes.certification_bytes,
                Field::OriginalCertificate,
            ),
            (
                self.bytes.execution_source != other.bytes.execution_source,
                Field::OriginalExecutionSource,
            ),
        ] {
            if different {
                fields.push(field);
            }
        }
        self.canonical
            .record_metadata_differences(&other.canonical, fields);
    }
}
impl OriginalFacts {
    pub(crate) fn canonical(&self) -> &Arc<crate::certified_products::CanonicalFacts> {
        &self.canonical
    }
    pub(crate) fn native(&self) -> &Arc<crate::certified_products::OriginalNativeWitness> {
        &self.native
    }
    pub(crate) fn adopt_canonical_owner(
        self: &Arc<Self>,
        canonical: Arc<crate::certified_products::CanonicalFacts>,
    ) -> Arc<Self> {
        assert_eq!(
            self.canonical, canonical,
            "interning cannot change canonical facts"
        );
        if Arc::ptr_eq(&self.canonical, &canonical) {
            return Arc::clone(self);
        }
        Arc::new(Self {
            bytes: Arc::clone(&self.bytes),
            canonical,
            native: Arc::clone(&self.native),
        })
    }
}

impl std::ops::Deref for CertifiedRecoveryProduct {
    type Target = OriginalBytes;
    fn deref(&self) -> &OriginalBytes {
        &self.facts.bytes
    }
}
impl std::ops::Deref for OriginalDraft {
    type Target = OriginalBytes;
    fn deref(&self) -> &OriginalBytes {
        &self.bytes
    }
}
impl PartialEq for CertifiedRecoveryProduct {
    fn eq(&self, other: &Self) -> bool {
        self.source_admission()
            .map(|admission| admission.source_sha256())
            == other
                .source_admission()
                .map(|admission| admission.source_sha256())
            && self.same_durable_artifact(other)
    }
}
impl Eq for CertifiedRecoveryProduct {}

impl CertifiedRecoveryProduct {
    /// Immutable identity of the certified original, including the source receipt.
    /// Multiple binding scopes can refer to this same artifact.
    pub fn artifact_id(&self) -> crate::artifact_inventory::ArtifactId {
        self.original_native().descriptor().id
    }

    pub(crate) fn same_durable_artifact(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.facts, &other.facts) || self.facts == other.facts
    }
    pub(crate) fn facts(&self) -> &Arc<OriginalFacts> {
        &self.facts
    }

    /// Intern equal immutable facts while preserving this acquisition's inputs.
    pub(crate) fn adopt_fact_owner(mut self, facts: Arc<OriginalFacts>) -> Self {
        assert_eq!(self.facts, facts, "interning cannot replace original facts");
        self.module_interface = self
            .module_interface
            .with_facts(Arc::clone(&facts.canonical));
        self.facts = facts;
        self
    }

    /// Borrow the immutable proof only. A receiving compilation supplies its own
    /// canonical interface and completed-source observation.
    pub(crate) fn acquire_support_facts(
        facts: &Arc<OriginalFacts>,
        current: &crate::certified_products::CertifiedModuleInterface,
        admission: crate::certified_products::OriginalSourceAdmission,
    ) -> Option<Self> {
        let product = Self::acquire_promoted_support(facts, current)?;
        Self::from_source_admission(product, admission).ok()
    }

    /// A promoted original borrows its current canonical carrier without
    /// claiming that this compilation observed the original source.
    pub(crate) fn acquire_promoted_support(
        facts: &Arc<OriginalFacts>,
        current: &crate::certified_products::CertifiedModuleInterface,
    ) -> Option<Self> {
        if facts.bytes.execution_source.is_some() || facts.canonical() != current.facts() {
            return None;
        }
        Some(Self {
            facts: Arc::clone(facts),
            admission: OriginalAdmission::Recovered,
            module_interface: current.clone().with_facts(Arc::clone(facts.canonical())),
        })
    }

    /// The certifier supplies the actual completed observation for this owner.
    pub(crate) fn from_source_admission(
        mut product: Self,
        admission: crate::certified_products::OriginalSourceAdmission,
    ) -> Result<Self, RecoveryArtifactError> {
        if !admission.matches(&product.owner, &product.module_interface) {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        product.admission = OriginalAdmission::Fresh(admission);
        Ok(product)
    }
    /// Reuse of an acquired input preserves actual admission and transport owners.
    /// Immutable fact equality and derived witness allocation are irrelevant here.
    pub(crate) fn same_admission_and_transport(&self, other: &Self) -> bool {
        let same_admission = match (&self.admission, &other.admission) {
            (OriginalAdmission::Recovered, OriginalAdmission::Recovered) => true,
            (OriginalAdmission::Fresh(left), OriginalAdmission::Fresh(right)) => {
                Arc::ptr_eq(left.evidence(), right.evidence())
            }
            _ => false,
        };
        same_admission
    }

    /// Completed-source admission for this acquisition. Recovery retains canonical
    /// source identity without issuing this witness.
    pub fn source_admission(&self) -> Option<&crate::certified_products::OriginalSourceAdmission> {
        match &self.admission {
            OriginalAdmission::Recovered => None,
            OriginalAdmission::Fresh(admission) => Some(admission),
        }
    }

    /// Check physical custody of this receipt independently of fresh source
    /// admission, lexical visibility and executable group selection.
    pub fn is_retained_by(&self, view: &crate::artifact_inventory::ArtifactView) -> bool {
        use crate::artifact_inventory::ArtifactPayload;
        view.observed_payload(&self.artifact_id())
            .is_some_and(|entry| match &entry.payload {
                ArtifactPayload::Original(product) => self.same_durable_artifact(product),
                _ => false,
            })
    }

    pub fn owner(&self) -> &CachedHomeOwner {
        &self.owner
    }
    pub fn interface_bytes(&self) -> &[u8] {
        &self.interface_bytes
    }
    pub fn product_bytes(&self) -> &[u8] {
        &self.product_bytes
    }
    pub(crate) fn package_imports_bytes(&self) -> &[u8] {
        &self.package_imports_bytes
    }
    pub(crate) fn certification_bytes(&self) -> &[u8] {
        &self.certification_bytes
    }
    pub(crate) fn module_interface(&self) -> &crate::certified_products::CertifiedModuleInterface {
        &self.module_interface
    }
    pub(crate) fn original_native(&self) -> &Arc<crate::certified_products::OriginalNativeWitness> {
        &self.facts.native
    }
    pub(crate) fn original_byte_anchors(&self) -> [&Arc<[u8]>; 4] {
        self.facts.bytes.anchors()
    }
    pub(crate) fn execution_source(
        &self,
    ) -> Option<&Arc<crate::execution_source::CertifiedExecutionSourceGraph>> {
        self.execution_source.as_ref()
    }
}

impl OriginalBytes {
    pub(crate) fn owner(&self) -> &CachedHomeOwner {
        &self.owner
    }
    fn anchors(&self) -> [&Arc<[u8]>; 4] {
        [
            &self.interface_bytes,
            &self.product_bytes,
            &self.package_imports_bytes,
            &self.certification_bytes,
        ]
    }
}

impl OriginalDraft {
    #[cfg(test)]
    pub(crate) fn from_certification(
        owner: CachedHomeOwner,
        interface_bytes: Vec<u8>,
        product_bytes: Vec<u8>,
        package_imports_bytes: Vec<u8>,
        certification_bytes: Vec<u8>,
    ) -> Self {
        Self {
            #[cfg(test)]
            fixture_inputs: Default::default(),
            bytes: Arc::new(OriginalBytes {
                owner,
                interface_bytes: interface_bytes.into(),
                product_bytes: product_bytes.into(),
                package_imports_bytes: package_imports_bytes.into(),
                certification_bytes: certification_bytes.into(),
                execution_source: None,
            }),
            source_admission: None,
            module_interface: None,
        }
    }
    pub(crate) fn from_finalized_certification(
        owner: CachedHomeOwner,
        product_bytes: Vec<u8>,
        certification_bytes: Vec<u8>,
        binding: crate::certified_products::ValidatedModuleBinding,
    ) -> Self {
        let interface = binding.into_interface();
        Self {
            #[cfg(test)]
            fixture_inputs: Default::default(),
            bytes: Arc::new(OriginalBytes {
                owner,
                interface_bytes: interface.interface_anchor(),
                product_bytes: product_bytes.into(),
                package_imports_bytes: interface.package_imports_anchor(),
                certification_bytes: certification_bytes.into(),
                execution_source: None,
            }),
            source_admission: None,
            module_interface: Some(interface),
        }
    }
    pub(crate) fn owner(&self) -> &CachedHomeOwner {
        &self.owner
    }
    pub(crate) fn source_admission(
        &self,
    ) -> Option<&crate::certified_products::OriginalSourceAdmission> {
        self.source_admission.as_ref()
    }
    pub(crate) fn interface_bytes(&self) -> &[u8] {
        &self.interface_bytes
    }
    pub(crate) fn product_bytes(&self) -> &[u8] {
        &self.product_bytes
    }
    pub(crate) fn package_imports_bytes(&self) -> &[u8] {
        &self.package_imports_bytes
    }
    pub(crate) fn certification_bytes(&self) -> &[u8] {
        &self.certification_bytes
    }
    pub(crate) fn module_interface(
        &self,
    ) -> Option<&crate::certified_products::CertifiedModuleInterface> {
        self.module_interface.as_ref()
    }
    pub(crate) fn original_byte_anchors(&self) -> [&Arc<[u8]>; 4] {
        self.bytes.anchors()
    }
    pub(crate) fn execution_source(
        &self,
    ) -> Option<&Arc<crate::execution_source::CertifiedExecutionSourceGraph>> {
        self.execution_source.as_ref()
    }
    pub(crate) fn with_source_admission(
        mut self,
        admission: crate::certified_products::OriginalSourceAdmission,
    ) -> Result<Self, RecoveryArtifactError> {
        let canonical = self
            .module_interface
            .as_ref()
            .ok_or(RecoveryArtifactError::InvalidReference)?;
        if !admission.matches(&self.owner, canonical) {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        self.source_admission = Some(admission);
        Ok(self)
    }
    pub(crate) fn with_module_interface(
        self,
        interface: crate::certified_products::CertifiedModuleInterface,
    ) -> Result<Self, RecoveryArtifactError> {
        self.with_module_interface_with_validation(
            interface,
            &mut PackageInterfaceValidation::default(),
        )
    }
    pub(crate) fn with_module_interface_with_validation(
        mut self,
        interface: crate::certified_products::CertifiedModuleInterface,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Self, RecoveryArtifactError> {
        crate::certified_products::validate_original_source_admission(
            self.source_admission(),
            self.owner(),
            &interface,
        )
        .map_err(|error| {
            recovery_validation_error(error, RecoveryArtifactError::InvalidReference)
        })?;
        crate::certified_products::validate_canonical_native_bytes_with_operation(
            self.owner(),
            self.certification_bytes(),
            self.interface_bytes(),
            self.package_imports_bytes(),
            None,
            &interface,
            &validation.inventory,
        )
        .map_err(|error| {
            recovery_validation_error(error, RecoveryArtifactError::InvalidReference)
        })?;
        let bytes = Arc::make_mut(&mut self.bytes);
        bytes.interface_bytes = interface.interface_anchor();
        bytes.package_imports_bytes = interface.package_imports_anchor();
        self.module_interface = Some(interface);
        Ok(self)
    }
    pub(crate) fn with_execution_source(
        mut self,
        graph: Arc<crate::execution_source::CertifiedExecutionSourceGraph>,
    ) -> Result<Self, RecoveryArtifactError> {
        if !graph.eligible_source_replay_root(&self.owner) {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        // The original cannot be admitted until finish checks the exact graph
        // digest against its authenticated receipt and byte anchors.
        Arc::make_mut(&mut self.bytes).execution_source = Some(graph);
        Ok(self)
    }
    pub(crate) fn finish(
        self,
        native: Arc<crate::certified_products::OriginalNativeWitness>,
    ) -> Result<CertifiedRecoveryProduct, RecoveryArtifactError> {
        if !native.matches_original_bytes(&self.owner, self.bytes.anchors())
            || native.execution_source_digest()
                != self.execution_source().map(|graph| graph.digest())
        {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        let module_interface = self
            .module_interface
            .ok_or(RecoveryArtifactError::InvalidReference)?;
        let facts = Arc::new(OriginalFacts {
            bytes: self.bytes,
            canonical: Arc::clone(module_interface.facts()),
            native,
        });
        Ok(CertifiedRecoveryProduct {
            facts,
            admission: match self.source_admission {
                Some(admission) => OriginalAdmission::Fresh(admission),
                None => OriginalAdmission::Recovered,
            },
            module_interface,
        })
    }
}

/// A source-less interface sealed by declaration certification or verified
/// recovery admission. Only the toolchain's owning workflows construct it.
#[derive(Clone, Debug)]
pub struct CertifiedJoinedInterface {
    facts: Arc<JoinedInterfaceBytes>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JoinedInterfaceBytes {
    toolchain_identity_sha256: [u8; 32],
    unit: String,
    module: String,
    interface_bytes: Arc<[u8]>,
    package_imports_bytes: Arc<[u8]>,
    lexical_descriptor: crate::artifact_inventory::ArtifactDescriptor,
    value_descriptor: crate::artifact_inventory::ArtifactDescriptor,
}

impl PartialEq for CertifiedJoinedInterface {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.facts, &other.facts) || self.facts == other.facts
    }
}
impl Eq for CertifiedJoinedInterface {}
impl std::ops::Deref for CertifiedJoinedInterface {
    type Target = JoinedInterfaceBytes;
    fn deref(&self) -> &JoinedInterfaceBytes {
        &self.facts
    }
}
impl CertifiedJoinedInterface {
    pub(crate) fn compiler_type_transport(
        &self,
        max_bytes: u64,
    ) -> Result<
        Vec<(
            crate::declaration_context::original_inputs::OriginalInputKind,
            crate::owned_input_arena::OwnedInputPayload,
        )>,
        crate::owned_input_arena::ArenaError,
    > {
        use crate::declaration_context::original_inputs::OriginalInputKind as K;
        let parts = vec![
            (
                K::Interface,
                self.interface_bytes.clone(),
                self.lexical_descriptor.interface_sha256,
            ),
            (
                K::Packages,
                self.package_imports_bytes.clone(),
                self.lexical_descriptor.package_imports_sha256,
            ),
        ];
        let length = parts
            .iter()
            .try_fold(0u64, |n, (_, bytes, _)| n.checked_add(bytes.len() as u64))
            .ok_or(crate::owned_input_arena::ArenaError::RangeOverflow)?;
        if length > max_bytes {
            return Err(crate::owned_input_arena::ArenaError::RangeOutsideArena);
        }
        parts
            .into_iter()
            .map(|(kind, bytes, seal)| {
                crate::owned_input_arena::OwnedInputPayload::from_verified_bytes(bytes, seal)
                    .map(|payload| (kind, payload))
            })
            .collect()
    }

    pub(crate) fn from_certification(
        producer: [u8; 32],
        unit: String,
        module: String,
        interface_bytes: Vec<u8>,
        package_imports_bytes: Vec<u8>,
    ) -> Result<Self, RecoveryArtifactError> {
        Self::from_certification_with_validation(
            producer,
            unit,
            module,
            interface_bytes.into(),
            package_imports_bytes.into(),
            &mut PackageInterfaceValidation::default(),
        )
    }

    pub(crate) fn from_certification_with_validation(
        producer: [u8; 32],
        unit: String,
        module: String,
        interface_bytes: Arc<[u8]>,
        package_imports_bytes: Arc<[u8]>,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Self, RecoveryArtifactError> {
        if producer == [0; 32] || unit.is_empty() || module.is_empty() {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        let digest: [u8; 32] = Sha256::digest(&interface_bytes).into();
        validate_package_imports_with_validation(
            &package_imports_bytes,
            &unit,
            &module,
            &digest,
            Path::new("owned-join.hi.packages"),
            validation,
        )?;
        let package_digest = Sha256::digest(&package_imports_bytes).into();
        let make_descriptor = |kind| {
            crate::artifact_inventory::joined_descriptor(
                kind,
                crate::declaration_join::ExactModuleIdentity {
                    unit: unit.clone(),
                    module: module.clone(),
                },
                producer,
                digest,
                package_digest,
            )
        };
        let lexical_descriptor =
            make_descriptor(crate::artifact_inventory::ArtifactKind::LexicalJoin);
        let value_descriptor =
            make_descriptor(crate::artifact_inventory::ArtifactKind::ValueInterface);
        Ok(Self {
            facts: Arc::new(JoinedInterfaceBytes {
                toolchain_identity_sha256: producer,
                unit,
                module,
                interface_bytes,
                package_imports_bytes,
                lexical_descriptor,
                value_descriptor,
            }),
        })
    }
    pub(crate) fn descriptor(
        &self,
        role: crate::artifact_inventory::JoinedInterfaceRole,
    ) -> &crate::artifact_inventory::ArtifactDescriptor {
        match role {
            crate::artifact_inventory::JoinedInterfaceRole::LexicalJoin => &self.lexical_descriptor,
            crate::artifact_inventory::JoinedInterfaceRole::ValueInterface => {
                &self.value_descriptor
            }
        }
    }
    pub fn unit(&self) -> &str {
        &self.unit
    }
    pub fn module(&self) -> &str {
        &self.module
    }
    pub fn interface_bytes(&self) -> &[u8] {
        &self.interface_bytes
    }
    pub fn package_imports_bytes(&self) -> &[u8] {
        &self.package_imports_bytes
    }
    pub fn toolchain_identity_sha256(&self) -> [u8; 32] {
        self.toolchain_identity_sha256
    }
    /// Immutable payload identity for the lexical join role. A value interface
    /// has its own role identity through `CertifiedValueInterface::artifact_id`.
    pub fn artifact_id(&self) -> crate::artifact_inventory::ArtifactId {
        self.lexical_descriptor.id
    }
    pub fn materialize(&self, root: &Path) -> Result<RecoveryJoinRef, RecoveryArtifactError> {
        self.materialize_with_work(root, &mut RecoveryArtifactWork::default())
    }

    pub(crate) fn materialize_with_work(
        &self,
        root: &Path,
        work: &mut RecoveryArtifactWork,
    ) -> Result<RecoveryJoinRef, RecoveryArtifactError> {
        with_artifact_work(work, |validation| {
            self.materialize_with_validation(root, validation, MaterializationMode::Durable)
        })
    }

    pub(crate) fn materialize_with_validation(
        &self,
        root: &Path,
        validation: &mut PackageInterfaceValidation,
        mode: MaterializationMode,
    ) -> Result<RecoveryJoinRef, RecoveryArtifactError> {
        materialize_owned_join(
            root,
            self.toolchain_identity_sha256,
            &self.unit,
            &self.module,
            &self.interface_bytes,
            &self.package_imports_bytes,
            validation,
            mode,
        )
    }
}

/// Retained typechecking evidence for an original Val module. This does not
/// authorize any native import; execution still requires a completed lease.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CertifiedValueInterface {
    interface: CertifiedJoinedInterface,
    requirements: Vec<crate::declaration_join::ExactModuleIdentity>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RecoveryValueInterfaceRef {
    pub artifact_id: crate::artifact_inventory::ArtifactId,
    pub interface: RecoveryJoinRef,
    pub requirements: Vec<crate::declaration_join::ExactModuleIdentity>,
}

impl CertifiedValueInterface {
    /// Checked-cell and host-interface issuers call this after admitting the
    /// compiler's same-transaction output and original canonical Val identity.
    pub(crate) fn from_checked_compilation(
        producer: [u8; 32],
        owner: crate::declaration_join::ExactModuleIdentity,
        interface_bytes: Vec<u8>,
        package_imports_bytes: Vec<u8>,
        mut requirements: Vec<crate::declaration_join::ExactModuleIdentity>,
    ) -> Result<Self, RecoveryArtifactError> {
        requirements.sort();
        requirements.dedup();
        Ok(Self {
            interface: CertifiedJoinedInterface::from_certification(
                producer,
                owner.unit,
                owner.module,
                interface_bytes,
                package_imports_bytes,
            )?,
            requirements,
        })
    }
    pub(crate) fn from_admitted_interface(
        interface: CertifiedJoinedInterface,
        requirements: Vec<crate::declaration_join::ExactModuleIdentity>,
    ) -> Self {
        Self {
            interface,
            requirements,
        }
    }
    pub fn interface(&self) -> &CertifiedJoinedInterface {
        &self.interface
    }
    pub(crate) fn interface_bytes_owned(&self) -> Arc<[u8]> {
        self.interface.interface_bytes.clone()
    }
    pub fn requirements(&self) -> &[crate::declaration_join::ExactModuleIdentity] {
        &self.requirements
    }
    pub fn artifact_id(&self) -> crate::artifact_inventory::ArtifactId {
        self.interface.value_descriptor.id
    }
    pub fn materialize(
        &self,
        root: &Path,
    ) -> Result<RecoveryValueInterfaceRef, RecoveryArtifactError> {
        self.materialize_with_work(root, &mut RecoveryArtifactWork::default())
    }

    pub(crate) fn materialize_with_work(
        &self,
        root: &Path,
        work: &mut RecoveryArtifactWork,
    ) -> Result<RecoveryValueInterfaceRef, RecoveryArtifactError> {
        with_artifact_work(work, |validation| {
            self.materialize_with_validation(root, validation, MaterializationMode::Durable)
        })
    }

    pub(crate) fn materialize_with_validation(
        &self,
        root: &Path,
        validation: &mut PackageInterfaceValidation,
        mode: MaterializationMode,
    ) -> Result<RecoveryValueInterfaceRef, RecoveryArtifactError> {
        Ok(RecoveryValueInterfaceRef {
            artifact_id: self.artifact_id(),
            interface: self
                .interface
                .materialize_with_validation(root, validation, mode)?,
            requirements: self.requirements.clone(),
        })
    }
}

/// Physical acquisition retains one immutable record. Admission-bearing bytes
/// and their reference cannot be replaced independently of the decoded proof.
#[derive(Debug)]
pub struct VerifiedRecoveryArtifact {
    reference: RecoveryArtifactRef,
    interface_path: PathBuf,
    package_imports_path: PathBuf,
    certification: crate::certified_products::VerifiedHomeCertification,
    product_bytes: Vec<u8>,
    module_interface: crate::certified_products::CertifiedModuleInterface,
    execution_source: Option<Arc<crate::execution_source::CertifiedExecutionSourceGraph>>,
}

impl VerifiedRecoveryArtifact {
    pub(crate) fn module_interface(&self) -> &crate::certified_products::CertifiedModuleInterface {
        &self.module_interface
    }
    pub(crate) fn package_interfaces(&self) -> &crate::certified_products::PackageInterfaceCustody {
        self.certification.package_interfaces()
    }
    pub fn interface_path(&self) -> &Path {
        &self.interface_path
    }

    pub fn package_imports_path(&self) -> &Path {
        &self.package_imports_path
    }

    pub fn reference(&self) -> &RecoveryArtifactRef {
        &self.reference
    }

    pub fn interface_bytes(&self) -> &[u8] {
        self.module_interface.interface_bytes()
    }

    pub fn package_imports_bytes(&self) -> &[u8] {
        self.module_interface.package_imports_bytes()
    }

    pub fn product_bytes(&self) -> &[u8] {
        &self.product_bytes
    }

    pub fn certification_bytes(&self) -> &[u8] {
        self.certification.bytes()
    }

    pub(crate) fn execution_source(
        &self,
    ) -> Option<&Arc<crate::execution_source::CertifiedExecutionSourceGraph>> {
        self.execution_source.as_ref()
    }

    pub fn certification(&self) -> &crate::certified_products::VerifiedHomeCertification {
        &self.certification
    }

    pub(crate) fn into_original(
        self,
    ) -> Result<
        (
            OriginalDraft,
            crate::certified_products::HomeCertification,
            crate::certified_products::PackageInterfaceCustody,
        ),
        crate::certified_products::CertificationError,
    > {
        let owner = self.certification.owner().clone();
        let binding = self.certification.bind_module(
            &self.module_interface,
            self.interface_bytes(),
            self.package_imports_bytes(),
        )?;
        if let Some(graph) = &self.execution_source {
            if !graph.eligible_source_replay_root(&owner)
                || self.certification.execution_source_digest() != Some(graph.digest())
            {
                return Err(crate::certified_products::CertificationError::Mismatch(
                    "execution source owner",
                ));
            }
        }
        let (certificate_bytes, witness, custody) = self.certification.into_parts();
        let mut product = OriginalDraft::from_finalized_certification(
            owner,
            self.product_bytes,
            certificate_bytes,
            binding,
        );
        if let Some(graph) = self.execution_source {
            Arc::make_mut(&mut product.bytes).execution_source = Some(graph);
        }
        Ok((product, witness, custody))
    }
}

#[derive(Debug)]
pub struct VerifiedRecoveryJoin {
    pub reference: RecoveryJoinRef,
    pub interface_path: PathBuf,
    pub package_imports_path: PathBuf,
    pub interface_bytes: Vec<u8>,
    pub package_imports_bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RecoveryAdmissionFailure {
    #[error("{0}")]
    Decode(#[source] tidepool_repr::execution_schema::ParseError),
    #[error("{format:?} size {actual} exceeds {limit} bytes")]
    CertificateSize {
        format: crate::certified_products::CertificationFormat,
        actual: usize,
        limit: usize,
    },
    #[error("evidence {} size {actual} exceeds {limit} bytes", path.display())]
    EvidenceSize {
        path: PathBuf,
        actual: u64,
        limit: u64,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum RecoveryArtifactError {
    #[error("World program cursor refused: {0}")]
    WorldProgramCursor(#[source] crate::declaration_context::WorldProgramCursorFailure),
    #[error("selected original {artifact:?} is outside retained custody")]
    MissingRetainedCustody {
        artifact: crate::artifact_inventory::ArtifactId,
    },
    #[error("input native decision for {owner:?} refused: {reason:?}")]
    InputDecision {
        owner: crate::declaration_join::ExactModuleIdentity,
        reason: crate::certified_products::InputDecisionRefusal,
    },
    #[error("completed source evidence for {} failed: {failure:?}", input.display())]
    CompletedSourceEvidence {
        input: PathBuf,
        failure: Box<crate::cache::DependencyEvidenceFailure>,
    },
    #[error("inventory accounting: {0}")]
    InventoryAccounting(RecoveryAdmissionFailure),
    #[error("invalid recovery artifact reference")]
    InvalidReference,
    #[error("execution source producer differs for {unit}:{module}")]
    ExecutionSourceProducerMismatch {
        unit: String,
        module: String,
        expected: [u8; 32],
        actual: [u8; 32],
    },
    #[error("missing HOME fragment {0:?}")]
    FragmentUnavailable(FragmentKey),
    #[error("HOME fragment does not match its manifest: {0:?}")]
    FragmentMismatch(FragmentKey),
    #[error("recovery artifact unavailable: {0}")]
    Unavailable(PathBuf),
    #[error("recovery artifact checksum mismatch: {0}")]
    DigestMismatch(PathBuf),
    #[error("invalid package import witness: {0}")]
    InvalidPackageImports(PathBuf),
    #[error("package import witness {} has version {found}; expected 2", path.display())]
    UnsupportedPackageImportsVersion { path: PathBuf, found: String },
    #[error("home certification unavailable: {0}")]
    CertifiedOwnersUnavailable(PathBuf),
    #[error("home certification checksum mismatch: {0}")]
    CertifiedOwnersDigestMismatch(PathBuf),
    #[error("invalid home certification: {0}")]
    InvalidCertifiedOwners(PathBuf),
    #[error("recovery artifact unreadable at {path}: {error}")]
    Unreadable {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("invalid captured artifact payload: {0}")]
    InvalidCapturedPayload(PathBuf),
    #[error("invalid finalized module certificate: {0}")]
    InvalidModuleCertificate(PathBuf),
    #[error("recovery artifact I/O: {0}")]
    Io(#[from] io::Error),
}

fn accounting_charge_error(
    cause: tidepool_repr::execution_schema::ParseError,
) -> RecoveryArtifactError {
    RecoveryArtifactError::InventoryAccounting(RecoveryAdmissionFailure::Decode(cause))
}

// Limits describe this admission's resources, not damage to immutable bytes.
// All semantic/canonical failures retain the caller's precise artifact path.
fn recovery_validation_error(
    error: crate::certified_products::CertificationError,
    invalid: RecoveryArtifactError,
) -> RecoveryArtifactError {
    use crate::certified_products::CertificationError;
    use tidepool_repr::execution_schema::ParseError;
    match error {
        CertificationError::WorldProgramCursor(cause) => {
            RecoveryArtifactError::WorldProgramCursor(cause)
        }
        CertificationError::Interrupted(error) => RecoveryArtifactError::Io(error),
        CertificationError::MissingRetainedCustody { artifact } => {
            RecoveryArtifactError::MissingRetainedCustody { artifact }
        }
        CertificationError::InputDecision { owner, reason } => {
            RecoveryArtifactError::InputDecision { owner, reason }
        }
        CertificationError::CompletedSourceEvidence { input, failure } => {
            RecoveryArtifactError::CompletedSourceEvidence { input, failure }
        }
        CertificationError::Product(cause) => match cause {
            cause @ (ParseError::ByteLimit { .. }
            | ParseError::InventoryByteLimit { .. }
            | ParseError::ModuleByteLimit { .. }
            | ParseError::LimitExceeded(_)) => accounting_charge_error(cause),
            ParseError::Truncated
            | ParseError::TrailingBytes
            | ParseError::InvalidTag(_)
            | ParseError::UnsupportedVersion(_)
            | ParseError::UnsupportedTarget(_)
            | ParseError::InvalidReference(_)
            | ParseError::InvalidScope(_)
            | ParseError::InvalidSignature(_)
            | ParseError::InvalidLayout(_)
            | ParseError::DuplicateDefinition(_)
            | ParseError::Malformed(_) => invalid,
        },
        CertificationError::SizeLimit {
            format,
            actual,
            limit,
        } => {
            RecoveryArtifactError::InventoryAccounting(RecoveryAdmissionFailure::CertificateSize {
                format,
                actual,
                limit,
            })
        }
        CertificationError::CapturedModulePayload(error) => error,
        CertificationError::EvidenceRead {
            path,
            failure: crate::certified_products::EvidenceReadFailure::SizeLimit { actual, limit },
        } => RecoveryArtifactError::InventoryAccounting(RecoveryAdmissionFailure::EvidenceSize {
            path,
            actual,
            limit,
        }),
        CertificationError::EvidenceRead { .. }
        | CertificationError::UnsupportedVersion { .. }
        | CertificationError::Receipt(_)
        | CertificationError::Mismatch(_)
        | CertificationError::ContextRootMismatch
        | CertificationError::SourceOutsideCompilerSelection { .. }
        | CertificationError::RetainedCoreReplacesNativeOwner { .. }
        | CertificationError::DuplicateSourceBinder(_)
        | CertificationError::OriginalGroupConflict(_)
        | CertificationError::OriginalSelectionConflict(_)
        | CertificationError::OriginalMembership(_)
        | CertificationError::OriginalAvailability(_)
        | CertificationError::OriginalClosure(_)
        | CertificationError::FinalizedInterfaceRequirement { .. }
        | CertificationError::OriginalInterfaceClosure { .. }
        | CertificationError::ForeignLaunchRow { .. }
        | CertificationError::ChangedNativePermissionRequiresIssuance { .. }
        | CertificationError::StaleEvidence
        | CertificationError::CandidateEvidence { .. }
        | CertificationError::ExecutionSource(_) => invalid,
    }
}

fn hex(digest: &[u8; 32]) -> String {
    use std::fmt::Write;
    digest.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub(crate) const PACKAGE_IMPORTS_LIMIT: u64 = 4 * 1024 * 1024;
const PACKAGE_IMPORT_ROOT_LIMIT: usize = 16_384;
pub(crate) const PACKAGE_INTERFACE_LIMIT: u64 = 32 * 1024 * 1024;
pub(crate) const CERTIFICATION_LIMIT: u64 = 32 * 1024 * 1024;

// Captures belong to one validation stage, never to a later filesystem check.
// Limit retained bytes without rejecting an otherwise valid large closure:
// interfaces and execution graphs beyond the budget are read and verified again.
const PACKAGE_VALIDATION_RETAIN_LIMIT: usize = 64 * 1024 * 1024;

/// Payload work at the recovery materialization/verification boundary.
/// This excludes descriptor-ID hashing and unrelated compiler input work.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RecoveryArtifactWork {
    pub hash_bytes: u64,
    pub read_bytes: u64,
    pub written_bytes: u64,
    /// Package witnesses and execution graphs submitted to tracked decoders.
    pub decoded_bytes: u64,
}

pub(crate) fn with_artifact_work<T, E>(
    work: &mut RecoveryArtifactWork,
    operation: impl FnOnce(&mut PackageInterfaceValidation) -> Result<T, E>,
) -> Result<T, E> {
    let mut validation = PackageInterfaceValidation::default();
    let result = operation(&mut validation);
    work.hash_bytes += validation.hash_bytes;
    work.read_bytes += validation.read_bytes;
    work.written_bytes += validation.written_bytes;
    work.decoded_bytes += validation.decoded_bytes;
    result
}

/// Share bounded package captures across one filesystem validation operation.
/// A later operation starts fresh and rechecks the files.
pub fn with_recovery_artifact_verification<T, E>(
    root: &Path,
    work: &mut RecoveryArtifactWork,
    operation: impl FnOnce(&mut RecoveryArtifactVerification<'_>) -> Result<T, E>,
) -> Result<T, E> {
    with_artifact_work(work, |validation| {
        operation(&mut RecoveryArtifactVerification { root, validation })
    })
}

/// Retained physical inputs of successful verification. Reuse observes their
/// bytes afresh and never carries a filesystem validation memo between checks.
#[derive(Clone, Debug)]
pub struct RetainedRecoveryArtifactObservations {
    root: PathBuf,
    observed: Arc<ObservedInputs>,
}

#[derive(Debug, Default)]
struct ObservedInputs {
    files: BTreeMap<PathBuf, RecoveryFileObservation>,
    fragments: BTreeMap<FragmentKey, u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RecoveryFileObservation {
    sha256: [u8; 32],
    bytes: u64,
    owned: bool,
}

pub fn capture_recovery_artifact_observations<T, E>(
    root: &Path,
    work: &mut RecoveryArtifactWork,
    operation: impl FnOnce(&mut RecoveryArtifactVerification<'_>) -> Result<T, E>,
) -> Result<(T, RetainedRecoveryArtifactObservations), E> {
    with_artifact_work(work, |validation| {
        validation.observed = Some(ObservedInputs::default());
        let value = operation(&mut RecoveryArtifactVerification { root, validation })?;
        Ok((
            value,
            RetainedRecoveryArtifactObservations {
                root: root.to_path_buf(),
                observed: Arc::new(
                    validation
                        .observed
                        .take()
                        .expect("observation capture enabled"),
                ),
            },
        ))
    })
}

impl RetainedRecoveryArtifactObservations {
    #[cfg(test)]
    pub(crate) fn entry_owned_paths(&self) -> std::collections::BTreeSet<PathBuf> {
        self.observed
            .files
            .iter()
            .filter(|(_, file)| file.owned)
            .filter_map(|(path, _)| path.strip_prefix(&self.root).ok().map(Path::to_owned))
            .collect()
    }

    pub(crate) fn verify_entry_inventory(
        &self,
        root: &Path,
        inventory: &BTreeMap<PathBuf, String>,
    ) -> Result<(), RecoveryArtifactError> {
        if fs::canonicalize(root)? != self.root {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        // Raw compiler output is a file inventory. A recovery database row
        // cannot stand in for a physical entry in that inventory.
        if !self.observed.fragments.is_empty() {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        for (path, observed) in self.observed.files.iter() {
            // Physical membership and semantic witness role are independent:
            // an external package witness may still live inside this container.
            let canonical;
            let relative = match path.strip_prefix(&self.root) {
                // A lexically owned name must itself remain confined. Do not
                // turn an escaping symlink into an external dependency.
                Ok(relative) => relative,
                Err(_) if observed.owned => return Err(RecoveryArtifactError::InvalidReference),
                Err(_) => {
                    canonical = fs::canonicalize(path)?;
                    match canonical.strip_prefix(&self.root) {
                        Ok(relative) => relative,
                        Err(_) => continue,
                    }
                }
            };
            resolve_owned(root, relative)?;
            if inventory.get(relative) != Some(&hex(&observed.sha256)) {
                return Err(RecoveryArtifactError::DigestMismatch(path.clone()));
            }
        }
        Ok(())
    }

    /// Recheck owned path confinement and every file, including external
    /// package interfaces, without decoding their unchanged certificates.
    pub fn observe(
        &self,
        root: &Path,
        work: &mut RecoveryArtifactWork,
    ) -> Result<(), RecoveryArtifactError> {
        if fs::canonicalize(root)? != self.root {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        let mut fragments = Reader::new(root, MaterializationMode::Durable);
        for (&key, &bytes) in &self.observed.fragments {
            fragments.observe(key, bytes, work)?;
        }
        fragments.finish()?;
        for (path, expected) in self.observed.files.iter() {
            crate::host_work::checkpoint()?;
            let path = if expected.owned {
                let relative = path
                    .strip_prefix(&self.root)
                    .map_err(|_| RecoveryArtifactError::InvalidReference)?;
                resolve_owned(root, relative)?
            } else {
                path.clone()
            };
            let file = File::open(&path).map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    RecoveryArtifactError::Unavailable(path.clone())
                } else {
                    RecoveryArtifactError::Unreadable {
                        path: path.clone(),
                        error,
                    }
                }
            })?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || metadata.len() != expected.bytes {
                return Err(RecoveryArtifactError::DigestMismatch(path));
            }
            let mut reader = file.take(expected.bytes + 1);
            let mut hash = Sha256::new();
            let mut observed = 0u64;
            let mut buffer = [0u8; 64 * 1024];
            loop {
                crate::host_work::checkpoint()?;
                let count = reader.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                hash.update(&buffer[..count]);
                observed += count as u64;
                work.read_bytes += count as u64;
                work.hash_bytes += count as u64;
            }
            let digest: [u8; 32] = hash.finalize().into();
            if observed != expected.bytes || digest != expected.sha256 {
                return Err(RecoveryArtifactError::DigestMismatch(path));
            }
        }
        Ok(())
    }
}

/// Available only inside one `with_recovery_artifact_verification` operation.
pub struct RecoveryArtifactVerification<'a> {
    root: &'a Path,
    validation: &'a mut PackageInterfaceValidation,
}

impl RecoveryArtifactVerification<'_> {
    pub fn verify_home(
        &mut self,
        reference: &RecoveryArtifactRef,
    ) -> Result<VerifiedRecoveryArtifact, RecoveryArtifactError> {
        verify_materialized_ref_with_validation(self.root, reference, self.validation)
    }

    pub fn verify_module_interface(
        &mut self,
        reference: &RecoveryModuleInterfaceRef,
    ) -> Result<(), RecoveryArtifactError> {
        recover_module_interface(self.root, reference, self.validation).map(|_| ())
    }

    pub fn verify_join(
        &mut self,
        reference: &RecoveryJoinRef,
    ) -> Result<VerifiedRecoveryJoin, RecoveryArtifactError> {
        verify_materialized_join_with_validation(self.root, reference, self.validation)
    }
}

// Count actual package payload I/O across all contexts on this test thread.
// A regression that accidentally creates hidden fresh contexts must be visible.
#[cfg(test)]
thread_local! {
    static PACKAGE_INTERFACE_IO: std::cell::Cell<(u64, u64)> = const { std::cell::Cell::new((0, 0)) };
}

#[cfg(test)]
pub(crate) fn package_interface_io() -> (u64, u64) {
    PACKAGE_INTERFACE_IO.with(std::cell::Cell::get)
}

/// World capture already authenticated the exact immutable bytes. Other
/// captures still need their own digest, even at a previously observed path.
pub(crate) enum CapturedFile<'a> {
    World(&'a crate::compiler_world::WorldOutputFile),
    Unverified(&'a Arc<[u8]>),
}

impl<'a> CapturedFile<'a> {
    pub(crate) fn bytes(&self) -> &'a Arc<[u8]> {
        match *self {
            Self::World(file) => file.bytes(),
            Self::Unverified(bytes) => bytes,
        }
    }
}

pub(crate) struct PackageInterfaceValidation {
    pub(crate) native_group_rows: crate::certified_products::NativeGroupRowAssembly,
    pub(crate) inventory: Arc<tidepool_repr::execution_schema::InventoryOperation>,
    // Canonical code owners may be shared across contexts admitted by this one
    // operation. Their presence never supplies a missing product or source grant.
    pub(crate) native_code_components:
        BTreeMap<[u8; 32], Arc<tidepool_repr::native_code::NativeCodeComponent>>,
    // Only actual file reads populate this map. A historical sidecar records
    // the path used by its compiler, never a current observation of that path.
    captured: BTreeMap<PathBuf, CapturedPackageInterface>,
    // A completed output can move before admission. Its issuing names are
    // valid only for its receipt, even if an installed root has the same name.
    output_seals: BTreeMap<PathBuf, [u8; 32]>,
    retained_package_bytes: usize,
    retained_graph_bytes: usize,
    hash_bytes: u64,
    read_bytes: u64,
    written_bytes: u64,
    decoded_bytes: u64,
    #[cfg(test)]
    pub(crate) home_witness_validations: usize,
    execution_sources:
        BTreeMap<PathBuf, Arc<crate::execution_source::CertifiedExecutionSourceGraph>>,
    observed: Option<ObservedInputs>,
}

impl Default for PackageInterfaceValidation {
    fn default() -> Self {
        Self::with_inventory(Arc::new(
            tidepool_repr::execution_schema::InventoryOperation::new(Default::default()),
        ))
    }
}

struct CapturedPackageInterface {
    bytes: Arc<[u8]>,
    sha256: [u8; 32],
}

impl PackageInterfaceValidation {
    fn retention_remaining(&self, limit: usize) -> usize {
        limit
            .saturating_sub(self.retained_package_bytes)
            .saturating_sub(self.retained_graph_bytes)
    }

    /// The entry admission owns one complete verification scope. Physical
    /// observations leave it only with successfully admitted semantic facts.
    pub(crate) fn capture_entry<T, E>(
        root: &Path,
        inventory: Arc<tidepool_repr::execution_schema::InventoryOperation>,
        operation: impl FnOnce(&mut Self) -> Result<T, E>,
    ) -> Result<(T, RetainedRecoveryArtifactObservations), E> {
        let mut validation = Self::with_inventory(inventory);
        validation.observed = Some(ObservedInputs::default());
        let value = operation(&mut validation)?;
        Ok((
            value,
            RetainedRecoveryArtifactObservations {
                root: root.to_path_buf(),
                observed: Arc::new(validation.observed.take().expect("entry observation scope")),
            },
        ))
    }

    pub(crate) fn record_captured_bytes(
        &mut self,
        path: &Path,
        bytes: &[u8],
    ) -> Result<(), RecoveryArtifactError> {
        if self.observed.is_some() {
            let digest = self.digest(bytes);
            self.record_observed(path, digest, bytes.len() as u64, true)?;
        }
        Ok(())
    }

    fn record_observed(
        &mut self,
        path: &Path,
        sha256: [u8; 32],
        bytes: u64,
        owned: bool,
    ) -> Result<(), RecoveryArtifactError> {
        let Some(observed) = &mut self.observed else {
            return Ok(());
        };
        let files = &mut observed.files;
        if let Some(previous) = files.get_mut(path) {
            if previous.sha256 != sha256 || previous.bytes != bytes {
                return Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()));
            }
            previous.owned |= owned;
        } else {
            files.insert(
                path.to_path_buf(),
                RecoveryFileObservation {
                    sha256,
                    bytes,
                    owned,
                },
            );
        }
        Ok(())
    }

    fn admitted_digest(&mut self, path: &Path, bytes: &[u8]) -> [u8; 32] {
        match self
            .observed
            .as_ref()
            .and_then(|observed| observed.files.get(path))
        {
            Some(observed) => observed.sha256,
            None => self.digest(bytes),
        }
    }

    pub(crate) fn with_inventory(
        inventory: Arc<tidepool_repr::execution_schema::InventoryOperation>,
    ) -> Self {
        Self {
            inventory,
            native_code_components: BTreeMap::new(),
            native_group_rows: Default::default(),
            captured: BTreeMap::new(),
            output_seals: BTreeMap::new(),
            retained_package_bytes: 0,
            retained_graph_bytes: 0,
            hash_bytes: 0,
            read_bytes: 0,
            written_bytes: 0,
            decoded_bytes: 0,
            #[cfg(test)]
            home_witness_validations: 0,
            execution_sources: BTreeMap::new(),
            observed: None,
        }
    }

    pub(crate) fn work(&self) -> RecoveryArtifactWork {
        RecoveryArtifactWork {
            hash_bytes: self.hash_bytes,
            read_bytes: self.read_bytes,
            written_bytes: self.written_bytes,
            decoded_bytes: self.decoded_bytes,
        }
    }

    fn digest(&mut self, bytes: &[u8]) -> [u8; 32] {
        self.hash_bytes += bytes.len() as u64;
        Sha256::digest(bytes).into()
    }

    pub(crate) fn verify(
        &mut self,
        path: &Path,
        expected_sha256: &[u8; 32],
    ) -> Result<(), RecoveryArtifactError> {
        self.verify_with_budget(path, expected_sha256, PACKAGE_VALIDATION_RETAIN_LIMIT)
    }

    pub(crate) fn verify_receipt_interface(
        &mut self,
        path: &Path,
        expected_sha256: &[u8; 32],
    ) -> Result<(), RecoveryArtifactError> {
        match self.output_seals.get(path) {
            Some(sha256) if sha256 == expected_sha256 => Ok(()),
            Some(_) => Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf())),
            None => self.verify(path, expected_sha256),
        }
    }

    /// Bind the receipt path to the physical owner's actual bytes. World
    /// supplies their checked seal, finite output still requires a digest.
    pub(crate) fn verify_captured_file<'a>(
        &mut self,
        path: &Path,
        physical_path: &Path,
        expected_sha256: &[u8; 32],
        file: CapturedFile<'a>,
    ) -> Result<&'a Arc<[u8]>, RecoveryArtifactError> {
        let bytes = file.bytes();
        if !path.is_absolute()
            || !physical_path.is_absolute()
            || bytes.len() as u64 > PACKAGE_INTERFACE_LIMIT
        {
            return Err(RecoveryArtifactError::InvalidPackageImports(
                path.to_path_buf(),
            ));
        }
        crate::host_work::checkpoint()?;
        self.inventory
            .charge(bytes.len())
            .map_err(accounting_charge_error)?;
        let sha256 = match file {
            CapturedFile::World(pin) => *pin.sha256(),
            CapturedFile::Unverified(_) => self.digest(bytes),
        };
        if &sha256 != expected_sha256
            || self
                .output_seals
                .get(path)
                .is_some_and(|previous| *previous != sha256)
        {
            return Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()));
        }
        self.record_observed(physical_path, sha256, bytes.len() as u64, true)?;
        if !self.output_seals.contains_key(path) {
            self.inventory
                .reserve::<(PathBuf, [u8; 32])>(1)
                .map_err(accounting_charge_error)?;
            self.inventory
                .charge(path.as_os_str().as_encoded_bytes().len())
                .map_err(accounting_charge_error)?;
            self.output_seals.insert(path.to_path_buf(), sha256);
        }
        Ok(bytes)
    }

    pub(crate) fn capture_owned_package_interface(
        &mut self,
        path: &Path,
        expected: &[u8; 32],
    ) -> Result<Arc<[u8]>, RecoveryArtifactError> {
        if let Some(captured) = self.captured.get(path) {
            if captured.sha256 != *expected {
                return Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()));
            }
            return Ok(Arc::clone(&captured.bytes));
        }
        let bytes = read_checked(path, expected, PACKAGE_INTERFACE_LIMIT, self)?;
        // read_checked authenticated the physical file. Reserve the shared
        // copy before converting it, without hashing its contents again.
        self.inventory
            .charge(bytes.len())
            .map_err(accounting_charge_error)?;
        let bytes: Arc<[u8]> = bytes.into();
        if bytes.len() <= self.retention_remaining(PACKAGE_VALIDATION_RETAIN_LIMIT) {
            self.retain_file(path, *expected, Arc::clone(&bytes))?;
        }
        Ok(bytes)
    }

    fn retain_file(
        &mut self,
        path: &Path,
        sha256: [u8; 32],
        bytes: Arc<[u8]>,
    ) -> Result<(), RecoveryArtifactError> {
        self.inventory
            .reserve::<(PathBuf, CapturedPackageInterface)>(1)
            .map_err(accounting_charge_error)?;
        self.inventory
            .charge(path.as_os_str().as_encoded_bytes().len())
            .map_err(accounting_charge_error)?;
        self.retained_package_bytes += bytes.len();
        self.captured.insert(
            path.to_path_buf(),
            CapturedPackageInterface { bytes, sha256 },
        );
        Ok(())
    }

    fn verify_with_budget(
        &mut self,
        path: &Path,
        expected_sha256: &[u8; 32],
        retain_limit: usize,
    ) -> Result<(), RecoveryArtifactError> {
        if !path.is_absolute() {
            return Err(RecoveryArtifactError::InvalidPackageImports(
                path.to_path_buf(),
            ));
        }
        if let Some(captured) = self.captured.get(path) {
            return if &captured.sha256 == expected_sha256 {
                Ok(())
            } else {
                Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()))
            };
        }
        crate::host_work::checkpoint()?;
        let file = File::open(path).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                RecoveryArtifactError::Unavailable(path.to_path_buf())
            } else {
                RecoveryArtifactError::Unreadable {
                    path: path.to_path_buf(),
                    error,
                }
            }
        })?;
        #[cfg(test)]
        PACKAGE_INTERFACE_IO.with(|work| {
            let (opens, bytes) = work.get();
            work.set((opens + 1, bytes));
        });
        let metadata = file
            .metadata()
            .map_err(|error| RecoveryArtifactError::Unreadable {
                path: path.to_path_buf(),
                error,
            })?;
        if !metadata.is_file() || metadata.len() > PACKAGE_INTERFACE_LIMIT {
            return Err(RecoveryArtifactError::InvalidPackageImports(
                path.to_path_buf(),
            ));
        }
        self.inventory
            .charge(metadata.len() as usize + 1)
            .map_err(accounting_charge_error)?;
        let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
        crate::host_work::read_to_end(&mut file.take(metadata.len() + 1), &mut bytes).map_err(
            |error| RecoveryArtifactError::Unreadable {
                path: path.to_path_buf(),
                error,
            },
        )?;
        #[cfg(test)]
        PACKAGE_INTERFACE_IO.with(|work| {
            let (opens, read_bytes) = work.get();
            work.set((opens, read_bytes + bytes.len() as u64));
        });
        self.read_bytes += bytes.len() as u64;
        if bytes.len() as u64 != metadata.len() {
            return Err(RecoveryArtifactError::InvalidPackageImports(
                path.to_path_buf(),
            ));
        }
        let sha256 = self.digest(&bytes);
        if &sha256 != expected_sha256 {
            return Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()));
        }
        self.record_observed(path, sha256, bytes.len() as u64, false)?;
        if bytes.len() <= self.retention_remaining(retain_limit) {
            self.retain_file(path, sha256, bytes.into())?;
        }
        Ok(())
    }
}

fn package_sidecar_path(interface_path: &Path) -> PathBuf {
    let mut path = interface_path.as_os_str().to_os_string();
    path.push(".packages");
    PathBuf::from(path)
}

fn certification_sidecar_path(interface_path: &Path) -> PathBuf {
    let mut path = interface_path.as_os_str().to_os_string();
    path.push(".owners");
    PathBuf::from(path)
}

fn certified_owners_path(digest: &[u8; 32]) -> PathBuf {
    PathBuf::from("artifacts").join(format!("{}.owners", hex(digest)))
}

pub(crate) fn execution_source_path(digest: &[u8; 32]) -> PathBuf {
    PathBuf::from("artifacts").join(format!("execution-{}.cbor", hex(digest)))
}

fn verify_execution_source(
    root: &Path,
    reference: &RecoveryExecutionSourceRef,
    producer: [u8; 32],
    owner: &CachedHomeOwner,
    validation: &mut PackageInterfaceValidation,
) -> Result<Arc<crate::execution_source::CertifiedExecutionSourceGraph>, RecoveryArtifactError> {
    if reference.sha256 == [0; 32] || reference.path != execution_source_path(&reference.sha256) {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    let path = resolve_owned(root, &reference.path)?;
    let graph = if let Some(graph) = validation.execution_sources.get(&path) {
        if graph.digest() != reference.sha256 || graph.bytes().len() as u64 != reference.bytes {
            return Err(RecoveryArtifactError::DigestMismatch(path));
        }
        graph.clone()
    } else {
        let file = File::open(&path)?;
        let metadata = file.metadata()?;
        if metadata.len() != reference.bytes {
            return Err(RecoveryArtifactError::DigestMismatch(path));
        }
        if !metadata.is_file() || metadata.len() > crate::execution_source::GRAPH_BYTES_LIMIT as u64
        {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        let mut bytes = Vec::new();
        crate::host_work::read_to_end(&mut file.take(reference.bytes + 1), &mut bytes)?;
        validation.read_bytes += bytes.len() as u64;
        if bytes.len() as u64 != reference.bytes {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        let digest = validation.digest(&bytes);
        if digest != reference.sha256 {
            return Err(RecoveryArtifactError::DigestMismatch(path));
        }
        validation.record_observed(&path, digest, bytes.len() as u64, true)?;
        validation.decoded_bytes += bytes.len() as u64;
        let graph =
            crate::execution_source::CertifiedExecutionSourceGraph::recover_verified(bytes, digest)
                .map_err(|_| RecoveryArtifactError::InvalidReference)?;
        if graph.bytes().len() <= validation.retention_remaining(PACKAGE_VALIDATION_RETAIN_LIMIT) {
            validation.retained_graph_bytes += graph.bytes().len();
            validation.execution_sources.insert(path, graph.clone());
        }
        graph
    };
    if graph.producer_sha256() != producer {
        return Err(RecoveryArtifactError::ExecutionSourceProducerMismatch {
            unit: owner.unit.clone(),
            module: owner.module.clone(),
            expected: producer,
            actual: graph.producer_sha256(),
        });
    }
    if !graph.eligible_source_replay_root(owner) {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    Ok(graph)
}

fn canonical_interface_path(skinny_iface_sha256: &[u8; 32]) -> PathBuf {
    PathBuf::from("artifacts").join(format!("{}.joined.hi", hex(skinny_iface_sha256)))
}

// A checked TPPKGROOTS witness names the .hi digest. Its own digest therefore
// identifies the exact pair when the compiler requires adjacent files.
fn compiler_interface_path(package_sha256: &[u8; 32]) -> PathBuf {
    PathBuf::from("artifacts").join(format!("{}.hi", hex(package_sha256)))
}

fn package_reference_path(package_sha256: &[u8; 32]) -> PathBuf {
    package_sidecar_path(&compiler_interface_path(package_sha256))
}

fn home_product_path(owner: &CachedHomeOwner) -> PathBuf {
    PathBuf::from("artifacts").join(format!("{}.products.cbor", hex(&owner.product_sha256)))
}

fn ref_owner(reference: &RecoveryArtifactRef) -> CachedHomeOwner {
    CachedHomeOwner {
        unit: reference.interface().unit.clone(),
        module: reference.interface().module.clone(),
        module_version: tidepool_repr::execution_schema::ModuleVersion(reference.module_version),
        skinny_iface_sha256: reference.interface().skinny_iface_sha256,
        product_sha256: reference.product_sha256,
    }
}

#[cfg(test)]
fn read_certification(
    path: &Path,
    expected_sha256: Option<&[u8; 32]>,
    owner: &CachedHomeOwner,
    validation: &mut PackageInterfaceValidation,
) -> Result<crate::certified_products::ParsedHomeCertification, RecoveryArtifactError> {
    let metadata = fs::metadata(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            RecoveryArtifactError::CertifiedOwnersUnavailable(path.to_path_buf())
        } else {
            RecoveryArtifactError::Io(error)
        }
    })?;
    if !metadata.is_file() || metadata.len() > CERTIFICATION_LIMIT {
        return Err(RecoveryArtifactError::InvalidCertifiedOwners(
            path.to_path_buf(),
        ));
    }
    let bytes = read_admission_bytes(path, CERTIFICATION_LIMIT, validation)?;
    validation.read_bytes += bytes.len() as u64;
    if bytes.len() as u64 > CERTIFICATION_LIMIT {
        return Err(RecoveryArtifactError::InvalidCertifiedOwners(
            path.to_path_buf(),
        ));
    }
    if expected_sha256.is_some_and(|expected| &validation.admitted_digest(path, &bytes) != expected)
    {
        return Err(RecoveryArtifactError::CertifiedOwnersDigestMismatch(
            path.to_path_buf(),
        ));
    }
    if let Some(expected) = expected_sha256 {
        validation.record_observed(path, *expected, bytes.len() as u64, true)?;
    }
    crate::certified_products::ParsedHomeCertification::parse(bytes, owner, validation).map_err(
        |error| {
            recovery_validation_error(
                error,
                RecoveryArtifactError::InvalidCertifiedOwners(path.to_path_buf()),
            )
        },
    )
}

fn read_package_imports(
    path: &Path,
    expected_sha256: Option<&[u8; 32]>,
    unit: &str,
    module: &str,
    skinny_iface_sha256: &[u8; 32],
    validation: &mut PackageInterfaceValidation,
) -> Result<Vec<u8>, RecoveryArtifactError> {
    let metadata = fs::metadata(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            RecoveryArtifactError::Unavailable(path.to_path_buf())
        } else {
            RecoveryArtifactError::Io(error)
        }
    })?;
    if !metadata.is_file() || metadata.len() > PACKAGE_IMPORTS_LIMIT {
        return Err(RecoveryArtifactError::InvalidPackageImports(
            path.to_path_buf(),
        ));
    }
    let bytes = read_admission_bytes(path, PACKAGE_IMPORTS_LIMIT, validation)?;
    validation.read_bytes += bytes.len() as u64;
    if bytes.len() as u64 > PACKAGE_IMPORTS_LIMIT {
        return Err(RecoveryArtifactError::InvalidPackageImports(
            path.to_path_buf(),
        ));
    }
    if let Some(expected) = expected_sha256 {
        if &validation.admitted_digest(path, &bytes) != expected {
            return Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()));
        }
        validation.record_observed(path, *expected, bytes.len() as u64, true)?;
    }
    validate_package_imports_with_validation(
        &bytes,
        unit,
        module,
        skinny_iface_sha256,
        path,
        validation,
    )?;
    Ok(bytes)
}

pub(crate) fn validate_package_imports(
    bytes: &[u8],
    unit: &str,
    module: &str,
    skinny_iface_sha256: &[u8; 32],
    sidecar_path: &Path,
) -> Result<PackageRoots, RecoveryArtifactError> {
    validate_package_imports_with_validation(
        bytes,
        unit,
        module,
        skinny_iface_sha256,
        sidecar_path,
        &mut PackageInterfaceValidation::default(),
    )
}

pub(crate) fn validate_package_imports_with_validation(
    bytes: &[u8],
    unit: &str,
    module: &str,
    skinny_iface_sha256: &[u8; 32],
    sidecar_path: &Path,
    validation: &mut PackageInterfaceValidation,
) -> Result<PackageRoots, RecoveryArtifactError> {
    let ValidatedPackageImports(imports) = validate_package_import_evidence_with_validation(
        bytes,
        unit,
        module,
        skinny_iface_sha256,
        sidecar_path,
        validation,
    )?;
    Ok(imports.roots)
}

type PackageRoots = BTreeMap<(String, String), (PathBuf, [u8; 32])>;

/// Read-only facts issued by the package sidecar validator. Compiler-provided
/// imports remain distinct from package interfaces and native code authority.
pub(crate) struct ValidatedPackageImports(PackageImportObligations);

impl ValidatedPackageImports {
    pub(crate) fn roots(&self) -> &PackageRoots {
        &self.0.roots
    }

    pub(crate) fn compiler_provided(&self) -> &[CompilerProvidedImport] {
        &self.0.compiler_provided
    }

    pub(crate) fn into_installed_roots(
        self,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<PackageRoots, RecoveryArtifactError> {
        self.0.verify_installed(validation)?;
        Ok(self.0.roots)
    }
}

pub(crate) fn validate_package_import_evidence_with_validation(
    bytes: &[u8],
    unit: &str,
    module: &str,
    skinny_iface_sha256: &[u8; 32],
    sidecar_path: &Path,
    validation: &mut PackageInterfaceValidation,
) -> Result<ValidatedPackageImports, RecoveryArtifactError> {
    let obligations = decode_package_import_obligations(
        bytes,
        unit,
        module,
        skinny_iface_sha256,
        sidecar_path,
        validation,
    )?;
    obligations.verify_installed(validation)?;
    Ok(ValidatedPackageImports(obligations))
}

/// Structurally checked exact import obligations. Byte custody is validated
/// separately by the current filesystem observer or immutable capture owner.
pub(crate) struct PackageImportObligations {
    roots: PackageRoots,
    compiler_provided: Vec<CompilerProvidedImport>,
}

impl PackageImportObligations {
    pub(crate) fn into_interface_seals(
        self,
        validation: &PackageInterfaceValidation,
    ) -> Result<BTreeMap<(String, String), [u8; 32]>, RecoveryArtifactError> {
        validation
            .inventory
            .reserve::<((String, String), [u8; 32])>(self.roots.len())
            .map_err(accounting_charge_error)?;
        Ok(self
            .roots
            .into_iter()
            .map(|(owner, (_, seal))| (owner, seal))
            .collect())
    }

    fn verify_installed(
        &self,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<(), RecoveryArtifactError> {
        for (path, seal) in self.roots.values() {
            validation.verify(path, seal)?;
        }
        Ok(())
    }
}

pub(crate) fn validate_package_imports_with_custody(
    obligations: PackageImportObligations,
    custody: &crate::certified_products::PackageInterfaceCustody,
) -> Result<ValidatedPackageImports, RecoveryArtifactError> {
    for (owner, (path, seal)) in &obligations.roots {
        custody
            .get(owner)
            .filter(|interface| interface.sha256() == seal)
            .ok_or_else(|| RecoveryArtifactError::InvalidPackageImports(path.clone()))?;
    }
    Ok(ValidatedPackageImports(obligations))
}

pub(crate) fn decode_package_import_obligations(
    bytes: &[u8],
    unit: &str,
    module: &str,
    skinny_iface_sha256: &[u8; 32],
    sidecar_path: &Path,
    validation: &mut PackageInterfaceValidation,
) -> Result<PackageImportObligations, RecoveryArtifactError> {
    use ciborium::value::Value;

    let invalid = || RecoveryArtifactError::InvalidPackageImports(sidecar_path.to_path_buf());
    validation.decoded_bytes += bytes.len() as u64;
    let witness: Value = validation
        .inventory
        .decode_value(bytes, 32 << 20)
        .map_err(|cause| recovery_validation_error(cause.into(), invalid()))?;
    validation
        .inventory
        .charge_value_copies(&witness, 2)
        .map_err(accounting_charge_error)?;
    validation
        .inventory
        .charge(bytes.len())
        .map_err(accounting_charge_error)?;
    let mut canonical = Vec::new();
    ciborium::ser::into_writer(&witness, &mut canonical).map_err(|_| invalid())?;
    if canonical != bytes {
        return Err(invalid());
    }
    let Value::Array(fields) = witness else {
        return Err(invalid());
    };
    if fields.first().and_then(Value::as_text) != Some("TPPKGROOTS") {
        return Err(invalid());
    }
    let version = fields.get(1).and_then(Value::as_text).ok_or_else(invalid)?;
    if version != "2" {
        return Err(RecoveryArtifactError::UnsupportedPackageImportsVersion {
            path: sidecar_path.into(),
            found: version.into(),
        });
    }
    if fields.len() != 5 {
        return Err(invalid());
    }
    let compiler_provided = decode_compiler_provided_imports(&fields[4]).map_err(|_| invalid())?;
    let Value::Array(owner) = &fields[2] else {
        return Err(invalid());
    };
    if owner.len() != 3
        || owner[0].as_text() != Some(unit)
        || owner[1].as_text() != Some(module)
        || owner[2].as_text() != Some(hex(skinny_iface_sha256).as_str())
    {
        return Err(invalid());
    }
    let Value::Array(roots) = &fields[3] else {
        return Err(invalid());
    };
    if roots.len() > PACKAGE_IMPORT_ROOT_LIMIT {
        return Err(invalid());
    }
    let mut selected = BTreeMap::new();
    for root in roots {
        let Value::Array(fields) = root else {
            return Err(invalid());
        };
        if fields.len() != 4 {
            return Err(invalid());
        }
        let Some(package_unit) = fields[0].as_text().filter(|text| !text.is_empty()) else {
            return Err(invalid());
        };
        let Some(package_module) = fields[1].as_text().filter(|text| !text.is_empty()) else {
            return Err(invalid());
        };
        let Some(package_path) = fields[2].as_text() else {
            return Err(invalid());
        };
        let package_path = Path::new(package_path);
        let Some(package_sha256) = fields[3].as_text() else {
            return Err(invalid());
        };
        if !package_path.is_absolute()
            || package_sha256.len() != 64
            || !package_sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid());
        }
        let mut expected = [0; 32];
        for (index, pair) in package_sha256.as_bytes().chunks_exact(2).enumerate() {
            let digit = |byte: u8| {
                if byte <= b'9' {
                    byte - b'0'
                } else {
                    byte - b'a' + 10
                }
            };
            expected[index] = digit(pair[0]) * 16 + digit(pair[1]);
        }
        if selected
            .insert(
                (package_unit.to_owned(), package_module.to_owned()),
                (package_path.to_path_buf(), expected),
            )
            .is_some()
        {
            return Err(invalid());
        }
    }
    Ok(PackageImportObligations {
        roots: selected,
        compiler_provided,
    })
}

/// Closed compiler-owned input category. This attestation supplies neither a
/// package interface file nor native code authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompilerProvidedImport {
    Primitive,
}

pub(crate) fn decode_compiler_provided_imports(
    value: &ciborium::value::Value,
) -> Result<Vec<CompilerProvidedImport>, ()> {
    let rows = value.as_array().filter(|rows| rows.len() <= 1).ok_or(())?;
    rows.iter()
        .map(|row| {
            let row = row.as_array().filter(|row| row.len() == 3).ok_or(())?;
            // These fields are the identity of the positively tagged v2 category,
            // never a heuristic for classifying an ordinary package interface.
            if row[0].as_text() == Some("primitive")
                && row[1].as_text() == Some("ghc-prim")
                && row[2].as_text() == Some("GHC.Prim")
            {
                Ok(CompilerProvidedImport::Primitive)
            } else {
                Err(())
            }
        })
        .collect()
}

fn checked_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

pub(crate) fn resolve_owned(
    recovery_root: &Path,
    relative: &Path,
) -> Result<PathBuf, RecoveryArtifactError> {
    if !checked_relative(relative) {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    let canonical_root = fs::canonicalize(recovery_root)?;
    let candidate = recovery_root.join(relative);
    let mut component = canonical_root.clone();
    for part in relative.components() {
        component.push(part);
        match fs::symlink_metadata(&component) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(RecoveryArtifactError::InvalidCapturedPayload(candidate));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(RecoveryArtifactError::Unavailable(candidate));
            }
            Err(error) => {
                return Err(RecoveryArtifactError::Unreadable {
                    path: candidate,
                    error,
                });
            }
        }
    }
    let canonical = match fs::canonicalize(&candidate) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(RecoveryArtifactError::Unavailable(candidate));
        }
        Err(error) => return Err(error.into()),
    };
    if !canonical.starts_with(&canonical_root) {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    Ok(canonical)
}

fn classify_certification_path_error(error: RecoveryArtifactError) -> RecoveryArtifactError {
    match error {
        RecoveryArtifactError::Unavailable(path) => {
            RecoveryArtifactError::CertifiedOwnersUnavailable(path)
        }
        RecoveryArtifactError::DigestMismatch(path) => {
            RecoveryArtifactError::CertifiedOwnersDigestMismatch(path)
        }
        other => other,
    }
}

fn read_admission_bytes(
    path: &Path,
    limit: u64,
    validation: &mut PackageInterfaceValidation,
) -> Result<Vec<u8>, RecoveryArtifactError> {
    crate::host_work::checkpoint()?;
    let file = File::open(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            RecoveryArtifactError::Unavailable(path.to_path_buf())
        } else {
            RecoveryArtifactError::Unreadable {
                path: path.to_path_buf(),
                error,
            }
        }
    })?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(RecoveryArtifactError::InvalidCapturedPayload(
            path.to_path_buf(),
        ));
    }
    validation
        .inventory
        .charge(metadata.len() as usize + 1)
        .map_err(accounting_charge_error)?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    crate::host_work::read_to_end(&mut file.take(metadata.len() + 1), &mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(RecoveryArtifactError::InvalidCapturedPayload(
            path.to_path_buf(),
        ));
    }
    validation.record_captured_bytes(path, &bytes)?;
    Ok(bytes)
}

pub(crate) fn read_checked(
    path: &Path,
    expected: &[u8; 32],
    limit: u64,
    validation: &mut PackageInterfaceValidation,
) -> Result<Vec<u8>, RecoveryArtifactError> {
    let bytes = read_admission_bytes(path, limit, validation)?;
    validation.read_bytes += bytes.len() as u64;
    if &validation.admitted_digest(path, &bytes) != expected {
        return Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()));
    }
    validation.record_observed(path, *expected, bytes.len() as u64, true)?;
    Ok(bytes)
}

pub(crate) fn materialize_copy_with_validation(
    path: &Path,
    bytes: &[u8],
    digest: &[u8; 32],
    mode: MaterializationMode,
    validation: &mut PackageInterfaceValidation,
) -> Result<(), RecoveryArtifactError> {
    crate::host_work::checkpoint()?;
    reject_symlink(path)?;
    if verify_existing_materialization(path, bytes.len(), digest, mode, validation)? {
        return Ok(());
    }
    crate::host_work::checkpoint()?;
    match mode {
        MaterializationMode::Durable => {
            tidepool_atomic_write::write_durable_new(path, bytes).map_err(io::Error::from)?;
            validation.written_bytes += bytes.len() as u64;
        }
        MaterializationMode::Scratch => {
            let mut temporary = tempfile::NamedTempFile::new_in(
                path.parent()
                    .ok_or(RecoveryArtifactError::InvalidReference)?,
            )?;
            for chunk in bytes.chunks(64 * 1024) {
                crate::host_work::checkpoint()?;
                temporary.write_all(chunk)?;
            }
            crate::host_work::checkpoint()?;
            validation.written_bytes += bytes.len() as u64;
            match temporary.persist_noclobber(path) {
                Ok(_) => {}
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.error.into()),
            }
        }
    }
    reject_symlink(path)?;
    if verify_existing_materialization(path, bytes.len(), digest, mode, validation)? {
        Ok(())
    } else {
        Err(RecoveryArtifactError::Unavailable(path.to_path_buf()))
    }
}

#[cfg(test)]
fn materialize_copy(
    path: &Path,
    bytes: &[u8],
    digest: &[u8; 32],
    mode: MaterializationMode,
) -> Result<(), RecoveryArtifactError> {
    materialize_copy_with_validation(
        path,
        bytes,
        digest,
        mode,
        &mut PackageInterfaceValidation::default(),
    )
}

#[cfg(test)]
fn durable_copy(path: &Path, bytes: &[u8], digest: &[u8; 32]) -> Result<(), RecoveryArtifactError> {
    materialize_copy(path, bytes, digest, MaterializationMode::Durable)
}

fn verify_existing_materialization(
    path: &Path,
    expected_len: usize,
    digest: &[u8; 32],
    mode: MaterializationMode,
    validation: &mut PackageInterfaceValidation,
) -> Result<bool, RecoveryArtifactError> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    if metadata.len() != expected_len as u64 {
        return Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()));
    }
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; expected_len.clamp(1, 64 * 1024)];
    let mut remaining = metadata.len();
    while remaining != 0 {
        let limit = buffer.len().min(remaining as usize);
        let read = file.read(&mut buffer[..limit])?;
        if read == 0 {
            return Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()));
        }
        validation.read_bytes += read as u64;
        validation.hash_bytes += read as u64;
        hasher.update(&buffer[..read]);
        remaining -= read as u64;
    }
    let trailing = file.read(&mut buffer[..1])?;
    validation.read_bytes += trailing as u64;
    if trailing != 0 || hasher.finalize().as_slice() != digest {
        return Err(RecoveryArtifactError::DigestMismatch(path.to_path_buf()));
    }
    let current = fs::symlink_metadata(path)?;
    if !current.is_file() {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if current.dev() != metadata.dev() || current.ino() != metadata.ino() {
            return Err(RecoveryArtifactError::InvalidReference);
        }
    }
    // A readable existing file is not evidence that a previous durable
    // publication completed. Durable callers confirm it and its directory.
    if mode == MaterializationMode::Durable {
        file.sync_all()?;
        tidepool_atomic_write::sync_parent_directory(path).map_err(io::Error::from)?;
    }
    Ok(true)
}

fn reject_symlink(path: &Path) -> Result<(), RecoveryArtifactError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Err(RecoveryArtifactError::InvalidReference)
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// The materialization owner controls this directory; checking its
/// canonical identity before writing rejects preexisting redirects.
fn prepare_owned_directory(
    recovery_root: &Path,
    mode: MaterializationMode,
) -> Result<PathBuf, RecoveryArtifactError> {
    let canonical_root = fs::canonicalize(recovery_root)?;
    let owned = recovery_root.join("artifacts");
    match fs::symlink_metadata(&owned) {
        Ok(metadata) if !metadata.file_type().is_dir() => {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::create_dir(&owned) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        },
        Err(error) => return Err(error.into()),
    }
    let metadata = fs::symlink_metadata(&owned)?;
    if !metadata.file_type().is_dir() {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    let canonical_owned = fs::canonicalize(&owned)?;
    if canonical_owned != canonical_root.join("artifacts") {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    if mode == MaterializationMode::Durable {
        File::open(&canonical_root)?.sync_all()?;
    }
    Ok(canonical_owned)
}

/// Interface files carry no native or lexical role authority. Only the caller's
/// authenticated owner determines which contract consumes them.
pub(crate) struct MaterializedInterfaceFiles {
    pub interface_path: PathBuf,
    pub skinny_iface_sha256: [u8; 32],
    package_imports_path: PathBuf,
    package_imports_sha256: [u8; 32],
}

/// Project only the interface and package witness of an already authenticated
/// payload. This does not issue, inspect or materialize its native availability.
fn admit_certified_interface<'a>(
    payload: &'a crate::artifact_inventory::ArtifactPayload,
    producer: [u8; 32],
    validation: &mut PackageInterfaceValidation,
) -> Result<ValidatedInterfaceBytes<'a>, RecoveryArtifactError> {
    use crate::artifact_inventory::ArtifactPayload;
    let canonical = match payload {
        ArtifactPayload::PackageCode(_) => return Err(RecoveryArtifactError::InvalidReference),
        ArtifactPayload::Original(product) => product.module_interface(),
        ArtifactPayload::Canonical(interface) => interface,
        ArtifactPayload::Interface(interface, _) => {
            if interface.toolchain_identity_sha256() != producer {
                return Err(RecoveryArtifactError::InvalidReference);
            }
            return ValidatedInterfaceBytes::admit(
                producer,
                interface.unit(),
                interface.module(),
                interface.interface_bytes(),
                interface.package_imports_bytes(),
                validation,
            );
        }
    };
    if canonical.producer_sha256() != producer {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    ValidatedInterfaceBytes::from_module(canonical, validation)
}

struct ValidatedInterfaceInput {
    entry: Arc<crate::artifact_inventory::ArtifactEntry>,
}

impl ValidatedInterfaceInput {
    fn admit(
        owner: &crate::declaration_join::ExactModuleIdentity,
        entry: Arc<crate::artifact_inventory::ArtifactEntry>,
        producer: [u8; 32],
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Self, RecoveryArtifactError> {
        if entry.descriptor.owner != *owner
            || entry.descriptor.producer_sha256 != producer
            || entry.descriptor.kind != entry.payload.artifact_kind()
        {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        let checked = admit_certified_interface(&entry.payload, producer, validation)?;
        if checked.skinny_iface_sha256 != entry.descriptor.interface_sha256
            || checked.package_imports_sha256 != entry.descriptor.package_imports_sha256
        {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        Ok(Self { entry })
    }

    fn materialize(
        self,
        root: &Path,
        validation: &mut PackageInterfaceValidation,
        mode: MaterializationMode,
    ) -> Result<MaterializedInterfaceInput, RecoveryArtifactError> {
        let (bytes, packages) = match &self.entry.payload {
            crate::artifact_inventory::ArtifactPayload::PackageCode(_) => {
                return Err(RecoveryArtifactError::InvalidReference)
            }
            crate::artifact_inventory::ArtifactPayload::Original(product) => {
                (product.interface_bytes(), product.package_imports_bytes())
            }
            crate::artifact_inventory::ArtifactPayload::Canonical(interface) => (
                interface.interface_bytes(),
                interface.package_imports_bytes(),
            ),
            crate::artifact_inventory::ArtifactPayload::Interface(interface, _) => (
                interface.interface_bytes(),
                interface.package_imports_bytes(),
            ),
        };
        let checked = ValidatedInterfaceBytes {
            bytes,
            packages,
            skinny_iface_sha256: self.entry.descriptor.interface_sha256,
            package_imports_sha256: self.entry.descriptor.package_imports_sha256,
        };
        let files = checked.materialize(root, validation, mode, InterfaceLayout::Compiler)?;
        Ok(MaterializedInterfaceInput {
            entry: self.entry,
            files,
        })
    }
}

pub(crate) struct MaterializedInterfaceInput {
    pub(crate) entry: Arc<crate::artifact_inventory::ArtifactEntry>,
    pub(crate) files: MaterializedInterfaceFiles,
}

pub(crate) fn materialize_selected_interface(
    root: &Path,
    owner: &crate::declaration_join::ExactModuleIdentity,
    entry: Arc<crate::artifact_inventory::ArtifactEntry>,
    producer: [u8; 32],
    validation: &mut PackageInterfaceValidation,
) -> Result<MaterializedInterfaceFiles, RecoveryArtifactError> {
    Ok(
        ValidatedInterfaceInput::admit(owner, entry, producer, validation)?
            .materialize(root, validation, MaterializationMode::Scratch)?
            .files,
    )
}

fn materialize_owned_join(
    recovery_root: &Path,
    toolchain_identity_sha256: [u8; 32],
    unit: &str,
    module: &str,
    bytes: &[u8],
    package_imports: &[u8],
    validation: &mut PackageInterfaceValidation,
    mode: MaterializationMode,
) -> Result<RecoveryJoinRef, RecoveryArtifactError> {
    let files = ValidatedInterfaceBytes::admit(
        toolchain_identity_sha256,
        unit,
        module,
        bytes,
        package_imports,
        validation,
    )?
    .materialize(recovery_root, validation, mode, InterfaceLayout::Recovery)?;
    Ok(RecoveryJoinRef {
        interface_bytes: bytes.len() as u64,
        package_imports_bytes: package_imports.len() as u64,
        toolchain_identity_sha256,
        unit: unit.to_owned(),
        module: module.to_owned(),
        skinny_iface_sha256: files.skinny_iface_sha256,
        interface_path: files.interface_path,
        package_imports_path: files.package_imports_path,
        package_imports_sha256: files.package_imports_sha256,
    })
}

/// Compiler file inputs discover the package witness beside the interface.
/// Recovery stores each immutable fact once, even if two witnesses share a .hi.
enum InterfaceLayout {
    Compiler,
    Recovery,
}

/// Checked interface/package bytes. This borrows the issuing payload and
/// carries no filesystem, lexical or native authority.
struct ValidatedInterfaceBytes<'a> {
    bytes: &'a [u8],
    packages: &'a [u8],
    skinny_iface_sha256: [u8; 32],
    package_imports_sha256: [u8; 32],
}

impl<'a> ValidatedInterfaceBytes<'a> {
    fn from_module(
        interface: &'a crate::certified_products::CertifiedModuleInterface,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Self, RecoveryArtifactError> {
        if interface.producer_sha256() == [0; 32]
            || interface.unit().is_empty()
            || interface.module().is_empty()
        {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        interface.validate_package_interfaces(validation)?;
        Ok(Self {
            bytes: interface.interface_bytes(),
            packages: interface.package_imports_bytes(),
            skinny_iface_sha256: interface.interface_sha256(),
            package_imports_sha256: interface.package_imports_sha256(),
        })
    }

    fn admit(
        toolchain_identity_sha256: [u8; 32],
        unit: &'a str,
        module: &'a str,
        bytes: &'a [u8],
        package_imports: &'a [u8],
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Self, RecoveryArtifactError> {
        if toolchain_identity_sha256 == [0; 32] || unit.is_empty() || module.is_empty() {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        let skinny_iface_sha256 = validation.digest(bytes);
        validate_package_imports_with_validation(
            package_imports,
            unit,
            module,
            &skinny_iface_sha256,
            Path::new("owned-join.hi.packages"),
            validation,
        )?;
        Ok(Self {
            bytes,
            packages: package_imports,
            skinny_iface_sha256,
            package_imports_sha256: validation.digest(package_imports),
        })
    }

    fn materialize(
        &self,
        recovery_root: &Path,
        validation: &mut PackageInterfaceValidation,
        mode: MaterializationMode,
        layout: InterfaceLayout,
    ) -> Result<MaterializedInterfaceFiles, RecoveryArtifactError> {
        let bytes = self.bytes;
        let package_imports = self.packages;
        let skinny_iface_sha256 = self.skinny_iface_sha256;
        let package_imports_sha256 = self.package_imports_sha256;
        let owned = prepare_owned_directory(recovery_root, mode)?;
        let interface_path = match layout {
            InterfaceLayout::Compiler => compiler_interface_path(&package_imports_sha256),
            InterfaceLayout::Recovery => canonical_interface_path(&skinny_iface_sha256),
        };
        let package_imports_path = package_reference_path(&package_imports_sha256);
        materialize_copy_with_validation(
            &owned.join(
                interface_path
                    .file_name()
                    .ok_or(RecoveryArtifactError::InvalidReference)?,
            ),
            bytes,
            &skinny_iface_sha256,
            mode,
            validation,
        )?;
        materialize_copy_with_validation(
            &owned.join(
                package_imports_path
                    .file_name()
                    .ok_or(RecoveryArtifactError::InvalidReference)?,
            ),
            package_imports,
            &package_imports_sha256,
            mode,
            validation,
        )?;
        if mode == MaterializationMode::Durable {
            File::open(&owned)?.sync_all()?;
        }
        Ok(MaterializedInterfaceFiles {
            skinny_iface_sha256,
            interface_path,
            package_imports_path,
            package_imports_sha256,
        })
    }
}

struct ValidatedModuleInterface<'a> {
    interface: &'a crate::certified_products::CertifiedModuleInterface,
    bytes: ValidatedInterfaceBytes<'a>,
}

impl<'a> ValidatedModuleInterface<'a> {
    fn admit(
        interface: &'a crate::certified_products::CertifiedModuleInterface,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<Self, RecoveryArtifactError> {
        let bytes = ValidatedInterfaceBytes::from_module(interface, validation)?;
        Ok(Self { interface, bytes })
    }

    fn materialize(
        &self,
        root: &Path,
        validation: &mut PackageInterfaceValidation,
        mode: MaterializationMode,
    ) -> Result<RecoveryModuleInterfaceRef, RecoveryArtifactError> {
        let interface = self.interface;
        let files = self
            .bytes
            .materialize(root, validation, mode, InterfaceLayout::Recovery)?;
        let anchor = RecoveryJoinRef {
            interface_bytes: interface.interface_bytes().len() as u64,
            package_imports_bytes: interface.package_imports_bytes().len() as u64,
            toolchain_identity_sha256: interface.producer_sha256(),
            unit: interface.unit().to_owned(),
            module: interface.module().to_owned(),
            skinny_iface_sha256: files.skinny_iface_sha256,
            interface_path: files.interface_path,
            package_imports_path: files.package_imports_path,
            package_imports_sha256: files.package_imports_sha256,
        };
        let evidence = materialize_module_evidence(root, interface, validation, mode)?;
        Ok(RecoveryModuleInterfaceRef {
            interface: anchor,
            certificate_path: evidence.certificate_path,
            certificate_sha256: interface.certificate_sha256(),
            core: evidence.core,
            package_interfaces: interface
                .package_interfaces()
                .materialize(root, mode, validation)
                .map_err(|error| {
                    recovery_validation_error(error, RecoveryArtifactError::InvalidReference)
                })?,
        })
    }
}

pub(crate) struct MaterializedModuleEvidence {
    pub certificate_path: PathBuf,
    pub core: Option<RecoveryCoreRef>,
}

/// Compiler inputs already own the interface and its adjacent package witness.
/// Their scope rows require only the immutable module certificate and Core.
pub(crate) fn materialize_module_evidence(
    root: &Path,
    interface: &crate::certified_products::CertifiedModuleInterface,
    validation: &mut PackageInterfaceValidation,
    mode: MaterializationMode,
) -> Result<MaterializedModuleEvidence, RecoveryArtifactError> {
    let certificate_sha256 = interface.certificate_sha256();
    let certificate_path =
        PathBuf::from("artifacts").join(format!("{}.finalized.cbor", hex(&certificate_sha256)));
    let owned = prepare_owned_directory(root, mode)?;
    materialize_copy_with_validation(
        &root.join(&certificate_path),
        interface.certificate_bytes(),
        &certificate_sha256,
        mode,
        validation,
    )?;
    let core = interface
        .core_bytes()
        .map(|bytes| {
            let sha256 = interface
                .core_descriptor()
                .ok_or(RecoveryArtifactError::InvalidReference)?
                .sha256;
            let path = PathBuf::from("artifacts").join(format!("{}.finalized.core", hex(&sha256)));
            materialize_copy_with_validation(&root.join(&path), bytes, &sha256, mode, validation)?;
            Ok::<_, RecoveryArtifactError>(RecoveryCoreRef {
                path,
                sha256,
                bytes: bytes.len() as u64,
            })
        })
        .transpose()?;
    if mode == MaterializationMode::Durable {
        File::open(&owned)?.sync_all()?;
    }
    Ok(MaterializedModuleEvidence {
        certificate_path,
        core,
    })
}

pub(crate) fn materialize_module_interface(
    root: &Path,
    interface: &crate::certified_products::CertifiedModuleInterface,
    validation: &mut PackageInterfaceValidation,
    mode: MaterializationMode,
) -> Result<RecoveryModuleInterfaceRef, RecoveryArtifactError> {
    ValidatedModuleInterface::admit(interface, validation)?.materialize(root, validation, mode)
}

pub(crate) fn capture_module_payload(
    root: &Path,
    relative: &Path,
    expected: &[u8; 32],
    size: Option<u64>,
    limit: u64,
    validation: &mut PackageInterfaceValidation,
) -> Result<Vec<u8>, RecoveryArtifactError> {
    let path = resolve_owned(root, relative)?;
    let file = File::open(&path).map_err(|error| RecoveryArtifactError::Unreadable {
        path: path.clone(),
        error,
    })?;
    let metadata = file
        .metadata()
        .map_err(|error| RecoveryArtifactError::Unreadable {
            path: path.clone(),
            error,
        })?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > limit {
        return Err(RecoveryArtifactError::InvalidCapturedPayload(path));
    }
    if size.is_some_and(|size| size != metadata.len()) {
        return Err(RecoveryArtifactError::DigestMismatch(path));
    }
    validation
        .inventory
        .charge(metadata.len() as usize + 1)
        .map_err(accounting_charge_error)?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    crate::host_work::read_to_end(&mut file.take(metadata.len() + 1), &mut bytes).map_err(
        |error| RecoveryArtifactError::Unreadable {
            path: path.clone(),
            error,
        },
    )?;
    validation.read_bytes += bytes.len() as u64;
    if bytes.len() as u64 != metadata.len()
        || size.is_some_and(|size| size != bytes.len() as u64)
        || validation.digest(&bytes) != *expected
    {
        return Err(RecoveryArtifactError::DigestMismatch(path));
    }
    validation.record_observed(&path, *expected, bytes.len() as u64, true)?;
    Ok(bytes)
}

pub(crate) fn recover_module_interface(
    root: &Path,
    reference: &RecoveryModuleInterfaceRef,
    validation: &mut PackageInterfaceValidation,
) -> Result<crate::certified_products::CertifiedModuleInterface, RecoveryArtifactError> {
    let anchor = &reference.interface;
    anchor.validate_paths()?;
    let interface_bytes = capture_module_payload(
        root,
        &anchor.interface_path,
        &anchor.skinny_iface_sha256,
        Some(anchor.interface_bytes),
        PACKAGE_INTERFACE_LIMIT,
        validation,
    )?;
    let package_imports_bytes = capture_module_payload(
        root,
        &anchor.package_imports_path,
        &anchor.package_imports_sha256,
        Some(anchor.package_imports_bytes),
        PACKAGE_IMPORTS_LIMIT,
        validation,
    )?;
    let obligations = decode_package_import_obligations(
        &package_imports_bytes,
        &anchor.unit,
        &anchor.module,
        &anchor.skinny_iface_sha256,
        &root.join(&anchor.package_imports_path),
        validation,
    )?;
    let package_interfaces = crate::certified_products::PackageInterfaceCustody::restore(
        root,
        &reference.package_interfaces,
        &obligations.into_interface_seals(validation)?,
        validation,
    )
    .map_err(|error| recovery_validation_error(error, RecoveryArtifactError::InvalidReference))?;
    let certificate = capture_module_payload(
        root,
        &reference.certificate_path,
        &reference.certificate_sha256,
        None,
        CERTIFICATION_LIMIT,
        validation,
    )?;
    let core = reference
        .core
        .as_ref()
        .map(|core| {
            capture_module_payload(
                root,
                &core.path,
                &core.sha256,
                Some(core.bytes),
                PACKAGE_INTERFACE_LIMIT,
                validation,
            )
        })
        .transpose()?;
    let interface = crate::certified_products::recover_module_interface(
        reference.interface.toolchain_identity_sha256,
        certificate,
        interface_bytes,
        package_imports_bytes,
        core,
        &package_interfaces,
        validation,
    )
    .map_err(|error| {
        recovery_validation_error(
            error,
            RecoveryArtifactError::InvalidModuleCertificate(root.join(&reference.certificate_path)),
        )
    })?;
    if interface.unit() != anchor.unit
        || interface.module() != anchor.module
        || interface.producer_sha256() != anchor.toolchain_identity_sha256
        || interface.interface_sha256() != anchor.skinny_iface_sha256
        || interface.package_imports_sha256() != anchor.package_imports_sha256
    {
        return Err(RecoveryArtifactError::InvalidModuleCertificate(
            root.join(&reference.certificate_path),
        ));
    }
    Ok(interface)
}

/// Materialize compiler-certified original module products into the run-owned
/// closure. The bundle owns its bytes, so no worker scratch path survives here.
pub fn materialize_certified_products(
    recovery_root: &Path,
    toolchain_identity_sha256: [u8; 32],
    products: &[CertifiedRecoveryProduct],
) -> Result<Vec<RecoveryArtifactRef>, RecoveryArtifactError> {
    materialize_certified_products_with_work(
        recovery_root,
        toolchain_identity_sha256,
        products,
        &mut RecoveryArtifactWork::default(),
    )
}

pub fn materialize_certified_products_with_work(
    recovery_root: &Path,
    toolchain_identity_sha256: [u8; 32],
    products: &[CertifiedRecoveryProduct],
    work: &mut RecoveryArtifactWork,
) -> Result<Vec<RecoveryArtifactRef>, RecoveryArtifactError> {
    with_artifact_work(work, |validation| {
        materialize_certified_products_with_validation(
            recovery_root,
            toolchain_identity_sha256,
            products,
            validation,
            MaterializationMode::Durable,
        )
    })
}

#[cfg(test)]
thread_local! {
    static NATIVE_MATERIALIZATION_WORK: std::cell::Cell<Option<(u64, u64)>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn observe_native_materialization<T>(operation: impl FnOnce() -> T) -> (T, (u64, u64)) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            NATIVE_MATERIALIZATION_WORK.with(|work| work.set(None));
        }
    }
    NATIVE_MATERIALIZATION_WORK.with(|work| {
        assert!(
            work.replace(Some((0, 0))).is_none(),
            "nested native work observation"
        );
    });
    let _reset = Reset;
    let result = operation();
    let work = NATIVE_MATERIALIZATION_WORK.with(|work| work.get().unwrap());
    (result, work)
}

#[cfg(test)]
fn record_native_materialization(hashed: usize, copied: usize) {
    NATIVE_MATERIALIZATION_WORK.with(|work| {
        if let Some((hashes, copies)) = work.get() {
            work.set(Some((hashes + hashed as u64, copies + copied as u64)));
        }
    });
}

/// Shared semantic admission over actual immutable product owners. No output
/// directory, recovery references or writer-only naming hashes are constructed.
pub(crate) struct ValidatedCertifiedProducts<'a, 'validation> {
    products: &'a [CertifiedRecoveryProduct],
    source_graphs:
        BTreeMap<[u8; 32], &'a Arc<crate::execution_source::CertifiedExecutionSourceGraph>>,
    interfaces: Vec<ValidatedModuleInterface<'a>>,
    validation: &'validation mut PackageInterfaceValidation,
    inherited_interfaces: Vec<ValidatedInterfaceInput>,
}

impl<'a, 'validation> ValidatedCertifiedProducts<'a, 'validation> {
    pub(crate) fn admit(
        toolchain_identity_sha256: [u8; 32],
        products: &'a [CertifiedRecoveryProduct],
        validation: &'validation mut PackageInterfaceValidation,
    ) -> Result<Self, RecoveryArtifactError> {
        if toolchain_identity_sha256 == [0; 32] {
            return Err(RecoveryArtifactError::InvalidReference);
        }
        let mut source_graphs = BTreeMap::new();
        for product in products {
            crate::host_work::checkpoint()?;
            if let Some(graph) = product.execution_source() {
                if graph.producer_sha256() != toolchain_identity_sha256 {
                    return Err(RecoveryArtifactError::ExecutionSourceProducerMismatch {
                        unit: product.owner().unit.clone(),
                        module: product.owner().module.clone(),
                        expected: toolchain_identity_sha256,
                        actual: graph.producer_sha256(),
                    });
                }
                if !graph.eligible_source_replay_root(product.owner()) {
                    return Err(RecoveryArtifactError::InvalidReference);
                }
                if let Some(previous) = source_graphs.insert(graph.digest(), graph) {
                    if !Arc::ptr_eq(previous, graph) && previous.bytes() != graph.bytes() {
                        return Err(RecoveryArtifactError::InvalidReference);
                    }
                }
            }
        }
        for (digest, graph) in &source_graphs {
            crate::host_work::checkpoint()?;
            if validation.digest(graph.bytes()) != *digest {
                return Err(RecoveryArtifactError::DigestMismatch(
                    execution_source_path(digest),
                ));
            }
        }
        let mut interfaces = Vec::with_capacity(products.len());
        for product in products {
            crate::host_work::checkpoint()?;
            let owner = &product.owner;
            if owner.unit.is_empty() || owner.module.is_empty() {
                return Err(RecoveryArtifactError::InvalidReference);
            }
            if !product.original_native().matches_original(product) {
                return Err(RecoveryArtifactError::InvalidReference);
            }
            let interface_path = canonical_interface_path(&owner.skinny_iface_sha256);
            let package_imports_path = package_sidecar_path(&interface_path);
            if product.package_imports_bytes.len() as u64 > PACKAGE_IMPORTS_LIMIT {
                return Err(RecoveryArtifactError::InvalidPackageImports(
                    package_imports_path,
                ));
            }
            if product.certification_bytes.len() as u64 > CERTIFICATION_LIMIT {
                return Err(RecoveryArtifactError::InvalidCertifiedOwners(
                    certification_sidecar_path(&interface_path),
                ));
            }
            let source_digest = product.original_native().execution_source_digest();
            if source_digest != product.execution_source().map(|graph| graph.digest()) {
                return Err(RecoveryArtifactError::InvalidCertifiedOwners(
                    certified_owners_path(&validation.digest(&product.certification_bytes)),
                ));
            }
            let interface = product.module_interface();
            if interface.producer_sha256() != toolchain_identity_sha256
                || interface.unit() != owner.unit
                || interface.module() != owner.module
                || interface.interface_bytes() != product.interface_bytes()
                || interface.package_imports_bytes() != product.package_imports_bytes()
            {
                return Err(RecoveryArtifactError::InvalidReference);
            }
            interfaces.push(ValidatedModuleInterface::admit(interface, validation)?);
            crate::host_work::checkpoint()?;
        }
        Ok(Self {
            products,
            source_graphs,
            interfaces,
            validation,
            inherited_interfaces: Vec::new(),
        })
    }

    pub(crate) fn validation(&mut self) -> &mut PackageInterfaceValidation {
        self.validation
    }

    pub(crate) fn include_interfaces(
        &mut self,
        producer: [u8; 32],
        entries: impl IntoIterator<
            Item = (
                crate::declaration_join::ExactModuleIdentity,
                Arc<crate::artifact_inventory::ArtifactEntry>,
            ),
        >,
    ) -> Result<(), RecoveryArtifactError> {
        for (owner, entry) in entries {
            crate::host_work::checkpoint()?;
            self.inherited_interfaces
                .push(ValidatedInterfaceInput::admit(
                    &owner,
                    entry,
                    producer,
                    self.validation,
                )?);
        }
        Ok(())
    }

    pub(crate) fn interface_entries(
        &self,
    ) -> impl Iterator<Item = &crate::artifact_inventory::ArtifactEntry> {
        self.inherited_interfaces
            .iter()
            .map(|input| input.entry.as_ref())
    }

    /// File-based compiler requests still consume canonical singleton frames.
    /// The resulting paths cannot serve as published recovery references.
    pub(crate) fn materialize_compiler_inputs(
        self,
        root: &Path,
        mode: MaterializationMode,
    ) -> Result<MaterializedCompilerInputs, RecoveryArtifactError> {
        let validation = self.validation;
        let mut products = Vec::with_capacity(self.products.len());
        for (product, interface) in self.products.iter().zip(&self.interfaces) {
            let owner = product.owner();
            let product_path = home_product_path(owner);
            let files =
                interface
                    .bytes
                    .materialize(root, validation, mode, InterfaceLayout::Compiler)?;
            #[cfg(test)]
            let before = validation.work();
            materialize_copy_with_validation(
                &root.join(&product_path),
                product.product_bytes(),
                &owner.product_sha256,
                mode,
                validation,
            )?;
            #[cfg(test)]
            record_native_materialization(
                (validation.hash_bytes - before.hash_bytes) as usize,
                (validation.written_bytes - before.written_bytes) as usize,
            );
            let certification_sha256 = product
                .original_native()
                .descriptor()
                .certification_sha256
                .ok_or(RecoveryArtifactError::InvalidReference)?;
            let certification_path = certified_owners_path(&certification_sha256);
            materialize_copy_with_validation(
                &root.join(&certification_path),
                product.certification_bytes(),
                &certification_sha256,
                mode,
                validation,
            )?;
            products.push(CompilerProductFiles {
                owner: owner.clone(),
                interface_path: files.interface_path,
                product_path,
                certification_path,
                certification_sha256,
            });
        }
        let mut interfaces = Vec::with_capacity(self.inherited_interfaces.len());
        for input in self.inherited_interfaces {
            interfaces.push(input.materialize(root, validation, mode)?);
        }
        Ok(MaterializedCompilerInputs {
            products,
            interfaces,
        })
    }

    fn publish(
        self,
        recovery_root: &Path,
        mode: MaterializationMode,
    ) -> Result<Vec<RecoveryArtifactRef>, RecoveryArtifactError> {
        let validation = self.validation;
        let owned = prepare_owned_directory(recovery_root, mode)?;
        for (digest, graph) in &self.source_graphs {
            let path = execution_source_path(digest);
            materialize_copy_with_validation(
                &owned.join(
                    path.file_name()
                        .ok_or(RecoveryArtifactError::InvalidReference)?,
                ),
                graph.bytes(),
                digest,
                mode,
                validation,
            )?;
        }
        let mut batch = Batch::default();
        let mut refs = Vec::with_capacity(self.products.len());
        for (product, interface) in self.products.iter().zip(&self.interfaces) {
            let owner = &product.owner;
            let certification_sha256 = product
                .original_native()
                .descriptor()
                .certification_sha256
                .ok_or(RecoveryArtifactError::InvalidReference)?;
            let parts = crate::certified_products::split_fragment_receipt(
                product.certification_bytes(),
                &validation.inventory,
            )
            .map_err(|error| {
                recovery_validation_error(error, RecoveryArtifactError::InvalidReference)
            })?;
            let header_sha256 = validation.digest(&parts.header);
            let execution_source =
                product
                    .execution_source()
                    .map(|graph| RecoveryExecutionSourceRef {
                        path: execution_source_path(&graph.digest()),
                        sha256: graph.digest(),
                        bytes: graph.bytes().len() as u64,
                    });
            let fragments =
                RecoveryFragments::prepare(&mut batch, product, parts.groups, validation)?;
            materialize_copy_with_validation(
                &recovery_root.join(header_path(&header_sha256)),
                &parts.header,
                &header_sha256,
                mode,
                validation,
            )?;
            refs.push(RecoveryArtifactRef {
                module_version: owner.module_version.0,
                product_sha256: owner.product_sha256,
                product_bytes: product.product_bytes().len() as u64,
                certification_bytes: product.certification_bytes().len() as u64,
                header_sha256,
                certification_sha256,
                fragments: Arc::new(fragments),
                package_interfaces: product
                    .original_native()
                    .package_interfaces()
                    .materialize(recovery_root, mode, validation)
                    .map_err(|error| {
                        recovery_validation_error(error, RecoveryArtifactError::InvalidReference)
                    })?,
                module_interface: interface.materialize(recovery_root, validation, mode)?,
                execution_source,
            });
        }
        batch.publish(&owned, mode, validation)?;
        if mode == MaterializationMode::Durable {
            File::open(&owned)?.sync_all()?;
        }
        Ok(refs)
    }
}

pub(crate) struct CompilerProductFiles {
    pub(crate) owner: CachedHomeOwner,
    pub(crate) interface_path: PathBuf,
    pub(crate) product_path: PathBuf,
    pub(crate) certification_path: PathBuf,
    pub(crate) certification_sha256: [u8; 32],
}

pub(crate) struct MaterializedCompilerInputs {
    pub(crate) products: Vec<CompilerProductFiles>,
    pub(crate) interfaces: Vec<MaterializedInterfaceInput>,
}

pub(crate) fn materialize_certified_products_with_validation(
    recovery_root: &Path,
    toolchain_identity_sha256: [u8; 32],
    products: &[CertifiedRecoveryProduct],
    validation: &mut PackageInterfaceValidation,
    mode: MaterializationMode,
) -> Result<Vec<RecoveryArtifactRef>, RecoveryArtifactError> {
    ValidatedCertifiedProducts::admit(toolchain_identity_sha256, products, validation)?
        .publish(recovery_root, mode)
}

/// Verify path confinement and both immutable bytes before using a durable
/// recovery ref. The captured bytes let a caller avoid a second unbound read.
pub fn verify_materialized_ref(
    recovery_root: &Path,
    reference: &RecoveryArtifactRef,
) -> Result<VerifiedRecoveryArtifact, RecoveryArtifactError> {
    verify_materialized_ref_with_work(
        recovery_root,
        reference,
        &mut RecoveryArtifactWork::default(),
    )
}

pub fn verify_materialized_ref_with_work(
    recovery_root: &Path,
    reference: &RecoveryArtifactRef,
    work: &mut RecoveryArtifactWork,
) -> Result<VerifiedRecoveryArtifact, RecoveryArtifactError> {
    with_recovery_artifact_verification(recovery_root, work, |verification| {
        verification.verify_home(reference)
    })
}

pub(crate) fn verify_materialized_ref_with_validation(
    recovery_root: &Path,
    reference: &RecoveryArtifactRef,
    validation: &mut PackageInterfaceValidation,
) -> Result<VerifiedRecoveryArtifact, RecoveryArtifactError> {
    let interface =
        recover_module_interface(recovery_root, &reference.module_interface, validation)?;
    verify_materialized_ref_with_module_interface(recovery_root, reference, &interface, validation)
}

pub(crate) fn verify_cached_candidate(
    root: &Path,
    reference: &RecoveryArtifactRef,
    validation: &mut PackageInterfaceValidation,
) -> Result<VerifiedRecoveryArtifact, RecoveryArtifactError> {
    let interface = recover_module_interface(root, &reference.module_interface, validation)?;
    verify_home(
        Reader::new(root, MaterializationMode::Scratch),
        reference,
        &interface,
        validation,
    )
}

pub(crate) fn verify_materialized_ref_with_module_interface(
    recovery_root: &Path,
    reference: &RecoveryArtifactRef,
    canonical: &crate::certified_products::CertifiedModuleInterface,
    validation: &mut PackageInterfaceValidation,
) -> Result<VerifiedRecoveryArtifact, RecoveryArtifactError> {
    verify_home(
        Reader::new(recovery_root, MaterializationMode::Durable),
        reference,
        canonical,
        validation,
    )
}

fn verify_home(
    mut reader: Reader<'_>,
    reference: &RecoveryArtifactRef,
    canonical: &crate::certified_products::CertifiedModuleInterface,
    validation: &mut PackageInterfaceValidation,
) -> Result<VerifiedRecoveryArtifact, RecoveryArtifactError> {
    let recovery_root = reader.root;
    let anchor = reference.interface();
    let owner = ref_owner(reference);
    anchor.validate_paths()?;
    if !canonical.matches_recovery_reference(&reference.module_interface) {
        return Err(RecoveryArtifactError::InvalidModuleCertificate(
            recovery_root.join(&reference.module_interface.certificate_path),
        ));
    }
    let interface_path = recovery_root.join(&anchor.interface_path);
    let package_imports_path = recovery_root.join(&anchor.package_imports_path);
    let certification_path = recovery_root.join(reference.header_path());
    let certification_bytes = reference
        .recover_certificate(&mut reader, validation)
        .map_err(classify_certification_path_error)?;
    let parsed = crate::certified_products::ParsedHomeCertification::parse(
        certification_bytes,
        &owner,
        validation,
    )
    .map_err(|error| {
        recovery_validation_error(
            error,
            RecoveryArtifactError::InvalidCertifiedOwners(certification_path.clone()),
        )
    })?;
    let package_interfaces = crate::certified_products::PackageInterfaceCustody::restore(
        recovery_root,
        &reference.package_interfaces,
        parsed.package_interface_seals(),
        validation,
    )
    .map_err(|error| recovery_validation_error(error, RecoveryArtifactError::InvalidReference))?;
    let certification = parsed
        .authenticate_with_custody(package_interfaces)
        .map_err(|error| {
            recovery_validation_error(
                error,
                RecoveryArtifactError::InvalidCertifiedOwners(certification_path.clone()),
            )
        })?;
    if certification.module_certificate_digest()
        != Some(reference.module_interface.certificate_sha256)
    {
        return Err(RecoveryArtifactError::InvalidCertifiedOwners(
            certification_path,
        ));
    }
    if certification.execution_source_digest()
        != reference
            .execution_source
            .as_ref()
            .map(|source| source.sha256)
    {
        return Err(RecoveryArtifactError::InvalidCertifiedOwners(
            certification_path,
        ));
    }
    let (coverage, fragments) = reference.fragments.parts();
    if certification.coverage() != coverage
        || !certification
            .fragments()
            .map(|fragment| fragment.body_sha256())
            .eq(fragments.iter().map(|fragment| &fragment.body_sha256))
    {
        return Err(RecoveryArtifactError::InvalidCertifiedOwners(
            certification_path,
        ));
    }
    let execution_source = reference
        .execution_source
        .as_ref()
        .map(|source| {
            verify_execution_source(
                recovery_root,
                source,
                anchor.toolchain_identity_sha256,
                &owner,
                validation,
            )
        })
        .transpose()?;
    let product_bytes =
        reference.recover_product(&mut reader, canonical.interface_bytes(), validation)?;
    reader.finish()?;
    Ok(VerifiedRecoveryArtifact {
        module_interface: canonical.clone(),
        reference: reference.clone(),
        interface_path,
        package_imports_path,
        certification,
        product_bytes,
        execution_source,
    })
}

/// Check a sealed Joined interface independently of retained implementation
/// products, returning the exact captured bytes used for rehydration.
pub fn verify_materialized_join(
    recovery_root: &Path,
    reference: &RecoveryJoinRef,
) -> Result<VerifiedRecoveryJoin, RecoveryArtifactError> {
    verify_materialized_join_with_work(
        recovery_root,
        reference,
        &mut RecoveryArtifactWork::default(),
    )
}

pub fn verify_materialized_join_with_work(
    recovery_root: &Path,
    reference: &RecoveryJoinRef,
    work: &mut RecoveryArtifactWork,
) -> Result<VerifiedRecoveryJoin, RecoveryArtifactError> {
    with_recovery_artifact_verification(recovery_root, work, |verification| {
        verification.verify_join(reference)
    })
}

pub(crate) fn verify_materialized_join_with_validation(
    recovery_root: &Path,
    reference: &RecoveryJoinRef,
    validation: &mut PackageInterfaceValidation,
) -> Result<VerifiedRecoveryJoin, RecoveryArtifactError> {
    reference.validate_paths()?;
    let interface_path = resolve_owned(recovery_root, &reference.interface_path)?;
    let interface_bytes = read_checked(
        &interface_path,
        &reference.skinny_iface_sha256,
        PACKAGE_INTERFACE_LIMIT,
        validation,
    )?;
    let package_imports_path = resolve_owned(recovery_root, &reference.package_imports_path)?;
    let package_imports_bytes = read_package_imports(
        &package_imports_path,
        Some(&reference.package_imports_sha256),
        &reference.unit,
        &reference.module,
        &reference.skinny_iface_sha256,
        validation,
    )?;
    if interface_bytes.len() as u64 != reference.interface_bytes
        || package_imports_bytes.len() as u64 != reference.package_imports_bytes
    {
        return Err(RecoveryArtifactError::InvalidReference);
    }
    Ok(VerifiedRecoveryJoin {
        reference: reference.clone(),
        interface_path,
        package_imports_path,
        interface_bytes,
        package_imports_bytes,
    })
}

// This consumer control accepts only an already compiler-certified product;
// it cannot create one or manufacture source/native authority.
#[cfg(test)]
pub(crate) fn check_entry_unsealed_input_observations(product: &CertifiedRecoveryProduct) {
    let root = tempfile::tempdir().unwrap();
    let certificate = root.path().join("original.census");
    let packages = root.path().join("original.packages");
    fs::write(&certificate, product.certification_bytes()).unwrap();
    fs::write(&packages, product.package_imports_bytes()).unwrap();
    let (_, observations) = PackageInterfaceValidation::capture_entry(
        root.path(),
        Arc::new(tidepool_repr::execution_schema::InventoryOperation::new(
            Default::default(),
        )),
        |validation| {
            let owner = product.owner();
            read_certification(&certificate, None, owner, validation)?;
            read_package_imports(
                &packages,
                None,
                &owner.unit,
                &owner.module,
                &owner.skinny_iface_sha256,
                validation,
            )?;
            Ok::<_, RecoveryArtifactError>(())
        },
    )
    .unwrap();
    let observed = observations.entry_owned_paths();
    assert!(
        observed.contains(Path::new("original.census")),
        "unsealed certification reader escaped capture"
    );
    assert!(
        observed.contains(Path::new("original.packages")),
        "unsealed package reader escaped capture"
    );
    observations
        .verify_entry_inventory(
            root.path(),
            &BTreeMap::from([
                (
                    PathBuf::from("original.census"),
                    hex(&Sha256::digest(product.certification_bytes()).into()),
                ),
                (
                    PathBuf::from("original.packages"),
                    hex(&Sha256::digest(product.package_imports_bytes()).into()),
                ),
            ]),
        )
        .unwrap();
    assert!(observations
        .verify_entry_inventory(root.path(), &BTreeMap::new())
        .is_err());
}

#[cfg(test)]
mod tests {
    use super::*;
    use ciborium::value::Value;
    use tidepool_repr::execution_schema::ModuleVersion;

    #[test]
    fn entry_observations_bind_consumed_bytes_before_manifest_and_refuse_escape() {
        let directory = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(directory.path()).unwrap();
        // This primitive control does not establish production reader coverage.
        for name in ["admitted.bin"] {
            let path = root.join(name);
            fs::write(&path, b"admitted").unwrap();
            let (bytes, observations) = PackageInterfaceValidation::capture_entry(
                &root,
                Arc::new(tidepool_repr::execution_schema::InventoryOperation::new(
                    Default::default(),
                )),
                |validation| read_admission_bytes(&path, 64, validation),
            )
            .unwrap();
            assert_eq!(bytes, b"admitted");
            let mut inventory =
                BTreeMap::from([(PathBuf::from(name), hex(&Sha256::digest(&bytes).into()))]);
            observations
                .verify_entry_inventory(&root, &inventory)
                .unwrap();
            observations
                .observe(&root, &mut Default::default())
                .unwrap();
            fs::write(&path, b"mutated-after-admission").unwrap();
            inventory.insert(
                PathBuf::from(name),
                hex(&Sha256::digest(b"mutated-after-admission").into()),
            );
            assert!(matches!(
                observations.verify_entry_inventory(&root, &inventory),
                Err(RecoveryArtifactError::DigestMismatch(_))
            ));
            assert!(matches!(
                observations.observe(&root, &mut Default::default()),
                Err(RecoveryArtifactError::DigestMismatch(_))
            ));
        }
        let inside_package = root.join("Package.hi");
        fs::write(&inside_package, b"package-interface").unwrap();
        let digest: [u8; 32] = Sha256::digest(b"package-interface").into();
        let (_, package_observations) = PackageInterfaceValidation::capture_entry(
            &root,
            Arc::new(tidepool_repr::execution_schema::InventoryOperation::new(
                Default::default(),
            )),
            |validation| validation.verify(&inside_package, &digest),
        )
        .unwrap();
        // The package reader issues an external witness role. Its physical
        // presence under raw still requires equality with the entry manifest.
        assert!(matches!(
            package_observations.verify_entry_inventory(&root, &BTreeMap::new()),
            Err(RecoveryArtifactError::DigestMismatch(_))
        ));
        package_observations
            .verify_entry_inventory(
                &root,
                &BTreeMap::from([(PathBuf::from("Package.hi"), hex(&digest))]),
            )
            .unwrap();
        #[cfg(unix)]
        {
            let aliases = tempfile::tempdir().unwrap();
            let alias = aliases.path().join("Package.hi");
            std::os::unix::fs::symlink(&inside_package, &alias).unwrap();
            let (_, alias_observations) = PackageInterfaceValidation::capture_entry(
                &root,
                Arc::new(tidepool_repr::execution_schema::InventoryOperation::new(
                    Default::default(),
                )),
                |validation| validation.verify(&alias, &digest),
            )
            .unwrap();
            let stale_inventory = BTreeMap::from([(PathBuf::from("Package.hi"), hex(&[42; 32]))]);
            assert!(matches!(
                alias_observations.verify_entry_inventory(&root, &stale_inventory),
                Err(RecoveryArtifactError::DigestMismatch(_))
            ));
            alias_observations
                .verify_entry_inventory(
                    &root,
                    &BTreeMap::from([(PathBuf::from("Package.hi"), hex(&digest))]),
                )
                .unwrap();
        }
        let external = tempfile::NamedTempFile::new().unwrap();
        fs::write(external.path(), b"not-owned-by-entry").unwrap();
        let (_, escaped) = PackageInterfaceValidation::capture_entry(
            &root,
            Arc::new(tidepool_repr::execution_schema::InventoryOperation::new(
                Default::default(),
            )),
            |validation| read_admission_bytes(external.path(), 64, validation),
        )
        .unwrap();
        assert!(matches!(
            escaped.verify_entry_inventory(&root, &BTreeMap::new()),
            Err(RecoveryArtifactError::InvalidReference)
        ));
        let path = root.join("conflicting-read");
        fs::write(&path, b"first").unwrap();
        let conflict = PackageInterfaceValidation::capture_entry(
            &root,
            Arc::new(tidepool_repr::execution_schema::InventoryOperation::new(
                Default::default(),
            )),
            |validation| {
                read_admission_bytes(&path, 64, validation)?;
                fs::write(&path, b"second")?;
                read_admission_bytes(&path, 64, validation)
            },
        );
        assert!(matches!(
            conflict,
            Err(RecoveryArtifactError::DigestMismatch(_))
        ));
    }

    #[cfg(unix)]
    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config { cases: 24, ..proptest::test_runner::Config::default() })]
        #[test]
        fn retained_observation_histories_match_fresh_file_oracle(
            history in proptest::collection::vec((0usize..3, 0u8..5), 1..16)
        ) {
            let run = tempfile::tempdir().unwrap();
            let source = tempfile::tempdir().unwrap();
            let external = tempfile::tempdir().unwrap();
            let iface = source.path().join("Join.hi");
            let package = external.path().join("Package.hi");
            fs::write(&iface, b"joined-original").unwrap();
            fs::write(&package, b"package-original").unwrap();
            let digest: [u8; 32] = Sha256::digest(b"joined-original").into();
            let package_digest: [u8; 32] = Sha256::digest(b"package-original").into();
            fs::write(package_sidecar_path(&iface), package_witness("home", "Joined", &digest,
                vec![["package-unit".into(), "Package".into(), package.display().to_string(), hex(&package_digest)]]
            )).unwrap();
            let interface = CertifiedJoinedInterface::from_certification(
                [1; 32], "home".into(), "Joined".into(),
                fs::read(&iface).unwrap(), fs::read(package_sidecar_path(&iface)).unwrap(),
            ).unwrap();
            drop(source);
            let reference = interface.materialize(run.path()).unwrap();
            let mut capture_work = RecoveryArtifactWork::default();
            let (_, observations) = capture_recovery_artifact_observations(run.path(), &mut capture_work,
                |verification| verification.verify_join(&reference)
            ).unwrap();
            let paths = [run.path().join(&reference.interface_path), run.path().join(&reference.package_imports_path), package];
            let originals = paths.iter().map(|path| fs::read(path).unwrap()).collect::<Vec<_>>();
            proptest::prop_assert_eq!(observations.observed.files.len(), 3);
            let other = tempfile::tempdir().unwrap();
            proptest::prop_assert!(observations.observe(other.path(), &mut Default::default()).is_err());
            for (index, operation) in history {
                let path = &paths[index];
                fs::remove_file(path).unwrap();
                match operation {
                    0 => fs::write(path, &originals[index]).unwrap(),
                    1 => {
                        let mut changed = originals[index].clone();
                        changed[0] ^= 1;
                        fs::write(path, changed).unwrap();
                    }
                    2 => {},
                    3 => {
                        let redirect = external.path().join("redirect");
                        fs::write(&redirect, &originals[index]).unwrap();
                        std::os::unix::fs::symlink(&redirect, path).unwrap();
                    }
                    4 => {
                        let replacement = path.with_extension("replacement");
                        fs::write(&replacement, &originals[index]).unwrap();
                        fs::rename(replacement, path).unwrap();
                    }
                    _ => unreachable!(),
                }
                // The oracle reads the exact issued bytes and path kind anew;
                // it shares neither a digest implementation nor observation state.
                let oracle = paths.iter().zip(&originals).enumerate().all(|(i, (path, bytes))| {
                    fs::read(path).is_ok_and(|actual| &actual == bytes)
                        && (i == 2 || fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.file_type().is_symlink()))
                });
                let mut work = RecoveryArtifactWork::default();
                let observed = observations.observe(run.path(), &mut work);
                proptest::prop_assert_eq!(observed.is_ok(), oracle, "operation={} file={}", operation, index);
                proptest::prop_assert_eq!(work.decoded_bytes, 0);
                if oracle {
                    proptest::prop_assert_eq!(work.hash_bytes, originals.iter().map(|bytes| bytes.len() as u64).sum::<u64>());
                }
                if path.try_exists().unwrap() { fs::remove_file(path).unwrap(); }
                fs::write(path, &originals[index]).unwrap();
                observations.observe(run.path(), &mut Default::default()).unwrap();
            }
        }
    }

    #[test]
    fn malformed_package_witness_and_admission_limits_remain_distinct() {
        use tidepool_repr::execution_schema::{
            InventoryDecodeLimits, InventoryOperation, ParseError,
        };
        let path = Path::new("owner.packages");
        let bytes = package_witness("home", "A", &[7; 32], vec![]);
        assert!(validate_package_imports(&bytes, "home", "A", &[7; 32], path).is_ok());
        let mut truncated = bytes.clone();
        truncated.pop();
        assert!(matches!(
            validate_package_imports(&truncated, "home", "A", &[7; 32], path),
            Err(RecoveryArtifactError::InvalidPackageImports(actual)) if actual == path
        ));
        let mut limited = PackageInterfaceValidation::with_inventory(Arc::new(
            InventoryOperation::new(InventoryDecodeLimits {
                max_work: 0,
                ..InventoryDecodeLimits::default()
            }),
        ));
        assert!(matches!(
            validate_package_imports_with_validation(
                &bytes,
                "home",
                "A",
                &[7; 32],
                path,
                &mut limited
            ),
            Err(RecoveryArtifactError::InventoryAccounting(
                RecoveryAdmissionFailure::Decode(ParseError::LimitExceeded(_))
            ))
        ));
    }

    #[test]
    fn package_interface_primary_causes_survive_recovery_and_classification() {
        use crate::certified_products::{
            certify_target_package_interfaces, package_validation_error, CertificationError,
            PackageInterfaceWitness,
        };
        use crate::failclass::{
            classify_compile, CompileFailureCause, CompilerEvidenceFailure, EvidenceReadCause,
            FailureClass, Phase,
        };
        use tidepool_repr::execution_schema::testing;

        fn check(
            error: CertificationError,
            path: &Path,
            expected: EvidenceReadCause,
            class: FailureClass,
        ) {
            let recovery =
                recovery_validation_error(error, RecoveryArtifactError::InvalidReference);
            match (&recovery, &expected) {
                (RecoveryArtifactError::Unavailable(actual), EvidenceReadCause::Unavailable)
                | (
                    RecoveryArtifactError::DigestMismatch(actual),
                    EvidenceReadCause::DigestMismatch,
                ) => assert_eq!(actual, path),
                (
                    RecoveryArtifactError::Unreadable {
                        path: actual,
                        error,
                    },
                    EvidenceReadCause::Unreadable,
                ) => {
                    assert_eq!(actual, path);
                    assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
                }
                _ => panic!("primary recovery cause changed: {recovery:?}"),
            }
            let failure = classify_compile(&crate::CompileError::CompilerEvidence(Box::new(
                package_validation_error(recovery),
            )));
            assert_eq!((failure.class, failure.phase), (class, Phase::Compile));
            assert!(failure.message.contains(path.to_str().unwrap()));
            let expected = CompileFailureCause::CompilerEvidence {
                failure: CompilerEvidenceFailure::Read {
                    path: path.to_path_buf(),
                    failure: expected,
                },
            };
            assert_eq!(failure.cause, Some(expected.clone()));
            let encoded = serde_json::to_vec(&expected).unwrap();
            assert_eq!(
                serde_json::from_slice::<CompileFailureCause>(&encoded).unwrap(),
                expected
            );
        }

        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("package");
        fs::create_dir(&parent).unwrap();
        let path = parent.join("Selected.hi");
        let bytes = b"selected package interface";
        fs::write(&path, bytes).unwrap();
        let target = Arc::new(testing::prepare(testing::wire_program()).unwrap());
        let packages = BTreeMap::from([(
            ("package-unit".into(), "Selected".into()),
            PackageInterfaceWitness {
                selected_path: path.clone(),
                sha256: Sha256::digest(bytes).into(),
            },
        )]);
        let admit = || certify_target_package_interfaces(&target, &packages);
        admit().unwrap();
        fs::write(&path, b"changed package interface").unwrap();
        check(
            admit().unwrap_err(),
            &path,
            EvidenceReadCause::DigestMismatch,
            FailureClass::VersionSkew,
        );
        fs::remove_file(&path).unwrap();
        check(
            admit().unwrap_err(),
            &path,
            EvidenceReadCause::Unavailable,
            FailureClass::Infra,
        );
        // A non-directory ancestor exercises inaccessible storage without
        // depending on the test account's permission capabilities.
        fs::remove_dir(&parent).unwrap();
        fs::write(&parent, b"not a directory").unwrap();
        check(
            admit().unwrap_err(),
            &path,
            EvidenceReadCause::Unreadable,
            FailureClass::Infra,
        );
        fs::remove_file(&parent).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::write(&path, bytes).unwrap();
        admit().unwrap();
    }

    #[test]
    fn missing_retained_custody_survives_recovery_and_diagnostic_boundaries() {
        let artifact = crate::artifact_inventory::ArtifactId([85; 32]);
        let recovery = recovery_validation_error(
            crate::certified_products::CertificationError::MissingRetainedCustody { artifact },
            RecoveryArtifactError::InvalidReference,
        );
        assert!(matches!(recovery,
            RecoveryArtifactError::MissingRetainedCustody { artifact: actual } if actual == artifact));
        for error in [
            crate::certified_products::CertificationError::MissingRetainedCustody { artifact },
            crate::certified_products::CertificationError::CapturedModulePayload(recovery),
        ] {
            let classified = crate::failclass::classify_compile(
                &crate::CompileError::CompilerEvidence(Box::new(error)),
            );
            assert_eq!(
                classified.class,
                crate::failclass::FailureClass::VersionSkew
            );
            assert_eq!(
                classified.cause,
                Some(crate::failclass::CompileFailureCause::CompilerEvidence {
                    failure: crate::failclass::CompilerEvidenceFailure::MissingRetainedCustody {
                        artifact
                    },
                })
            );
            let encoded = serde_json::to_value(&classified).unwrap();
            assert_eq!(
                encoded["cause"]["failure"]["kind"],
                "missing_retained_custody"
            );
            assert_eq!(
                encoded["cause"]["failure"]["artifact"],
                serde_json::to_value(artifact).unwrap()
            );
            let decoded: crate::failclass::CompilerEvidenceFailure =
                serde_json::from_value(encoded["cause"]["failure"].clone()).unwrap();
            assert_eq!(
                decoded,
                crate::failclass::CompilerEvidenceFailure::MissingRetainedCustody { artifact }
            );
        }
    }

    #[test]
    fn completed_source_refusal_survives_recovery_and_diagnostic_boundaries() {
        let input = PathBuf::from("/retained/source.hs");
        let failure = crate::cache::DependencyEvidenceFailure::Resolution {
            index: 85,
            reason: crate::cache::ResolutionWitnessFailure::NegativeCandidateUnavailable {
                index: 16,
            },
        };
        let recovery = recovery_validation_error(
            crate::certified_products::CertificationError::CompletedSourceEvidence {
                input: input.clone(),
                failure: Box::new(failure.clone()),
            },
            RecoveryArtifactError::InvalidReference,
        );
        let error = crate::CompileError::CompilerEvidence(Box::new(
            crate::certified_products::CertificationError::CapturedModulePayload(recovery),
        ));
        let classified = crate::failclass::classify_compile(&error);
        assert_eq!(classified.class, crate::failclass::FailureClass::Infra);
        assert_eq!(
            classified.cause,
            Some(crate::failclass::CompileFailureCause::CompilerEvidence {
                failure: crate::failclass::CompilerEvidenceFailure::SourceEvidence {
                    input,
                    failure
                },
            })
        );
    }

    #[test]
    fn evidence_read_size_refusal_preserves_path_and_bounds_without_artifact_loss() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("evidence.cbor");
        fs::write(&path, b"evidence").unwrap();
        let operation = tidepool_repr::execution_schema::InventoryOperation::new(
            tidepool_repr::execution_schema::InventoryDecodeLimits::default(),
        );
        assert_eq!(
            crate::certified_products::read_bounded_with_operation(&path, 8, &operation).unwrap(),
            b"evidence"
        );
        let error = crate::certified_products::read_bounded_with_operation(&path, 7, &operation)
            .unwrap_err();
        assert!(matches!(
            recovery_validation_error(error, RecoveryArtifactError::InvalidCertifiedOwners(path.clone())),
            RecoveryArtifactError::InventoryAccounting(RecoveryAdmissionFailure::EvidenceSize {
                path: actual_path, actual: 8, limit: 7
            }) if actual_path == path
        ));
        fs::remove_file(&path).unwrap();
        let error = crate::certified_products::read_bounded_with_operation(&path, 8, &operation)
            .unwrap_err();
        assert!(matches!(
            recovery_validation_error(error, RecoveryArtifactError::InvalidCertifiedOwners(path.clone())),
            RecoveryArtifactError::InvalidCertifiedOwners(actual) if actual == path
        ));
    }

    #[test]
    fn certificate_size_refusal_retains_its_original_format_and_bounds() {
        use tidepool_repr::execution_schema::{InventoryDecodeLimits, InventoryOperation};
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("owner.cert");
        let owner = CachedHomeOwner {
            unit: "home".into(),
            module: "A".into(),
            module_version: tidepool_repr::execution_schema::ModuleVersion([3; 32]),
            skinny_iface_sha256: [7; 32],
            product_sha256: [8; 32],
        };
        let bytes =
            crate::certified_products::encode_home_certification(&owner, &[], &BTreeMap::new())
                .unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(read_certification(
            &path,
            None,
            &owner,
            &mut PackageInterfaceValidation::default()
        )
        .is_ok());
        let limit = bytes.len() - 1;
        let mut limited = PackageInterfaceValidation::with_inventory(Arc::new(
            InventoryOperation::new(InventoryDecodeLimits {
                max_module_bytes: limit,
                ..InventoryDecodeLimits::default()
            }),
        ));
        assert!(matches!(
            read_certification(&path, None, &owner, &mut limited),
            Err(RecoveryArtifactError::InventoryAccounting(
                RecoveryAdmissionFailure::CertificateSize { format, actual, limit: bound }
            )) if format == crate::certified_products::CertificationFormat::HomeOwners
                && actual == bytes.len() && bound == limit
        ));
        let mut changed = bytes;
        changed.push(0);
        fs::write(&path, changed).unwrap();
        assert!(matches!(
            read_certification(&path, None, &owner, &mut PackageInterfaceValidation::default()),
            Err(RecoveryArtifactError::InvalidCertifiedOwners(actual)) if actual == path
        ));
    }

    #[test]
    fn overlapping_fragment_receipts_survive_cold_context_recovery_in_either_order() {
        use crate::artifact_inventory::ArtifactDescriptor;
        use crate::declaration_context::{ExactDeclarationContext, RecoveredArtifactAcquisition};
        use crate::exact_context::{hydrate_contexts, Materializer};
        use fvm_ipld_blockstore::{Blockstore, MemoryBlockstore};

        let dir = tempfile::tempdir().unwrap();
        let references = [vec![17], vec![17, 29]].map(|ordinals| {
            let product = crate::certified_products::tests::fixture_slice_product(
                "Overlapping",
                &ordinals,
                [7; 32],
            );
            materialize_certified_products(dir.path(), [7; 32], &[product])
                .unwrap()
                .remove(0)
        });
        let contexts = references.each_ref().map(|reference| {
            ExactDeclarationContext::capture_recovery(
                dir.path(),
                std::slice::from_ref(reference),
                &[],
                &[],
                vec![],
            )
            .unwrap()
        });
        let original_ids = references
            .each_ref()
            .map(|reference| ArtifactDescriptor::from_recovery_product(reference).id);
        let snapshots = contexts.each_ref().map(ExactDeclarationContext::snapshot);
        let introduced = snapshots[1]
            .selection()
            .artifact_ids_introduced(Some(snapshots[0].selection()))
            .unwrap();
        assert!(introduced.contains(&original_ids[1]));
        assert!(!introduced.contains(&original_ids[0]));
        let store = MemoryBlockstore::new();
        let mut writer = Materializer::new(&store);
        let first = writer.materialize_context(None, &snapshots[0]).unwrap();
        let second = writer
            .materialize_context(Some(&first), &snapshots[1])
            .unwrap();
        let roots = [first.root().clone(), second.root().clone()];
        assert_ne!(roots[0], roots[1]);
        for (cid, bytes) in writer.finish().unwrap().into_blocks() {
            store.put_keyed(&cid, &bytes).unwrap();
        }
        let decoded = hydrate_contexts(&store, &roots).unwrap();
        for order in [[0, 1], [1, 0]] {
            let mut acquisition = RecoveredArtifactAcquisition::new(dir.path());
            for index in order {
                let snapshot = decoded[index].snapshot();
                let graph = snapshot.graph_selection().unwrap();
                let restored = acquisition
                    .capture_bound(
                        std::slice::from_ref(&references[index]),
                        &[],
                        &[],
                        &[],
                        &contexts[index].artifact_view().descriptors(),
                        &graph.bindings,
                        &snapshot.binding_dependencies().unwrap(),
                    )
                    .unwrap()
                    .context_for_expected_snapshot(&roots[index], &decoded[index])
                    .unwrap();
                assert_eq!(restored.artifact_view().capture_graph_selection(), graph);
                let products = restored.recovery_products();
                assert_eq!(products.len(), 1);
                assert_eq!(
                    products[0].owner().product_sha256,
                    references[index].product_sha256
                );
                assert_eq!(
                    products[0].original_native().group(29).is_some(),
                    index == 1
                );
            }
        }
    }

    #[test]
    fn candidate_writes_and_recovery_acquisition_use_independent_stores() {
        use crate::artifact_inventory::ArtifactDescriptor;
        use crate::declaration_context::{
            ExactDeclarationContext, RecoveredArtifactAcquisition, RecoveryInventoryError,
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let publish = |mode| publish_fragment_fixture(root, &[17], mode).unwrap();
        let cached = publish(MaterializationMode::Scratch);
        let read_candidate = || verify_cached_candidate(root, &cached, &mut Default::default());
        read_candidate().unwrap();
        let db = root.join("artifacts").join(fragments::STORE);
        assert!(matches!(
            verify_materialized_ref(root, &cached),
            Err(RecoveryArtifactError::CertifiedOwnersUnavailable(path)) if path == db
        ));
        assert!(!db.exists());
        let retained = publish(MaterializationMode::Durable);
        assert_eq!(
            cached, retained,
            "physical placement cannot change identity"
        );
        let refs = std::slice::from_ref(&retained);
        let context =
            ExactDeclarationContext::capture_recovery(root, refs, &[], &[], vec![]).unwrap();
        let snapshot = context.snapshot();
        let graph = snapshot.graph_selection().unwrap();
        let acquire = || {
            let mut stage = RecoveredArtifactAcquisition::new(root)
                .stage_inputs(refs, &[], &[], &[])
                .unwrap();
            stage.capture_bound(
                refs,
                &[],
                &[],
                &[],
                &context.artifact_view().descriptors(),
                &graph.bindings,
                &snapshot.binding_dependencies().unwrap(),
            )
        };
        acquire().unwrap();
        let [body, _] = &retained.fragment_fixtures(root)[0];
        let original = body.read().unwrap();
        body.remove();
        assert_eq!(publish(MaterializationMode::Scratch), retained);
        read_candidate().unwrap();
        let id = ArtifactDescriptor::from_recovery_product(&retained).id;
        assert!(
            matches!(acquire(), Err(RecoveryInventoryError::Artifacts(losses))
            if matches!(losses.as_slice(), [(owner, RecoveryArtifactError::FragmentUnavailable(key))]
                if *owner == id && *key == body.key))
        );
        body.replace(&original);
        acquire().unwrap();
        let [_, witness] = &cached.fragment_fixtures_in(root, MaterializationMode::Scratch)[0];
        witness.remove();
        assert!(matches!(read_candidate(),
            Err(RecoveryArtifactError::FragmentUnavailable(key)) if key == witness.key));
        acquire().unwrap();
    }

    #[test]
    fn recovery_file_count_is_independent_of_group_count() {
        use crate::certified_products::tests::fixture_slice_product;
        let materialize = |groups| {
            let root = tempfile::tempdir().unwrap();
            let producer = [7; 32];
            let ordinals = (1..=groups).collect::<Vec<u32>>();
            let product = fixture_slice_product("Shared", &ordinals, producer);
            let references =
                materialize_certified_products(root.path(), producer, &[product]).unwrap();
            assert_eq!(references[0].fragments.parts().1.len(), groups as usize);
            fs::read_dir(root.path().join("artifacts")).unwrap().count()
        };
        assert_eq!(materialize(1), materialize(128));
    }

    #[test]
    fn extending_selection_preserves_earlier_fragment_and_exact_receipts() {
        use crate::certified_products::tests::fixture_slice_product;
        let run = tempfile::tempdir().unwrap();
        let producer = [7; 32];
        let issue = |ordinals: &[u32]| {
            let product = fixture_slice_product("Shared", ordinals, producer);
            let reference = materialize_certified_products(
                run.path(),
                producer,
                std::slice::from_ref(&product),
            )
            .unwrap()
            .remove(0);
            (product, reference)
        };
        let (a, first) = issue(&[17]);
        let (_, earlier) = capture_recovery_artifact_observations(
            run.path(),
            &mut Default::default(),
            |verification| verification.verify_home(&first),
        )
        .unwrap();
        assert_eq!(earlier.observed.fragments.len(), 2);
        let db = rusqlite::Connection::open(run.path().join("artifacts").join(fragments::STORE))
            .unwrap();
        db.execute_batch(
            "
            CREATE TABLE installed AS SELECT kind, digest FROM fragments;
            CREATE TRIGGER refuse_updates BEFORE UPDATE ON fragments
            BEGIN SELECT RAISE(ABORT, 'immutable fragment updated'); END;
            CREATE TRIGGER refuse_rewrites AFTER INSERT ON fragments
            WHEN EXISTS(SELECT 1 FROM installed WHERE kind=new.kind AND digest=new.digest)
            BEGIN SELECT RAISE(ABORT, 'immutable fragment rewritten'); END;
        ",
        )
        .unwrap();
        let (ab, second) = issue(&[17, 29]);
        let count: usize = db
            .query_row("SELECT count(*) FROM fragments", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 4, "two bodies and their witnesses");
        let first_pair = &first.fragment_fixtures(run.path())[0];
        let pairs = second.fragment_fixtures(run.path());
        assert_eq!(first_pair, &pairs[0]);
        earlier
            .observe(run.path(), &mut Default::default())
            .unwrap();
        db.execute_batch("DROP TRIGGER refuse_updates; DROP TRIGGER refuse_rewrites")
            .unwrap();
        drop(db);
        assert_ne!(first.header_sha256, second.header_sha256);
        assert_eq!(first.module_interface, second.module_interface);
        assert_eq!(first.interface(), second.interface());
        assert!(fs::read_dir(run.path().join("artifacts"))
            .unwrap()
            .all(|entry| {
                let path = entry.unwrap().path();
                !path.to_string_lossy().ends_with(".products.cbor")
                    && path.extension().is_none_or(|ext| ext != "owners")
            }));
        assert_ne!(first.product_sha256, second.product_sha256);
        assert_ne!(first.certification_sha256, second.certification_sha256);
        for (reference, expected) in [(&first, &a), (&second, &ab)] {
            let verified = verify_materialized_ref(run.path(), reference).unwrap();
            assert_eq!(verified.product_bytes(), expected.product_bytes());
            assert_eq!(
                verified.certification_bytes(),
                expected.certification_bytes()
            );
        }
        let [later, later_witness] = &pairs[1];
        let witness = later_witness.read().unwrap();
        let mut damaged = witness.clone();
        damaged[0] ^= 1;
        later_witness.replace(&damaged);
        assert!(matches!(
            verify_materialized_ref(run.path(), &second),
            Err(RecoveryArtifactError::FragmentMismatch(key)) if key == later_witness.key
        ));
        later_witness.remove();
        assert!(matches!(
            verify_materialized_ref(run.path(), &second),
            Err(RecoveryArtifactError::FragmentUnavailable(key)) if key == later_witness.key
        ));
        earlier
            .observe(run.path(), &mut Default::default())
            .unwrap();
        assert!(verify_materialized_ref(run.path(), &first).is_ok());
        later_witness.replace(&witness);

        let mut swapped = second.clone();
        assert!(Arc::ptr_eq(&swapped.fragments, &second.fragments));
        let RecoveryFragments::Selected(rows) = Arc::make_mut(&mut swapped.fragments) else {
            panic!("selected receipt")
        };
        rows.swap(0, 1);
        assert!(matches!(
            verify_materialized_ref(run.path(), &swapped),
            Err(RecoveryArtifactError::CertifiedOwnersDigestMismatch(_))
        ));
        let (_, extended) = capture_recovery_artifact_observations(
            run.path(),
            &mut Default::default(),
            |verification| verification.verify_home(&second),
        )
        .unwrap();
        later.replace(&first_pair[0].read().unwrap());
        assert!(
            matches!(extended.observe(run.path(), &mut Default::default()),
            Err(RecoveryArtifactError::FragmentMismatch(key)) if key == later.key)
        );
        assert!(matches!(
            verify_materialized_ref(run.path(), &second),
            Err(RecoveryArtifactError::FragmentMismatch(key)) if key == later.key
        ));
        later.remove();
        assert!(
            matches!(extended.observe(run.path(), &mut Default::default()),
            Err(RecoveryArtifactError::FragmentUnavailable(key)) if key == later.key)
        );
        earlier
            .observe(run.path(), &mut Default::default())
            .unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &second),
            Err(RecoveryArtifactError::FragmentUnavailable(key)) if key == later.key
        ));
        assert_eq!(
            verify_materialized_ref(run.path(), &first)
                .unwrap()
                .product_bytes(),
            a.product_bytes(),
        );
    }

    #[test]
    fn same_native_owner_preserves_distinct_source_context_certificates() {
        let source = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let (first_graph, originals) = crate::execution_source::test_prepared_graph(source.path());
        let second_graph = crate::execution_source::test_graph_with_large_origin(&first_graph, 80);
        assert_ne!(first_graph.digest(), second_graph.digest());
        let products = [first_graph, second_graph].map(|graph| graph_product(&originals[0], graph));
        assert_eq!(products[0].owner(), products[1].owner());
        assert_eq!(products[0].home_code_owner(), products[1].home_code_owner());
        assert_ne!(products[0].artifact_id(), products[1].artifact_id());
        assert_ne!(
            products[0].certification_bytes(),
            products[1].certification_bytes()
        );
        let references = products.each_ref().map(|product| {
            materialize_certified_products(run.path(), [7; 32], std::slice::from_ref(product))
                .unwrap()
                .remove(0)
        });
        assert_eq!(
            references[0].interface().interface_path,
            references[1].interface().interface_path
        );
        assert_eq!(references[0].fragments, references[1].fragments);
        assert_ne!(references[0].header_path(), references[1].header_path());
        for (reference, product) in references.iter().zip(&products) {
            let recovered = crate::declaration_context::ExactDeclarationContext::capture_recovery(
                run.path(),
                std::slice::from_ref(reference),
                &[],
                &[],
                vec![],
            )
            .unwrap();
            for requested in &products {
                assert_eq!(
                    requested.is_retained_by(recovered.artifact_view()),
                    requested.certification_bytes() == product.certification_bytes(),
                    "the same module bytes cannot stand in for a different source receipt",
                );
            }

            let verified = verify_materialized_ref(run.path(), reference).unwrap();
            assert_eq!(
                verified.certification_bytes(),
                product.certification_bytes()
            );
            assert_eq!(
                reference.certification_sha256,
                <[u8; 32]>::from(Sha256::digest(product.certification_bytes()))
            );
        }
        let mut substituted = references[0].clone();
        substituted.header_sha256 = references[1].header_sha256;
        substituted.certification_bytes = references[1].certification_bytes;
        substituted.certification_sha256 = references[1].certification_sha256;
        assert!(matches!(
            verify_materialized_ref(run.path(), &substituted),
            Err(RecoveryArtifactError::InvalidCertifiedOwners(_))
        ));
        fs::write(run.path().join(&references[0].header_path()), b"corrupt").unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &references[0]),
            Err(RecoveryArtifactError::CertifiedOwnersDigestMismatch(_))
        ));
        assert!(matches!(
            materialize_certified_products(run.path(), [7; 32], &products[..1]),
            Err(RecoveryArtifactError::DigestMismatch(_))
        ));
        assert!(verify_materialized_ref(run.path(), &references[1]).is_ok());
    }

    #[test]
    fn execution_source_sidecar_is_shared_and_verified_once() {
        let source = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let (graph, originals) =
            crate::execution_source::test_prepared_graph_with_interfaces(source.path(), |module| {
                format!("{module} iface").into_bytes()
            });
        let owners = originals
            .iter()
            .map(|original| original.owner.clone())
            .collect::<Vec<_>>();
        let products = originals[..2]
            .iter()
            .map(|original| graph_product(original, Arc::clone(&graph)))
            .collect::<Vec<_>>();
        let mut materialization = PackageInterfaceValidation::default();
        let references = materialize_certified_products_with_validation(
            run.path(),
            [7; 32],
            &products,
            &mut materialization,
            MaterializationMode::Durable,
        )
        .unwrap();
        assert_eq!(materialization.home_witness_validations, 0);
        assert_eq!(
            references[0].execution_source,
            references[1].execution_source
        );
        assert_eq!(
            fs::read_dir(run.path().join("artifacts"))
                .unwrap()
                .filter(|entry| {
                    entry
                        .as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("execution-")
                })
                .count(),
            1
        );
        let mut validation = PackageInterfaceValidation::default();
        let first =
            verify_materialized_ref_with_validation(run.path(), &references[0], &mut validation)
                .unwrap();
        let second =
            verify_materialized_ref_with_validation(run.path(), &references[1], &mut validation)
                .unwrap();
        assert!(Arc::ptr_eq(
            first.execution_source.as_ref().unwrap(),
            second.execution_source.as_ref().unwrap()
        ));
        assert_eq!(validation.execution_sources.len(), 1);
        assert_eq!(validation.home_witness_validations, references.len());
        let mut graph_validation = PackageInterfaceValidation::default();
        for (reference, owner) in references.iter().zip(&owners) {
            verify_execution_source(
                run.path(),
                reference.execution_source.as_ref().unwrap(),
                [7; 32],
                owner,
                &mut graph_validation,
            )
            .unwrap();
        }
        assert_eq!(graph_validation.hash_bytes, graph.bytes().len() as u64);
        assert_eq!(graph_validation.retained_graph_bytes, graph.bytes().len());
        let mut uncaptured = PackageInterfaceValidation {
            retained_package_bytes: PACKAGE_VALIDATION_RETAIN_LIMIT,
            ..Default::default()
        };
        for (reference, owner) in references.iter().zip(&owners) {
            verify_execution_source(
                run.path(),
                reference.execution_source.as_ref().unwrap(),
                [7; 32],
                owner,
                &mut uncaptured,
            )
            .unwrap();
        }
        assert!(uncaptured.execution_sources.is_empty());
        assert_eq!(uncaptured.hash_bytes, 2 * graph.bytes().len() as u64);
        fs::remove_file(source.path().join("A.hs")).unwrap();
        assert!(verify_materialized_ref(run.path(), &references[0]).is_ok());
        let mut mismatched = references[0].clone();
        mismatched.execution_source = None;
        assert!(verify_materialized_ref(run.path(), &mismatched).is_err());
        let path = run
            .path()
            .join(&references[0].execution_source.as_ref().unwrap().path);
        fs::write(&path, b"corrupt").unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &references[0]),
            Err(RecoveryArtifactError::DigestMismatch(_))
        ));
        fs::remove_file(&path).unwrap();
        assert!(
            verify_materialized_ref(run.path(), &references[0]).is_err(),
            "a declared but missing supplement is corruption"
        );
    }

    #[test]
    fn execution_source_sidecar_rejects_wrong_owner_producer_and_malformed_bytes() {
        let source = tempfile::tempdir().unwrap();
        let run = tempfile::tempdir().unwrap();
        let (graph, owners) = crate::execution_source::test_graph(source.path());
        let owned = prepare_owned_directory(run.path(), MaterializationMode::Scratch).unwrap();
        let reference = RecoveryExecutionSourceRef {
            path: execution_source_path(&graph.digest()),
            bytes: graph.bytes().len() as u64,
            sha256: graph.digest(),
        };
        fs::write(
            owned.join(reference.path.file_name().unwrap()),
            graph.bytes(),
        )
        .unwrap();
        let mut other = owners[0].clone();
        other.module_version = ModuleVersion([99; 32]);
        assert!(verify_execution_source(
            run.path(),
            &reference,
            [7; 32],
            &other,
            &mut PackageInterfaceValidation::default()
        )
        .is_err());
        assert!(verify_execution_source(
            run.path(),
            &reference,
            [8; 32],
            &owners[0],
            &mut PackageInterfaceValidation::default()
        )
        .is_err());
        let digest = Sha256::digest(b"malformed").into();
        let malformed = RecoveryExecutionSourceRef {
            path: execution_source_path(&digest),
            bytes: b"malformed".len() as u64,
            sha256: digest,
        };
        fs::write(
            owned.join(malformed.path.file_name().unwrap()),
            b"malformed",
        )
        .unwrap();
        assert!(verify_execution_source(
            run.path(),
            &malformed,
            [7; 32],
            &owners[0],
            &mut PackageInterfaceValidation::default()
        )
        .is_err());
    }

    #[test]
    fn package_import_v2_marker_is_not_a_file_and_refuses_legacy_or_unknown_identity() {
        let bytes = package_witness("main", "Owner", &[7; 32], vec![]);
        let mut value: Value = ciborium::de::from_reader(bytes.as_slice()).unwrap();
        value.as_array_mut().unwrap()[4] = Value::Array(vec![Value::Array(vec![
            text("primitive"),
            text("ghc-prim"),
            text("GHC.Prim"),
        ])]);
        let encode = |value: &Value| {
            let mut bytes = Vec::new();
            ciborium::ser::into_writer(value, &mut bytes).unwrap();
            bytes
        };
        let path = Path::new("marker.packages");
        assert!(
            validate_package_imports(&encode(&value), "main", "Owner", &[7; 32], path)
                .unwrap()
                .is_empty()
        );
        assert!(
            validate_package_imports(&encode(&value), "main", "AnotherOwner", &[7; 32], path)
                .is_err()
        );
        assert!(
            validate_package_imports(&encode(&value), "main", "Owner", &[8; 32], path).is_err()
        );
        let mut legacy = value.clone();
        legacy.as_array_mut().unwrap()[1] = text("1");
        legacy.as_array_mut().unwrap().pop();
        assert!(
            matches!(validate_package_imports(&encode(&legacy), "main", "Owner", &[7; 32], path), Err(RecoveryArtifactError::UnsupportedPackageImportsVersion { found, .. }) if found == "1")
        );
        let mut unknown = value.clone();
        unknown.as_array_mut().unwrap()[4].as_array_mut().unwrap()[0]
            .as_array_mut()
            .unwrap()[2] = text("GHC.Prim.Ext");
        assert!(matches!(
            validate_package_imports(&encode(&unknown), "main", "Owner", &[7; 32], path),
            Err(RecoveryArtifactError::InvalidPackageImports(_))
        ));
        unknown.as_array_mut().unwrap()[4].as_array_mut().unwrap()[0]
            .as_array_mut()
            .unwrap()[0] = text("unknown");
        assert!(matches!(
            validate_package_imports(&encode(&unknown), "main", "Owner", &[7; 32], path),
            Err(RecoveryArtifactError::InvalidPackageImports(_))
        ));
    }

    mod process_helpers {
        use super::*;

        #[cfg(target_os = "linux")]
        #[test]
        #[ignore = "fault-injection child; invoked by materialization_modes_preserve_durable_sync"]
        fn materialization_sync_fault_child() {
            let root = PathBuf::from(std::env::var_os("MATERIALIZATION_FAULT_ROOT").unwrap());
            let mode = match std::env::var("MATERIALIZATION_FAULT_MODE")
                .unwrap()
                .as_str()
            {
                "scratch" => MaterializationMode::Scratch,
                "durable" => MaterializationMode::Durable,
                other => panic!("unknown materialization mode {other}"),
            };
            let digest: [u8; 32] = Sha256::digest(b"owned").into();
            let operation = std::env::var("MATERIALIZATION_OPERATION").unwrap();
            if operation == "fragments" {
                let ordinals: &[u32] = match std::env::var("MATERIALIZATION_FAULT_KIND")
                    .unwrap()
                    .as_str()
                {
                    "database-fail" => &[17],
                    "database-crash" => &[17, 29],
                    _ => unreachable!(),
                };
                let result = publish_fragment_fixture(&root, ordinals, mode);
                assert!(
                    matches!(&result, Err(RecoveryArtifactError::Unreadable { path, .. })
                    if path == &root.join("artifacts").join(fragments::STORE)),
                    "{result:?}"
                );
                return;
            }
            let result = if operation == "copy" {
                materialize_copy(&root.join("value"), b"owned", &digest, mode)
                    .map_err(|error| error.to_string())
            } else {
                use crate::declaration_context::ExactDeclarationContext;
                use crate::declaration_join::ExactModuleIdentity;
                let producer = b"materialization-test-producer";
                let value = Arc::new(
                    CertifiedValueInterface::from_checked_compilation(
                        Sha256::digest(producer).into(),
                        ExactModuleIdentity {
                            unit: "main".into(),
                            module: "Tidepool.Session.Val.G1".into(),
                        },
                        b"owned".to_vec(),
                        package_witness("main", "Tidepool.Session.Val.G1", &digest, Vec::new()),
                        Vec::new(),
                    )
                    .unwrap(),
                );
                let empty = Arc::new(ExactDeclarationContext::new(&[], &[], Vec::new()).unwrap());
                let context = Arc::new(
                    (*empty)
                        .clone()
                        .extend_program_value_interface(value)
                        .unwrap(),
                );
                match operation.as_str() {
                    "request" => context
                        .prepare_compilation(&root.join("request"), producer)
                        .map(|_| ()),
                    "public" => context.materialize(&root).map(|_| ()),
                    "inspection" => {
                        let directory = tempfile::tempdir_in(&root).unwrap();
                        context.materialize_scratch(&directory).map(|_| ())
                    }
                    other => panic!("unknown operation {other}"),
                }
                .map_err(|error| error.to_string())
            };
            let expected_ok = std::env::var("MATERIALIZATION_EXPECT_OK").unwrap() == "yes";
            assert_eq!(result.is_ok(), expected_ok, "{result:?}");
            if expected_ok && operation == "copy" {
                assert_eq!(fs::read(root.join("value")).unwrap(), b"owned");
                assert_eq!(fs::read_dir(root).unwrap().count(), 1);
            }
        }
    }
    #[cfg(target_os = "linux")]
    #[allow(
        clippy::disallowed_methods,
        reason = "short synchronous C fault-library compilation"
    )]
    fn sync_fault_library(directory: &Path) -> PathBuf {
        use std::process::Command;
        let source = directory.join("fault.c");
        fs::write(
            &source,
            include_str!("../tests/fixtures/materialization-fault.c"),
        )
        .unwrap();
        let library = directory.join("fault.so");
        assert!(Command::new("cc")
            .args(["-shared", "-fPIC", "-Wall", "-Werror"])
            .arg(source)
            .arg("-o")
            .arg(&library)
            .arg("-ldl")
            .status()
            .unwrap()
            .success());
        library
    }

    fn publish_fragment_fixture(
        root: &Path,
        ordinals: &[u32],
        mode: MaterializationMode,
    ) -> Result<RecoveryArtifactRef, RecoveryArtifactError> {
        let producer = [7; 32];
        let product =
            crate::certified_products::tests::fixture_slice_product("Shared", ordinals, producer);
        let mut references = materialize_certified_products_with_validation(
            root,
            producer,
            &[product],
            &mut PackageInterfaceValidation::default(),
            mode,
        )?;
        Ok(references.remove(0))
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "short synchronous fault-injection child"
    )]
    fn durable_fragment_hits_require_sync_and_interrupted_extensions_recover() {
        let temporary = tempfile::tempdir().unwrap();
        let library = sync_fault_library(temporary.path());
        let root = temporary.path().canonicalize().unwrap();
        let db = root.join("artifacts").join(fragments::STORE);
        let child = |fault| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "recovery_artifacts::tests::process_helpers::materialization_sync_fault_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env("LD_PRELOAD", &library)
                .env("MATERIALIZATION_FAULT_ROOT", &root)
                .env("MATERIALIZATION_FAULT_DATABASE", &db)
                .env("MATERIALIZATION_FAULT_KIND", fault)
                .env("MATERIALIZATION_FAULT_LOG", root.join("syncs"))
                .env("MATERIALIZATION_FAULT_MODE", "durable")
                .env("MATERIALIZATION_OPERATION", "fragments")
                .output()
                .unwrap()
        };
        let first = publish_fragment_fixture(&root, &[17], MaterializationMode::Durable).unwrap();
        let refused = child("database-fail");
        assert!(
            refused.status.success()
                && String::from_utf8_lossy(&refused.stdout).contains("1 passed; 0 failed"),
            "{refused:?}"
        );
        let durable = publish_fragment_fixture(&root, &[17], MaterializationMode::Durable).unwrap();
        assert_eq!(first, durable);
        let interrupted = child("database-crash");
        assert_eq!(interrupted.status.code(), Some(86), "{interrupted:?}");
        assert!(db.with_extension("sqlite-journal").is_file());
        verify_materialized_ref(&root, &durable).unwrap();
        let count: usize =
            rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap()
                .query_row("SELECT count(*) FROM fragments", [], |row| row.get(0))
                .unwrap();
        assert_eq!(
            count, 2,
            "only the original fragment and its witness survived"
        );
        let retry =
            publish_fragment_fixture(&root, &[17, 29], MaterializationMode::Durable).unwrap();
        verify_materialized_ref(&root, &retry).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "short synchronous fault-injection child"
    )]
    fn materialization_modes_preserve_durable_sync() {
        use std::process::Command;
        let temporary = tempfile::tempdir().unwrap();
        let library = sync_fault_library(temporary.path());
        for (index, (operation, mode, existing, fault, ok, file_syncs, directory_syncs)) in [
            ("copy", "scratch", false, "trace", true, 0, 0),
            ("copy", "durable", false, "trace", true, 2, 2),
            ("copy", "scratch", true, "trace", true, 0, 0),
            ("copy", "durable", true, "trace", true, 1, 1),
            ("copy", "scratch", false, "file", true, 0, 0),
            ("copy", "durable", false, "file", false, 1, 0),
            ("copy", "scratch", true, "directory", true, 0, 0),
            ("copy", "durable", true, "directory", false, 1, 1),
            ("request", "scratch", false, "file", true, 0, 0),
            ("public", "durable", false, "trace", true, 4, 6),
            ("public", "durable", false, "directory", false, 0, 1),
            ("inspection", "scratch", false, "directory", true, 0, 0),
        ]
        .into_iter()
        .enumerate()
        {
            let root = temporary.path().join(index.to_string());
            fs::create_dir(&root).unwrap();
            if existing {
                // A readable winner is deliberately not an established durable receipt.
                fs::write(root.join("value"), b"owned").unwrap();
            }
            let log = temporary.path().join(format!("syncs-{index}"));
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "recovery_artifacts::tests::process_helpers::materialization_sync_fault_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env("LD_PRELOAD", &library)
                .env("MATERIALIZATION_FAULT_ROOT", &root)
                .env("MATERIALIZATION_FAULT_KIND", fault)
                .env("MATERIALIZATION_FAULT_LOG", &log)
                .env("MATERIALIZATION_FAULT_MODE", mode)
                .env("MATERIALIZATION_OPERATION", operation)
                .env("MATERIALIZATION_EXPECT_OK", if ok { "yes" } else { "no" })
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed; 0 failed"),
                "{operation}/{mode}/{existing}/{fault}: {stdout} {}",
                String::from_utf8_lossy(&output.stderr),
            );
            let syncs = fs::read_to_string(log).unwrap_or_default();
            assert_eq!(
                syncs.lines().filter(|line| *line == "file").count(),
                file_syncs
            );
            assert_eq!(
                syncs.lines().filter(|line| *line == "directory").count(),
                directory_syncs,
            );
        }
    }

    mod measurements {
        use super::*;

        #[test]
        #[ignore = "requires an exact retained original declaration packet"]
        fn retained_original_durable_copy_cost() {
            use std::time::Instant;

            fn io_counters() -> (u64, u64, u64) {
                let counters = fs::read_to_string("/proc/thread-self/io").unwrap();
                let value = |key: &str| {
                    counters
                        .lines()
                        .find_map(|line| line.strip_prefix(key))
                        .unwrap()
                        .trim()
                        .parse::<u64>()
                        .unwrap()
                };
                (value("wchar:"), value("syscw:"), value("write_bytes:"))
            }

            let packet =
                PathBuf::from(std::env::var_os("TIDEPOOL_PACKAGE_VALIDATION_PACKET").unwrap());
            for (name, repetitions) in [
                ("original.hi", vec![1, 10, 100]),
                ("module-products.cbor", vec![2]),
            ] {
                let bytes = fs::read(packet.join(name)).unwrap();
                let digest: [u8; 32] = Sha256::digest(&bytes).into();
                for count in repetitions {
                    let root = tempfile::tempdir().unwrap();
                    let destination = root.path().join(name);
                    let creation_before = io_counters();
                    let creation_started = Instant::now();
                    durable_copy(&destination, &bytes, &digest).unwrap();
                    let creation_elapsed = creation_started.elapsed();
                    let creation_after = io_counters();
                    println!(
                        "DURABLE_COPY_CREATE_COST {}",
                        serde_json::json!({
                            "artifact": name, "artifact_sha256": hex(&digest), "artifact_bytes": bytes.len(),
                            "following_existing_repetitions": count, "nanoseconds": creation_elapsed.as_nanos(),
                            "thread_wchar": creation_after.0-creation_before.0, "thread_write_syscalls": creation_after.1-creation_before.1,
                            "thread_write_bytes": creation_after.2-creation_before.2,
                            "qualification": "first creation plus full verification and durability, measured separately from reuse"
                        })
                    );
                    let before = io_counters();
                    let started = Instant::now();
                    for _ in 0..count {
                        durable_copy(&destination, &bytes, &digest).unwrap();
                    }
                    let elapsed = started.elapsed();
                    let after = io_counters();
                    assert_eq!(fs::read(&destination).unwrap(), bytes);
                    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
                    println!(
                        "DURABLE_COPY_COST {}",
                        serde_json::json!({
                            "artifact": name, "artifact_sha256": hex(&digest), "artifact_bytes": bytes.len(),
                            "existing_repetitions": count, "nanoseconds": elapsed.as_nanos(),
                            "thread_wchar": after.0-before.0, "thread_write_syscalls": after.1-before.1,
                            "thread_write_bytes": after.2-before.2,
                            "qualification": "actual captured payload; first publication excluded, exact existing path reused; no compiler/native authority issued"
                        })
                    );
                }
            }
        }
    }
    #[test]
    fn materialization_modes_existing_payload_refuses_wrong_digest_bytes_and_symlink() {
        for mode in [MaterializationMode::Scratch, MaterializationMode::Durable] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("owned.cbor");
            let digest: [u8; 32] = Sha256::digest(b"owned").into();
            materialize_copy(&path, b"owned", &digest, mode).unwrap();
            materialize_copy(&path, b"owned", &digest, mode).unwrap();
            assert!(matches!(
                materialize_copy(&path, b"owned", &[0; 32], mode),
                Err(RecoveryArtifactError::DigestMismatch(_))
            ));
            fs::write(&path, b"other").unwrap();
            assert!(matches!(
                materialize_copy(&path, b"owned", &digest, mode),
                Err(RecoveryArtifactError::DigestMismatch(_))
            ));
            assert_eq!(fs::read(&path).unwrap(), b"other");
            fs::write(&path, b"different-length").unwrap();
            assert!(materialize_copy(&path, b"owned", &digest, mode).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"different-length");
            #[cfg(unix)]
            {
                let target = root.path().join("target.cbor");
                fs::write(&target, b"owned").unwrap();
                fs::remove_file(&path).unwrap();
                std::os::unix::fs::symlink(&target, &path).unwrap();
                assert!(matches!(
                    materialize_copy(&path, b"owned", &digest, mode),
                    Err(RecoveryArtifactError::InvalidReference)
                ));
                assert_eq!(fs::read(&target).unwrap(), b"owned");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn materialization_modes_nonregular_fifo_refuses_without_blocking() {
        for mode in [MaterializationMode::Scratch, MaterializationMode::Durable] {
            use std::os::unix::ffi::OsStrExt;
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("fifo");
            let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            // SAFETY: the C string is terminated and valid for the call; the path
            // is a new entry in this test's private directory.
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            let digest: [u8; 32] = Sha256::digest(b"owned").into();
            assert!(matches!(
                materialize_copy(&path, b"owned", &digest, mode),
                Err(RecoveryArtifactError::InvalidReference)
            ));
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
            assert!(matches!(
                materialize_copy(root.path(), b"owned", &digest, mode),
                Err(RecoveryArtifactError::InvalidReference)
            ));
        }
    }

    #[test]
    fn materialization_modes_racing_publishers_verify_the_actual_winner() {
        for mode in [MaterializationMode::Scratch, MaterializationMode::Durable] {
            use std::sync::{Arc, Barrier};
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("same.cbor");
            let digest: [u8; 32] = Sha256::digest(b"owned").into();
            let barrier = Arc::new(Barrier::new(2));
            let threads: Vec<_> = (0..2)
                .map(|_| {
                    let path = path.clone();
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        barrier.wait();
                        materialize_copy(&path, b"owned", &digest, mode)
                    })
                })
                .collect();
            for thread in threads {
                thread.join().unwrap().unwrap();
            }
            assert_eq!(fs::read(&path).unwrap(), b"owned");
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);

            let path = root.path().join("mixed.cbor");
            let barrier = Arc::new(Barrier::new(2));
            let wrong = {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    tidepool_atomic_write::write_durable_new(&path, b"other").unwrap()
                })
            };
            let correct = {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    materialize_copy(&path, b"owned", &digest, mode)
                })
            };
            if wrong.join().unwrap() {
                assert!(matches!(
                    correct.join().unwrap(),
                    Err(RecoveryArtifactError::DigestMismatch(_))
                ));
                assert_eq!(fs::read(&path).unwrap(), b"other");
            } else {
                correct.join().unwrap().unwrap();
                assert_eq!(fs::read(&path).unwrap(), b"owned");
            }
            assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
        }
    }

    #[test]
    fn package_payload_read_work_does_not_depend_on_optional_expected_digest() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Owner.hi.packages");
        let bytes = package_witness("main", "Owner", &[7; 32], vec![]);
        fs::write(&path, &bytes).unwrap();
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        for expected in [None, Some(&digest)] {
            let mut work = RecoveryArtifactWork::default();
            let actual = with_artifact_work(&mut work, |validation| {
                read_package_imports(&path, expected, "main", "Owner", &[7; 32], validation)
            })
            .unwrap();
            assert_eq!(actual, bytes);
            assert_eq!(work.read_bytes, bytes.len() as u64);
            assert_eq!(work.decoded_bytes, bytes.len() as u64);
            assert_eq!(work.written_bytes, 0);
            assert_eq!(
                work.hash_bytes,
                if expected.is_some() {
                    bytes.len() as u64
                } else {
                    0
                }
            );
        }
    }

    #[test]
    fn artifact_work_counts_consumed_bytes_and_preserves_validation_boundaries() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("payload");
        let bytes = b"abc";
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        let mut work = RecoveryArtifactWork::default();
        with_artifact_work(&mut work, |validation| {
            materialize_copy_with_validation(
                &path,
                bytes,
                &digest,
                MaterializationMode::Scratch,
                validation,
            )
        })
        .unwrap();
        assert_eq!(
            work.hash_bytes, 3,
            "new file verification hashes exactly the stored bytes"
        );
        assert_eq!(work.read_bytes, 3);
        assert_eq!(work.written_bytes, 3);
        assert_eq!(work.decoded_bytes, 0);
        with_artifact_work(&mut work, |validation| {
            materialize_copy_with_validation(
                &path,
                bytes,
                &digest,
                MaterializationMode::Scratch,
                validation,
            )
        })
        .unwrap();
        assert_eq!(work.hash_bytes, 6, "existing bytes are freshly verified");
        assert_eq!(work.read_bytes, 6);
        assert_eq!(
            work.written_bytes, 3,
            "existing materialization performs no payload write"
        );
        let refused = with_artifact_work(&mut work, |validation| {
            materialize_copy_with_validation(
                &path,
                bytes,
                &[0; 32],
                MaterializationMode::Scratch,
                validation,
            )
        });
        assert!(matches!(
            refused,
            Err(RecoveryArtifactError::DigestMismatch(_))
        ));
        assert_eq!(
            work.hash_bytes, 9,
            "a refused digest still consumed actual hash input"
        );
        fs::write(&path, b"").unwrap();
        assert!(with_artifact_work(&mut work, |validation| {
            materialize_copy_with_validation(
                &path,
                bytes,
                &digest,
                MaterializationMode::Scratch,
                validation,
            )
        })
        .is_err());
        assert_eq!(work.hash_bytes, 9, "length refusal precedes hashing");
        assert_eq!(work.read_bytes, 9);
        assert_eq!(work.written_bytes, 3);
        fs::write(&path, bytes).unwrap();
        let mut cached = PackageInterfaceValidation::default();
        cached.verify(&path, &digest).unwrap();
        cached.verify(&path, &digest).unwrap();
        assert_eq!(
            cached.hash_bytes, 3,
            "existing within-stage capture avoids a second hash"
        );
        assert_eq!(
            cached.read_bytes, 3,
            "stage capture also avoids another payload read"
        );
        let mut uncached = PackageInterfaceValidation::default();
        uncached.verify_with_budget(&path, &digest, 0).unwrap();
        uncached.verify_with_budget(&path, &digest, 0).unwrap();
        assert_eq!(
            uncached.hash_bytes, 6,
            "budget fallback measures both real file hashes"
        );
    }

    #[test]
    fn package_validation_authenticates_captured_bytes_without_reopening_issuing_path() {
        let root = tempfile::tempdir().unwrap();
        let issuing_path = root.path().join("removed-preparing-output/package.hi");
        let physical_path = root.path().join("retained-package.hi");
        let bytes: Arc<[u8]> = Arc::from(&b"captured package interface"[..]);
        fs::write(&physical_path, &bytes).unwrap();
        let expected: [u8; 32] = Sha256::digest(&bytes).into();
        let before = package_interface_io();
        let operation = Arc::new(tidepool_repr::execution_schema::InventoryOperation::new(
            Default::default(),
        ));
        let (_, observations) =
            PackageInterfaceValidation::capture_entry(root.path(), operation, |validation| {
                validation.verify_captured_file(
                    &issuing_path,
                    &physical_path,
                    &expected,
                    CapturedFile::Unverified(&bytes),
                )?;
                assert_eq!(validation.work().hash_bytes, bytes.len() as u64);
                validation.verify_receipt_interface(&issuing_path, &expected)?;
                assert!(matches!(
                    validation.verify(&issuing_path, &expected),
                    Err(RecoveryArtifactError::Unavailable(path)) if path == issuing_path
                ));
                validation.retained_package_bytes = PACKAGE_VALIDATION_RETAIN_LIMIT;
                let uncached = root.path().join("another-issuing-output/package.hi");
                validation.verify_captured_file(
                    &uncached,
                    &physical_path,
                    &expected,
                    CapturedFile::Unverified(&bytes),
                )?;
                validation.verify_receipt_interface(&uncached, &expected)?;
                assert_eq!(
                    validation.retained_package_bytes,
                    PACKAGE_VALIDATION_RETAIN_LIMIT
                );
                assert!(matches!(
                    validation.verify_captured_file(
                        &issuing_path,
                        &physical_path,
                        &expected,
                        CapturedFile::Unverified(&Arc::from(&b"corrupt"[..]))
                    ),
                    Err(RecoveryArtifactError::DigestMismatch(_))
                ));
                Ok::<_, RecoveryArtifactError>(())
            })
            .unwrap();
        assert!(!issuing_path.exists());
        assert_eq!(package_interface_io(), before);
        assert!(!observations.observed.files.contains_key(&issuing_path));
        let observed = &observations.observed.files[&physical_path];
        assert_eq!(observed.sha256, expected);
        assert_eq!(observed.bytes, bytes.len() as u64);
        assert!(observed.owned);
    }

    #[test]
    fn package_validation_stage_keeps_one_capture_and_refuses_conflicting_digest() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("package.hi");
        fs::write(&path, b"first").unwrap();
        let first: [u8; 32] = Sha256::digest(b"first").into();
        let second: [u8; 32] = Sha256::digest(b"second").into();
        let mut stage = PackageInterfaceValidation::default();
        stage.verify(&path, &first).unwrap();
        fs::write(&path, b"second").unwrap();
        stage.verify(&path, &first).unwrap();
        assert_eq!(stage.captured[&path].bytes.as_ref(), b"first");
        assert!(matches!(
            stage.verify(&path, &second),
            Err(RecoveryArtifactError::DigestMismatch(_))
        ));
        assert!(PackageInterfaceValidation::default()
            .verify(&path, &first)
            .is_err());
        PackageInterfaceValidation::default()
            .verify(&path, &second)
            .unwrap();
    }

    #[test]
    fn package_validation_new_stage_rechecks_path_and_inode_replacement() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("package.hi");
        let replacement = root.path().join("replacement.hi");
        fs::write(&path, b"first").unwrap();
        fs::write(&replacement, b"other").unwrap();
        let first: [u8; 32] = Sha256::digest(b"first").into();
        let mut stage = PackageInterfaceValidation::default();
        stage.verify(&path, &first).unwrap();
        fs::rename(&replacement, &path).unwrap();
        stage.verify(&path, &first).unwrap();
        assert!(PackageInterfaceValidation::default()
            .verify(&path, &first)
            .is_err());
        #[cfg(unix)]
        {
            fs::write(&replacement, b"first").unwrap();
            fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&replacement, &path).unwrap();
            PackageInterfaceValidation::default()
                .verify(&path, &first)
                .unwrap();
            fs::write(&replacement, b"other").unwrap();
            assert!(PackageInterfaceValidation::default()
                .verify(&path, &first)
                .is_err());
        }
    }

    #[test]
    fn package_validation_budget_falls_back_to_fresh_reads() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("package.hi");
        fs::write(&path, b"first").unwrap();
        let first: [u8; 32] = Sha256::digest(b"first").into();
        let mut stage = PackageInterfaceValidation::default();
        stage.verify_with_budget(&path, &first, 0).unwrap();
        assert!(stage.captured.is_empty());
        fs::write(&path, b"other").unwrap();
        assert!(stage.verify_with_budget(&path, &first, 0).is_err());
        assert_eq!(stage.retained_package_bytes, 0);
    }

    #[test]
    fn package_validation_keeps_regular_file_and_size_bounds() {
        let root = tempfile::tempdir().unwrap();
        let mut stage = PackageInterfaceValidation::default();
        assert!(stage.verify(root.path(), &[0; 32]).is_err());
        assert!(stage.verify(Path::new("relative.hi"), &[0; 32]).is_err());
        assert!(stage
            .verify(&root.path().join("absent.hi"), &[0; 32])
            .is_err());
        let path = root.path().join("oversized.hi");
        File::create(&path)
            .unwrap()
            .set_len(PACKAGE_INTERFACE_LIMIT + 1)
            .unwrap();
        assert!(stage.verify(&path, &[0; 32]).is_err());
        assert!(stage.captured.is_empty());
    }

    fn text(value: impl Into<String>) -> ciborium::value::Value {
        ciborium::value::Value::Text(value.into())
    }

    fn package_witness(
        unit: &str,
        module: &str,
        iface_sha256: &[u8; 32],
        roots: Vec<[String; 4]>,
    ) -> Vec<u8> {
        let root_values = roots
            .into_iter()
            .map(|root| ciborium::value::Value::Array(root.into_iter().map(text).collect()))
            .collect();
        let value = ciborium::value::Value::Array(vec![
            text("TPPKGROOTS"),
            text("2"),
            ciborium::value::Value::Array(vec![text(unit), text(module), text(hex(iface_sha256))]),
            ciborium::value::Value::Array(root_values),
            Value::Array(vec![]),
        ]);
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&value, &mut bytes).unwrap();
        bytes
    }

    fn write_interface_and_sidecar(
        interface: &Path,
        unit: &str,
        module: &str,
        contents: &[u8],
    ) -> [u8; 32] {
        fs::write(interface, contents).unwrap();
        let iface_sha256: [u8; 32] = Sha256::digest(contents).into();
        fs::write(
            package_sidecar_path(interface),
            package_witness(unit, module, &iface_sha256, Vec::new()),
        )
        .unwrap();
        iface_sha256
    }

    fn materialization_product(
        module: &str,
        version: u8,
        interface: &[u8],
        literal: &[u8],
    ) -> CertifiedRecoveryProduct {
        crate::certified_products::fixture_finalized_product(
            crate::certified_products::tests::original_groups_fixture_in_unit_with_sites(
                "home",
                module,
                vec![(7, vec![])],
                version,
                &BTreeMap::new(),
                interface.to_vec(),
                &BTreeMap::new(),
                literal,
            ),
            [1; 32],
        )
    }

    fn graph_product(
        original: &crate::execution_source::PreparedExecutionSourceOriginal,
        graph: Arc<crate::execution_source::CertifiedExecutionSourceGraph>,
    ) -> CertifiedRecoveryProduct {
        let owner = &original.owner;
        let packages = package_witness(
            &owner.unit,
            &owner.module,
            &owner.skinny_iface_sha256,
            vec![],
        );
        let canonical = crate::certified_products::fixture_interface_bytes(
            [7; 32],
            &owner.unit,
            &owner.module,
            original.interface.clone(),
            packages.clone(),
        );
        let seal = crate::certified_products::encode_home_certification_with_module(
            owner,
            &[],
            &BTreeMap::new(),
            &BTreeMap::new(),
            Sha256::digest(canonical.certificate_bytes()).into(),
        )
        .unwrap();
        let seal = crate::certified_products::bind_home_execution_source(
            &seal,
            owner,
            graph.digest(),
            &mut PackageInterfaceValidation::default(),
        )
        .unwrap();
        let draft = OriginalDraft::from_certification(
            owner.clone(),
            original.interface.clone(),
            original.product.clone(),
            packages,
            seal,
        )
        .with_module_interface(canonical)
        .unwrap()
        .with_execution_source(graph)
        .unwrap();
        crate::certified_products::certify_original_draft_with_validation(
            draft,
            &mut PackageInterfaceValidation::default(),
        )
        .unwrap()
    }

    fn package_materialization_product(package: &Path) -> CertifiedRecoveryProduct {
        let interface = b"iface".to_vec();
        let product = tidepool_test_data::prepared_encode::encode_module_products(&[
            tidepool_repr::execution_schema::RawModuleProduct {
                unit: "home".into(),
                module: "A".into(),
                interface: interface.clone(),
                groups: vec![],
            },
        ]);
        let owner = CachedHomeOwner {
            unit: "home".into(),
            module: "A".into(),
            module_version: ModuleVersion([3; 32]),
            skinny_iface_sha256: Sha256::digest(&interface).into(),
            product_sha256: Sha256::digest(&product).into(),
        };
        let packages = package_witness(
            &owner.unit,
            &owner.module,
            &owner.skinny_iface_sha256,
            vec![[
                "base-unit".into(),
                "Data.Base".into(),
                package.display().to_string(),
                hex(&Sha256::digest(fs::read(package).unwrap()).into()),
            ]],
        );
        let canonical = crate::certified_products::fixture_interface_bytes(
            [1; 32],
            &owner.unit,
            &owner.module,
            interface.clone(),
            packages.clone(),
        );
        let seal = crate::certified_products::encode_home_certification_with_module(
            &owner,
            &[],
            &BTreeMap::new(),
            &BTreeMap::new(),
            Sha256::digest(canonical.certificate_bytes()).into(),
        )
        .unwrap();
        let draft = OriginalDraft::from_certification(owner, interface, product, packages, seal)
            .with_module_interface(canonical)
            .unwrap();
        crate::certified_products::certify_original_draft_with_validation(
            draft,
            &mut PackageInterfaceValidation::default(),
        )
        .unwrap()
    }

    #[test]
    fn canonical_recovery_requires_exact_package_interface_references() {
        let root = tempfile::tempdir().unwrap();
        let interface_bytes = b"canonical-only".to_vec();
        let digest = Sha256::digest(&interface_bytes).into();
        let interface = crate::certified_products::fixture_interface_bytes(
            [1; 32],
            "home",
            "CanonicalOnly",
            interface_bytes,
            package_witness("home", "CanonicalOnly", &digest, vec![]),
        );
        let reference = materialize_module_interface(
            root.path(),
            &interface,
            &mut PackageInterfaceValidation::default(),
            MaterializationMode::Durable,
        )
        .unwrap();
        assert!(reference.package_interfaces.is_empty());
        assert!(interface.matches_recovery_reference(&reference));
        let restored = recover_module_interface(
            root.path(),
            &reference,
            &mut PackageInterfaceValidation::default(),
        )
        .unwrap();
        assert_eq!(restored, interface);

        let mut old = serde_json::to_value(&reference).unwrap();
        old.as_object_mut().unwrap().remove("package_interfaces");
        assert!(serde_json::from_value::<RecoveryModuleInterfaceRef>(old).is_err());

        let mut unrelated = reference;
        unrelated
            .package_interfaces
            .push(crate::certified_products::RecoveryPackageInterfaceRef {
                unit: "foreign".into(),
                module: "Unrelated".into(),
                path: PathBuf::from("package-code/unrelated.hi"),
                sha256: [9; 32],
            });
        assert!(!interface.matches_recovery_reference(&unrelated));
        assert!(matches!(
            recover_module_interface(
                root.path(),
                &unrelated,
                &mut PackageInterfaceValidation::default(),
            ),
            Err(RecoveryArtifactError::InvalidReference)
        ));
    }

    #[test]
    fn materialized_pair_is_confined_and_checksum_verified() {
        let run = tempfile::tempdir().unwrap();
        let product = materialization_product("A", 3, b"iface", b"product");
        let refs = materialize_certified_products(run.path(), [1; 32], &[product]).unwrap();
        let verified = verify_materialized_ref(run.path(), &refs[0]).unwrap();
        assert_eq!(verified.interface_bytes(), b"iface");
        assert!(!verified.package_imports_bytes().is_empty());
        assert!(!verified.certification_bytes().is_empty());
        assert_eq!(
            <[u8; 32]>::from(Sha256::digest(verified.certification_bytes())),
            verified.reference.certification_sha256
        );
        assert!(verified
            .reference
            .interface()
            .package_imports_path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".hi.packages")));
        let mut escaped = refs[0].clone();
        escaped.module_interface.interface.interface_path = PathBuf::from("../outside");
        assert!(matches!(
            verify_materialized_ref(run.path(), &escaped),
            Err(RecoveryArtifactError::InvalidReference)
        ));
        let mut empty_slice = serde_json::to_value(&refs[0]).unwrap();
        empty_slice["fragments"] = serde_json::json!({"Selected": []});
        assert!(serde_json::from_value::<RecoveryArtifactRef>(empty_slice).is_err());
        let mut misplaced = refs[0].clone();
        misplaced.fragments = Arc::new(RecoveryFragments::Selected(
            refs[0].fragments.parts().1.to_vec(),
        ));
        assert!(matches!(
            verify_materialized_ref(run.path(), &misplaced),
            Err(RecoveryArtifactError::InvalidCertifiedOwners(_))
        ));
        misplaced = refs[0].clone();
        misplaced.certification_sha256 = [99; 32];
        assert!(matches!(
            verify_materialized_ref(run.path(), &misplaced),
            Err(RecoveryArtifactError::CertifiedOwnersDigestMismatch(_))
        ));
        let [row, _] = &verified.reference.fragment_fixtures(run.path())[0];
        let body = row.read().unwrap();
        row.replace(b"tampered");
        assert!(matches!(
            verify_materialized_ref(run.path(), &refs[0]),
            Err(RecoveryArtifactError::FragmentMismatch(key)) if key == row.key
        ));
        row.replace(&body);
        fs::write(&verified.package_imports_path, b"tampered").unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &refs[0]),
            Err(RecoveryArtifactError::DigestMismatch(_))
        ));
        fs::write(
            &verified.package_imports_path,
            verified.package_imports_bytes(),
        )
        .unwrap();
        let header = run.path().join(verified.reference.header_path());
        fs::remove_file(&header).unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &refs[0]),
            Err(RecoveryArtifactError::CertifiedOwnersUnavailable(_))
        ));
        fs::write(&header, b"tampered").unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &refs[0]),
            Err(RecoveryArtifactError::CertifiedOwnersDigestMismatch(_))
        ));
        let mut legacy = serde_json::to_value(&refs[0]).unwrap();
        let record = legacy.as_object_mut().unwrap();
        record.remove("header_sha256");
        record.remove("certification_sha256");
        assert!(serde_json::from_value::<RecoveryArtifactRef>(legacy).is_err());
    }

    #[test]
    fn historical_custody_does_not_satisfy_a_join_requiring_installed_bytes() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let package = source.path().join("base.hi");
        fs::write(&package, b"original").unwrap();
        let product = package_materialization_product(&package);
        let join = CertifiedJoinedInterface::from_certification(
            [1; 32],
            "home".into(),
            "A".into(),
            product.interface_bytes().to_vec(),
            product.package_imports_bytes().to_vec(),
        )
        .unwrap()
        .materialize(root.path())
        .unwrap();
        let reference = materialize_certified_products(root.path(), [1; 32], &[product])
            .unwrap()
            .remove(0);
        let after_recovery = || {
            let mut validation = PackageInterfaceValidation::default();
            verify_materialized_ref_with_validation(root.path(), &reference, &mut validation)
                .unwrap();
            verify_materialized_join_with_validation(root.path(), &join, &mut validation)
        };
        after_recovery().unwrap();
        fs::remove_file(&package).unwrap();
        for result in [
            verify_materialized_join(root.path(), &join),
            after_recovery(),
        ] {
            assert!(
                matches!(result, Err(RecoveryArtifactError::Unavailable(path)) if path == package)
            );
        }
        fs::write(&package, b"replacement").unwrap();
        for result in [
            verify_materialized_join(root.path(), &join),
            after_recovery(),
        ] {
            assert!(
                matches!(result, Err(RecoveryArtifactError::DigestMismatch(path)) if path == package)
            );
        }
    }

    #[test]
    fn independent_historical_package_versions_restore_in_either_order() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let package = source.path().join("base.hi");
        let refs = [b"old", b"new"].map(|bytes| {
            fs::write(&package, bytes).unwrap();
            let product = package_materialization_product(&package);
            materialize_certified_products(root.path(), [1; 32], &[product])
                .unwrap()
                .remove(0)
        });
        for [first, second] in [[0, 1], [1, 0]] {
            let mut validation = PackageInterfaceValidation::default();
            for index in [first, second] {
                let restored = verify_materialized_ref_with_validation(
                    root.path(),
                    &refs[index],
                    &mut validation,
                )
                .unwrap();
                assert_eq!(
                    restored.module_interface().certificate_sha256(),
                    refs[index].module_interface.certificate_sha256
                );
            }
            validation
                .verify(&package, &Sha256::digest(b"new").into())
                .unwrap();
        }
    }

    #[test]
    fn canonical_receipts_reuse_the_interface_across_distinct_package_witnesses() {
        let source = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let products = ["one.hi", "two.hi"].map(|name| {
            let package = source.path().join(name);
            fs::write(&package, b"same package interface").unwrap();
            package_materialization_product(&package)
        });
        assert_eq!(products[0].interface_bytes(), products[1].interface_bytes());
        assert_ne!(
            products[0].package_imports_bytes(),
            products[1].package_imports_bytes()
        );
        let refs = products.each_ref().map(|product| {
            materialize_certified_products(root.path(), [1; 32], std::slice::from_ref(product))
                .unwrap()
                .remove(0)
        });
        assert_eq!(
            refs[0].interface().interface_path,
            refs[1].interface().interface_path
        );
        assert_ne!(
            refs[0].interface().package_imports_path,
            refs[1].interface().package_imports_path
        );
        assert_ne!(
            refs[0].module_interface.certificate_sha256,
            refs[1].module_interface.certificate_sha256
        );
        drop(source);
        let compiler_root = tempfile::tempdir().unwrap();
        let compiler = products.each_ref().map(|product| {
            let mut validation = PackageInterfaceValidation::default();
            ValidatedCertifiedProducts::admit(
                [1; 32],
                std::slice::from_ref(product),
                &mut validation,
            )
            .unwrap()
            .materialize_compiler_inputs(compiler_root.path(), MaterializationMode::Scratch)
            .unwrap()
            .products
            .remove(0)
        });
        assert_ne!(compiler[0].interface_path, compiler[1].interface_path);
        for (files, expected) in compiler.iter().zip(&products) {
            let interface_path = compiler_root.path().join(&files.interface_path);
            assert_eq!(
                fs::read(&interface_path).unwrap(),
                expected.interface_bytes()
            );
            assert_eq!(
                fs::read(package_sidecar_path(&interface_path)).unwrap(),
                expected.package_imports_bytes()
            );
        }
        let mut validation = PackageInterfaceValidation::default();
        let restored = refs.each_ref().map(|reference| {
            verify_materialized_ref_with_validation(root.path(), reference, &mut validation)
                .unwrap()
        });
        for (verified, expected) in restored.iter().zip(&products) {
            assert_eq!(
                verified.package_imports_bytes(),
                expected.package_imports_bytes()
            );
            assert_eq!(
                verified.certification_bytes(),
                expected.certification_bytes()
            );
        }
        let held = restored.each_ref().map(|verified| {
            verified
                .module_interface()
                .package_interfaces()
                .get(&("base-unit".into(), "Data.Base".into()))
                .unwrap()
                .bytes()
        });
        assert!(Arc::ptr_eq(held[0], held[1]));
        let blob = root
            .path()
            .join(&refs[0].module_interface.package_interfaces[0].path);
        fs::remove_file(&blob).unwrap();
        assert!(matches!(
            verify_materialized_ref_with_validation(root.path(), &refs[1], &mut validation),
            Err(RecoveryArtifactError::Unavailable(path)) if path == blob
        ));
    }

    #[test]
    fn same_interface_bytes_keep_distinct_home_owner_certificates() {
        let run = tempfile::tempdir().unwrap();
        let products = [
            materialization_product("A", 3, b"same iface", b"first product"),
            materialization_product("A", 4, b"same iface", b"first product"),
            materialization_product("A", 3, b"same iface", b"second product"),
        ];
        assert_eq!(products[0].product_bytes(), products[1].product_bytes());
        assert_ne!(products[0].product_bytes(), products[2].product_bytes());
        let references = products.each_ref().map(|product| {
            materialize_certified_products(run.path(), [1; 32], std::slice::from_ref(product))
                .unwrap()
                .remove(0)
        });
        assert_eq!(
            references[0].interface().interface_path,
            references[1].interface().interface_path
        );
        assert_ne!(references[0].header_path(), references[1].header_path());
        assert_eq!(
            references[0].interface().interface_path,
            references[2].interface().interface_path
        );
        for (reference, product) in references.iter().zip(&products) {
            let verified = verify_materialized_ref(run.path(), reference).unwrap();
            assert_eq!(
                verified.certification_bytes(),
                product.certification_bytes()
            );
            assert_eq!(verified.product_bytes(), product.product_bytes());
        }
    }

    #[test]
    fn conflicting_witness_cannot_replace_an_existing_owner_reference() {
        let run = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let product = materialization_product("A", 3, b"same iface", b"same product");
        let first =
            materialize_certified_products(run.path(), [1; 32], std::slice::from_ref(&product))
                .unwrap()
                .remove(0);
        let original = verify_materialized_ref(run.path(), &first).unwrap();
        assert_eq!(
            materialize_certified_products(run.path(), [1; 32], std::slice::from_ref(&product))
                .unwrap()
                .remove(0),
            first
        );
        let package = source.path().join("base.hi");
        fs::write(&package, b"package interface").unwrap();
        let changed = package_witness(
            "home",
            "A",
            &product.owner().skinny_iface_sha256,
            vec![[
                "base-unit".into(),
                "Data.Base".into(),
                package.display().to_string(),
                hex(&Sha256::digest(b"package interface").into()),
            ]],
        );
        let draft = OriginalDraft::from_certification(
            product.owner().clone(),
            product.interface_bytes().to_vec(),
            product.product_bytes().to_vec(),
            changed,
            product.certification_bytes().to_vec(),
        );
        assert!(matches!(
            draft.with_module_interface(product.module_interface().clone()),
            Err(RecoveryArtifactError::InvalidReference)
        ));
        let retained = verify_materialized_ref(run.path(), &first).unwrap();
        assert_eq!(
            retained.package_imports_bytes(),
            original.package_imports_bytes()
        );
        assert_eq!(
            retained.certification_bytes(),
            original.certification_bytes()
        );
    }

    #[test]
    fn joined_interface_has_no_dummy_product() {
        let run = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let iface = source.path().join("Join.hi");
        write_interface_and_sidecar(&iface, "home", "Joined", b"joined");
        let interface = CertifiedJoinedInterface::from_certification(
            [1; 32],
            "home".into(),
            "Joined".into(),
            fs::read(&iface).unwrap(),
            fs::read(package_sidecar_path(&iface)).unwrap(),
        )
        .unwrap();
        drop(source);
        let reference = interface.materialize(run.path()).unwrap();
        let verified = verify_materialized_join(run.path(), &reference).unwrap();
        assert_eq!(verified.interface_bytes, b"joined");
        assert!(!verified.package_imports_bytes.is_empty());
        assert_eq!(reference.interface_path.extension().unwrap(), "hi");
        let mut escaped = reference.clone();
        escaped.interface_path = PathBuf::from("../outside");
        assert!(matches!(
            verify_materialized_join(run.path(), &escaped),
            Err(RecoveryArtifactError::InvalidReference)
        ));
        fs::write(&verified.package_imports_path, b"corrupt").unwrap();
        assert!(matches!(
            verify_materialized_join(run.path(), &reference),
            Err(RecoveryArtifactError::DigestMismatch(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn materialization_rejects_redirected_artifact_directory_before_writing() {
        use std::os::unix::fs::symlink;
        let run = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), run.path().join("artifacts")).unwrap();
        let product = materialization_product("A", 3, b"iface", b"product");
        assert!(matches!(
            materialize_certified_products(run.path(), [1; 32], std::slice::from_ref(&product)),
            Err(RecoveryArtifactError::InvalidReference)
        ));
        let interface = CertifiedJoinedInterface::from_certification(
            [1; 32],
            "home".into(),
            "A".into(),
            product.interface_bytes().to_vec(),
            product.package_imports_bytes().to_vec(),
        )
        .unwrap();
        assert!(matches!(
            interface.materialize(run.path()),
            Err(RecoveryArtifactError::InvalidReference)
        ));
        assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
    }

    #[test]
    fn package_sidecar_binds_owner_and_selected_package_bytes() {
        let run = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let package = source.path().join("base.hi");
        fs::write(&package, b"package interface").unwrap();
        let product = package_materialization_product(&package);
        let reference =
            materialize_certified_products(run.path(), [1; 32], std::slice::from_ref(&product))
                .unwrap()
                .remove(0);
        let verified = verify_materialized_ref(run.path(), &reference).unwrap();
        let path = run.path().join(verified.reference.header_path());
        let header = fs::read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &reference),
            Err(RecoveryArtifactError::CertifiedOwnersUnavailable(_))
        ));
        fs::write(&path, &header).unwrap();

        let mut wrong_owner = product.owner().clone();
        wrong_owner.module_version = ModuleVersion([9; 32]);
        let wrong = crate::certified_products::encode_home_certification_with_module(
            &wrong_owner,
            &[],
            &BTreeMap::new(),
            &BTreeMap::new(),
            Sha256::digest(product.module_interface().certificate_bytes()).into(),
        )
        .unwrap();
        let mut substituted = reference.clone();
        substituted.replace_certificate_fixture(run.path(), MaterializationMode::Durable, &wrong);
        assert!(matches!(
            verify_materialized_ref(run.path(), &substituted),
            Err(RecoveryArtifactError::InvalidCertifiedOwners(_))
        ));
        let mut malformed_header = header;
        malformed_header.push(0);
        let malformed = crate::certified_products::join_fragment_receipt(
            &malformed_header,
            &[] as &[Vec<u8>],
            &PackageInterfaceValidation::default().inventory,
        )
        .unwrap();
        substituted.replace_certificate_fixture(
            run.path(),
            MaterializationMode::Durable,
            &malformed,
        );
        assert!(matches!(
            verify_materialized_ref(run.path(), &substituted),
            Err(RecoveryArtifactError::InvalidCertifiedOwners(_))
        ));

        // Captured complete products own their package bytes independently of later source changes.
        fs::write(&package, b"changed issuing package interface").unwrap();
        assert_eq!(
            materialize_certified_products(run.path(), [1; 32], std::slice::from_ref(&product))
                .unwrap()
                .remove(0),
            reference
        );
        let copied = &reference.module_interface.package_interfaces[0].path;
        fs::write(
            run.path().join(copied),
            b"changed retained package interface",
        )
        .unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &reference),
            Err(RecoveryArtifactError::DigestMismatch(_))
        ));
    }

    #[test]
    fn missing_or_wrong_owner_package_sidecar_cannot_be_recovered() {
        let run = tempfile::tempdir().unwrap();
        let product = materialization_product("A", 3, b"iface", b"product");
        let reference =
            materialize_certified_products(run.path(), [1; 32], std::slice::from_ref(&product))
                .unwrap()
                .remove(0);
        let sidecar = run.path().join(&reference.interface().package_imports_path);
        fs::remove_file(&sidecar).unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &reference),
            Err(RecoveryArtifactError::Unavailable(_))
        ));
        let wrong = package_witness(
            "other-unit",
            "A",
            &product.owner().skinny_iface_sha256,
            vec![],
        );
        let mut changed = reference.clone();
        let anchor = &mut changed.module_interface.interface;
        anchor.package_imports_sha256 = Sha256::digest(&wrong).into();
        anchor.package_imports_path = package_reference_path(&anchor.package_imports_sha256);
        anchor.package_imports_bytes = wrong.len() as u64;
        fs::write(run.path().join(&anchor.package_imports_path), &wrong).unwrap();
        assert!(matches!(
            verify_materialized_ref(run.path(), &changed),
            Err(RecoveryArtifactError::InvalidPackageImports(_))
        ));
    }
}
