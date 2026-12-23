//! A manifest issues ordered module owners and exact fragment references.
//! Physical delivery carries just the missing content in first-reference
//! order. Neither a cached body nor an offer establishes source selection.

use super::{
    parse_projected_group_with_budget, wire, FramedModuleProduct, FramedProductData,
    InventoryDecodeLimits, InventoryOperation, ModuleProductCoverage, OperationBudget, ParseError,
    ProgramRequirements, ProjectedGroup, RawModuleProduct,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

// The observed 39-module World uses 24 MiB of singleton bytes. The ceiling
// includes decoded groups, framing, indexes, policy storage and any companion files.
const MAX_RETAINED_MODULE_WORK: usize = 256 << 20;
type DigestBytes = [u8; 32];

#[derive(Clone)]
struct DecodedGroup {
    group: ProjectedGroup,
    work: usize,
}

#[derive(Clone)]
struct Fragment {
    bytes: Arc<[u8]>,
    // Interfaces are opaque. Bytes first encountered as an interface must
    // still pass the TPGRP decoder before use as a projected group.
    decoded: Option<DecodedGroup>,
}

struct Generation {
    requirements: ProgramRequirements,
    limits: InventoryDecodeLimits,
    remaining: usize,
    fragments: BTreeMap<DigestBytes, Fragment>,
    // Pin a whole row only when its *exact* manifest entry is selected.
    rows: BTreeMap<DigestBytes, FramedModuleProduct>,
}

/// Only the terminal stage of an admitted cell can supply the next request's offer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModuleOfferEligibility {
    IntermediateStage,
    FinalStage,
}

/// An immutable pin on the exact fragments advertised by one request.
#[derive(Clone, Default)]
pub struct ModuleProductOffer(Option<Arc<Generation>>);

impl ModuleProductOffer {
    pub fn offered_fragments(&self) -> impl ExactSizeIterator<Item = (DigestBytes, u64)> + '_ {
        static EMPTY: BTreeMap<DigestBytes, Fragment> = BTreeMap::new();
        self.0
            .as_ref()
            .map_or(&EMPTY, |generation| &generation.fragments)
            .iter()
            .map(|(digest, row)| (*digest, row.bytes.len() as u64))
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
        budget.charge(manifest.len())?;
        let final_stage = eligibility == ModuleOfferEligibility::FinalStage;
        let decoded = decode_inventory(
            manifest,
            pack,
            requirements,
            limits,
            budget,
            self.0.as_deref(),
            final_stage.then_some(retention_limit),
        )?;
        Ok(WorldModuleProducts {
            products: decoded.products,
            operation: Arc::clone(operation),
            manifest_sha256: Sha256::digest(manifest).into(),
            expanded_len: decoded.expanded_len,
            full_pack_len: decoded.full_pack_len,
            reused_groups: decoded.reused_groups,
            received_fragments: decoded.received_fragments,
            fragment_count: decoded.fragment_count,
            next: Mutex::new(final_stage.then_some(ModuleProductOffer(decoded.generation))),
        })
    }
}

#[derive(Clone, Copy)]
struct Reference {
    digest: DigestBytes,
    len: usize,
}

impl Reference {
    fn read(input: &mut &[u8]) -> Result<Self, ParseError> {
        let len = usize::try_from(wire::take_head(input, 0)?).map_err(|_| row_error())?;
        let digest = wire::take_payload(input, 2)?
            .try_into()
            .map_err(|_| row_error())?;
        if len == 0 {
            return Err(row_error());
        }
        Ok(Self { digest, len })
    }
}

fn row_error() -> ParseError {
    malformed("invalid fragment manifest row")
}

struct ManifestRow<'a> {
    unit: &'a str,
    module: &'a str,
    coverage: ModuleProductCoverage,
    interface: Reference,
    groups: Vec<(u32, Reference)>,
    framed_len: usize,
    stamp: DigestBytes,
}

