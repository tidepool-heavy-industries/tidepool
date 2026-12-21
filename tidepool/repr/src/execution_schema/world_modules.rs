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
// includes decoded groups, framing, indexes, policy storage and any companion files.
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
    remaining: usize,
    rows: BTreeMap<DigestBytes, Row>,
}

/// Only the terminal stage of an admitted cell can supply the next request's offer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModuleOfferEligibility {
    IntermediateStage,
    FinalStage,
}

/// The optional index has its own retention allowance. Reaching that limit
/// discards the partial candidate while mandatory stage validation continues.
struct CandidateRows {
    rows: BTreeMap<DigestBytes, Row>,
    remaining: usize,
}

impl CandidateRows {
    fn new(
        eligibility: ModuleOfferEligibility,
        requirements: &ProgramRequirements,
        row_count: usize,
        limit: usize,
    ) -> Option<Self> {
        if eligibility == ModuleOfferEligibility::IntermediateStage || row_count == 0 {
            return None;
        }
        let index_bytes =
            row_count.checked_mul(std::mem::size_of::<(DigestBytes, Row, [usize; 4])>())?;
        let remaining = limit
            .checked_sub(retention_policy_bytes(requirements))?
            .checked_sub(index_bytes)?;
        Some(Self {
            rows: BTreeMap::new(),
            remaining,
        })
    }

