//! The ordinary disk record references a complete immutable dependency proof.
//! Resolution restores the full proof before any existing candidate validation.

use super::*;
use std::io::Cursor;

#[derive(Debug, Clone)]
pub(crate) struct SharedEvidence(Arc<SharedProof>);

#[derive(Debug, Clone)]
struct SharedProof {
    evidence: DependencyEvidence,
    reference: std::sync::OnceLock<Option<EvidenceRef>>,
    json_sha256: std::sync::OnceLock<Option<[u8; 32]>>,
}

impl From<DependencyEvidence> for SharedEvidence {
    fn from(evidence: DependencyEvidence) -> Self {
        Self(Arc::new(SharedProof {
            evidence,
            reference: std::sync::OnceLock::new(),
            json_sha256: std::sync::OnceLock::new(),
        }))
    }
}

impl std::ops::Deref for SharedEvidence {
    type Target = DependencyEvidence;
    fn deref(&self) -> &Self::Target {
        &self.0.evidence
    }
}

impl Serialize for SharedEvidence {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.evidence.serialize(serializer)
    }
}

impl SharedEvidence {
    fn captured(evidence: DependencyEvidence, reference: EvidenceRef) -> Self {
        Self(Arc::new(SharedProof {
            evidence,
            reference: std::sync::OnceLock::from(Some(reference)),
            json_sha256: std::sync::OnceLock::new(),
        }))
    }

    /// The receipt hashes the original JSON representation. This immutable
    /// digest is reusable independently of current source freshness.
    pub(crate) fn json_sha256(&self) -> Option<[u8; 32]> {
        *self.0.json_sha256.get_or_init(|| {
            serde_json::to_vec(&self.0.evidence)
                .ok()
                .map(|bytes| Sha256::digest(&bytes).into())
        })
    }

    pub(super) fn reference(&self) -> Option<&EvidenceRef> {
        self.0
            .reference
            .get_or_init(|| encode_evidence(self).map(|(reference, _)| reference))
            .as_ref()
    }
}

#[cfg(test)]
impl SharedEvidence {
    pub(crate) fn make_mut(&mut self) -> &mut DependencyEvidence {
        let proof = Arc::make_mut(&mut self.0);
        proof.reference.take();
        proof.json_sha256.take();
        &mut proof.evidence
    }
}

/// One preparation owns its proof, exact encoding and every issued record.
/// Uncaptured preparations retain semantics for refusal diagnostics and cannot
/// hold records. Captured bytes remain local to this publication.
pub(super) struct PublicationCohort<'a>(PublicationCohortState<'a>);

enum PublicationCohortState<'a> {
    Uncaptured(&'a DependencyEvidence),
    Captured {
        shared: SharedEvidence,
        bytes: Vec<u8>,
        records: Vec<PreparedRecord>,
    },
}

impl<'a> PublicationCohort<'a> {
    pub(super) fn new(evidence: &'a DependencyEvidence) -> Self {
        Self(PublicationCohortState::Uncaptured(evidence))
    }

    pub(super) fn evidence(&self) -> &DependencyEvidence {
        match &self.0 {
            PublicationCohortState::Uncaptured(evidence) => evidence,
            PublicationCohortState::Captured { shared, .. } => shared,
        }
    }

    pub(super) fn capture(&mut self) -> Option<()> {
        if let PublicationCohortState::Uncaptured(evidence) = &self.0 {
            let (reference, bytes) = encode_evidence(evidence)?;
            let shared = SharedEvidence::captured((*evidence).clone(), reference);
            self.0 = PublicationCohortState::Captured {
                shared,
                bytes,
                records: Vec::new(),
            };
        }
        Some(())
    }

    pub(super) fn records(&self) -> &[PreparedRecord] {
        match &self.0 {
            PublicationCohortState::Uncaptured(_) => &[],
            PublicationCohortState::Captured { records, .. } => records,
        }
    }

    pub(super) fn into_records(self) -> Vec<PreparedRecord> {
        match self.0 {
            PublicationCohortState::Uncaptured(_) => Vec::new(),
            PublicationCohortState::Captured { records, .. } => records,
        }
    }