impl<'a> ManifestRow<'a> {
    fn read(
        input: &mut &'a [u8],
        limits: InventoryDecodeLimits,
        budget: &mut OperationBudget,
    ) -> Result<Self, ParseError> {
        let before = *input;
        budget.charge(8)?;
        if wire::take_head(input, 4)? != 5 {
            return Err(row_error());
        }
        let text = |input: &mut &'a [u8]| {
            std::str::from_utf8(wire::take_payload(input, 3)?).map_err(|_| row_error())
        };
        let unit = text(input)?;
        let module = text(input)?;
        let coverage = match wire::take_payload(input, 3)? {
            b"complete" => ModuleProductCoverage::Complete,
            b"selected" => ModuleProductCoverage::Selected,
            _ => return Err(row_error()),
        };
        if wire::take_head(input, 4)? != 2 {
            return Err(row_error());
        }
        let interface = Reference::read(input)?;
        let count = usize::try_from(wire::take_head(input, 4)?).map_err(|_| row_error())?;
        wire::check_header(coverage, unit, module, interface.len, count, limits)?;
        let mut framed_len = wire::frame_header_len(coverage, unit, module, interface.len, count)?;
        let check_len = |actual| {
            if actual > limits.max_module_bytes {
                Err(ParseError::ModuleByteLimit {
                    limit: limits.max_module_bytes,
                    actual,
                })
            } else {
                Ok(())
            }
        };
        check_len(framed_len)?;
        // An ordinal, length, 32-byte digest and array head occupy at least
        // 37 bytes. Never allocate by an unverified declared array length.
        if count > input.len() / 37 {
            return Err(ParseError::Truncated);
        }
        budget.reserve::<(u32, Reference)>(count)?;
        budget.reserve_index::<u32>(count)?;
        let mut groups = Vec::with_capacity(count);
        let mut seen = BTreeSet::new();
        for _ in 0..count {
            budget.charge(4)?;
            if wire::take_head(input, 4)? != 3 {
                return Err(row_error());
            }
            let ordinal = u32::try_from(wire::take_head(input, 0)?).map_err(|_| row_error())?;
            if !seen.insert(ordinal) {
                return Err(ParseError::DuplicateDefinition(
                    "original group ordinal".into(),
                ));
            }
            let reference = Reference::read(input)?;
            framed_len = add_size(framed_len, wire::ModulePack::inline_len(reference.len)?)?;
            check_len(framed_len)?;
            groups.push((ordinal, reference));
        }
        let bytes = &before[..before.len() - input.len()];
        budget.charge(bytes.len())?;
        Ok(Self {
            unit,
            module,
            coverage,
            interface,
            groups,
            framed_len,
            stamp: Sha256::digest(bytes).into(),
        })
    }
}

fn add_size(left: usize, right: usize) -> Result<usize, ParseError> {
    left.checked_add(right)
        .ok_or(ParseError::LimitExceeded("inventory bytes"))
}

struct Delivery<'a> {
    offered: Option<&'a Generation>,
    bodies: wire::ModulePack<'a>,
    fragments: BTreeMap<DigestBytes, Fragment>,
    full_body_bytes: usize,
    reused_groups: usize,
}