    fn try_insert(&mut self, digest: DigestBytes, row: &Row) -> bool {
        // Hash, canonical size and equality each charge a pass over existing
        // bytes without retaining another copy.
        let resident_work = row
            .validation_work
            .saturating_sub(row.product.framing().len().saturating_mul(3));
        let Some(remaining) = self.remaining.checked_sub(resident_work) else {
            return false;
        };
        self.remaining = remaining;
        self.rows.insert(digest, row.clone());
        true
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
        let mut full_pack_len = bodies.header_len_for(entries.len());
        if received_rows > entries.len() {
            return Err(malformed("extra module pack bodies"));
        }
        budget.reserve::<FramedModuleProduct>(entries.len())?;
        budget.reserve_index::<DigestBytes>(entries.len())?;
        let mut digests = BTreeSet::new();
        let mut candidate =
            CandidateRows::new(eligibility, requirements, entries.len(), retention_limit);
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
            full_pack_len = full_pack_len
                .checked_add(wire::ModulePack::inline_len(entry.len)?)
                .ok_or(ParseError::LimitExceeded("inventory bytes"))?;
            check_inventory_bytes(
                manifest.len().saturating_add(full_pack_len),
                limits.max_bytes,
            )?;
            if !owners.insert((entry.unit, entry.module)) {
                return Err(ParseError::DuplicateDefinition(format!(
                    "module {}:{}",
                    entry.unit, entry.module
                )));
            }
            if !digests.insert(entry.digest) {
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
            if let Some(pending) = &mut candidate {
                if !pending.try_insert(entry.digest, &row) {
                    candidate = None;
                }
            }
            products.push(row.product);
        }
        bodies.finish()?;
        let next = Mutex::new(
            (eligibility == ModuleOfferEligibility::FinalStage).then(|| {
                ModuleProductOffer(candidate.map(|candidate| {
                    Arc::new(Generation {
                        requirements: requirements.clone(),
                        limits,
                        remaining: candidate.remaining,
                        rows: candidate.rows,
                    })
                }))
            }),
        );
        Ok(WorldModuleProducts {
            products,
            operation: Arc::clone(operation),
            manifest_sha256,
            expanded_len,
            full_pack_len,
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
        super::ModuleEnvelope::WorldSingleton,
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
pub struct ModuleProductBodyCache<Files = ()> {
    previous: Mutex<(ModuleProductOffer, Files)>,
}

impl ModuleProductBodyCache {
    pub fn offer(
        &self,
        requirements: &ProgramRequirements,
        limits: InventoryDecodeLimits,
        max_rows: usize,
    ) -> Result<ModuleProductOffer, ParseError> {
        self.offer_with_files(requirements, limits, max_rows)
            .map(|(offer, ())| offer)
    }

    pub fn publish(&self, products: &WorldModuleProducts) -> Result<(), ParseError> {
        self.publish_with_files(products, |_| ())
    }
}

impl<Files: Clone + Default> ModuleProductBodyCache<Files> {
    /// The host owns the companion file index. Keep its pin and publication
    /// atomic with the row generation, including policy misses and eviction.
    pub fn offer_with_files(
        &self,
        requirements: &ProgramRequirements,
        limits: InventoryDecodeLimits,
        max_rows: usize,
    ) -> Result<(ModuleProductOffer, Files), ParseError> {
        let previous = self
            .previous
            .lock()
            .map_err(|_| ParseError::LimitExceeded("module body cache"))?;
        let (rows, files) = &*previous;
        Ok(match &rows.0 {
            Some(g)
                if g.requirements == *requirements
                    && g.limits == limits
                    && g.rows.len() <= max_rows =>
            {
                (rows.clone(), files.clone())
            }
            _ => Default::default(),
        })
    }

    /// Share the existing retention allowance. An ineligible stage never
    /// allocates the companion index or displaces a preceding offer.
    pub fn publish_with_files(
        &self,
        products: &WorldModuleProducts,
        index: impl FnOnce(usize) -> Files,
    ) -> Result<(), ParseError> {
        let Some(next) = products
            .next
            .lock()
            .map_err(|_| ParseError::LimitExceeded("pending module offer"))?
            .take()
        else {
            return Ok(());
        };
        let files = next
            .0
            .as_ref()
            .map(|g| index(g.remaining))
            .unwrap_or_default();
        let previous = {
            let mut slot = self
                .previous
                .lock()
                .map_err(|_| ParseError::LimitExceeded("module body cache"))?;
            std::mem::replace(&mut *slot, (next, files))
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
    full_pack_len: usize,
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
    /// Size of the canonical TPMODPACK with every manifest row included.
    pub fn full_pack_len(&self) -> usize {
        self.full_pack_len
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
    let cache = ModuleProductBodyCache::<Arc<Vec<u8>>>::default();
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
    cache
        .publish_with_files(&both, |remaining| {
            assert!(remaining > 0 && remaining < MAX_RETAINED_MODULE_WORK);
            Arc::new(vec![1])
        })
        .unwrap();
    let (pinned, files) = cache.offer_with_files(&req, limits, 2).unwrap();
    let historical_files = Arc::downgrade(&files);
    assert_eq!(files.as_slice(), &[1]);
    let (too_small, absent) = cache.offer_with_files(&req, limits, 1).unwrap();
    assert!(absent.is_empty());
    assert_eq!(too_small.offered_rows().len(), 0);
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
    cache
        .publish_with_files(&intermediate, |_| panic!("intermediate file pin"))
        .unwrap();
    let (current, companion) = cache.offer_with_files(&req, limits, 2).unwrap();
    assert_eq!(current.offered_rows().len(), 2);
    assert!(Arc::ptr_eq(&files, &companion));
    drop((current, companion));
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
    cache
        .publish_with_files(&one, |_| Arc::new(vec![2]))
        .unwrap();
    assert_eq!(files.as_slice(), &[1]);
    drop(files);
    assert!(historical_files.upgrade().is_none());
    assert!(discarded_row.upgrade().is_some());
    drop(pinned);
    assert!(historical_generation.upgrade().is_none());
    cache
        .publish_with_files(&both, |_| panic!("repeated file pin"))
        .unwrap();
    let (current, companion) = cache.offer_with_files(&req, limits, 2).unwrap();
    assert_eq!(current.offered_rows().len(), 1);
    assert_eq!(companion.as_slice(), &[2]);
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
    cache
        .publish_with_files(&large_policy, |_| panic!("pin exceeds policy"))
        .unwrap();
    let (current, companion) = cache.offer_with_files(&req, limits, 10).unwrap();
    assert_eq!(current.offered_rows().len(), 0);
    assert!(companion.is_empty());
}