    pub(super) fn issue_record(
        &mut self,
        recipe: CandidateRecipe,
        product: &RawModuleProduct,
        module_bytes: &[u8],
        package_imports: &[u8],
        current: CurrentProducts<'_>,
    ) -> bool {
        let PublicationCohortState::Captured {
            shared, records, ..
        } = &mut self.0
        else {
            return false;
        };
        let Some(original) = current.get(&product.unit, &product.module) else {
            return false;
        };
        if !original.original_native().is_complete()
            || original.interface_bytes() != product.interface
            || original.product_bytes() != module_bytes
            || original.package_imports_bytes() != package_imports
            || !recipe.matches(
                original.owner(),
                original.module_interface(),
                module_bytes,
                original.execution_source(),
            )
        {
            return false;
        }
        records.push(PreparedRecord {
            recipe,
            group_rows: product.groups.len(),
            evidence: shared.clone(),
            original: original.clone(),
        });
        true
    }

    pub(super) fn publish_if_records(&self, root: &Path) -> Option<()> {
        if self.records().is_empty() {
            return Some(());
        }
        self.publish_captured(root)
    }

    fn publish_captured(&self, root: &Path) -> Option<()> {
        let PublicationCohortState::Captured { shared, bytes, .. } = &self.0 else {
            return None;
        };
        let reference = shared.0.reference.get()?.as_ref()?;
        fs::create_dir_all(root).ok()?;
        let path = evidence_path(root, &reference.sha256);
        tidepool_atomic_write::write_best_effort(&path, bytes).ok()?;
        #[cfg(test)]
        super::publication_observer::observe(super::publication_observer::Stage::ProofPublished {
            sha256: reference.sha256.clone(),
            bytes: reference.encoded_len,
            path,
        });
        Some(())
    }
}

/// One observation of mutable source contents and negative import witnesses.
/// Acquisition and post-worker publication each construct a fresh stage; only
/// owners sharing the exact immutable proof and generated input share its walk.
pub(crate) struct ValidationStage {
    kind: ValidationStageKind,
    proofs: BTreeMap<usize, ValidatedSharedProof>,
    walks: u64,
    hits: u64,
    work: crate::cache::DependencyEvidenceWork,
}

#[derive(Debug)]
enum ValidationStageKind {
    Acquisition,
    Publication,
    ConfiguredPackage,
}

struct ValidatedSharedProof {
    // Retaining the Arc prevents reuse of a pointer key after its proof is freed.
    _proof: SharedEvidence,
    sources: BTreeMap<String, Result<(), crate::cache::DependencyEvidenceFailure>>,
}

impl ValidationStage {
    pub(crate) fn acquisition() -> Self {
        Self::new(ValidationStageKind::Acquisition)
    }
    pub(crate) fn publication() -> Self {
        Self::new(ValidationStageKind::Publication)
    }
    pub(crate) fn configured_package() -> Self {
        Self::new(ValidationStageKind::ConfiguredPackage)
    }
    pub(crate) fn work(&self) -> crate::cache::DependencyEvidenceWork {
        self.work
    }
    fn new(kind: ValidationStageKind) -> Self {
        Self {
            kind,
            proofs: BTreeMap::new(),
            walks: 0,
            hits: 0,
            work: Default::default(),
        }
    }

    pub(crate) fn validate(
        &mut self,
        proof: &SharedEvidence,
        target_source: &str,
    ) -> Result<(), crate::cache::DependencyEvidenceFailure> {
        crate::host_work::checkpoint()
            .map_err(|_| crate::cache::DependencyEvidenceFailure::Interrupted)?;
        let key = Arc::as_ptr(&proof.0) as usize;
        let retained = self
            .proofs
            .entry(key)
            .or_insert_with(|| ValidatedSharedProof {
                _proof: proof.clone(),
                sources: BTreeMap::new(),
            });
        if let Some(result) = retained.sources.get(target_source) {
            self.hits += 1;
            return result.clone();
        }
        self.walks += 1;
        let result = proof
            .0
            .evidence
            .validate_with_work(target_source, &mut self.work);
        retained
            .sources
            .insert(target_source.to_owned(), result.clone());
        result
    }
}