impl Delivery<'_> {
    /// The first occurrence consumes exactly one inline body unless the
    /// current request offered it. Every subsequent use still checks length.
    fn fragment(
        &mut self,
        reference: Reference,
        budget: &mut OperationBudget,
    ) -> Result<&mut Fragment, ParseError> {
        use std::collections::btree_map::Entry;
        budget.charge(1)?;
        let Reference { len, digest } = reference;
        let fragment = match self.fragments.entry(digest) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(slot) => {
                budget.reserve_index::<(DigestBytes, Fragment)>(1)?;
                budget.reserve::<[usize; 2]>(1)?;
                budget.charge(len)?;
                self.full_body_bytes =
                    add_size(self.full_body_bytes, wire::ModulePack::inline_len(len)?)?;
                let bytes =
                    if let Some(offered) = self.offered.and_then(|g| g.fragments.get(&digest)) {
                        Arc::clone(&offered.bytes)
                    } else {
                        let inline = self.bodies.take_inline()?;
                        if inline.len() != len {
                            return Err(malformed("inline fragment length differs from manifest"));
                        }
                        Arc::from(inline)
                    };
                slot.insert(Fragment {
                    bytes,
                    decoded: None,
                })
            }
        };
        if fragment.bytes.len() != len {
            return Err(malformed("conflicting fragment length"));
        }
        Ok(fragment)
    }

    fn interface(
        &mut self,
        reference: Reference,
        budget: &mut OperationBudget,
    ) -> Result<Arc<[u8]>, ParseError> {
        let known = self.fragments.contains_key(&reference.digest)
            || self
                .offered
                .is_some_and(|g| g.fragments.contains_key(&reference.digest));
        let fragment = self.fragment(reference, budget)?;
        budget.charge(reference.len)?;
        if !known && DigestBytes::from(Sha256::digest(&fragment.bytes)) != reference.digest {
            return Err(malformed("interface digest differs from manifest"));
        }
        Ok(Arc::clone(&fragment.bytes))
    }

    fn group(
        &mut self,
        reference: Reference,
        requirements: &ProgramRequirements,
        limits: InventoryDecodeLimits,
        budget: &mut OperationBudget,
    ) -> Result<(ProjectedGroup, Arc<[u8]>), ParseError> {
        let known = self
            .offered
            .and_then(|g| g.fragments.get(&reference.digest))
            .and_then(|f| f.decoded.as_ref())
            .cloned();
        let fragment = self.fragment(reference, budget)?;
        let bytes = Arc::clone(&fragment.bytes);
        let before = budget.remaining();
        // With insufficient remaining work, replay the decoder's partial
        // charges so hits observe the same first refusal as a cold read.
        let (group, reused) = if let Some(known) = known.filter(|g| g.work <= before) {
            budget.charge(known.work)?;
            (known.group, true)
        } else {
            let group =
                parse_projected_group_with_budget(&bytes, requirements, limits.program, budget)?;
            if *group.fragment_sha256() != reference.digest {
                return Err(malformed("projected group digest differs from manifest"));
            }
            (group, false)
        };
        fragment.decoded = Some(DecodedGroup {
            group: group.clone(),
            work: before - budget.remaining(),
        });
        self.reused_groups += usize::from(reused);
        Ok((group, bytes))
    }
    fn resolve_product(
        &mut self,
        row: ManifestRow<'_>,
        requirements: &ProgramRequirements,
        limits: InventoryDecodeLimits,
        budget: &mut OperationBudget,
    ) -> Result<FramedModuleProduct, ParseError> {
        let ManifestRow {
            unit,
            module,
            coverage,
            interface,
            groups,
            framed_len,
            stamp,
        } = row;
        let iface = self.interface(interface, budget)?;
        budget.charge(unit.len() + module.len() + interface.len)?;
        budget.reserve::<(FramedProductData, [usize; 2])>(1)?;
        budget.reserve::<(ProjectedGroup, Arc<[u8]>)>(groups.len())?;
        budget.charge(framed_len)?;
        let cached = self.offered.and_then(|g| g.rows.get(&stamp));
        enum Assembly<'a> {
            Shared(&'a FramedModuleProduct),
            Fresh {
                groups: Vec<ProjectedGroup>,
                fragments: Vec<Arc<[u8]>>,
            },
        }
        let mut assembly = match cached {
            Some(product) => Assembly::Shared(product),
            None => Assembly::Fresh {
                groups: Vec::with_capacity(groups.len()),
                fragments: Vec::with_capacity(groups.len()),
            },
        };
        for (ordinal, reference) in groups {
            let (group, bytes) = self.group(reference, requirements, limits, budget)?;
            if group.original_ordinal() != ordinal {
                return Err(malformed("projected group ordinal differs from manifest"));
            }
            if let Assembly::Fresh {
                groups: projected,
                fragments,
            } = &mut assembly
            {
                projected.push(group);
                fragments.push(bytes);
            }
        }
        let product = match assembly {
            Assembly::Shared(product) => product.clone(),
            Assembly::Fresh { groups, fragments } => {
                FramedModuleProduct(Arc::new(FramedProductData {
                    coverage,
                    product: RawModuleProduct {
                        unit: unit.to_owned(),
                        module: module.to_owned(),
                        interface: iface.to_vec(),
                        groups,
                    },
                    fragments,
                    framing_len: framed_len,
                    framing: Default::default(),
                    framing_digest: Default::default(),
                    interface_digest: interface.digest.into(),
                }))
            }
        };
        // Neither an offered TPGRP nor a matching hash authorizes a binder
        // under a different owner. Check every logical association.
        super::validate_module_binders(&product.groups, unit, module, budget)?;
        Ok(product)
    }
}

struct DecodedInventory {
    products: Vec<FramedModuleProduct>,
    expanded_len: usize,
    full_pack_len: usize,
    reused_groups: usize,
    received_fragments: usize,
    fragment_count: usize,
    generation: Option<Arc<Generation>>,
}

