//! A World preparation supplies a full manifest and only the singleton bodies
//! the issuing operation did not offer. These rows carry neutral definitions.
//! Selection, certification, and publication still belong to the caller.

use super::{
    frame_module_product, parse_module_products_inner, wire, FramedModuleProduct,
    InventoryDecodeLimits, InventoryOperation, OperationBudget, ParseError, ProgramRequirements,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

// The observed 39-module World uses 24 MiB of singleton bytes. The ceiling
// includes decoded group work, retained framing, owner/index and policy storage.
const MAX_RETAINED_MODULE_WORK: usize = 256 << 20;
type DigestBytes = [u8; 32];

#[derive(Clone)]
struct Row {
    product: FramedModuleProduct,
    validation_work: usize,
}

struct Generation {
    requirements: ProgramRequirements,
    limits: InventoryDecodeLimits,
    rows: BTreeMap<DigestBytes, Row>,
}

/// Only the terminal stage of an admitted cell can supply the next request's offer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModuleOfferEligibility {
    IntermediateStage,
    FinalStage,
}

enum RowIndex {
    Validation(BTreeSet<DigestBytes>),
    Candidate {
        rows: BTreeMap<DigestBytes, Row>,
        retained_work: usize,
    },
}

impl RowIndex {
    fn new(
        eligibility: ModuleOfferEligibility,
        req: &ProgramRequirements,
        count: usize,
        budget: &mut OperationBudget,
    ) -> Result<Self, ParseError> {
        match eligibility {
            ModuleOfferEligibility::IntermediateStage => {
                budget.reserve_index::<DigestBytes>(count)?;
                Ok(Self::Validation(BTreeSet::new()))
            }
            ModuleOfferEligibility::FinalStage => {
                budget.reserve_index::<(DigestBytes, Row)>(count)?;
                Ok(Self::Candidate {
                    rows: BTreeMap::new(),
                    retained_work: retention_policy_bytes(req),
                })
            }
        }
    }

    fn has_digest(&self, digest: &DigestBytes) -> bool {
        match self {
            Self::Validation(digests) => digests.contains(digest),
            Self::Candidate { rows, .. } => rows.contains_key(digest),
        }
    }

    fn insert(&mut self, digest: DigestBytes, row: &Row) {
        match self {
            Self::Validation(digests) => {
                digests.insert(digest);
            }
            Self::Candidate {
                rows,
                retained_work,
            } => {
                // Hash, canonical size and equality each charge a pass over
                // existing bytes without retaining another copy.
                let resident_work = row
                    .validation_work
                    .saturating_sub(row.product.framing().len().saturating_mul(3));
                *retained_work = retained_work
                    .saturating_add(resident_work)
                    .saturating_add(std::mem::size_of::<(DigestBytes, Row, [usize; 4])>());
                rows.insert(digest, row.clone());
            }
        }
    }

    fn pending_offer(
        self,
        requirements: &ProgramRequirements,
        limits: InventoryDecodeLimits,
        retention_limit: usize,
    ) -> Option<ModuleProductOffer> {
        let Self::Candidate {
            rows,
            retained_work,
        } = self
        else {
            return None;
        };
        // Optional future metadata has its own cap. Current accounting carries
        // through package and receipt validation.
        let generation = (!rows.is_empty() && retained_work <= retention_limit).then(|| {
            Arc::new(Generation {
                requirements: requirements.clone(),
                limits,
                rows,
            })
        });
        Some(ModuleProductOffer(generation))
    }
}

/// An immutable pin on the exact bodies advertised by one request.
#[derive(Clone, Default)]
pub struct ModuleProductOffer(Option<Arc<Generation>>);