impl Drop for ValidationStage {
    fn drop(&mut self) {
        let work = self.work();
        tracing::info!(target: "tidepool_toolchain::module_candidates", phase = "shared_evidence_validation",
            stage = ?self.kind, shared_proofs = self.proofs.len(), proof_walks = self.walks,
            proof_reuses = self.hits, source_read_attempts = work.source_read_attempts,
            source_read_bytes = work.source_read_bytes,
            negative_metadata_calls = work.negative_metadata_calls,
            "source evidence stage completed");
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EvidenceRef {
    sha256: String,
    encoded_len: u64,
}

pub(super) fn encode_evidence(evidence: &DependencyEvidence) -> Option<(EvidenceRef, Vec<u8>)> {
    let mut bytes = Vec::new();
    ciborium::ser::into_writer(evidence, &mut bytes).ok()?;
    if bytes.len() > RECORD_LIMIT {
        return None;
    }
    let reference = EvidenceRef {
        sha256: sha(&bytes),
        encoded_len: bytes.len() as u64,
    };
    #[cfg(test)]
    super::publication_observer::observe(super::publication_observer::Stage::ProofEncoded {
        sha256: reference.sha256.clone(),
        bytes: reference.encoded_len,
    });
    Some((reference, bytes))
}

fn evidence_path(root: &Path, digest: &str) -> PathBuf {
    root.join(format!("evidence-{digest}.cbor"))
}

#[cfg(test)]
pub(super) fn publish(root: &Path, evidence: &DependencyEvidence) -> Option<()> {
    let mut evidence = PublicationCohort::new(evidence);
    evidence.capture()?;
    evidence.publish_captured(root)
}

pub(super) fn encode_record(record: &Record) -> Option<Vec<u8>> {
    // The resolved dependency proof must authenticate the retained wire reference.
    if record.evidence.reference()? != &record.data.evidence {
        return None;
    }
    let mut bytes = Vec::new();
    ciborium::ser::into_writer(&record.data, &mut bytes).ok()?;
    Some(bytes)
}

pub(super) struct ReadBudget {
    limit: u64,
    pub(super) bytes: u64,
    pub(super) evidence_bytes: u64,
    evidence: BTreeMap<String, (u64, SharedEvidence)>,
}

impl Default for ReadBudget {
    fn default() -> Self {
        Self::new(PAYLOAD_LIMIT as u64)
    }
}

impl ReadBudget {
    pub(super) fn new(limit: u64) -> Self {
        Self {
            limit,
            bytes: 0,
            evidence_bytes: 0,
            evidence: BTreeMap::new(),
        }
    }

    /// A refusal leaves space for a smaller row. Completed reads and
    /// reservations stay charged, including those followed by a bad proof.
    pub(super) fn charge(&mut self, bytes: u64) -> Result<(), CacheOfferOmission> {
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .filter(|total| *total <= self.limit)
            .ok_or(CacheOfferOmission::ReadBudget)?;
        Ok(())
    }

    pub(super) fn evidence_count(&self) -> usize {
        self.evidence.len()
    }

    fn resolve(
        &mut self,
        root: &Path,
        reference: &EvidenceRef,
    ) -> Result<SharedEvidence, CacheOfferOmission> {
        if reference.sha256.len() != 64
            || !reference
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || reference.encoded_len > RECORD_LIMIT as u64
        {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        if let Some((len, evidence)) = self.evidence.get(&reference.sha256) {
            return (*len == reference.encoded_len)
                .then(|| evidence.clone())
                .ok_or(CacheOfferOmission::InvalidRecord);
        }
        let mut file = fs::File::open(evidence_path(root, &reference.sha256))
            .inspect_err(|_error| {
                #[cfg(test)]
                eprintln!("candidate record dependency proof open refused: {_error}");
            })
            .map_err(|_| CacheOfferOmission::InvalidRecord)?;
        if file
            .metadata()
            .map_err(|_| CacheOfferOmission::InvalidRecord)?
            .len()
            != reference.encoded_len
        {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        self.charge(reference.encoded_len)?;
        let mut bytes = Vec::new();
        crate::host_work::read_to_end(&mut (&mut file).take(reference.encoded_len + 1), &mut bytes)
            .map_err(|_| CacheOfferOmission::InvalidRecord)?;
        if bytes.len() as u64 != reference.encoded_len || sha(&bytes) != reference.sha256 {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        let mut cursor = Cursor::new(bytes.as_slice());
        let evidence: DependencyEvidence = ciborium::de::from_reader(&mut cursor)
            .inspect_err(|_error| {
                #[cfg(test)]
                eprintln!("candidate record dependency proof decode refused: {_error}");
            })
            .map_err(|_| CacheOfferOmission::InvalidRecord)?;
        if cursor.position() != reference.encoded_len {
            return Err(CacheOfferOmission::InvalidRecord);
        }
        // This reference was authenticated against exactly these bytes. Keep
        // it with the decoded proof instead of reconstructing it on reoffer.
        let evidence = SharedEvidence::captured(evidence, reference.clone());
        self.evidence_bytes += reference.encoded_len;
        self.evidence.insert(
            reference.sha256.clone(),
            (reference.encoded_len, evidence.clone()),
        );
        Ok(evidence)
    }
}

pub(super) fn decode_record(
    payload: &[u8],
    header: &RecordHeader,
    root: &Path,
    budget: &mut ReadBudget,
) -> Result<Record, CacheOfferOmission> {
    if payload.len() > RECORD_LIMIT || payload.len() as u64 != header.payload_len {
        return Err(CacheOfferOmission::InvalidRecord);
    }
    let mut cursor = Cursor::new(payload);
    let data: RecordData = ciborium::de::from_reader(&mut cursor)
        .inspect_err(|_error| {
            #[cfg(test)]
            eprintln!("candidate record body decode refused: {_error}");
        })
        .map_err(|_| CacheOfferOmission::InvalidRecord)?;
    if cursor.position() != payload.len() as u64
        || data.tag != "TPMCAN"
        || data.version != RECORD_VERSION
        || RecordHeader::for_record(&data.recipe, payload) != *header
        || data.original.interface().unit != data.recipe.unit
        || data.original.interface().module != data.recipe.module
        || data.original.interface().toolchain_identity_sha256 != data.recipe.producer()
    {
        return Err(CacheOfferOmission::InvalidRecord);
    }
    // Moving payloads into shared custody cannot evade the aggregate read
    // budget. Recovery preflights the same lengths against the actual files.
    let original = &data.original;
    let bytes = original
        .product_bytes
        .checked_add(original.certification_bytes)
        .ok_or(CacheOfferOmission::ReadBudget)?
        .checked_add(original.interface().interface_bytes)
        .ok_or(CacheOfferOmission::ReadBudget)?
        .checked_add(original.interface().package_imports_bytes)
        .ok_or(CacheOfferOmission::ReadBudget)?;
    budget.charge(bytes)?;
    let evidence = budget.resolve(root, &data.evidence)?;
    Ok(Record {
        root: root.to_owned(),
        data,
        evidence,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Record, Vec<u8>) {
        let root = tempfile::tempdir().unwrap();
        let record = super::super::tests::candidate_fixture(root.path(), "Library");
        let record = record.with_original_at(record.original(), root.path());
        publish(root.path(), &record.evidence).unwrap();
        let payload = encode_record(&record).unwrap();
        (root, record, payload)
    }

    fn delivery_bytes(record: &Record) -> u64 {
        let original = record.verified();
        (original.interface_bytes().len()
            + original.product_bytes().len()
            + original.package_imports_bytes().len()
            + original.certification_bytes().len()) as u64
    }

    fn decode(
        payload: &[u8],
        record: &Record,
        root: &Path,
        budget: &mut ReadBudget,
    ) -> Result<Record, CacheOfferOmission> {
        budget.charge(payload.len() as u64)?;
        decode_record(
            payload,
            &RecordHeader::for_record(record, payload),
            root,
            budget,
        )
    }

    #[test]
    fn captured_publication_owns_exact_bytes_reference_and_semantic_proof() {
        let (root, record, _) = fixture();
        let mut expected = Vec::new();
        ciborium::ser::into_writer(&*record.evidence, &mut expected).unwrap();
        let output = root.path().join("captured-publication");
        let mut publication = PublicationCohort::new(&record.evidence);
        assert_eq!(publication.evidence(), &*record.evidence);
        assert_eq!(publication.publish_if_records(&output), Some(()));
        assert!(
            !output.exists(),
            "uncaptured evidence cannot publish a proof"
        );
        publication.capture().unwrap();
        assert!(publication.records().is_empty());
        assert_eq!(publication.publish_if_records(&output), Some(()));
        assert!(!output.exists(), "captured empty cohorts publish no proof");
        let original = record.original();
        let raw = CandidateProduct::decode(original.product_bytes().to_vec()).unwrap();
        let issue = |cohort: &mut PublicationCohort<'_>, current: &[CertifiedRecoveryProduct]| {
            cohort.issue_record(
                record.data.recipe.clone(),
                &raw,
                original.product_bytes(),
                original.package_imports_bytes(),
                CurrentProducts::fixture(current),
            )
        };
        assert!(!issue(&mut publication, &[]));
        assert!(publication.records().is_empty());
        assert!(issue(&mut publication, std::slice::from_ref(&original)));
        let retained = publication.records()[0].evidence.clone();
        let reference = retained.reference().unwrap().clone();
        assert_eq!(reference.sha256, sha(&expected));
        assert_eq!(reference.encoded_len, expected.len() as u64);
        assert_eq!(retained.reference(), Some(&reference));
        publication.capture().unwrap();
        assert!(Arc::ptr_eq(
            &publication.records()[0].evidence.0,
            &retained.0
        ));
        assert_eq!(
            publication.records()[0].evidence.reference(),
            Some(&reference)
        );
        let mut replacement = retained.clone();
        replacement.make_mut().sources[0].sha256 = sha(b"replacement input");
        assert_ne!(&*replacement, publication.evidence());
        assert_eq!(publication.evidence(), &*record.evidence);
        assert!(issue(&mut publication, std::slice::from_ref(&original)));
        assert_eq!(
            publication.records()[1].evidence.reference(),
            Some(&reference)
        );
        assert!(Arc::ptr_eq(
            &publication.records()[1].evidence.0,
            &retained.0
        ));
        publication.publish_if_records(&output).unwrap();
        let bytes = fs::read(evidence_path(&output, &reference.sha256)).unwrap();
        assert_eq!(bytes, expected);
        let restored: DependencyEvidence = ciborium::de::from_reader(bytes.as_slice()).unwrap();
        assert_eq!(&restored, publication.evidence());
        let blocked = root.path().join("blocked-publication");
        fs::write(&blocked, b"regular file").unwrap();
        assert_eq!(publication.publish_if_records(&blocked), None);
        assert_eq!(fs::read(&blocked).unwrap(), b"regular file");
    }

    #[test]
    fn oversized_publication_proof_remains_unpublishable() {
        let (root, record, _) = fixture();
        let mut evidence = (*record.evidence).clone();
        evidence.packages.push("x".repeat(RECORD_LIMIT));
        let mut publication = PublicationCohort::new(&evidence);
        assert!(publication.capture().is_none());
        assert_eq!(publication.evidence(), &evidence);
        let output = root.path().join("oversized-publication");
        assert_eq!(publication.publish_if_records(&output), Some(()));
        assert!(!output.exists());
    }

    #[test]
    fn validation_stage_shares_walk_but_publication_observes_changed_sources() {
        let (root, record, _) = fixture();
        let shared = record.evidence.clone();
        let mut acquisition = ValidationStage::acquisition();
        acquisition
            .validate(&record.evidence, &record.target_source)
            .unwrap();
        acquisition
            .validate(&shared, &record.target_source)
            .unwrap();
        assert_eq!((acquisition.walks, acquisition.hits), (1, 1));
        fs::write(&record.source, b"module Library where\nchanged = ()\n").unwrap();
        let mut publication = ValidationStage::publication();
        assert!(matches!(
            publication.validate(&shared, &record.target_source),
            Err(crate::cache::DependencyEvidenceFailure::Source { .. })
        ));
        assert_eq!((publication.walks, publication.hits), (1, 0));
        assert!(root.path().is_dir());
    }

    #[test]
    fn validation_stage_keys_exact_proof_and_generated_input() {
        let (_root, record, _) = fixture();
        let mut stage = ValidationStage::acquisition();
        stage
            .validate(&record.evidence, &record.target_source)
            .unwrap();
        assert!(stage
            .validate(&record.evidence, "different generated source")
            .is_err());
        assert_eq!((stage.walks, stage.hits), (2, 0));
        stage
            .validate(&record.evidence, &record.target_source)
            .unwrap();
        let distinct: SharedEvidence = (*record.evidence).clone().into();
        stage.validate(&distinct, &record.target_source).unwrap();
        assert_eq!((stage.walks, stage.hits), (3, 1));
        assert_eq!(stage.proofs.len(), 2);
    }

    #[test]
    fn publication_stage_rechecks_negative_shadow_witnesses() {
        let (root, mut record, _) = fixture();
        let shadow = root.path().join("higher-priority-Library.hs");
        let module = record.module.clone();
        let source = record.source.clone();
        record
            .evidence
            .make_mut()
            .resolutions
            .push(crate::cache::ResolutionEvidence {
                qualifier: crate::cache::ImportQualifier::Unqualified,
                module,
                boot: false,
                selected: Some(source.clone()),
                candidates: vec![shadow.clone(), source],
            });
        let mut acquisition = ValidationStage::acquisition();
        acquisition
            .validate(&record.evidence, &record.target_source)
            .unwrap();
        acquisition
            .validate(&record.evidence.clone(), &record.target_source)
            .unwrap();
        assert_eq!((acquisition.walks, acquisition.hits), (1, 1));
        fs::write(shadow, b"module Library where\nshadow = ()\n").unwrap();
        let mut publication = ValidationStage::publication();
        assert!(matches!(
            publication.validate(&record.evidence, &record.target_source),
            Err(crate::cache::DependencyEvidenceFailure::Resolution { .. })
        ));
    }

    #[test]
    fn immutable_receipt_digest_matches_original_encoding_and_tracks_new_proof() {
        let (_, record, _) = fixture();
        let expected: [u8; 32] =
            Sha256::digest(serde_json::to_vec(&*record.evidence).unwrap()).into();
        assert_eq!(record.evidence.json_sha256(), Some(expected));
        let mut replacement = record.evidence.clone();
        replacement.make_mut().sources[0].sha256 = sha(b"different original input");
        assert_ne!(replacement.json_sha256(), Some(expected));
        assert_eq!(record.evidence.json_sha256(), Some(expected));
    }

    #[test]
    fn records_share_full_proof_and_preserve_original_identity() {
        let (root, record, payload) = fixture();
        let mut budget = ReadBudget::default();
        let first = decode(&payload, &record, root.path(), &mut budget).unwrap();
        let second = decode(&payload, &record, root.path(), &mut budget).unwrap();
        assert!(Arc::ptr_eq(&first.evidence.0, &second.evidence.0));
        assert_eq!(budget.evidence_count(), 1);
        let (_, proof) = encode_evidence(&record.evidence).unwrap();
        assert_eq!(
            budget.bytes,
            2 * (payload.len() as u64 + delivery_bytes(&record)) + proof.len() as u64
        );
        assert_eq!(
            serde_json::to_vec(&first.evidence).unwrap(),
            serde_json::to_vec(&record.evidence).unwrap()
        );
        assert_eq!(first.data.original, record.data.original);
        assert_eq!(second.data.original, record.data.original);
        let recovered = first.verified();
        let original = record.verified();
        assert_eq!(recovered.product_bytes(), original.product_bytes());
        assert_eq!(
            recovered.certification_bytes(),
            original.certification_bytes()
        );
        assert_eq!(recovered.module_interface(), original.module_interface());
        assert_eq!(encode_record(&first), Some(payload));
    }

    #[test]
    fn durable_projection_roundtrips_complete_canonical_and_native_evidence() {
        let (root, mut record, _) = fixture();
        record.data.original.execution_source =
            Some(crate::recovery_artifacts::RecoveryExecutionSourceRef {
                path: crate::recovery_artifacts::execution_source_path(&[91; 32]),
                sha256: [91; 32],
                bytes: 17,
            });
        let payload = encode_record(&record).unwrap();
        let decoded = decode(&payload, &record, root.path(), &mut ReadBudget::default()).unwrap();
        let mut original_data = Vec::new();
        ciborium::ser::into_writer(&record.data, &mut original_data).unwrap();
        let mut decoded_data = Vec::new();
        ciborium::ser::into_writer(&decoded.data, &mut decoded_data).unwrap();
        assert_eq!(original_data, payload);
        assert_eq!(decoded_data, payload);
        assert_eq!(decoded.data.original, record.data.original);
        assert!(decoded.data.original.module_interface.core.is_some());
        assert!(decoded.data.original.certification_bytes > 0);
        assert!(
            crate::recovery_artifacts::verify_cached_candidate(
                &decoded.root,
                &decoded.data.original,
                &mut Default::default(),
            )
            .is_err(),
            "a decoded graph reference alone is insufficient"
        );
    }

    #[test]
    fn changed_resolved_proof_cannot_publish_an_old_reference() {
        let (_, mut record, _) = fixture();
        record.evidence.make_mut().sources[0].sha256 = sha(b"changed invocation");
        assert!(encode_record(&record).is_none());
    }

    #[test]
    fn durable_records_require_canonical_and_native_certificates() {
        let (root, record, _) = fixture();
        for missing in [
            "module_interface",
            "header_sha256",
            "fragments",
            "certification_sha256",
            "certification_bytes",
        ] {
            let Value::Map(mut fields) = Value::serialized(&record.data).unwrap() else {
                panic!("record map")
            };
            let Value::Map(original) = &mut fields
                .iter_mut()
                .find(|(key, _)| key.as_text() == Some("original"))
                .unwrap()
                .1
            else {
                panic!("original map")
            };
            original.retain(|(key, _)| key.as_text() != Some(missing));
            let mut payload = Vec::new();
            ciborium::ser::into_writer(&Value::Map(fields), &mut payload).unwrap();
            let mut budget = ReadBudget::default();
            assert!(decode(&payload, &record, root.path(), &mut budget).is_err());
            assert_eq!(budget.evidence_count(), 0);
        }
    }

    #[test]
    fn unknown_durable_fields_are_refused_before_shared_proof_resolution() {
        let (root, record, payload) = fixture();
        let Value::Map(mut fields) = ciborium::de::from_reader(payload.as_slice()).unwrap() else {
            unreachable!()
        };
        fields.push((Value::Text("unsealed_evidence".into()), Value::Bool(true)));
        let mut payload = Vec::new();
        ciborium::ser::into_writer(&Value::Map(fields), &mut payload).unwrap();
        let mut budget = ReadBudget::default();
        assert!(decode(&payload, &record, root.path(), &mut budget).is_err());
        assert_eq!(budget.evidence_count(), 0);
        assert_eq!(budget.evidence_bytes, 0);
    }

    #[test]
    fn storage_format_refuses_inline_proof_and_previous_version() {
        let (root, mut record, _) = fixture();
        let mut inline = Vec::new();
        let Value::Map(mut fields) = Value::serialized(&record.data).unwrap() else {
            panic!("record map")
        };
        fields
            .iter_mut()
            .find(|(key, _)| key.as_text() == Some("evidence"))
            .unwrap()
            .1 = Value::serialized(&record.evidence).unwrap();
        ciborium::ser::into_writer(&Value::Map(fields), &mut inline).unwrap();
        assert!(decode(&inline, &record, root.path(), &mut ReadBudget::default()).is_err());
        record.data.version = RECORD_VERSION - 1;
        let previous = encode_record(&record).unwrap();
        assert!(decode(&previous, &record, root.path(), &mut ReadBudget::default()).is_err());
    }

    #[test]
    fn distinct_proofs_charge_the_aggregate_and_remain_separate() {
        let (root, record, payload) = fixture();
        let mut different = record.clone();
        different.evidence.make_mut().sources[0].sha256 = sha(b"different invocation");
        different.data.evidence = different.evidence.reference().unwrap().clone();
        publish(root.path(), &different.evidence).unwrap();
        let second_payload = encode_record(&different).unwrap();
        let mut budget = ReadBudget::default();
        let first = decode(&payload, &record, root.path(), &mut budget).unwrap();
        let second = decode(&second_payload, &different, root.path(), &mut budget).unwrap();
        assert!(!Arc::ptr_eq(&first.evidence.0, &second.evidence.0));
        assert_eq!(budget.evidence_count(), 2);
        let (_, proof) = encode_evidence(&record.evidence).unwrap();
        let (_, different_proof) = encode_evidence(&different.evidence).unwrap();
        assert_eq!(
            budget.bytes,
            (payload.len() + second_payload.len() + proof.len() + different_proof.len()) as u64
                + delivery_bytes(&record)
                + delivery_bytes(&different)
        );

        let mut budget = ReadBudget::default();
        decode(&payload, &record, root.path(), &mut budget).unwrap();
        budget.bytes =
            PAYLOAD_LIMIT as u64 - second_payload.len() as u64 - delivery_bytes(&different);
        assert_eq!(
            decode(&second_payload, &different, root.path(), &mut budget).unwrap_err(),
            CacheOfferOmission::ReadBudget
        );
    }

    #[test]
    fn missing_changed_or_trailing_shared_proof_is_a_miss() {
        let (root, record, payload) = fixture();
        let (reference, mut proof) = encode_evidence(&record.evidence).unwrap();
        let path = evidence_path(root.path(), &reference.sha256);
        fs::remove_file(&path).unwrap();
        assert!(decode(&payload, &record, root.path(), &mut ReadBudget::default()).is_err());
        *proof.last_mut().unwrap() ^= 1;
        fs::write(&path, &proof).unwrap();
        assert!(decode(&payload, &record, root.path(), &mut ReadBudget::default()).is_err());

        let (_, mut proof) = encode_evidence(&record.evidence).unwrap();
        proof.push(0);
        let trailing = EvidenceRef {
            sha256: sha(&proof),
            encoded_len: proof.len() as u64,
        };
        fs::write(evidence_path(root.path(), &trailing.sha256), &proof).unwrap();
        let mut changed = Vec::new();
        let mut altered_data = record.data.clone();
        altered_data.evidence = trailing;
        ciborium::ser::into_writer(&altered_data, &mut changed).unwrap();
        assert!(decode(&changed, &record, root.path(), &mut ReadBudget::default()).is_err());
    }

    #[test]
    fn references_and_aggregate_input_remain_bounded() {
        let (root, record, payload) = fixture();
        let (reference, _) = encode_evidence(&record.evidence).unwrap();
        for altered in [
            EvidenceRef {
                sha256: "../proof".into(),
                encoded_len: reference.encoded_len,
            },
            EvidenceRef {
                sha256: reference.sha256.clone(),
                encoded_len: reference.encoded_len + 1,
            },
            EvidenceRef {
                sha256: reference.sha256.clone(),
                encoded_len: RECORD_LIMIT as u64 + 1,
            },
        ] {
            let mut changed = Vec::new();
            let mut altered_data = record.data.clone();
            altered_data.evidence = altered;
            ciborium::ser::into_writer(&altered_data, &mut changed).unwrap();
            assert!(decode(&changed, &record, root.path(), &mut ReadBudget::default()).is_err());
        }
        let mut budget = ReadBudget {
            bytes: PAYLOAD_LIMIT as u64 - payload.len() as u64 - delivery_bytes(&record),
            ..Default::default()
        };
        assert_eq!(
            decode(&payload, &record, root.path(), &mut budget).unwrap_err(),
            CacheOfferOmission::ReadBudget,
            "the unique proof is charged to the aggregate input"
        );

        let mut trailing = payload;
        trailing.push(0);
        assert!(decode(&trailing, &record, root.path(), &mut ReadBudget::default()).is_err());
    }
}