fn decode_inventory(
    manifest: &[u8],
    pack: &[u8],
    requirements: &ProgramRequirements,
    limits: InventoryDecodeLimits,
    budget: &mut OperationBudget,
    offered: Option<&Generation>,
    retention_limit: Option<usize>,
) -> Result<DecodedInventory, ParseError> {
    check_inventory_bytes(add_size(manifest.len(), pack.len())?, limits.max_bytes)?;
    let initial = budget.remaining();
    budget.charge(4)?;
    let mut input = manifest;
    if wire::take_head(&mut input, 4)? != 3
        || wire::take_payload(&mut input, 3)? != b"TPFRAGMAN"
        || wire::take_head(&mut input, 0)? != 1
    {
        return Err(malformed("unsupported fragment manifest"));
    }
    let count = usize::try_from(wire::take_head(&mut input, 4)?).map_err(|_| row_error())?;
    if count > input.len() / 37 {
        return Err(ParseError::Truncated);
    }
    let bodies = wire::ModulePack::read(pack, budget)?;
    let received_fragments = bodies.len();
    let mut delivery = Delivery {
        offered,
        bodies,
        fragments: BTreeMap::new(),
        full_body_bytes: 0,
        reused_groups: 0,
    };
    budget.reserve::<FramedModuleProduct>(count)?;
    budget.reserve_index::<(&str, &str)>(count)?;
    let mut owners = BTreeSet::new();
    let mut products = Vec::with_capacity(count);
    let retention_limit = retention_limit.filter(|_| count != 0).and_then(|limit| {
        let index = count.checked_mul(std::mem::size_of::<(
            DigestBytes,
            FramedModuleProduct,
            [usize; 4],
        )>())?;
        limit
            .checked_sub(index)?
            .checked_sub(retention_policy_bytes(requirements))
    });
    let mut rows = BTreeMap::new();
    let mut expanded_len = 0;
    let mut logical_bodies = 0;
    let mut logical_bytes = 0;
    for _ in 0..count {
        let row = ManifestRow::read(&mut input, limits, budget)?;
        if !owners.insert((row.unit, row.module)) {
            return Err(ParseError::DuplicateDefinition(format!(
                "module {}:{}",
                row.unit, row.module
            )));
        }
        expanded_len = add_size(expanded_len, row.framed_len)?;
        check_inventory_bytes(expanded_len, limits.max_bytes)?;
        // Charge every logical reference, including duplicate interfaces and
        // omissions. Physical delivery is bounded independently at entry.
        logical_bodies = add_size(logical_bodies, 1 + row.groups.len())?;
        logical_bytes = add_size(
            logical_bytes,
            wire::ModulePack::inline_len(row.interface.len)?,
        )?;
        for (_, reference) in &row.groups {
            logical_bytes = add_size(logical_bytes, wire::ModulePack::inline_len(reference.len)?)?;
        }
        let logical = add_size(
            logical_bytes,
            delivery.bodies.header_len_for(logical_bodies),
        )?;
        check_inventory_bytes(add_size(manifest.len(), logical)?, limits.max_bytes)?;
        let stamp = row.stamp;
        let product = delivery.resolve_product(row, requirements, limits, budget)?;
        if retention_limit.is_some() {
            rows.insert(stamp, product.clone());
        }
        products.push(product);
    }
    if !input.is_empty() {
        return Err(ParseError::TrailingBytes);
    }
    let fragment_count = delivery.fragments.len();
    let full_pack_len = add_size(
        delivery.bodies.header_len_for(fragment_count),
        delivery.full_body_bytes,
    )?;
    delivery.bodies.finish()?;
    // Retaining validated fragments is optional. Include all charged
    // validation work conservatively, including future singleton materialization.
    let generation = retention_limit
        .and_then(|limit| limit.checked_sub(initial - budget.remaining()))
        .map(|remaining| {
            Arc::new(Generation {
                requirements: requirements.clone(),
                limits,
                remaining,
                fragments: delivery.fragments,
                rows,
            })
        });
    Ok(DecodedInventory {
        products,
        expanded_len,
        full_pack_len,
        reused_groups: delivery.reused_groups,
        received_fragments,
        fragment_count,
        generation,
    })
}