impl ModuleProductOffer {
    pub fn offered_rows(&self) -> impl ExactSizeIterator<Item = (DigestBytes, u64)> + '_ {
        static EMPTY: BTreeMap<DigestBytes, Row> = BTreeMap::new();
        self.0
            .as_ref()
            .map_or(&EMPTY, |generation| &generation.rows)
            .iter()
            .map(|(digest, row)| (*digest, row.product.framing().len() as u64))
    }

    pub fn resolve(
        &self,
        manifest: &[u8],
        pack: &[u8],
        requirements: &ProgramRequirements,
        operation: Arc<InventoryOperation>,
        eligibility: ModuleOfferEligibility,
    ) -> Result<WorldModuleProducts, ParseError> {
        operation.with_budget(|budget| {
            self.resolve_rows(
                manifest,
                pack,
                requirements,
                &operation,
                budget,
                eligibility,
                MAX_RETAINED_MODULE_WORK,
            )
        })
    }

    fn resolve_rows(
        &self,
        manifest: &[u8],
        pack: &[u8],
        requirements: &ProgramRequirements,
        operation: &Arc<InventoryOperation>,
        budget: &mut OperationBudget,
        eligibility: ModuleOfferEligibility,
        retention_limit: usize,
    ) -> Result<WorldModuleProducts, ParseError> {
        let limits = operation.limits();
        if self
            .0
            .as_ref()
            .is_some_and(|g| g.requirements != *requirements || g.limits != limits)
        {
            return Err(malformed(
                "module offer belongs to a different decode policy",
            ));
        }
        check_inventory_bytes(manifest.len().saturating_add(pack.len()), limits.max_bytes)?;
        budget.charge(manifest.len())?;
        let manifest_sha256 = Sha256::digest(manifest).into();
        let mut entries = manifest_rows(manifest, limits, budget)?;
        let mut bodies = wire::ModulePack::read(pack, budget)?;
        let received_rows = bodies.len();
        if received_rows > entries.len() {
            return Err(malformed("extra module pack bodies"));
        }
        budget.reserve::<FramedModuleProduct>(entries.len())?;
        let mut index = RowIndex::new(eligibility, requirements, entries.len(), budget)?;
        budget.reserve_index::<(&str, &str)>(entries.len())?;
        let mut owners = BTreeSet::new();
        let mut products = Vec::with_capacity(entries.len());
        let mut expanded_len = 0usize;
        let mut reused_groups = 0usize;
        while let Some(entry) = entries.next(budget)? {
            let entry = ManifestRow::read(entry, limits, budget)?;
            expanded_len = expanded_len
                .checked_add(entry.len)
                .ok_or(ParseError::LimitExceeded("inventory bytes"))?;
            check_inventory_bytes(expanded_len, limits.max_bytes)?;
            if !owners.insert((entry.unit, entry.module)) {
                return Err(ParseError::DuplicateDefinition(format!(
                    "module {}:{}",
                    entry.unit, entry.module
                )));
            }
            if index.has_digest(&entry.digest) {
                return Err(malformed("duplicate module manifest digest"));
            }
            budget.charge(1)?; // one logical pack position, including hits
            let known = self.0.as_ref().and_then(|g| g.rows.get(&entry.digest));
            let row = if let Some(known) = known {
                if known.product.framing().len() != entry.len {
                    return Err(malformed("offered module length differs from manifest"));
                }
                let resolved = if known.validation_work <= budget.remaining() {
                    budget.charge(known.validation_work)?;
                    known.clone()
                } else {
                    // Reproduce the cold decoder's partial charges and first
                    // refusal on a nearly exhausted receiving operation.
                    decode_row(
                        known.product.framing(),
                        &entry,
                        requirements,
                        limits,
                        budget,
                    )?
                };
                reused_groups += resolved.product.groups.len();
                resolved
            } else {
                let body = bodies.take_inline()?;
                decode_row(body, &entry, requirements, limits, budget)?
            };
            if row.product.unit != entry.unit || row.product.module != entry.module {
                return Err(malformed("module body owner differs from manifest"));
            }
            index.insert(entry.digest, &row);
            products.push(row.product);
        }
        bodies.finish()?;
        let next = Mutex::new(index.pending_offer(requirements, limits, retention_limit));
        Ok(WorldModuleProducts {
            products,
            operation: Arc::clone(operation),
            manifest_sha256,
            expanded_len,
            reused_groups,
            received_rows,
            next,
        })
    }
}

fn row_error() -> ParseError {
    malformed("invalid module manifest row")
}

struct ManifestRow<'a> {
    unit: &'a str,
    module: &'a str,
    len: usize,
    digest: DigestBytes,
}

impl<'a> ManifestRow<'a> {
    fn read(
        item: wire::Item<'a>,
        limits: InventoryDecodeLimits,
        budget: &mut OperationBudget,
    ) -> Result<Self, ParseError> {
        let fields = item.record(budget)?.ok_or_else(row_error)?;
        if fields.len() != 4 {
            return Err(row_error());
        }
        let name = |field: wire::Item<'a>| {
            field
                .text()
                .filter(|s| !s.is_empty() && s.len() <= limits.program.max_string_bytes)
                .ok_or_else(row_error)
        };
        let unit = name(fields[0])?;
        let module = name(fields[1])?;
        let len = fields[2]
            .unsigned()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n != 0)
            .ok_or_else(row_error)?;
        if len > limits.max_module_bytes {
            return Err(ParseError::ModuleByteLimit {
                limit: limits.max_module_bytes,
                actual: len,
            });
        }
        let digest = fields[3]
            .bytes()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(row_error)?;
        Ok(Self {
            unit,
            module,
            len,
            digest,
        })
    }
}