/// A portable product may enter ordinary admission. Preview support can
/// describe a selection, and still needs a separately certified driver.
pub(super) fn decode_archive(
    mut bytes: &[u8],
    requirements: &ProgramRequirements,
    limits: InventoryDecodeLimits,
    budget: &mut OperationBudget,
) -> Result<super::ActivationPreviewProducts, ParseError> {
    use super::ActivationPreviewProducts::{CompleteInventory, ExecutionArchive};
    if wire::take_head(&mut bytes, 4)? != 3
        || wire::take_payload(&mut bytes, 3)? != b"TPFRAGARCH"
        || wire::take_head(&mut bytes, 0)? != 1
        || wire::take_head(&mut bytes, 4)? != 3
    {
        return Err(malformed("invalid fragment archive header"));
    }
    enum Mode {
        Portable,
        Preview,
    }
    let mode = match wire::take_payload(&mut bytes, 3)? {
        b"portable" => Mode::Portable,
        b"preview" => Mode::Preview,
        _ => return Err(malformed("unknown fragment archive mode")),
    };
    let manifest = wire::take_payload(&mut bytes, 2)?;
    let pack = wire::take_payload(&mut bytes, 2)?;
    if !bytes.is_empty() {
        return Err(ParseError::TrailingBytes);
    }
    let products =
        decode_inventory(manifest, pack, requirements, limits, budget, None, None)?.products;
    let has = |coverage| products.iter().any(|p| p.coverage() == coverage);
    match mode {
        Mode::Portable if !has(ModuleProductCoverage::Selected) => Ok(CompleteInventory(products)),
        Mode::Preview
            if has(ModuleProductCoverage::Selected) && has(ModuleProductCoverage::Complete) =>
        {
            Ok(ExecutionArchive(products))
        }
        Mode::Portable => Err(malformed("portable archive includes selected groups")),
        Mode::Preview => Err(malformed(
            "preview archive requires complete and selected modules",
        )),
    }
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
                    && g.fragments.len() <= max_rows =>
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
    received_fragments: usize,
    fragment_count: usize,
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
    /// Size of the canonical TPFRAGPACK containing every distinct referenced body.
    pub fn full_pack_len(&self) -> usize {
        self.full_pack_len
    }

    pub fn fragment_count(&self) -> usize {
        self.fragment_count
    }
    pub fn received_fragments(&self) -> usize {
        self.received_fragments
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
        let body = name.as_bytes().to_vec();
        let entry = Value::Array(vec![
            "unit".into(),
            name.into(),
            "complete".into(),
            Value::Array(vec![
                (body.len() as u64).into(),
                Value::Bytes(Sha256::digest(&body).to_vec()),
            ]),
            Value::Array(Vec::new()),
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
            &packet("TPFRAGMAN", vec![a.clone(), b]),
            &packet("TPFRAGPACK", vec![a_body.clone(), b_body]),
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
    assert_eq!(too_small.offered_fragments().len(), 0);
    let manifest = packet("TPFRAGMAN", vec![a]);
    let historical_generation = Arc::downgrade(pinned.0.as_ref().unwrap());
    let intermediate = pinned
        .resolve(
            &manifest,
            &packet("TPFRAGPACK", vec![]),
            &req,
            operation(),
            ModuleOfferEligibility::IntermediateStage,
        )
        .unwrap();
    let reused = &intermediate.products()[0];
    assert_eq!(reused.framing_len(), both.products()[0].framing_len());
    assert_eq!(reused.framing_sha256(), both.products()[0].framing_sha256());
    assert!(reused.0.framing.get().is_none());
    assert_eq!(
        intermediate.products()[0].framing(),
        both.products()[0].framing()
    );
    assert!(intermediate.next.lock().unwrap().is_none());
    cache
        .publish_with_files(&intermediate, |_| panic!("intermediate file pin"))
        .unwrap();
    let (current, companion) = cache.offer_with_files(&req, limits, 2).unwrap();
    assert_eq!(current.offered_fragments().len(), 2);
    assert!(Arc::ptr_eq(&files, &companion));
    drop((current, companion));
    let one = pinned
        .resolve(
            &manifest,
            &packet("TPFRAGPACK", vec![]),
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
    assert_eq!(current.offered_fragments().len(), 1);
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
                &packet("TPFRAGPACK", vec![a_body]),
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
    assert_eq!(current.offered_fragments().len(), 0);
    assert!(companion.is_empty());
}