fn decode_row(
    body: &[u8],
    entry: &ManifestRow<'_>,
    requirements: &ProgramRequirements,
    limits: InventoryDecodeLimits,
    budget: &mut OperationBudget,
) -> Result<Row, ParseError> {
    let before = budget.remaining();
    if body.len() != entry.len {
        return Err(malformed("module body length differs from manifest"));
    }
    budget.charge(body.len())?;
    if DigestBytes::from(Sha256::digest(body)) != entry.digest {
        return Err(malformed("module body digest differs from manifest"));
    }
    let mut products = parse_module_products_inner(
        body,
        requirements,
        limits,
        budget,
        Some(1),
        frame_module_product,
    )?;
    let product = products.pop().expect("checked singleton count");
    budget.charge(body.len())?;
    if product.framing() != body {
        return Err(malformed("noncanonical singleton module framing"));
    }
    product
        .0
        .framing_digest
        .set(entry.digest)
        .expect("newly decoded singleton digest");
    Ok(Row {
        product,
        validation_work: before - budget.remaining(),
    })
}

fn retention_policy_bytes(req: &ProgramRequirements) -> usize {
    req.target.features.iter().fold(
        std::mem::size_of::<(Generation, [usize; 2])>()
            .saturating_add(req.projection_profile.len())
            .saturating_add(req.toolchain.len())
            .saturating_add(req.target.abi.len()),
        |size, feature| {
            size.saturating_add(std::mem::size_of::<String>())
                .saturating_add(feature.len())
        },
    )
}

fn manifest_rows<'a>(
    bytes: &'a [u8],
    limits: InventoryDecodeLimits,
    budget: &mut OperationBudget,
) -> Result<wire::Array<'a>, ParseError> {
    let envelope = wire::preflight(bytes, limits.max_bytes, budget)?
        .record(budget)?
        .ok_or_else(|| malformed("module envelope requires an array"))?;
    if envelope.len() != 3
        || envelope[0].text() != Some("TPMODMAN")
        || envelope[1].unsigned() != Some(1)
    {
        return Err(malformed("unsupported module envelope"));
    }
    envelope[2]
        .array()
        .ok_or_else(|| malformed("module envelope requires rows"))
}

fn check_inventory_bytes(actual: usize, limit: usize) -> Result<(), ParseError> {
    if actual > limit {
        return Err(ParseError::InventoryByteLimit { limit, actual });
    }
    Ok(())
}

fn malformed(message: &str) -> ParseError {
    ParseError::Malformed(message.into())
}

/// One preceding successful preparation. A concurrent replacement cannot
/// invalidate an issued offer or keep an older aggregate alive through a row.
#[derive(Default)]
pub struct ModuleProductBodyCache {
    previous: Mutex<ModuleProductOffer>,
}

impl ModuleProductBodyCache {
    pub fn offer(
        &self,
        requirements: &ProgramRequirements,
        limits: InventoryDecodeLimits,
        max_rows: usize,
    ) -> Result<ModuleProductOffer, ParseError> {
        let previous = self
            .previous
            .lock()
            .map_err(|_| ParseError::LimitExceeded("module body cache"))?;
        Ok(match &previous.0 {
            Some(g)
                if g.requirements == *requirements
                    && g.limits == limits
                    && g.rows.len() <= max_rows =>
            {
                previous.clone()
            }
            _ => ModuleProductOffer::default(),
        })
    }

    pub fn publish(&self, products: &WorldModuleProducts) -> Result<(), ParseError> {
        let previous = {
            let mut slot = self
                .previous
                .lock()
                .map_err(|_| ParseError::LimitExceeded("module body cache"))?;
            let mut pending = products
                .next
                .lock()
                .map_err(|_| ParseError::LimitExceeded("pending module offer"))?;
            pending
                .take()
                .map(|next| std::mem::replace(&mut *slot, next))
        };
        drop(previous);
        Ok(())
    }
}

/// Checked neutral products in manifest order, coupled to their receiving
/// operation. The manifest digest names the complete inventory on hits too.
pub struct WorldModuleProducts {
    products: Vec<FramedModuleProduct>,
    operation: Arc<InventoryOperation>,
    manifest_sha256: DigestBytes,
    expanded_len: usize,
    reused_groups: usize,
    received_rows: usize,
    next: Mutex<Option<ModuleProductOffer>>,
}

impl std::fmt::Debug for WorldModuleProducts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldModuleProducts")
            .field("rows", &self.products.len())
            .field("manifest_sha256", &self.manifest_sha256)
            .field("expanded_len", &self.expanded_len)
            .field("reused_groups", &self.reused_groups)
            .finish_non_exhaustive()
    }
}

impl WorldModuleProducts {
    pub fn products(&self) -> &[FramedModuleProduct] {
        &self.products
    }
    pub fn operation(&self) -> &Arc<InventoryOperation> {
        &self.operation
    }
    pub fn manifest_sha256(&self) -> &DigestBytes {
        &self.manifest_sha256
    }
    pub fn expanded_len(&self) -> usize {
        self.expanded_len
    }
    pub fn received_rows(&self) -> usize {
        self.received_rows
    }
    pub fn reused_groups(&self) -> usize {
        self.reused_groups
    }
}

#[cfg(test)]
#[test]
fn replacing_a_generation_releases_unselected_rows_and_bounds_policy_retention() {
    use ciborium::value::Value;

    fn packet(tag: &str, rows: Vec<Value>) -> Vec<u8> {
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&(tag, 1, rows), &mut bytes).unwrap();
        bytes
    }
    fn row(name: &str) -> (Value, Value) {
        let row = Value::Array(vec![
            "unit".into(),
            name.into(),
            Value::Bytes(vec![42]),
            Value::Array(Vec::new()),
        ]);
        let body = packet("TPMOD", vec![row]);
        let entry = Value::Array(vec![
            "unit".into(),
            name.into(),
            (body.len() as u64).into(),
            Value::Bytes(Sha256::digest(&body).to_vec()),
        ]);
        (entry, Value::Bytes(body))
    }

    let envelope = super::testing::envelope();
    let mut req = ProgramRequirements {
        schema_version: envelope.schema_version,
        projection_profile: envelope.projection_profile,
        toolchain: envelope.toolchain,
        execution_abi_version: envelope.execution_abi_version,
        target: envelope.target,
    };
    let limits = InventoryDecodeLimits::default();
    let operation = || Arc::new(InventoryOperation::new(limits));
    let cold = ModuleProductOffer::default();
    let cache = ModuleProductBodyCache::default();
    let (a, a_body) = row("A");
    let (b, b_body) = row("B");
    let both = cold
        .resolve(
            &packet("TPMODMAN", vec![a.clone(), b]),
            &packet("TPMODPACK", vec![a_body.clone(), b_body]),
            &req,
            operation(),
            ModuleOfferEligibility::FinalStage,
        )
        .unwrap();
    let discarded_row = Arc::downgrade(&both.products()[1].0);
    cache.publish(&both).unwrap();
    let pinned = cache.offer(&req, limits, 2).unwrap();
    let manifest = packet("TPMODMAN", vec![a]);
    let historical_generation = Arc::downgrade(pinned.0.as_ref().unwrap());
    let intermediate = pinned
        .resolve(
            &manifest,
            &packet("TPMODPACK", vec![]),
            &req,
            operation(),
            ModuleOfferEligibility::IntermediateStage,
        )
        .unwrap();
    assert_eq!(
        intermediate.products()[0].framing(),
        both.products()[0].framing()
    );
    assert!(intermediate.next.lock().unwrap().is_none());
    cache.publish(&intermediate).unwrap();
    assert_eq!(
        cache.offer(&req, limits, 2).unwrap().offered_rows().len(),
        2
    );
    let one = pinned
        .resolve(
            &manifest,
            &packet("TPMODPACK", vec![]),
            &req,
            operation(),
            ModuleOfferEligibility::FinalStage,
        )
        .unwrap();
    assert!(Arc::ptr_eq(&both.products()[0].0, &one.products()[0].0));
    cache.publish(&one).unwrap();
    assert!(discarded_row.upgrade().is_some());
    drop(pinned);
    assert!(historical_generation.upgrade().is_none());
    cache.publish(&both).unwrap();
    assert_eq!(
        cache.offer(&req, limits, 2).unwrap().offered_rows().len(),
        1
    );
    assert_eq!(both.products()[1].module, "B");
    drop(both);
    assert!(discarded_row.upgrade().is_none());

    // The stage can still be admitted when keeping its policy metadata would
    // exceed the optional next-offer ceiling.
    req.target.features.push("feature".repeat(600));
    let op = operation();
    let large_policy = op
        .with_budget(|budget| {
            cold.resolve_rows(
                &manifest,
                &packet("TPMODPACK", vec![a_body]),
                &req,
                &op,
                budget,
                ModuleOfferEligibility::FinalStage,
                4096,
            )
        })
        .unwrap();
    assert_eq!(large_policy.products()[0].module, "A");
    cache.publish(&large_policy).unwrap();
    assert_eq!(
        cache.offer(&req, limits, 10).unwrap().offered_rows().len(),
        0
    );
}
