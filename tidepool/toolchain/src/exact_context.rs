//! Immutable exact snapshots. Resident maps retain structural sharing; the
//! operation-local materializer applies their library diff to FVM HAMTs.

use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::OnceLock;

use cid::Cid;
use fvm_ipld_blockstore::Blockstore;
#[cfg(test)]
use fvm_ipld_blockstore::MemoryBlockstore;
use fvm_ipld_encoding::DAG_CBOR;
use fvm_ipld_hamt::{BytesKey, Config, Hamt};
use imbl::{ordmap::DiffItem, OrdMap};
use multihash_codetable::{Code, MultihashDigest};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::artifact_inventory::{
    ArtifactBinding, ArtifactBindingNode, ArtifactGraphSelection, ArtifactId, ArtifactSelectionId,
    ScopeProofV3,
};
use crate::declaration_context::{
    NativeAvailabilitySnapshotFacts, NativeContributionSnapshotFacts, NativeTransportMode,
};
use crate::declaration_join::{ExactLexicalNode, ExactModuleIdentity};

mod native_components;
pub(crate) use native_components::{
    ImmutableNativeAcquiredClosureRecordRef, ImmutableNativeComponentRecordRef,
    NativeAcquiredClosureRecordCodec, NativeAcquiredClosureRecords, NativeComponentRecordCodec,
    NativeComponentRecords,
};

// Transport facts retain canonical tuple order; decoding never acquires a view.
pub(crate) mod serde_ord_map {
    use super::*;
    pub fn serialize<K: Ord + Clone + Serialize, V: Clone + Serialize, S: serde::Serializer>(
        map: &OrdMap<K, V>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(map.iter())
    }
    pub fn deserialize<
        'de,
        K: Ord + Clone + Deserialize<'de>,
        V: Clone + Deserialize<'de>,
        D: serde::Deserializer<'de>,
    >(
        deserializer: D,
    ) -> Result<OrdMap<K, V>, D::Error> {
        let rows = Vec::<(K, V)>::deserialize(deserializer)?;
        if rows.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(serde::de::Error::custom("noncanonical immutable map"));
        }
        Ok(rows.into_iter().collect())
    }
}
pub(crate) mod serde_ord_set {
    use super::*;
    pub fn serialize<K: Ord + Clone + Serialize, S: serde::Serializer>(
        set: &imbl::OrdSet<K>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(set.iter())
    }
    pub fn deserialize<'de, K: Ord + Clone + Deserialize<'de>, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<imbl::OrdSet<K>, D::Error> {
        let rows = Vec::<K>::deserialize(deserializer)?;
        if rows.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(serde::de::Error::custom("noncanonical immutable set"));
        }
        Ok(rows.into_iter().collect())
    }
}

const HAMT_CONFIG: Config = Config {
    bit_width: 5,
    min_data_depth: 0,
    max_array_width: 3,
};

#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("missing immutable block {0}")]
    MissingBlock(Cid),
    #[error("immutable block {0} failed its CID integrity check")]
    Integrity(Cid),
    #[error("unsupported immutable block CID {0}")]
    UnsupportedCid(Cid),
    #[error("immutable block storage: {0}")]
    Storage(#[source] anyhow::Error),
    #[error("snapshot checkpoint: {0}")]
    Checkpoint(#[from] std::io::Error),
    #[error("compiler context encoding version {found} is unsupported; expected {expected}")]
    UnsupportedContextVersion { found: u32, expected: u32 },
    #[error("malformed immutable snapshot: {0}")]
    Malformed(String),
}

/// Projection keeps legacy materialization errors separate from operation refusal.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SnapshotProjectionError {
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
    #[error(transparent)]
    Operation(#[from] tidepool_repr::execution_schema::ParseError),
    #[error("snapshot projection checkpoint: {0}")]
    Checkpoint(#[from] std::io::Error),
    #[error("selected snapshot key is outside its cold fact owner")]
    MissingFact,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct MapProjectionWork {
    pub(crate) key_lookups: u64,
    pub(crate) reused_values: u64,
    pub(crate) route_blocks: u64,
    pub(crate) route_bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct FrontierProjectionWork {
    pub(crate) root_references: u64,
    pub(crate) edges: u64,
    pub(crate) reused_blocks: u64,
    pub(crate) reused_bytes: u64,
    pub(crate) new_blocks: u64,
    pub(crate) new_bytes: u64,
    pub(crate) staged_hash_bytes: u64,
}

/// Count borrowed scalar/key wire bytes before allocating their encoding or copy.
/// The publication codecs use scalar CID wires; this never serializes facts.
fn projection_wire_bound<T: Serialize>(
    value: &T,
    operation: &tidepool_repr::execution_schema::InventoryOperation,
) -> Result<(), SnapshotProjectionError> {
    struct Counter<'a> {
        operation: &'a tidepool_repr::execution_schema::InventoryOperation,
        refused: Option<tidepool_repr::execution_schema::ParseError>,
    }
    impl std::io::Write for Counter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let amount = bytes
                .len()
                .checked_mul(4)
                .ok_or_else(|| std::io::Error::other("snapshot wire bound overflow"))?;
            if let Err(error) = self.operation.charge(amount) {
                self.refused = Some(error);
                return Err(std::io::Error::other("snapshot wire budget"));
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter {
        operation,
        refused: None,
    };
    if let Err(error) = ciborium::ser::into_writer(value, &mut counter) {
        if let Some(error) = counter.refused {
            return Err(error.into());
        }
        return Err(malformed(error).into());
    }
    Ok(())
}

macro_rules! root_type {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Cid);

        impl $name {
            pub fn cid(&self) -> &Cid {
                &self.0
            }
        }
    };
}

root_type!(SnapshotMapRoot);
root_type!(SelectionRoot);
root_type!(ContextRoot);

/// A key's encoding is a typed tuple, never a rendered name or a CBOR map
/// with a compound key. Its concrete Rust type belongs to the map's owner.
pub trait SnapshotKey: Ord + Clone + Serialize + DeserializeOwned {
    fn encode_key(&self) -> Result<Vec<u8>, SnapshotError> {
        fvm_ipld_encoding::to_vec(&(self,)).map_err(malformed)
    }

    fn decode_key(bytes: &[u8]) -> Result<Self, SnapshotError> {
        let (key,): (Self,) = fvm_ipld_encoding::from_slice(bytes).map_err(malformed)?;
        Ok(key)
    }
}

impl SnapshotKey for u64 {}
impl SnapshotKey for [u8; 32] {}
impl SnapshotKey for String {}
impl SnapshotKey for ArtifactId {}
impl SnapshotKey for ArtifactSelectionId {}
impl SnapshotKey for ArtifactBinding {}
impl SnapshotKey for ArtifactBindingNode {}
impl SnapshotKey for crate::declaration_join::ExactModuleIdentity {}

fn malformed(error: impl std::fmt::Display) -> SnapshotError {
    SnapshotError::Malformed(error.to_string())
}

fn storage_error(source: anyhow::Error) -> SnapshotError {
    match source.downcast::<SnapshotError>() {
        Ok(error) => error,
        Err(source) => SnapshotError::Storage(source),
    }
}

fn hamt_error(error: fvm_ipld_hamt::Error) -> SnapshotError {
    match error {
        fvm_ipld_hamt::Error::Dynamic(source) => match source.downcast::<SnapshotError>() {
            Ok(error) => error,
            Err(source) => malformed(source),
        },
        other => malformed(other),
    }
}

struct CheckedStore<'a, BS>(&'a BS);
impl<BS: Blockstore> Blockstore for CheckedStore<'_, BS> {
    fn get(&self, cid: &Cid) -> anyhow::Result<Option<Vec<u8>>> {
        let bytes = self
            .0
            .get(cid)
            .map_err(storage_error)?
            .ok_or(SnapshotError::MissingBlock(*cid))?;
        verify_block(cid, &bytes)?;
        Ok(Some(bytes))
    }
    fn put_keyed(&self, cid: &Cid, bytes: &[u8]) -> anyhow::Result<()> {
        verify_block(cid, bytes)?;
        self.0.put_keyed(cid, bytes).map_err(storage_error)?;
        Ok(())
    }
}

pub fn verify_block(cid: &Cid, bytes: &[u8]) -> Result<(), SnapshotError> {
    if cid.version() != cid::Version::V1
        || cid.codec() != DAG_CBOR
        || cid.hash().code() != u64::from(Code::Blake2b256)
        || cid.hash().size() != 32
    {
        return Err(SnapshotError::UnsupportedCid(*cid));
    }
    if &Code::Blake2b256.digest(bytes) != cid.hash() {
        return Err(SnapshotError::Integrity(*cid));
    }
    Ok(())
}

fn read_checked_bytes<BS: Blockstore>(store: &BS, cid: &Cid) -> Result<Vec<u8>, SnapshotError> {
    let bytes = store
        .get(cid)
        .map_err(storage_error)?
        .ok_or(SnapshotError::MissingBlock(*cid))?;
    verify_block(cid, &bytes)?;
    Ok(bytes)
}

pub fn read_value<T: DeserializeOwned, BS: Blockstore>(
    store: &BS,
    cid: &Cid,
) -> Result<T, SnapshotError> {
    fvm_ipld_encoding::from_slice(&read_checked_bytes(store, cid)?).map_err(malformed)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MaterializationMetrics {
    pub blocks: u64,
    pub staged_bytes: u64,
    /// All bytes offered to this materializer's block writer, including
    /// previously encoded leaves and blocks whose CID already exists.
    pub offered_bytes: u64,
    /// Output bytes encoded by `materialize_value`. Library HAMT/key encoding
    /// and immutable leaf encoders execute outside this counter.
    pub serialized_bytes: u64,
    /// Bytes authenticated by this materializer, including existing block
    /// reads and reuse checks. CID construction is a separate hash operation.
    pub cid_validation_bytes: u64,
    pub changed_entries: u64,
}

/// Bytes stay owned until the run transaction either commits or refuses. This
/// packet has no durability or compiler authority of its own.
#[derive(Clone, Debug, Default)]
pub struct StagedBlocks {
    blocks: Vec<(Cid, Arc<[u8]>)>,
    issued_blocks: std::collections::BTreeMap<Cid, IssuedBlock>,
    metrics: MaterializationMetrics,
}

/// Only these owners can supply verified bytes and the links decoded from them.
/// A receiving frontier always computes the incoming count for its own roots.
#[derive(Clone, Debug)]
enum IssuedBlock {
    ScopeLeaf(Arc<[u8]>),
    Reachable {
        bytes: Arc<[u8]>,
        children: Arc<[Cid]>,
    },
}

impl IssuedBlock {
    fn bytes(&self) -> &Arc<[u8]> {
        match self {
            Self::ScopeLeaf(bytes) => bytes,
            Self::Reachable { bytes, .. } => bytes,
        }
    }
}

impl StagedBlocks {
    // Materializer::finish sorts once. Every frontier can borrow this index
    // without rebuilding a map of all staged blocks, including unreachable ones.
    fn bytes(&self, cid: &Cid) -> Result<&Arc<[u8]>, SnapshotError> {
        self.blocks
            .binary_search_by(|(key, _)| key.cmp(cid))
            .map(|index| &self.blocks[index].1)
            .map_err(|_| SnapshotError::MissingBlock(*cid))
    }

    fn issued_children(
        &self,
        cid: &Cid,
        bytes: &Arc<[u8]>,
        work: &mut FrontierWork,
    ) -> Option<Arc<[Cid]>> {
        match self
            .issued_blocks
            .get(cid)
            .filter(|block| Arc::ptr_eq(block.bytes(), bytes))?
        {
            IssuedBlock::ScopeLeaf(_) => {
                work.record_scope_leaf(bytes.len());
                Some(Arc::from([]))
            }
            IssuedBlock::Reachable { children, .. } => Some(Arc::clone(children)),
        }
    }

    pub fn blocks(&self) -> &[(Cid, Arc<[u8]>)] {
        &self.blocks
    }

    pub fn metrics(&self) -> MaterializationMetrics {
        self.metrics
    }

    pub fn into_blocks(self) -> impl Iterator<Item = (Cid, Arc<[u8]>)> {
        self.blocks.into_iter()
    }
}

/// Current-root block custody for an immutable snapshot. Reference counts are
/// local to this frontier, so forks share bytes without owning predecessor
/// frontiers. Only staged/replaced paths change during publication.
#[derive(Clone, Default)]
pub(crate) struct ReachableBlocks {
    roots: Vec<Cid>,
    blocks: OrdMap<Cid, ReachableBlock>,
    work: FrontierWork,
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(crate) struct FrontierWork {
    pub(crate) link_visits: u64,
    pub(crate) unlink_visits: u64,
    /// Submitted verification input, including rejection before digest computation.
    pub(crate) verified_bytes: u64,
    /// Submitted decode input, including rejection during budget admission.
    pub(crate) decoded_bytes: u64,
    pub(crate) issued_scope_leaves: u64,
    pub(crate) issued_scope_bytes: u64,
}

impl FrontierWork {
    fn record_scope_leaf(&mut self, bytes: usize) {
        use crate::host_work::{record_host_work, HostWorkCounter};
        self.issued_scope_leaves = self.issued_scope_leaves.saturating_add(1);
        self.issued_scope_bytes = self.issued_scope_bytes.saturating_add(bytes as u64);
        record_host_work(HostWorkCounter::FrontierIssuedScopeLeaf, 1);
        record_host_work(HostWorkCounter::FrontierIssuedScopeByte, bytes as u64);
    }

    fn record_verify(&mut self, bytes: usize) {
        use crate::host_work::{record_host_work, HostWorkCounter};
        self.verified_bytes = self.verified_bytes.saturating_add(bytes as u64);
        record_host_work(HostWorkCounter::FrontierVerificationInputByte, bytes as u64);
    }

    fn record_decode(&mut self, bytes: usize) {
        use crate::host_work::{record_host_work, HostWorkCounter};
        self.decoded_bytes = self.decoded_bytes.saturating_add(bytes as u64);
        record_host_work(HostWorkCounter::FrontierDecodeInputByte, bytes as u64);
    }
}

/// The named roots that define a compiler world's semantic frontier.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SemanticRoots {
    pub(crate) primary: Cid,
    pub(crate) associations: Cid,
    pub(crate) bindings: Cid,
    pub(crate) lexical: Cid,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ReachableBlock {
    bytes: Arc<[u8]>,
    children: Arc<[Cid]>,
    incoming: u64,
}

impl ReachableBlocks {
    pub(crate) fn work(&self) -> FrontierWork {
        self.work
    }

    pub(crate) fn roots(&self) -> &[Cid] {
        &self.roots
    }

    pub(crate) fn blocks(&self) -> impl Iterator<Item = (&Cid, &Arc<[u8]>)> {
        self.blocks.iter().map(|(cid, block)| (cid, &block.bytes))
    }

    /// Link all new roots before removing old roots: shared descendants never
    /// transiently disappear. Staged blocks outside the new closure are dropped.
    pub(crate) fn replace_roots(
        &self,
        staged: &StagedBlocks,
        roots: Vec<Cid>,
    ) -> Result<Self, SnapshotError> {
        if roots == self.roots {
            let mut unchanged = self.clone();
            unchanged.work = FrontierWork::default();
            return Ok(unchanged);
        }
        let mut next = self.clone();
        next.work = FrontierWork::default();
        for root in &roots {
            next.retain(*root, staged)?;
        }
        for root in &self.roots {
            next.release(*root)?;
        }
        next.roots = roots;
        Ok(next)
    }

    /// Borrow just one immutable fact closure. Temporary roots are
    /// balanced by replace_roots after the result descriptor is linked.
    fn retain_donor_root(
        &mut self,
        source: &Self,
        root: Cid,
        work: &mut NativeContributionDonorWork,
    ) -> Result<(), SnapshotError> {
        let mut pending = vec![root];
        while let Some(cid) = pending.pop() {
            crate::host_work::checkpoint()?;
            work.block_visits += 1;
            let source = source
                .blocks
                .get(&cid)
                .ok_or(SnapshotError::MissingBlock(cid))?;
            if let Some(held) = self.blocks.get_mut(&cid) {
                if held.bytes != source.bytes || held.children != source.children {
                    return Err(SnapshotError::Integrity(cid));
                }
                held.incoming = held
                    .incoming
                    .checked_add(1)
                    .ok_or_else(|| malformed("snapshot block reference overflow"))?;
                continue;
            }
            work.blocks += 1;
            work.bytes += source.bytes.len() as u64;
            self.blocks.insert(
                cid,
                ReachableBlock {
                    bytes: Arc::clone(&source.bytes),
                    children: Arc::clone(&source.children),
                    incoming: 1,
                },
            );
            pending.extend(source.children.iter().rev().copied());
        }
        self.roots.push(root);
        Ok(())
    }

    /// Replace the semantic frontier from its named roots.
    pub(crate) fn replace_semantic_roots(
        &self,
        staged: &StagedBlocks,
        roots: SemanticRoots,
    ) -> Result<(SemanticRoots, Self), SnapshotError> {
        let frontier = self.replace_roots(
            staged,
            vec![
                roots.primary,
                roots.associations,
                roots.bindings,
                roots.lexical,
            ],
        )?;
        Ok((roots, frontier))
    }

    /// Build independent custody for selected roots, borrowing only cached block
    /// bytes/links. Local incoming counts belong to this root set, never the base.
    pub(crate) fn project_roots(
        &self,
        staged: &StagedBlocks,
        roots: Vec<Cid>,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<(Self, FrontierProjectionWork), SnapshotProjectionError> {
        fn tag_capacity(value: &ciborium::value::Value) -> usize {
            use ciborium::value::Value;
            match value {
                Value::Array(values) => values.iter().map(tag_capacity).sum(),
                Value::Map(values) => values
                    .iter()
                    .map(|(k, v)| tag_capacity(k) + tag_capacity(v))
                    .sum(),
                Value::Tag(_, _) => 1,
                _ => 0,
            }
        }
        let mut next = Self::default();
        let mut work = FrontierProjectionWork::default();
        let mut pending = Vec::new();
        for root in &roots {
            operation.reserve::<Cid>(1)?;
            pending.push(*root);
            work.root_references += 1;
        }
        while let Some(cid) = pending.pop() {
            crate::host_work::checkpoint()?;
            operation.charge(1)?;
            next.work.link_visits += 1;
            if let Some(block) = next.blocks.get_mut(&cid) {
                block.incoming = block
                    .incoming
                    .checked_add(1)
                    .ok_or_else(|| malformed("snapshot block reference overflow"))?;
                continue;
            }
            operation.reserve::<(Cid, ReachableBlock)>(4)?;
            let (bytes, children) = if let Some(block) = self.blocks.get(&cid) {
                work.reused_blocks += 1;
                work.reused_bytes += block.bytes.len() as u64;
                (Arc::clone(&block.bytes), Arc::clone(&block.children))
            } else {
                let bytes = staged.bytes(&cid)?;
                if bytes.len() > operation.limits().max_bytes {
                    return Err(tidepool_repr::execution_schema::ParseError::ByteLimit {
                        limit: operation.limits().max_bytes,
                        actual: bytes.len(),
                    }
                    .into());
                }
                let children =
                    if let Some(children) = staged.issued_children(&cid, bytes, &mut next.work) {
                        children
                    } else {
                        operation.charge(bytes.len())?;
                        work.staged_hash_bytes += bytes.len() as u64;
                        next.work.record_verify(bytes.len());
                        verify_block(&cid, bytes)?;
                        next.work.record_decode(bytes.len());
                        let value = operation.decode_value(bytes, operation.limits().max_bytes)?;
                        let capacity = tag_capacity(&value);
                        operation.reserve::<Cid>(capacity)?;
                        let mut children = Vec::with_capacity(capacity);
                        snapshot_links(&value, &mut children)?;
                        children.into()
                    };
                work.new_blocks += 1;
                work.new_bytes += bytes.len() as u64;
                (Arc::clone(bytes), children)
            };
            for child in children.iter() {
                operation.reserve::<Cid>(1)?;
                pending.push(*child);
                work.edges += 1;
            }
            next.blocks.insert(
                cid,
                ReachableBlock {
                    bytes,
                    children,
                    incoming: 1,
                },
            );
        }
        next.roots = roots;
        Ok((next, work))
    }

    fn retain(&mut self, cid: Cid, packet: &StagedBlocks) -> Result<(), SnapshotError> {
        self.work.link_visits = self.work.link_visits.saturating_add(1);
        if let Some(block) = self.blocks.get_mut(&cid) {
            block.incoming = block
                .incoming
                .checked_add(1)
                .ok_or_else(|| malformed("snapshot block reference overflow"))?;
            return Ok(());
        }
        let bytes = packet.bytes(&cid)?;
        let children = if let Some(children) = packet.issued_children(&cid, bytes, &mut self.work) {
            children
        } else {
            self.work.record_verify(bytes.len());
            verify_block(&cid, bytes)?;
            self.work.record_decode(bytes.len());
            SnapshotLinks::decode(bytes)?.into()
        };
        // Preserve edge multiplicity, including identical child CIDs.
        for child in children.iter() {
            self.retain(*child, packet)?;
        }
        self.blocks.insert(
            cid,
            ReachableBlock {
                bytes: Arc::clone(bytes),
                children,
                incoming: 1,
            },
        );
        Ok(())
    }

    fn release(&mut self, cid: Cid) -> Result<(), SnapshotError> {
        self.work.unlink_visits = self.work.unlink_visits.saturating_add(1);
        let block = self
            .blocks
            .get_mut(&cid)
            .ok_or_else(|| malformed("released snapshot block is not retained"))?;
        if block.incoming > 1 {
            block.incoming -= 1;
            return Ok(());
        }
        let children = Arc::clone(&block.children);
        self.blocks.remove(&cid);
        for child in children.iter() {
            self.release(*child)?;
        }
        Ok(())
    }
}

impl Blockstore for ReachableBlocks {
    fn get(&self, cid: &Cid) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self.blocks.get(cid).map(|block| block.bytes.to_vec()))
    }
    fn put_keyed(&self, _: &Cid, _: &[u8]) -> anyhow::Result<()> {
        Err(malformed("immutable snapshot frontier cannot accept writes").into())
    }
}

/// New HAMT blocks only need their ordered outgoing links. Drive the DAG-CBOR
/// decoder directly so scalar keys and inline values never form a second tree.
/// Budgeted projections still use InventoryOperation::decode_value.
#[derive(Default)]
struct SnapshotLinks(Vec<Cid>);

impl SnapshotLinks {
    fn decode(bytes: &[u8]) -> Result<Vec<Cid>, SnapshotError> {
        if let Ok(links) = fvm_ipld_encoding::from_slice::<Self>(bytes) {
            return Ok(links.0);
        }
        // Preserve the existing CBOR reader's acceptance and errors for older
        // encodings outside the DAG-CBOR decoder's subset.
        let value = ciborium::de::from_reader(bytes).map_err(malformed)?;
        let mut links = Vec::new();
        snapshot_links(&value, &mut links)?;
        Ok(links)
    }
}

impl<'de> Deserialize<'de> for SnapshotLinks {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        let mut links = Self::default();
        decoder.deserialize_any(&mut links)?;
        Ok(links)
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for &mut SnapshotLinks {
    type Value = ();

    fn deserialize<D: serde::Deserializer<'de>>(self, decoder: D) -> Result<(), D::Error> {
        decoder.deserialize_any(self)
    }
}

impl<'de> serde::de::Visitor<'de> for &mut SnapshotLinks {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a DAG-CBOR snapshot block")
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq.next_element_seed(&mut *self)?.is_some() {}
        Ok(())
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while map.next_key_seed(&mut *self)?.is_some() {
            map.next_value_seed(&mut *self)?;
        }
        Ok(())
    }

    fn visit_newtype_struct<D: serde::Deserializer<'de>>(self, decoder: D) -> Result<(), D::Error> {
        // In DAG-CBOR only tag 42 enters this method. The decoder requires
        // a byte string with the identity prefix and strips that prefix.
        self.0
            .push(decoder.deserialize_bytes(cid::serde::BytesToCidVisitor)?);
        Ok(())
    }

    fn visit_bytes<E>(self, _: &[u8]) -> Result<(), E> {
        Ok(())
    }
    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }
    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }
    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }
    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }
    fn visit_i128<E>(self, _: i128) -> Result<(), E> {
        Ok(())
    }
    fn visit_f64<E>(self, _: f64) -> Result<(), E> {
        Ok(())
    }
    fn visit_none<E>(self) -> Result<(), E> {
        Ok(())
    }
}

fn snapshot_links(
    value: &ciborium::value::Value,
    links: &mut Vec<Cid>,
) -> Result<(), SnapshotError> {
    use ciborium::value::Value;
    match value {
        Value::Array(values) => {
            for value in values {
                snapshot_links(value, links)?;
            }
        }
        Value::Map(values) => {
            for (key, value) in values {
                snapshot_links(key, links)?;
                snapshot_links(value, links)?;
            }
        }
        Value::Tag(42, body) => {
            let Value::Bytes(bytes) = body.as_ref() else {
                return Err(malformed("snapshot CID link is not bytes"));
            };
            let Some((&0, cid)) = bytes.split_first() else {
                return Err(malformed("snapshot CID link lacks identity prefix"));
            };
            links.push(Cid::try_from(cid).map_err(malformed)?);
        }
        Value::Tag(_, _) => return Err(malformed("unsupported snapshot CBOR tag")),
        _ => (),
    }
    Ok(())
}

/// FVM HAMTs and their unsynchronized child caches never leave this owner.
/// The caller retains immutable CID storage for this operation. Another store
/// or publication attempt requires a fresh materializer and authentication.
pub struct Materializer<'a, BS: Blockstore> {
    base: &'a BS,
    native_frontier: Option<&'a ReachableBlocks>,
    borrowed_offers: std::collections::BTreeMap<[u8; 32], (&'a NativeOfferSnapshotFacts, Cid)>,
    pending: RefCell<std::collections::HashMap<Cid, Arc<[u8]>>>,
    changed_entries: u64,
    offered_bytes: Cell<u64>,
    serialized_bytes: Cell<u64>,
    cid_validation_bytes: Cell<u64>,
    selection_base: Option<MaterializedSelection>,
    native_availability_base: Option<
        MaterializedMap<ArtifactId, NativeAvailabilitySnapshotFacts, NativeAvailabilityCodec>,
    >,
    scopes: std::collections::BTreeMap<ArtifactSelectionId, MaterializedScope>,
    issued_blocks: std::collections::BTreeMap<Cid, IssuedBlock>,
    selections: std::collections::BTreeMap<usize, MaterializedSelection>,
    publication_native: std::collections::BTreeMap<usize, (Arc<PublicationNativeFacts>, Cid)>,
    publication_native_base: Option<Arc<PublicationNativeFacts>>,
    native_contributions: OrdMap<[u8; 32], MaterializedNativeContribution>,
    contribution_visits: std::collections::BTreeSet<[u8; 32]>,
    contribution_work: NativeContributionWork,
}

struct MaterializedScope {
    cid: Cid,
    owners: std::collections::BTreeMap<usize, ImmutableScopeProofRef>,
}

impl<'a, BS: Blockstore> Materializer<'a, BS> {
    pub fn new(base: &'a BS) -> Self {
        #[cfg(test)]
        NATIVE_FACT_WORK.with(|counter| {
            let mut work = counter.get();
            work.materializers_started += 1;
            counter.set(work);
        });
        Self {
            base,
            native_frontier: None,
            borrowed_offers: Default::default(),
            pending: RefCell::default(),
            changed_entries: 0,
            offered_bytes: Cell::new(0),
            serialized_bytes: Cell::new(0),
            cid_validation_bytes: Cell::new(0),
            selection_base: None,
            native_availability_base: None,
            scopes: Default::default(),
            issued_blocks: Default::default(),
            selections: Default::default(),
            publication_native: Default::default(),
            publication_native_base: None,
            native_contributions: OrdMap::new(),
            contribution_visits: Default::default(),
            contribution_work: Default::default(),
        }
    }

    pub fn materialize_value<T: Serialize>(&mut self, value: &T) -> Result<Cid, SnapshotError> {
        let bytes = fvm_ipld_encoding::to_vec(value).map_err(malformed)?;
        add_bytes(&self.serialized_bytes, bytes.len());
        let cid = Cid::new_v1(DAG_CBOR, Code::Blake2b256.digest(&bytes));
        self.put_keyed(&cid, &bytes).map_err(storage_error)?;
        Ok(cid)
    }

    /// The base receipt couples its root, actual facts and fixed codec family.
    pub fn materialize_map<K, V>(
        &mut self,
        base: Option<&MaterializedMap<K, V>>,
        next: &OrdMap<K, V>,
    ) -> Result<MaterializedMap<K, V>, SnapshotError>
    where
        K: SnapshotKey,
        V: Clone + Eq + Serialize + DeserializeOwned,
    {
        self.materialize_map_with::<K, V, InlineValues>(base, next)
    }

    /// The codec is chosen by the fact owner, rather than a per-call closure.
    pub fn materialize_map_with<K, V, C>(
        &mut self,
        base: Option<&MaterializedMap<K, V, C>>,
        next: &OrdMap<K, V>,
    ) -> Result<MaterializedMap<K, V, C>, SnapshotError>
    where
        K: SnapshotKey,
        V: Clone + Eq,
        C: SnapshotValueCodec<K, V>,
    {
        let empty = OrdMap::new();
        let previous = base.map_or(&empty, |base| &base.facts);
        let mut changes = previous.diff(next).peekable();
        if changes.peek().is_none() {
            if let Some(base) = base {
                return Ok(base.clone());
            }
        }
        let mut edits = Vec::new();
        for change in changes {
            self.changed_entries += 1;
            match change {
                DiffItem::Add(key, value)
                | DiffItem::Update {
                    new: (key, value), ..
                } => {
                    let encoded = key.encode_key()?;
                    let wire = C::encode_with_key(self, key, value)?;
                    edits.push((BytesKey(encoded), Some(wire)));
                }
                DiffItem::Remove(key, _) => edits.push((BytesKey(key.encode_key()?), None)),
            }
        }
        let mut hamt: Hamt<_, C::Wire> = match base {
            Some(base) => {
                Hamt::load_with_config(base.root.cid(), &*self, HAMT_CONFIG).map_err(hamt_error)?
            }
            None => Hamt::new_with_config(&*self, HAMT_CONFIG),
        };
        for (key, value) in edits {
            match value {
                Some(value) => {
                    hamt.set(key, value).map_err(hamt_error)?;
                }
                None => {
                    hamt.delete(&key).map_err(hamt_error)?;
                }
            }
        }
        let root = hamt.flush().map(SnapshotMapRoot).map_err(hamt_error)?;
        Ok(MaterializedMap {
            root,
            facts: next.clone(),
            codec: PhantomData,
        })
    }

    fn stage_issued(&mut self, cid: Cid, block: IssuedBlock) -> Result<(), SnapshotError> {
        add_bytes(&self.offered_bytes, block.bytes().len());
        // The same immutable allocation is already authenticated at this CID
        // in the closed native frontier. External stores never take this path.
        if self
            .native_frontier
            .and_then(|frontier| frontier.blocks.get(&cid))
            .is_some_and(|existing| Arc::ptr_eq(&existing.bytes, block.bytes()))
        {
            return Ok(());
        }
        // The issuer verified its own bytes. An independent destination must
        // still establish the integrity of any bytes already present there.
        if let Some(existing) = self.base.get(&cid).map_err(storage_error)? {
            add_bytes(&self.cid_validation_bytes, existing.len());
            verify_block(&cid, &existing)?;
        } else {
            self.issued_blocks.entry(cid).or_insert(block);
        }
        Ok(())
    }

    fn stage_reachable(&mut self, cid: Cid, block: &ReachableBlock) -> Result<(), SnapshotError> {
        self.stage_issued(
            cid,
            IssuedBlock::Reachable {
                bytes: Arc::clone(&block.bytes),
                children: Arc::clone(&block.children),
            },
        )
    }

    pub fn finish(self) -> Result<StagedBlocks, SnapshotError> {
        // Keep the same allocation from put_keyed through frontier publication.
        let mut blocks = self
            .pending
            .into_inner()
            .into_iter()
            .filter(|(cid, _)| !self.issued_blocks.contains_key(cid))
            .collect::<Vec<_>>();
        blocks.extend(
            self.issued_blocks
                .iter()
                .map(|(cid, block)| (*cid, Arc::clone(block.bytes()))),
        );
        blocks.sort_by_key(|(cid, _)| *cid);
        let metrics = MaterializationMetrics {
            blocks: blocks.len() as u64,
            staged_bytes: blocks.iter().map(|(_, bytes)| bytes.len() as u64).sum(),
            offered_bytes: self.offered_bytes.get(),
            serialized_bytes: self.serialized_bytes.get(),
            cid_validation_bytes: self.cid_validation_bytes.get(),
            changed_entries: self.changed_entries,
        };
        Ok(StagedBlocks {
            blocks,
            issued_blocks: self.issued_blocks,
            metrics,
        })
    }
}

impl<BS: Blockstore> Blockstore for Materializer<'_, BS> {
    fn get(&self, cid: &Cid) -> anyhow::Result<Option<Vec<u8>>> {
        if let Some(block) = self.issued_blocks.get(cid) {
            return Ok(Some(block.bytes().to_vec()));
        }
        match self.pending.borrow().get(cid) {
            Some(bytes) => Ok(Some(bytes.to_vec())),
            None => {
                let bytes = self
                    .base
                    .get(cid)
                    .map_err(storage_error)?
                    .ok_or(SnapshotError::MissingBlock(*cid))?;
                add_bytes(&self.cid_validation_bytes, bytes.len());
                verify_block(cid, &bytes)?;
                Ok(Some(bytes))
            }
        }
    }

    fn put_keyed(&self, cid: &Cid, bytes: &[u8]) -> anyhow::Result<()> {
        add_bytes(&self.offered_bytes, bytes.len());
        add_bytes(&self.cid_validation_bytes, bytes.len());
        verify_block(cid, bytes)?;
        if let Some(existing) = self.base.get(cid).map_err(storage_error)? {
            add_bytes(&self.cid_validation_bytes, existing.len());
            verify_block(cid, &existing)?;
            return Ok(());
        }
        self.pending.borrow_mut().insert(*cid, Arc::from(bytes));
        Ok(())
    }
}

fn add_bytes(counter: &Cell<u64>, bytes: usize) {
    counter.set(counter.get().saturating_add(bytes as u64));
}

/// Keyed reads borrow the actual immutable receipt so copy size is known
/// before Blockstore's Vec allocation. Cached block integrity is already held.
struct ProjectionReadStore<'a> {
    base: &'a ReachableBlocks,
    operation: &'a tidepool_repr::execution_schema::InventoryOperation,
    blocks: Cell<u64>,
    bytes: Cell<u64>,
}
impl Blockstore for ProjectionReadStore<'_> {
    fn get(&self, cid: &Cid) -> anyhow::Result<Option<Vec<u8>>> {
        let block = self
            .base
            .blocks
            .get(cid)
            .ok_or(SnapshotError::MissingBlock(*cid))?;
        // Reserve the copy plus bounded HAMT key/pointer decode storage before
        // exposing the encoded route. The byte counter below stays actual.
        self.operation
            .charge(block.bytes.len().checked_mul(8).ok_or_else(|| {
                SnapshotProjectionError::Operation(
                    tidepool_repr::execution_schema::ParseError::LimitExceeded("work"),
                )
            })?)
            .map_err(SnapshotProjectionError::Operation)?;
        self.blocks.set(self.blocks.get() + 1);
        self.bytes.set(self.bytes.get() + block.bytes.len() as u64);
        Ok(Some(block.bytes.to_vec()))
    }
    fn put_keyed(&self, _: &Cid, _: &[u8]) -> anyhow::Result<()> {
        Err(malformed("immutable projection cannot write its cold route").into())
    }
}
fn projection_hamt_error(error: fvm_ipld_hamt::Error) -> SnapshotProjectionError {
    match error {
        fvm_ipld_hamt::Error::Dynamic(source) => match source.downcast::<SnapshotProjectionError>()
        {
            Ok(error) => error,
            Err(source) => hamt_error(fvm_ipld_hamt::Error::Dynamic(source)).into(),
        },
        error => hamt_error(error).into(),
    }
}
impl Materializer<'_, ReachableBlocks> {
    /// Select actual cold CID wires by key. No caller-supplied fact, equality
    /// comparison, value clone or value codec participates in this operation.
    pub(crate) fn project_map_with<K, V, C>(
        &mut self,
        base: &MaterializedMap<K, V, C>,
        keys: &std::collections::BTreeSet<K>,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<(SnapshotMapRoot, MapProjectionWork), SnapshotProjectionError>
    where
        K: SnapshotKey,
        C: SnapshotValueCodec<K, V, Wire = Cid>,
    {
        let mut work = MapProjectionWork::default();
        let mut edits = Vec::new();
        let route = ProjectionReadStore {
            base: self.base,
            operation,
            blocks: Cell::new(0),
            bytes: Cell::new(0),
        };
        operation.reserve::<usize>(64)?;
        // Do not load any cold HAMT for an empty projection.
        let cold = if keys.is_empty() {
            None
        } else {
            Some(
                Hamt::<_, C::Wire>::load_with_config(base.root.cid(), &route, HAMT_CONFIG)
                    .map_err(projection_hamt_error)?,
            )
        };
        for key in keys {
            crate::host_work::checkpoint()?;
            operation.charge(1)?;
            work.key_lookups += 1;
            projection_wire_bound(&(key,), operation)?;
            if !base.facts.contains_key(key) {
                return Err(SnapshotProjectionError::MissingFact);
            }
            operation.reserve::<(BytesKey, C::Wire)>(4)?;
            operation.reserve::<usize>(64)?;
            let key = BytesKey(key.encode_key()?);
            let wire = cold
                .as_ref()
                .expect("nonempty projection")
                .get(&key)
                .map_err(projection_hamt_error)?
                .ok_or_else(|| malformed("cold snapshot facts lack their encoded value"))?;
            projection_wire_bound(wire, operation)?;
            edits.push((key, *wire));
            work.reused_values += 1;
        }
        work.route_blocks = route.blocks.get();
        work.route_bytes = route.bytes.get();
        let mut projected: Hamt<_, C::Wire> = Hamt::new_with_config(&*self, HAMT_CONFIG);
        for (key, wire) in edits {
            projected.set(key, wire).map_err(hamt_error)?;
        }
        let root = projected.flush().map(SnapshotMapRoot).map_err(hamt_error)?;
        Ok((root, work))
    }
}

/// A structurally authenticated root and its actual immutable resident facts.
/// Decoding establishes no compiler or source-instance authority.
#[derive(Debug)]
pub struct MaterializedMap<K: Ord, V, C = InlineValues> {
    root: SnapshotMapRoot,
    facts: OrdMap<K, V>,
    codec: PhantomData<C>,
}
impl<K: Ord, V, C> Clone for MaterializedMap<K, V, C> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            facts: self.facts.clone(),
            codec: PhantomData,
        }
    }
}
impl<K: Ord, V, C> MaterializedMap<K, V, C> {
    pub fn root(&self) -> &SnapshotMapRoot {
        &self.root
    }
    pub fn facts(&self) -> &OrdMap<K, V> {
        &self.facts
    }
    pub fn into_facts(self) -> OrdMap<K, V> {
        self.facts
    }
}

pub trait SnapshotValueCodec<K, V> {
    type Wire: Clone + Eq + Serialize + DeserializeOwned;
    fn encode<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        value: &V,
    ) -> Result<Self::Wire, SnapshotError>;
    fn encode_with_key<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        _key: &K,
        value: &V,
    ) -> Result<Self::Wire, SnapshotError> {
        Self::encode(store, value)
    }
    fn decode<BS: Blockstore>(
        store: &SnapshotHydrator<'_, BS>,
        value: Self::Wire,
    ) -> Result<V, SnapshotError>;
}
#[derive(Clone, Copy, Debug)]
pub struct InlineValues;
impl<K, V: Clone + Eq + Serialize + DeserializeOwned> SnapshotValueCodec<K, V> for InlineValues {
    type Wire = V;
    fn encode<BS: Blockstore>(_: &mut Materializer<'_, BS>, value: &V) -> Result<V, SnapshotError> {
        Ok(value.clone())
    }
    fn decode<BS: Blockstore>(_: &SnapshotHydrator<'_, BS>, value: V) -> Result<V, SnapshotError> {
        Ok(value)
    }
}

/// Authenticate only the HAMT route selected by this typed key. Unselected
/// leaves are neither inspected nor granted compiler authority.
pub fn lookup_map<K, V, BS>(
    store: &BS,
    root: &SnapshotMapRoot,
    key: &K,
) -> Result<Option<V>, SnapshotError>
where
    K: SnapshotKey,
    V: Clone + Eq + Serialize + DeserializeOwned,
    BS: Blockstore,
{
    lookup_map_with::<K, V, InlineValues, BS>(store, root, key)
}

pub fn lookup_map_with<K, V, C, BS>(
    store: &BS,
    root: &SnapshotMapRoot,
    key: &K,
) -> Result<Option<V>, SnapshotError>
where
    K: SnapshotKey,
    V: Clone + Eq,
    C: SnapshotValueCodec<K, V>,
    BS: Blockstore,
{
    let encoded = key.encode_key()?;
    if K::decode_key(&encoded)?.encode_key()? != encoded {
        return Err(malformed("noncanonical typed snapshot key"));
    }
    let checked = CheckedStore(store);
    let hamt: Hamt<_, C::Wire> =
        Hamt::load_with_config(root.cid(), &checked, HAMT_CONFIG).map_err(hamt_error)?;
    hamt.get(&BytesKey(encoded))
        .map_err(hamt_error)?
        .cloned()
        .map(|value| C::decode(&SnapshotHydrator::new(store), value))
        .transpose()
}

pub fn hydrate_map<K, V, BS>(
    store: &BS,
    root: &SnapshotMapRoot,
) -> Result<MaterializedMap<K, V>, SnapshotError>
where
    K: SnapshotKey,
    V: Clone + Eq + Serialize + DeserializeOwned,
    BS: Blockstore,
{
    hydrate_map_with::<K, V, InlineValues, BS>(store, root)
}

pub fn hydrate_map_with<K, V, C, BS>(
    store: &BS,
    root: &SnapshotMapRoot,
) -> Result<MaterializedMap<K, V, C>, SnapshotError>
where
    K: SnapshotKey,
    V: Clone + Eq,
    C: SnapshotValueCodec<K, V>,
    BS: Blockstore,
{
    hydrate_map_owned::<K, V, C, BS>(&SnapshotHydrator::new(store), root)
}

fn hydrate_map_owned<K, V, C, BS>(
    store: &SnapshotHydrator<'_, BS>,
    root: &SnapshotMapRoot,
) -> Result<MaterializedMap<K, V, C>, SnapshotError>
where
    K: SnapshotKey,
    V: Clone + Eq,
    C: SnapshotValueCodec<K, V>,
    BS: Blockstore,
{
    let checked = CheckedStore(store);
    let hamt: Hamt<_, C::Wire> =
        Hamt::load_with_config(root.cid(), &checked, HAMT_CONFIG).map_err(hamt_error)?;
    let mut facts = OrdMap::new();
    hamt.for_each_cacheless(|key, value| {
        let decoded = K::decode_key(&key.0)?;
        if decoded.encode_key()? != key.0 {
            return Err(malformed("noncanonical typed snapshot key").into());
        }
        let key = decoded;
        if facts
            .insert(key, C::decode(store, value.clone())?)
            .is_some()
        {
            return Err(malformed("duplicate typed snapshot key").into());
        }
        Ok(())
    })
    .map_err(hamt_error)?;
    Ok(MaterializedMap {
        root: root.clone(),
        facts,
        codec: PhantomData,
    })
}

/// One read operation shares immutable decoded graph owners by exact CID.
/// These decoded facts still require inventory authentication before use.
pub struct SnapshotHydrator<'a, BS> {
    publication_native: RefCell<std::collections::BTreeMap<Cid, Arc<PublicationNativeFacts>>>,
    store: &'a BS,
    selections: RefCell<std::collections::BTreeMap<SelectionRoot, MaterializedSelection>>,
    scopes: RefCell<std::collections::BTreeMap<Cid, ImmutableScopeProofRef>>,
    lexical_facts: RefCell<std::collections::BTreeMap<Cid, ImmutableLexicalFactRef>>,
    native_components: RefCell<std::collections::BTreeMap<Cid, ImmutableNativeComponentRecordRef>>,
    native_closures:
        RefCell<std::collections::BTreeMap<Cid, ImmutableNativeAcquiredClosureRecordRef>>,
}
impl<'a, BS: Blockstore> SnapshotHydrator<'a, BS> {
    fn new(store: &'a BS) -> Self {
        Self {
            publication_native: Default::default(),
            store,
            selections: RefCell::new(Default::default()),
            scopes: RefCell::new(Default::default()),
            lexical_facts: RefCell::new(Default::default()),
            native_components: RefCell::new(Default::default()),
            native_closures: RefCell::new(Default::default()),
        }
    }
    fn selection(&self, root: &SelectionRoot) -> Result<MaterializedSelection, SnapshotError> {
        if let Some(selection) = self.selections.borrow().get(root) {
            return Ok(selection.clone());
        }
        let selection = hydrate_selection_owned(self, root)?;
        self.selections
            .borrow_mut()
            .insert(root.clone(), selection.clone());
        Ok(selection)
    }
}
impl<BS: Blockstore> Blockstore for SnapshotHydrator<'_, BS> {
    fn get(&self, cid: &Cid) -> anyhow::Result<Option<Vec<u8>>> {
        self.store.get(cid)
    }
    fn put_keyed(&self, cid: &Cid, bytes: &[u8]) -> anyhow::Result<()> {
        self.store.put_keyed(cid, bytes)
    }
}

/// Scope facts keep their complete immutable proof. Independently decoded
/// facts with the same claimed scope identity need not have the same body.
#[derive(Clone, Debug)]
pub struct ImmutableScopeProofRef(Arc<ScopeFact>);

#[derive(Debug)]
struct ScopeFact {
    proof: Arc<ScopeProofV3>,
    direct_ancestors: std::collections::BTreeSet<ArtifactSelectionId>,
    encoded: OnceLock<ScopeEncoding>,
}

/// Issued only by the typed scope serializer. ScopeProofV3 contains exact
/// binding identifiers and dependency labels, never DAG-CBOR CID links. This
/// receipt authenticates bytes/link absence, not the proof's inventory claims.
#[derive(Clone, Debug)]
struct EncodedScopeLeaf {
    cid: Cid,
    bytes: Arc<[u8]>,
}

#[derive(Debug)]
enum ScopeEncoding {
    Issued(EncodedScopeLeaf),
    /// Recovery checked integrity and decoded typed data, but does not issue
    /// the serializer's leaf receipt for arbitrary incoming wire bytes.
    Recovered(Cid, Arc<[u8]>),
}

impl ScopeEncoding {
    fn parts(&self) -> (&Cid, &Arc<[u8]>) {
        match self {
            Self::Issued(leaf) => (&leaf.cid, &leaf.bytes),
            Self::Recovered(cid, bytes) => (cid, bytes),
        }
    }
}

impl ImmutableScopeProofRef {
    pub(crate) fn from_issued(proof: Arc<ScopeProofV3>) -> Self {
        let direct_ancestors = proof.scope_dependencies();
        Self(Arc::new(ScopeFact {
            proof,
            direct_ancestors,
            encoded: OnceLock::new(),
        }))
    }
    pub fn proof(&self) -> &Arc<ScopeProofV3> {
        &self.0.proof
    }
    /// Direct external scope references belong to this immutable proof owner.
    /// They are not the transitive proof closure and are derived only at birth.
    pub(crate) fn direct_ancestors(&self) -> &std::collections::BTreeSet<ArtifactSelectionId> {
        &self.0.direct_ancestors
    }
    /// Existing immutable encoding only; observation never initializes a leaf.
    pub(crate) fn observed_encoded_bytes(&self) -> Option<&Arc<[u8]>> {
        self.0.encoded.get().map(|encoded| encoded.parts().1)
    }
    fn encoded(&self) -> Result<(&Cid, &Arc<[u8]>), SnapshotError> {
        if let Some(encoded) = self.0.encoded.get() {
            return Ok(encoded.parts());
        }
        let bytes: Arc<[u8]> = fvm_ipld_encoding::to_vec(self.proof().as_ref())
            .map_err(malformed)?
            .into();
        let cid = Cid::new_v1(DAG_CBOR, Code::Blake2b256.digest(&bytes));
        let _ = self
            .0
            .encoded
            .set(ScopeEncoding::Issued(EncodedScopeLeaf { cid, bytes }));
        Ok(self
            .0
            .encoded
            .get()
            .expect("scope fact initialized")
            .parts())
    }
}

impl PartialEq for ImmutableScopeProofRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.proof() == other.proof()
    }
}
impl Eq for ImmutableScopeProofRef {}

/// Proof availability is distinct from selected roots, namespace and exact custody.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExactSelectionSnapshot {
    pub(crate) scopes: OrdMap<ArtifactSelectionId, ImmutableScopeProofRef>,
    pub(crate) roots: OrdMap<ArtifactBindingNode, ()>,
    pub(crate) namespace: OrdMap<ArtifactId, ArtifactBinding>,
    pub(crate) custody_roots: OrdMap<ArtifactBindingNode, ()>,
}

impl ExactSelectionSnapshot {
    pub(crate) fn from_graph_selection(graph: &ArtifactGraphSelection) -> Self {
        Self {
            scopes: graph
                .selections
                .iter()
                .map(|proof| {
                    (
                        proof.selection,
                        ImmutableScopeProofRef::from_issued(proof.clone()),
                    )
                })
                .collect(),
            roots: graph.roots.iter().map(|root| (*root, ())).collect(),
            namespace: graph
                .namespace
                .iter()
                .map(|binding| (binding.artifact, *binding))
                .collect(),
            custody_roots: graph
                .custody_roots
                .iter()
                .map(|binding| (*binding, ()))
                .collect(),
        }
    }

    pub(crate) fn retained_nodes(
        &self,
    ) -> Result<std::collections::BTreeSet<ArtifactBindingNode>, SnapshotError> {
        self.nodes_from_seeds(
            self.roots
                .keys()
                .copied()
                .chain(self.custody_roots.keys().copied()),
        )
    }

    pub(crate) fn nodes_from_seeds(
        &self,
        seeds: impl IntoIterator<Item = ArtifactBindingNode>,
    ) -> Result<std::collections::BTreeSet<ArtifactBindingNode>, SnapshotError> {
        let mut selected = std::collections::BTreeSet::new();
        self.walk_nodes(seeds, |node| selected.insert(node))?;
        Ok(selected)
    }

    /// Extend a completed closure in the same immutable scope proofs. Already
    /// closed nodes include every dependency, including scoped group carriers.
    pub(crate) fn extend_closed_nodes(
        &self,
        mut selected: imbl::OrdSet<ArtifactBindingNode>,
        seeds: impl IntoIterator<Item = ArtifactBindingNode>,
    ) -> Result<imbl::OrdSet<ArtifactBindingNode>, SnapshotError> {
        let pending = seeds
            .into_iter()
            .filter(|node| !selected.contains(node))
            .collect::<Vec<_>>();
        if !pending.is_empty() {
            self.walk_nodes(pending, |node| {
                if selected.contains(&node) {
                    return false;
                }
                selected.insert(node);
                true
            })?;
        }
        Ok(selected)
    }

    fn walk_nodes(
        &self,
        seeds: impl IntoIterator<Item = ArtifactBindingNode>,
        mut insert: impl FnMut(ArtifactBindingNode) -> bool,
    ) -> Result<(), SnapshotError> {
        use crate::host_work::{HostWorkBatch, HostWorkCounter::*};
        let mut work = HostWorkBatch::new([
            ExactSelectionWalkVisit,
            ExactSelectionSeedVisit,
            ExactSelectionNodeVisit,
            ExactSelectionEdgeVisit,
            ExactSelectionDuplicateVisit,
        ]);
        work.add(ExactSelectionWalkVisit, 1);
        let mut pending: Vec<_> = seeds.into_iter().collect();
        work.add(ExactSelectionSeedVisit, pending.len() as u64);
        while let Some(node) = pending.pop() {
            work.add(ExactSelectionNodeVisit, 1);
            if !insert(node) {
                work.add(ExactSelectionDuplicateVisit, 1);
                continue;
            }
            let proof = self
                .scopes
                .get(&node.selection())
                .ok_or_else(|| malformed("selected node lacks scope proof"))?
                .proof();
            if proof.nodes.binary_search(&node).is_err() {
                return Err(malformed("selected node outside scope proof"));
            }
            let start = proof
                .dependencies
                .partition_point(|(source, _, _)| *source < node);
            pending.extend(
                proof.dependencies[start..]
                    .iter()
                    .take_while(|(source, _, _)| *source == node)
                    .map(|(_, target, _)| {
                        work.add(ExactSelectionEdgeVisit, 1);
                        *target
                    }),
            );
        }
        Ok(())
    }

    /// Candidate raw artifacts reached by newly selected roots or byte custody.
    /// The run owner removes IDs whose durable references it already retains.
    /// An unchanged snapshot does not traverse its inherited closure.
    pub fn artifact_ids_introduced(
        &self,
        previous: Option<&Self>,
    ) -> Result<std::collections::BTreeSet<ArtifactId>, SnapshotError> {
        let Some(previous) = previous else {
            return Ok(self
                .retained_nodes()?
                .into_iter()
                .map(ArtifactBindingNode::artifact)
                .collect());
        };
        let roots = previous
            .roots
            .diff(&self.roots)
            .filter_map(|change| match change {
                DiffItem::Add(root, _) => Some(*root),
                DiffItem::Update { new: (root, _), .. } => Some(*root),
                DiffItem::Remove(_, _) => None,
            });
        let custody = previous
            .custody_roots
            .diff(&self.custody_roots)
            .filter_map(|change| match change {
                DiffItem::Add(binding, _) => Some(*binding),
                DiffItem::Update {
                    new: (binding, _), ..
                } => Some(*binding),
                DiffItem::Remove(_, _) => None,
            });
        Ok(self
            .nodes_from_seeds(roots.chain(custody))?
            .into_iter()
            .map(ArtifactBindingNode::artifact)
            .collect())
    }

    /// Derive retained payload/group rows from exact typed roots and custody.
    /// Proof-only ancestors remain available without becoming payload authority.
    /// A selected graph packet carries complete atomic scope proofs and their
    /// ancestry, independently of wider availability retained by this snapshot.
    pub(crate) fn scope_proofs_for_nodes(
        &self,
        nodes: impl IntoIterator<Item = ArtifactBindingNode>,
    ) -> Result<Vec<Arc<ScopeProofV3>>, SnapshotError> {
        use crate::host_work::{HostWorkBatch, HostWorkCounter::*};
        let mut work = HostWorkBatch::new([
            ScopeProofWalkVisit,
            ScopeProofRootVisit,
            ScopeProofVisit,
            ScopeProofDuplicateVisit,
            ScopeProofCachedAncestorVisit,
        ]);
        work.add(ScopeProofWalkVisit, 1);
        let mut required = std::collections::BTreeMap::new();
        let mut pending = nodes
            .into_iter()
            .map(|node| node.selection())
            .collect::<Vec<_>>();
        work.add(ScopeProofRootVisit, pending.len() as u64);
        while let Some(scope) = pending.pop() {
            work.add(ScopeProofVisit, 1);
            if required.contains_key(&scope) {
                work.add(ScopeProofDuplicateVisit, 1);
                continue;
            }
            let proof = self
                .scopes
                .get(&scope)
                .ok_or_else(|| malformed("selected binding scope proof missing"))?;
            work.add(
                ScopeProofCachedAncestorVisit,
                proof.direct_ancestors().len() as u64,
            );
            pending.extend(proof.direct_ancestors().iter().copied());
            required.insert(scope, Arc::clone(proof.proof()));
        }
        Ok(required.into_values().collect())
    }

    pub fn graph_selection(&self) -> Result<ArtifactGraphSelection, SnapshotError> {
        let selected = self.retained_nodes()?;
        if self
            .namespace
            .values()
            .any(|binding| !selected.contains(&ArtifactBindingNode::Artifact(*binding)))
        {
            return Err(malformed("namespace outside exact selected closure"));
        }
        Ok(ArtifactGraphSelection {
            selections: self.scope_proofs_for_nodes(selected.iter().copied())?,
            bindings: selected
                .iter()
                .filter_map(|node| match node {
                    ArtifactBindingNode::Artifact(binding) => Some(*binding),
                    _ => None,
                })
                .collect(),
            namespace: self.namespace.values().copied().collect(),
            roots: self.roots.keys().copied().collect(),
            native_groups: selected
                .iter()
                .filter_map(|node| match node {
                    ArtifactBindingNode::Group(group) => Some(*group),
                    _ => None,
                })
                .collect(),
            custody_roots: self.custody_roots.keys().copied().collect(),
        })
    }

    pub fn binding_dependencies(
        &self,
    ) -> Result<
        Vec<(
            ArtifactBindingNode,
            ArtifactBindingNode,
            crate::artifact_inventory::ArtifactDependency,
        )>,
        SnapshotError,
    > {
        let selected = self.retained_nodes()?;
        let mut edges = Vec::new();
        for source in &selected {
            let proof = self.scopes[&source.selection()].proof();
            let start = proof
                .dependencies
                .partition_point(|(node, _, _)| node < source);
            edges.extend(
                proof.dependencies[start..]
                    .iter()
                    .take_while(|(node, _, _)| node == source)
                    .cloned(),
            );
        }
        Ok(edges)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SelectionDescriptor {
    version: u32,
    scopes: SnapshotMapRoot,
    roots: SnapshotMapRoot,
    namespace: SnapshotMapRoot,
    custody_roots: SnapshotMapRoot,
}

#[derive(Clone, Copy, Debug)]
pub struct ScopeProofCodec;
impl SnapshotValueCodec<ArtifactSelectionId, ImmutableScopeProofRef> for ScopeProofCodec {
    type Wire = Cid;
    fn encode<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        value: &ImmutableScopeProofRef,
    ) -> Result<Cid, SnapshotError> {
        store.materialize_scope(value)
    }
    fn decode<BS: Blockstore>(
        store: &SnapshotHydrator<'_, BS>,
        cid: Cid,
    ) -> Result<ImmutableScopeProofRef, SnapshotError> {
        if let Some(proof) = store.scopes.borrow().get(&cid) {
            return Ok(proof.clone());
        }
        let bytes = store
            .get(&cid)
            .map_err(storage_error)?
            .ok_or(SnapshotError::MissingBlock(cid))?;
        verify_block(&cid, &bytes)?;
        let proof: ScopeProofV3 = fvm_ipld_encoding::from_slice(&bytes).map_err(malformed)?;
        // The inventory authenticates complete scope identities and ancestry
        // before these decoded facts become live compiler custody.
        let proof = ImmutableScopeProofRef::from_issued(Arc::new(proof));
        let _ = proof
            .0
            .encoded
            .set(ScopeEncoding::Recovered(cid, bytes.into()));
        store.scopes.borrow_mut().insert(cid, proof.clone());
        Ok(proof)
    }
}

#[derive(Clone, Debug)]
pub struct MaterializedSelection {
    root: SelectionRoot,
    snapshot: Arc<ExactSelectionSnapshot>,
    scopes: MaterializedMap<ArtifactSelectionId, ImmutableScopeProofRef, ScopeProofCodec>,
    roots: MaterializedMap<ArtifactBindingNode, ()>,
    namespace: MaterializedMap<ArtifactId, ArtifactBinding>,
    custody_roots: MaterializedMap<ArtifactBindingNode, ()>,
}
impl MaterializedSelection {
    pub fn root(&self) -> &SelectionRoot {
        &self.root
    }
    pub fn snapshot(&self) -> &Arc<ExactSelectionSnapshot> {
        &self.snapshot
    }
}
impl<BS: Blockstore> Materializer<'_, BS> {
    fn materialize_scope(&mut self, value: &ImmutableScopeProofRef) -> Result<Cid, SnapshotError> {
        let selection = value.proof().selection;
        let identity = Arc::as_ptr(&value.0) as usize;
        if let Some(receipt) = self.scopes.get_mut(&selection) {
            if receipt.owners.contains_key(&identity) {
                return Ok(receipt.cid);
            }
            // A different incoming owner must establish its own exact bytes.
            // A claimed scope identity alone cannot borrow another proof.
            let (cid, bytes) = value.encoded()?;
            add_bytes(&self.cid_validation_bytes, bytes.len());
            verify_block(cid, bytes)?;
            let original = receipt.owners.values().next().expect("issued scope owner");
            let (_, original_bytes) = original.encoded()?;
            if *cid != receipt.cid
                || value.proof() != original.proof()
                || bytes.as_ref() != original_bytes.as_ref()
            {
                return Err(malformed("conflicting immutable scope proof"));
            }
            receipt.owners.insert(identity, value.clone());
            return Ok(receipt.cid);
        }
        let (cid, bytes) = value.encoded()?;
        match value.0.encoded.get().expect("scope fact initialized") {
            ScopeEncoding::Issued(leaf) => {
                self.stage_issued(leaf.cid, IssuedBlock::ScopeLeaf(Arc::clone(&leaf.bytes)))?
            }
            ScopeEncoding::Recovered(_, _) => self.put_keyed(cid, bytes).map_err(storage_error)?,
        }
        self.scopes.insert(
            selection,
            MaterializedScope {
                cid: *cid,
                owners: [(identity, value.clone())].into(),
            },
        );
        Ok(*cid)
    }

    pub(crate) fn materialize_selection(
        &mut self,
        base: Option<&MaterializedSelection>,
        next: &Arc<ExactSelectionSnapshot>,
    ) -> Result<MaterializedSelection, SnapshotError> {
        let identity = Arc::as_ptr(next) as usize;
        if let Some(receipt) = self.selections.get(&identity) {
            return Ok(receipt.clone());
        }
        let scopes = self
            .materialize_map_with::<_, _, ScopeProofCodec>(base.map(|b| &b.scopes), &next.scopes)?;
        let roots = self.materialize_map(base.map(|b| &b.roots), &next.roots)?;
        let namespace = self.materialize_map(base.map(|b| &b.namespace), &next.namespace)?;
        let custody_roots =
            self.materialize_map(base.map(|b| &b.custody_roots), &next.custody_roots)?;
        let descriptor = SelectionDescriptor {
            version: 2,
            scopes: scopes.root.clone(),
            roots: roots.root.clone(),
            namespace: namespace.root.clone(),
            custody_roots: custody_roots.root.clone(),
        };
        let root = if base.is_some_and(|base| {
            base.scopes.root == scopes.root
                && base.roots.root == roots.root
                && base.namespace.root == namespace.root
                && base.custody_roots.root == custody_roots.root
        }) {
            base.expect("equal descriptor implies base").root.clone()
        } else {
            SelectionRoot(self.materialize_value(&descriptor)?)
        };
        let receipt = MaterializedSelection {
            root,
            snapshot: Arc::clone(next),
            scopes,
            roots,
            namespace,
            custody_roots,
        };
        // Retaining the original immutable snapshot prevents allocation-address
        // reuse. This lookup table lasts only for this materialization operation.
        self.selections.insert(identity, receipt.clone());
        Ok(receipt)
    }
}
pub fn hydrate_selection<BS: Blockstore>(
    store: &BS,
    root: &SelectionRoot,
) -> Result<MaterializedSelection, SnapshotError> {
    SnapshotHydrator::new(store).selection(root)
}
fn hydrate_selection_owned<BS: Blockstore>(
    store: &SnapshotHydrator<'_, BS>,
    root: &SelectionRoot,
) -> Result<MaterializedSelection, SnapshotError> {
    let descriptor: SelectionDescriptor = read_value(store, root.cid())?;
    if descriptor.version != 2 {
        return Err(malformed("selection encoding version"));
    }
    let scopes: MaterializedMap<ArtifactSelectionId, ImmutableScopeProofRef, ScopeProofCodec> =
        hydrate_map_owned::<_, _, ScopeProofCodec, _>(store, &descriptor.scopes)?;
    if scopes
        .facts
        .iter()
        .any(|(id, proof)| *id != proof.proof().selection)
    {
        return Err(malformed("scope fact has another binding identity"));
    }
    let roots = hydrate_map_owned::<_, _, InlineValues, _>(store, &descriptor.roots)?;
    let namespace = hydrate_map_owned::<_, _, InlineValues, _>(store, &descriptor.namespace)?;
    let custody_roots =
        hydrate_map_owned::<_, _, InlineValues, _>(store, &descriptor.custody_roots)?;
    let snapshot = Arc::new(ExactSelectionSnapshot {
        scopes: scopes.facts.clone(),
        roots: roots.facts.clone(),
        namespace: namespace.facts.clone(),
        custody_roots: custody_roots.facts.clone(),
    });
    snapshot.graph_selection()?;
    Ok(MaterializedSelection {
        root: root.clone(),
        snapshot,
        scopes,
        roots,
        namespace,
        custody_roots,
    })
}

/// A lexical refusal preserves the exact conflicting facts for its consumer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LexicalGraphError {
    #[error("duplicate selected lexical owner {}:{}", owner.unit, owner.module)]
    DuplicateOwner {
        owner: ExactModuleIdentity,
        previous: Vec<ExactModuleIdentity>,
        incoming: Vec<ExactModuleIdentity>,
    },
    #[error("conflicting selected lexical imports for {}:{}", owner.unit, owner.module)]
    ConflictingAdjacency {
        owner: ExactModuleIdentity,
        previous: Vec<ExactModuleIdentity>,
        incoming: Vec<ExactModuleIdentity>,
    },
    #[error("duplicate selected lexical import {}:{} -> {}:{}", owner.unit, owner.module, import.unit, import.module)]
    DuplicateImport {
        owner: ExactModuleIdentity,
        import: ExactModuleIdentity,
    },
}

impl From<LexicalGraphError> for crate::CompileError {
    fn from(error: LexicalGraphError) -> Self {
        Self::LexicalGraph(Box::new(error))
    }
}

/// Canonicalization validates one supplied row, without merging its edges.
struct CanonicalLexicalNode(ExactLexicalNode);

impl TryFrom<ExactLexicalNode> for CanonicalLexicalNode {
    type Error = LexicalGraphError;

    fn try_from(mut node: ExactLexicalNode) -> Result<Self, Self::Error> {
        node.imports.sort();
        if let Some(pair) = node.imports.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(LexicalGraphError::DuplicateImport {
                owner: node.owner,
                import: pair[0].clone(),
            });
        }
        Ok(Self(node))
    }
}

impl CanonicalLexicalNode {
    fn require_same(&self, previous: &ExactLexicalNode) -> Result<(), LexicalGraphError> {
        if previous != &self.0 {
            return Err(LexicalGraphError::ConflictingAdjacency {
                owner: self.0.owner.clone(),
                previous: previous.imports.clone(),
                incoming: self.0.imports.clone(),
            });
        }
        Ok(())
    }
}

/// Compose DATA rows with the same canonical policy as resident facts, without
/// encoding temporary immutable facts that the receiving owner would reissue.
pub(crate) fn compose_lexical_nodes<'a>(
    nodes: impl IntoIterator<Item = &'a ExactLexicalNode>,
) -> Result<Vec<ExactLexicalNode>, crate::CompileError> {
    let mut selected =
        std::collections::BTreeMap::<ExactModuleIdentity, CanonicalLexicalNode>::new();
    for node in nodes {
        let node = CanonicalLexicalNode::try_from(node.clone())?;
        if let Some(previous) = selected.get(&node.0.owner) {
            node.require_same(&previous.0)?;
        } else {
            selected.insert(node.0.owner.clone(), node);
        }
    }
    Ok(selected.into_values().map(|node| node.0).collect())
}

/// Canonical immutable lexical facts share resident nodes and their encoded bytes.
#[derive(Clone, Debug)]
pub struct ImmutableLexicalFactRef {
    cid: Cid,
    node: Arc<ExactLexicalNode>,
    bytes: Arc<[u8]>,
}
impl PartialEq for ImmutableLexicalFactRef {
    fn eq(&self, other: &Self) -> bool {
        self.cid == other.cid
    }
}
impl Eq for ImmutableLexicalFactRef {}
impl ImmutableLexicalFactRef {
    fn new(node: CanonicalLexicalNode) -> Result<Self, SnapshotError> {
        let node = node.0;
        let bytes: Arc<[u8]> = fvm_ipld_encoding::to_vec(&node).map_err(malformed)?.into();
        let cid = Cid::new_v1(DAG_CBOR, Code::Blake2b256.digest(&bytes));
        Ok(Self {
            cid,
            node: Arc::new(node),
            bytes,
        })
    }
}

#[cfg(test)]
thread_local! { static LEXICAL_APPEND_WORK: Cell<(usize, usize)> = const { Cell::new((0, 0)) }; }

#[derive(Clone, Debug, Default)]
pub(crate) struct ExactLexicalSnapshot {
    facts: OrdMap<ExactModuleIdentity, ImmutableLexicalFactRef>,
    rows: Arc<OnceLock<Vec<ExactLexicalNode>>>,
}
impl PartialEq for ExactLexicalSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.facts == other.facts
    }
}
impl Eq for ExactLexicalSnapshot {}
impl ExactLexicalSnapshot {
    pub(crate) fn append_issued(
        &self,
        nodes: impl IntoIterator<Item = ExactLexicalNode>,
    ) -> Result<Self, crate::CompileError> {
        let mut facts = self.facts.clone();
        let mut changed = false;
        for node in nodes {
            #[cfg(test)]
            LEXICAL_APPEND_WORK.with(|work| {
                let (rows, issued) = work.get();
                work.set((rows + 1, issued));
            });
            let node = CanonicalLexicalNode::try_from(node)?;
            if let Some(previous) = facts.get(&node.0.owner) {
                node.require_same(previous.node.as_ref())?;
                continue;
            }
            let owner = node.0.owner.clone();
            let fact = ImmutableLexicalFactRef::new(node)
                .map_err(|error| crate::CompileError::ExtractFailed(error.to_string()))?;
            #[cfg(test)]
            LEXICAL_APPEND_WORK.with(|work| {
                let (rows, issued) = work.get();
                work.set((rows, issued + 1));
            });
            facts.insert(owner, fact);
            changed = true;
        }
        Ok(if changed {
            Self {
                facts,
                rows: Arc::new(OnceLock::new()),
            }
        } else {
            self.clone()
        })
    }

    pub(crate) fn get(&self, owner: &ExactModuleIdentity) -> Option<&ExactLexicalNode> {
        self.facts.get(owner).map(|fact| fact.node.as_ref())
    }

    pub(crate) fn replace(
        &self,
        nodes: Vec<ExactLexicalNode>,
    ) -> Result<Self, crate::CompileError> {
        let mut facts = self.facts.clone();
        let mut selected = std::collections::BTreeSet::new();
        for node in nodes {
            if !selected.insert(node.owner.clone()) {
                tracing::debug!(
                    target: "exomonad_harness::compiler::lexical",
                    operation = "replace",
                    owner = ?node.owner,
                    previous_imports = ?facts.get(&node.owner).map(|fact| &fact.node.imports),
                    incoming_imports = ?node.imports,
                    backtrace = %std::backtrace::Backtrace::force_capture(),
                    "refused duplicate lexical owner"
                );
                return Err(LexicalGraphError::DuplicateOwner {
                    previous: facts[&node.owner].node.imports.clone(),
                    owner: node.owner,
                    incoming: node.imports,
                }
                .into());
            }
            let node = CanonicalLexicalNode::try_from(node)?;
            if facts
                .get(&node.0.owner)
                .is_some_and(|previous| previous.node.as_ref() == &node.0)
            {
                continue;
            }
            let owner = node.0.owner.clone();
            let fact = ImmutableLexicalFactRef::new(node)
                .map_err(|error| crate::CompileError::ExtractFailed(error.to_string()))?;
            facts.insert(owner, fact);
        }
        for owner in self.facts.keys().filter(|owner| !selected.contains(*owner)) {
            facts.remove(owner);
        }
        Ok(Self {
            facts,
            rows: Arc::new(OnceLock::new()),
        })
    }
}
impl std::ops::Deref for ExactLexicalSnapshot {
    type Target = [ExactLexicalNode];
    fn deref(&self) -> &Self::Target {
        self.rows.get_or_init(|| {
            self.facts
                .values()
                .map(|fact| fact.node.as_ref().clone())
                .collect()
        })
    }
}
impl<'a> IntoIterator for &'a ExactLexicalSnapshot {
    type Item = &'a ExactLexicalNode;
    type IntoIter = std::slice::Iter<'a, ExactLexicalNode>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LexicalFactCodec;
impl SnapshotValueCodec<ExactModuleIdentity, ImmutableLexicalFactRef> for LexicalFactCodec {
    type Wire = Cid;
    fn encode<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        fact: &ImmutableLexicalFactRef,
    ) -> Result<Cid, SnapshotError> {
        store
            .put_keyed(&fact.cid, &fact.bytes)
            .map_err(storage_error)?;
        Ok(fact.cid)
    }
    fn decode<BS: Blockstore>(
        store: &SnapshotHydrator<'_, BS>,
        cid: Cid,
    ) -> Result<ImmutableLexicalFactRef, SnapshotError> {
        if let Some(fact) = store.lexical_facts.borrow().get(&cid) {
            return Ok(fact.clone());
        }
        let bytes = store
            .get(&cid)
            .map_err(storage_error)?
            .ok_or(SnapshotError::MissingBlock(cid))?;
        verify_block(&cid, &bytes)?;
        let node: ExactLexicalNode = fvm_ipld_encoding::from_slice(&bytes).map_err(malformed)?;
        if node.imports.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(malformed("noncanonical lexical adjacency"));
        }
        let fact = ImmutableLexicalFactRef {
            cid,
            node: Arc::new(node),
            bytes: bytes.into(),
        };
        store.lexical_facts.borrow_mut().insert(cid, fact.clone());
        Ok(fact)
    }
}

/// Availability is an issuance fact independent of compiler roles and execution.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum NativeOfferSnapshotBody {
    Empty(crate::artifact_inventory::ExactArtifactSelection),
    Partial(crate::artifact_inventory::ExactArtifactSelection),
    Full(crate::artifact_inventory::ExactArtifactSelection),
}
impl PartialEq for NativeOfferSnapshotBody {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Empty(left), Self::Empty(right))
            | (Self::Partial(left), Self::Partial(right))
            | (Self::Full(left), Self::Full(right)) => {
                Arc::ptr_eq(left.snapshot(), right.snapshot())
                    || left.snapshot() == right.snapshot()
            }
            _ => false,
        }
    }
}
impl Eq for NativeOfferSnapshotBody {}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeOfferSnapshotFacts {
    pub(crate) original: ArtifactId,
    pub(crate) interface: ArtifactId,
    pub(crate) owner: ExactModuleIdentity,
    pub(crate) body: NativeOfferSnapshotBody,
}
impl NativeOfferSnapshotFacts {
    fn selection_snapshot(&self) -> &Arc<ExactSelectionSnapshot> {
        match &self.body {
            NativeOfferSnapshotBody::Empty(selection)
            | NativeOfferSnapshotBody::Partial(selection)
            | NativeOfferSnapshotBody::Full(selection) => selection.snapshot(),
        }
    }

    /// Offer identity describes selected semantics. Record equality separately
    /// includes every stored proof fact so Merkle updates preserve exact bytes.
    pub(crate) fn identity(&self) -> Result<[u8; 32], crate::CompileError> {
        use sha2::{Digest, Sha256};
        let (mode, selection) = match &self.body {
            NativeOfferSnapshotBody::Empty(custody) => (0u8, Some(custody.observation_digest()?)),
            NativeOfferSnapshotBody::Partial(selection) => {
                (1u8, Some(selection.observation_digest()?))
            }
            NativeOfferSnapshotBody::Full(selection) => {
                (2u8, Some(selection.observation_digest()?))
            }
        };
        let bytes = fvm_ipld_encoding::to_vec(&(
            self.original,
            self.interface,
            &self.owner,
            mode,
            selection,
        ))
        .map_err(|error| {
            crate::CompileError::ExtractFailed(format!("native offer identity: {error}"))
        })?;
        let mut digest = Sha256::new();
        digest.update(b"Tidepool native offer fact v1\0");
        digest.update(bytes);
        Ok(digest.finalize().into())
    }
    pub(crate) fn restore(
        &self,
        source: &crate::artifact_inventory::ArtifactView,
        validation: &mut crate::recovery_artifacts::PackageInterfaceValidation,
    ) -> Result<crate::artifact_inventory::IssuedNativeOffer, crate::CompileError> {
        crate::artifact_inventory::IssuedNativeOffer::restore_snapshot(self, source, validation)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum NativeOfferBodyWire {
    Empty { custody: SelectionRoot },
    Partial { selection: SelectionRoot },
    Full { selection: SelectionRoot },
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeOfferWire {
    original: ArtifactId,
    interface: ArtifactId,
    owner: ExactModuleIdentity,
    body: NativeOfferBodyWire,
}
#[derive(Clone, Copy, Debug)]
struct NativeOfferCodec;
impl SnapshotValueCodec<[u8; 32], NativeOfferSnapshotFacts> for NativeOfferCodec {
    type Wire = Cid;
    fn encode_with_key<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        key: &[u8; 32],
        facts: &NativeOfferSnapshotFacts,
    ) -> Result<Cid, SnapshotError> {
        if let Some((selected, cid)) = store.borrowed_offers.remove(key) {
            if !std::ptr::eq(selected, facts) {
                return Err(malformed("native offer receipt belongs to another row"));
            }
            // Preserve the operation-wide check against conflicting scope
            // bodies, including scopes in newly encoded roles or offers.
            for scope in facts.selection_snapshot().scopes.values() {
                store.materialize_scope(scope)?;
            }
            return Ok(cid);
        }
        Self::encode(store, facts)
    }

    fn encode<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        facts: &NativeOfferSnapshotFacts,
    ) -> Result<Cid, SnapshotError> {
        let body = match &facts.body {
            NativeOfferSnapshotBody::Empty(selection)
            | NativeOfferSnapshotBody::Partial(selection)
            | NativeOfferSnapshotBody::Full(selection) => {
                let base = store.selection_base.clone();
                let selection = store
                    .materialize_selection(base.as_ref(), selection.snapshot())?
                    .root;
                match &facts.body {
                    NativeOfferSnapshotBody::Empty(_) => {
                        NativeOfferBodyWire::Empty { custody: selection }
                    }
                    NativeOfferSnapshotBody::Partial(_) => {
                        NativeOfferBodyWire::Partial { selection }
                    }
                    _ => NativeOfferBodyWire::Full { selection },
                }
            }
        };
        store.materialize_value(&NativeOfferWire {
            original: facts.original,
            interface: facts.interface,
            owner: facts.owner.clone(),
            body,
        })
    }
    fn decode<BS: Blockstore>(
        store: &SnapshotHydrator<'_, BS>,
        cid: Cid,
    ) -> Result<NativeOfferSnapshotFacts, SnapshotError> {
        let wire: NativeOfferWire = read_value(store, &cid)?;
        let body = match wire.body {
            NativeOfferBodyWire::Empty { custody } => NativeOfferSnapshotBody::Empty(
                crate::artifact_inventory::ExactArtifactSelection::from_snapshot(
                    store.selection(&custody)?.snapshot,
                ),
            ),
            NativeOfferBodyWire::Partial { selection } => NativeOfferSnapshotBody::Partial(
                crate::artifact_inventory::ExactArtifactSelection::from_snapshot(
                    store.selection(&selection)?.snapshot,
                ),
            ),
            NativeOfferBodyWire::Full { selection } => NativeOfferSnapshotBody::Full(
                crate::artifact_inventory::ExactArtifactSelection::from_snapshot(
                    store.selection(&selection)?.snapshot,
                ),
            ),
        };
        Ok(NativeOfferSnapshotFacts {
            original: wire.original,
            interface: wire.interface,
            owner: wire.owner,
            body,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeContributionWire {
    offer: [u8; 32],
    reachable: SnapshotMapRoot,
}

#[derive(Clone, Copy, Debug)]
struct NativeContributionCodec;
impl SnapshotValueCodec<[u8; 32], NativeContributionSnapshotFacts> for NativeContributionCodec {
    type Wire = Cid;
    fn encode<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        facts: &NativeContributionSnapshotFacts,
    ) -> Result<Cid, SnapshotError> {
        let key = facts.identity().map_err(malformed)?;
        store.materialize_native_contribution(key, facts)
    }
    fn encode_with_key<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        key: &[u8; 32],
        facts: &NativeContributionSnapshotFacts,
    ) -> Result<Cid, SnapshotError> {
        store.materialize_native_contribution(*key, facts)
    }
    fn decode<BS: Blockstore>(
        store: &SnapshotHydrator<'_, BS>,
        cid: Cid,
    ) -> Result<NativeContributionSnapshotFacts, SnapshotError> {
        let wire: NativeContributionWire = read_value(store, &cid)?;
        let reachable =
            hydrate_map_owned::<ArtifactBindingNode, (), InlineValues, _>(store, &wire.reachable)?;
        Ok(NativeContributionSnapshotFacts {
            offer: wire.offer,
            reachable: reachable.facts.keys().copied().collect(),
        })
    }
}

/// Derived encoding evidence only. Blocks are owned by the current fact frontier,
/// never by a predecessor owner or an independent contribution cache.
#[derive(Clone)]
struct MaterializedNativeContribution {
    facts: NativeContributionSnapshotFacts,
    references: usize,
    wire: Option<Cid>,
}

#[derive(Clone, Copy, Default)]
struct NativeContributionWork {
    encoded: u64,
    imported: u64,
    reused: u64,
    reachable_nodes_encoded: u64,
}

#[derive(Clone, Copy, Default)]
struct NativeContributionDonorWork {
    offers: u64,
    contributions: u64,
    block_visits: u64,
    blocks: u64,
    bytes: u64,
}

impl<BS: Blockstore> Materializer<'_, BS> {
    fn materialize_native_contribution(
        &mut self,
        key: [u8; 32],
        facts: &NativeContributionSnapshotFacts,
    ) -> Result<Cid, SnapshotError> {
        if let Some(prior) = self.native_contributions.get(&key) {
            if prior.facts != *facts {
                return Err(malformed("native contribution key names different facts"));
            }
            if let Some(cid) = prior.wire {
                if self.contribution_visits.insert(key) {
                    // The receipt's immutable owner pairs this CID with this
                    // operation's actual frontier; a CID alone is insufficient.
                    if self.base.get(&cid).map_err(storage_error)?.is_none() {
                        return Err(SnapshotError::MissingBlock(cid));
                    }
                    self.contribution_work.imported += 1;
                } else {
                    self.contribution_work.reused += 1;
                }
                return Ok(cid);
            }
        }
        if key != facts.identity().map_err(malformed)? {
            return Err(malformed("native contribution key differs from its facts"));
        }
        let reachable = facts
            .reachable
            .iter()
            .copied()
            .map(|node| (node, ()))
            .collect();
        let reachable = self.materialize_map::<ArtifactBindingNode, ()>(None, &reachable)?;
        let wire = self.materialize_value(&NativeContributionWire {
            offer: facts.offer,
            reachable: reachable.root,
        })?;
        self.contribution_work.encoded += 1;
        self.contribution_work.reachable_nodes_encoded += facts.reachable.len() as u64;
        self.contribution_visits.insert(key);
        match self.native_contributions.get_mut(&key) {
            Some(receipt) => receipt.wire = Some(wire),
            None => {
                self.native_contributions.insert(
                    key,
                    MaterializedNativeContribution {
                        facts: facts.clone(),
                        references: 0,
                        wire: Some(wire),
                    },
                );
            }
        }
        Ok(wire)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum NativeAvailabilityModeWire {
    Full,
    IssuedGroups,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeAvailabilityOwnerWire {
    unit: String,
    module: String,
    module_version: [u8; 32],
    skinny_iface_sha256: [u8; 32],
    product_sha256: [u8; 32],
}

pub(crate) mod serde_cached_home_owner {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        owner: &tidepool_repr::execution_schema::CachedHomeOwner,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        NativeAvailabilityOwnerWire {
            unit: owner.unit.clone(),
            module: owner.module.clone(),
            module_version: owner.module_version.0,
            skinny_iface_sha256: owner.skinny_iface_sha256,
            product_sha256: owner.product_sha256,
        }
        .serialize(serializer)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<tidepool_repr::execution_schema::CachedHomeOwner, D::Error> {
        let owner = NativeAvailabilityOwnerWire::deserialize(deserializer)?;
        Ok(tidepool_repr::execution_schema::CachedHomeOwner {
            unit: owner.unit,
            module: owner.module,
            module_version: tidepool_repr::execution_schema::ModuleVersion(owner.module_version),
            skinny_iface_sha256: owner.skinny_iface_sha256,
            product_sha256: owner.product_sha256,
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeAvailabilityWire {
    original: ArtifactId,
    owner: NativeAvailabilityOwnerWire,
    mode: NativeAvailabilityModeWire,
    contributions: SnapshotMapRoot,
}

#[derive(Clone, Copy, Debug)]
struct NativeAvailabilityCodec;
impl SnapshotValueCodec<ArtifactId, NativeAvailabilitySnapshotFacts> for NativeAvailabilityCodec {
    type Wire = Cid;
    fn encode<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        facts: &NativeAvailabilitySnapshotFacts,
    ) -> Result<Cid, SnapshotError> {
        let prior = store.native_availability_base.as_ref().and_then(|base| {
            base.facts
                .get(&facts.original)
                .map(|fact| (base.root.clone(), fact.contributions.clone()))
        });
        let prior = if let Some((root, contributions)) = prior {
            let cid = lookup_map::<ArtifactId, Cid, _>(&*store, &root, &facts.original)?
                .ok_or_else(|| malformed("native availability base omits its row"))?;
            let wire: NativeAvailabilityWire = read_value(&SnapshotHydrator::new(&*store), &cid)?;
            Some(MaterializedMap::<_, _, NativeContributionCodec> {
                root: wire.contributions,
                facts: contributions,
                codec: PhantomData,
            })
        } else {
            None
        };
        let contributions = store.materialize_map_with::<_, _, NativeContributionCodec>(
            prior.as_ref(),
            &facts.contributions,
        )?;
        store.materialize_value(&NativeAvailabilityWire {
            original: facts.original,
            owner: NativeAvailabilityOwnerWire {
                unit: facts.owner.unit.clone(),
                module: facts.owner.module.clone(),
                module_version: facts.owner.module_version.0,
                skinny_iface_sha256: facts.owner.skinny_iface_sha256,
                product_sha256: facts.owner.product_sha256,
            },
            mode: match &facts.mode {
                NativeTransportMode::Full => NativeAvailabilityModeWire::Full,
                NativeTransportMode::IssuedGroups => NativeAvailabilityModeWire::IssuedGroups,
            },
            contributions: contributions.root,
        })
    }
    fn decode<BS: Blockstore>(
        store: &SnapshotHydrator<'_, BS>,
        cid: Cid,
    ) -> Result<NativeAvailabilitySnapshotFacts, SnapshotError> {
        let wire: NativeAvailabilityWire = read_value(store, &cid)?;
        let contributions =
            hydrate_map_owned::<_, _, NativeContributionCodec, _>(store, &wire.contributions)?;
        for (identity, fact) in &contributions.facts {
            if *identity != fact.identity().map_err(malformed)? {
                return Err(malformed(
                    "native contribution key differs from fact identity",
                ));
            }
        }
        Ok(NativeAvailabilitySnapshotFacts {
            original: wire.original,
            owner: tidepool_repr::execution_schema::CachedHomeOwner {
                unit: wire.owner.unit,
                module: wire.owner.module,
                module_version: tidepool_repr::execution_schema::ModuleVersion(
                    wire.owner.module_version,
                ),
                skinny_iface_sha256: wire.owner.skinny_iface_sha256,
                product_sha256: wire.owner.product_sha256,
            },
            mode: match wire.mode {
                NativeAvailabilityModeWire::Full => NativeTransportMode::Full,
                NativeAvailabilityModeWire::IssuedGroups => NativeTransportMode::IssuedGroups,
            },
            contributions: contributions.facts,
        })
    }
}

/// Already-maintained typed maps and their compact semantic root. Neither
/// decoding nor owning immutable bytes acquires native execution authority.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublicationNativeMaps {
    #[serde(with = "serde_ord_map")]
    pub(crate) roles: OrdMap<ExactModuleIdentity, RecordedCompilerRow>,
    #[serde(with = "serde_ord_map")]
    pub(crate) offers: OrdMap<[u8; 32], NativeOfferSnapshotFacts>,
    #[serde(with = "serde_ord_map")]
    pub(crate) native_availability: OrdMap<ArtifactId, NativeAvailabilitySnapshotFacts>,
}
pub(crate) struct PublicationNativeFacts {
    maps: PublicationNativeMaps,
    receipt: NativeFactReceipt,
    // Selected choices and availability contributions both retain offer facts.
    offer_references: OrdMap<[u8; 32], usize>,
    contribution_receipts: OrdMap<[u8; 32], MaterializedNativeContribution>,
}
impl std::ops::Deref for PublicationNativeFacts {
    type Target = PublicationNativeMaps;
    fn deref(&self) -> &Self::Target {
        &self.maps
    }
}
impl std::fmt::Debug for PublicationNativeFacts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PublicationNativeFacts")
            .field("root", &self.receipt.root)
            .finish()
    }
}
impl PartialEq for PublicationNativeFacts {
    fn eq(&self, other: &Self) -> bool {
        self.receipt.root == other.receipt.root
    }
}
impl Eq for PublicationNativeFacts {}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicationNativeTransport {
    root: Cid,
    maps: PublicationNativeMaps,
}
impl Serialize for PublicationNativeFacts {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut wire = serializer.serialize_struct("PublicationNativeFacts", 2)?;
        wire.serialize_field("root", &self.receipt.root)?;
        wire.serialize_field("maps", &self.maps)?;
        wire.end()
    }
}
impl<'de> Deserialize<'de> for PublicationNativeFacts {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = PublicationNativeTransport::deserialize(deserializer)?;
        let facts = Self::maintain(None, wire.maps).map_err(serde::de::Error::custom)?;
        if facts.receipt.root != wire.root {
            return Err(serde::de::Error::custom(
                "publication native commitment differs",
            ));
        }
        Arc::try_unwrap(facts)
            .map_err(|_| serde::de::Error::custom("decoded publication facts unexpectedly shared"))
    }
}
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct NativeFactWork {
    pub(crate) materializers_started: u64,
    pub(crate) availability_rows_checked: u64,
    pub(crate) contribution_edits_checked: u64,
    pub(crate) removed_offers_checked: u64,
    pub(crate) changed_entries: u64,
    pub(crate) serialized_bytes: u64,
    pub(crate) offered_bytes: u64,
    pub(crate) cid_validation_bytes: u64,
    pub(crate) link_visits: u64,
    pub(crate) unlink_visits: u64,
    pub(crate) contributions_encoded: u64,
    pub(crate) contributions_imported: u64,
    pub(crate) contributions_reused: u64,
    pub(crate) contribution_nodes_encoded: u64,
    pub(crate) contribution_receipts_pruned: u64,
    pub(crate) donor_offers: u64,
    pub(crate) donor_contributions: u64,
    pub(crate) donor_block_visits: u64,
    pub(crate) donor_blocks: u64,
    pub(crate) donor_bytes: u64,
}
#[cfg(test)]
thread_local! { static NATIVE_FACT_WORK:Cell<NativeFactWork>=Cell::new(NativeFactWork::default()); }
#[cfg(test)]
pub(crate) fn take_native_fact_work() -> NativeFactWork {
    NATIVE_FACT_WORK.with(|work| work.replace(NativeFactWork::default()))
}

/// Key selection is passive data, not a replacement permission/role value.
/// The actual consumer must refuse changed permission rows before selecting keys.
#[derive(Default)]
pub(crate) struct PublicationNativeMapKeys {
    pub(crate) roles: std::collections::BTreeSet<ExactModuleIdentity>,
    pub(crate) offers: std::collections::BTreeSet<[u8; 32]>,
    pub(crate) native_availability: std::collections::BTreeSet<ArtifactId>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct NativeFactProjectionWork {
    pub(crate) maps: MapProjectionWork,
    pub(crate) frontier: FrontierProjectionWork,
    pub(crate) materialization: MaterializationMetrics,
}

struct NativeReferenceLedgers {
    offer_references: OrdMap<[u8; 32], usize>,
    contribution_receipts: OrdMap<[u8; 32], MaterializedNativeContribution>,
    pruned_receipts: u64,
    new_contributions: std::collections::BTreeSet<[u8; 32]>,
}

impl PublicationNativeFacts {
    // A prior owner already proved all references. Nested persistent diffs
    // retain that proof for unchanged rows and contributions; removed offers
    // are checked after net reference transitions, without scanning other rows.
    fn maintain_native_references<E: From<SnapshotError>>(
        prior: Option<&Arc<Self>>,
        maps: &PublicationNativeMaps,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<NativeReferenceLedgers, E> {
        let empty_rows = OrdMap::new();
        let empty_contributions = OrdMap::new();
        let empty_offers = OrdMap::new();
        let rows = prior.map_or(&empty_rows, |prior| &prior.native_availability);
        let offers = prior.map_or(&empty_offers, |prior| &prior.offers);
        let mut references = prior.map_or_else(OrdMap::new, |prior| prior.offer_references.clone());
        let mut update_offer =
            |old: Option<[u8; 32]>, new: Option<[u8; 32]>| -> Result<(), SnapshotError> {
                if old == new {
                    return Ok(());
                }
                if let Some(id) = old {
                    let count = references
                        .get(&id)
                        .copied()
                        .and_then(|count| count.checked_sub(1))
                        .ok_or_else(|| {
                            malformed("publication native offer reference count is absent")
                        })?;
                    if count == 0 {
                        references.remove(&id);
                    } else {
                        references.insert(id, count);
                    }
                }
                if let Some(id) = new {
                    if !maps.offers.contains_key(&id) {
                        return Err(malformed("publication native row references missing offer"));
                    }
                    let count = references
                        .get(&id)
                        .copied()
                        .unwrap_or(0)
                        .checked_add(1)
                        .ok_or_else(|| {
                            malformed("publication native offer reference count overflow")
                        })?;
                    references.insert(id, count);
                }
                Ok(())
            };
        // A selected group can outlive demand for its body. Its exact issuer
        // must survive even if no availability contribution points to it.
        let no_roles = OrdMap::new();
        let no_choices = OrdMap::new();
        let roles = prior.map_or(&no_roles, |prior| &prior.roles);
        for edit in roles.diff(&maps.roles) {
            check()?;
            let (before, after) = match edit {
                DiffItem::Add(_, role) => {
                    (&no_choices, role.issued_groups().unwrap_or(&no_choices))
                }
                DiffItem::Remove(_, role) => {
                    (role.issued_groups().unwrap_or(&no_choices), &no_choices)
                }
                DiffItem::Update {
                    old: (_, old),
                    new: (_, new),
                } => (
                    old.issued_groups().unwrap_or(&no_choices),
                    new.issued_groups().unwrap_or(&no_choices),
                ),
            };
            for choice in before.diff(after) {
                check()?;
                match choice {
                    DiffItem::Add(_, group) => update_offer(None, group.offer_id())?,
                    DiffItem::Remove(_, group) => update_offer(group.offer_id(), None)?,
                    DiffItem::Update {
                        old: (_, old),
                        new: (_, new),
                    } => update_offer(old.offer_id(), new.offer_id())?,
                }
            }
        }
        let mut contributions =
            prior.map_or_else(OrdMap::new, |prior| prior.contribution_receipts.clone());
        let mut edited = std::collections::BTreeSet::new();
        for row in rows.diff(&maps.native_availability) {
            check()?;
            #[cfg(test)]
            NATIVE_FACT_WORK.with(|work| {
                let mut next = work.get();
                next.availability_rows_checked += 1;
                work.set(next);
            });
            let (before, after) = match row {
                DiffItem::Add(_, row) => (&empty_contributions, &row.contributions),
                DiffItem::Remove(_, row) => (&row.contributions, &empty_contributions),
                DiffItem::Update {
                    old: (_, old),
                    new: (_, new),
                } => (&old.contributions, &new.contributions),
            };
            for change in before.diff(after) {
                check()?;
                #[cfg(test)]
                NATIVE_FACT_WORK.with(|work| {
                    let mut next = work.get();
                    next.contribution_edits_checked += 1;
                    work.set(next);
                });
                let (old, new) = match change {
                    DiffItem::Add(key, contribution) => (None, Some((key, contribution))),
                    DiffItem::Remove(key, contribution) => (Some((key, contribution)), None),
                    DiffItem::Update {
                        old: (old_key, old),
                        new: (new_key, new),
                    } => (Some((old_key, old)), Some((new_key, new))),
                };
                if let Some((key, _)) = old.or(new) {
                    edited.insert(*key);
                }
                if let Some((key, old)) = old {
                    let receipt = contributions
                        .get_mut(key)
                        .ok_or_else(|| malformed("native contribution reference is absent"))?;
                    if receipt.facts != *old {
                        return Err(malformed(
                            "native contribution reference names different facts",
                        )
                        .into());
                    }
                    receipt.references = receipt
                        .references
                        .checked_sub(1)
                        .ok_or_else(|| malformed("native contribution reference underflow"))?;
                }
                if let Some((key, new)) = new {
                    match contributions.get_mut(key) {
                        Some(receipt) => {
                            if receipt.facts != *new {
                                return Err(malformed(
                                    "native contribution key names different facts",
                                )
                                .into());
                            }
                            receipt.references =
                                receipt.references.checked_add(1).ok_or_else(|| {
                                    malformed("native contribution reference overflow")
                                })?;
                        }
                        None => {
                            contributions.insert(
                                *key,
                                MaterializedNativeContribution {
                                    facts: new.clone(),
                                    references: 1,
                                    wire: None,
                                },
                            );
                        }
                    }
                }
                update_offer(
                    old.map(|(_, value)| value.offer),
                    new.map(|(_, value)| value.offer),
                )?;
            }
        }
        for change in offers.diff(&maps.offers) {
            if let DiffItem::Remove(key, _) = change {
                check()?;
                #[cfg(test)]
                NATIVE_FACT_WORK.with(|work| {
                    let mut next = work.get();
                    next.removed_offers_checked += 1;
                    work.set(next);
                });
                if references.contains_key(key) {
                    return Err(malformed("publication native row references missing offer").into());
                }
            }
        }
        // Only edited keys can reach zero. The persistent map retains no
        // predecessor and unchanged contributions need no traversal.
        let mut pruned_receipts = 0;
        for key in &edited {
            if contributions
                .get(key)
                .is_some_and(|receipt| receipt.references == 0)
            {
                contributions.remove(key);
                pruned_receipts += 1;
                #[cfg(test)]
                NATIVE_FACT_WORK.with(|work| {
                    let mut w = work.get();
                    w.contribution_receipts_pruned += 1;
                    work.set(w);
                });
            }
        }
        edited.retain(|key| {
            contributions
                .get(key)
                .is_some_and(|receipt| receipt.wire.is_none())
        });
        Ok(NativeReferenceLedgers {
            offer_references: references,
            contribution_receipts: contributions,
            pruned_receipts,
            new_contributions: edited,
        })
    }

    /// Select exact cold facts and their own encoded wires from the same owner.
    /// Changed permission/role facts require their issuing consumer's separate
    /// refusal/encoding path and cannot be supplied to this projection.
    pub(crate) fn project(
        self: &Arc<Self>,
        keys: PublicationNativeMapKeys,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<(Arc<Self>, NativeFactProjectionWork), SnapshotProjectionError> {
        fn role_strings(
            role: &RecordedCompilerRow,
            operation: &tidepool_repr::execution_schema::InventoryOperation,
        ) -> Result<(), SnapshotProjectionError> {
            if let Some(birth) = role.publication() {
                operation.charge(birth.source_revision.len())?;
                operation.charge(birth.original_input_identity.len())?;
            }
            Ok(())
        }
        fn owner_strings(
            owner: &ExactModuleIdentity,
            operation: &tidepool_repr::execution_schema::InventoryOperation,
        ) -> Result<(), SnapshotProjectionError> {
            operation.charge(owner.unit.len())?;
            operation.charge(owner.module.len())?;
            Ok(())
        }
        let mut maps = PublicationNativeMaps {
            roles: OrdMap::new(),
            offers: OrdMap::new(),
            native_availability: OrdMap::new(),
        };
        // Only these concrete immutable fact types are copied: their variable
        // owned strings are charged first; proof and persistent maps share roots.
        for key in &keys.roles {
            crate::host_work::checkpoint()?;
            owner_strings(key, operation)?;
            let value = self
                .receipt
                .roles
                .facts
                .get(key)
                .ok_or(SnapshotProjectionError::MissingFact)?;
            operation.reserve::<(ExactModuleIdentity, RecordedCompilerRow)>(4)?;
            role_strings(value, operation)?;
            maps.roles.insert(key.clone(), value.clone());
        }
        for key in &keys.offers {
            crate::host_work::checkpoint()?;
            let value = self
                .receipt
                .offers
                .facts
                .get(key)
                .ok_or(SnapshotProjectionError::MissingFact)?;
            operation.reserve::<([u8; 32], NativeOfferSnapshotFacts)>(4)?;
            owner_strings(&value.owner, operation)?;
            maps.offers.insert(*key, value.clone());
        }
        for key in &keys.native_availability {
            crate::host_work::checkpoint()?;
            let value = self
                .receipt
                .native_availability
                .facts
                .get(key)
                .ok_or(SnapshotProjectionError::MissingFact)?;
            operation.reserve::<(ArtifactId, NativeAvailabilitySnapshotFacts)>(4)?;
            operation.charge(value.owner.unit.len())?;
            operation.charge(value.owner.module.len())?;
            maps.native_availability.insert(*key, value.clone());
        }
        let NativeReferenceLedgers {
            offer_references,
            contribution_receipts,
            ..
        } = Self::maintain_native_references::<SnapshotProjectionError>(None, &maps, || {
            crate::host_work::checkpoint()?;
            operation.reserve::<([u8; 32], usize)>(4)?;
            operation.reserve::<([u8; 32], MaterializedNativeContribution)>(4)?;
            operation.reserve::<([u8; 32], [usize; 3])>(4)?;
            Ok(())
        })?;
        // Projection visits selected rows only, not every removed predecessor
        // row. Borrow their exact already-materialized contribution receipts.
        let contribution_receipts = contribution_receipts
            .into_iter()
            .map(|(id, mut receipt)| {
                operation.reserve::<([u8; 32], MaterializedNativeContribution)>(4)?;
                let issued = self
                    .contribution_receipts
                    .get(&id)
                    .ok_or_else(|| malformed("projected native contribution receipt is absent"))?;
                if receipt.facts != issued.facts {
                    return Err(malformed("projected native contribution facts differ").into());
                }
                receipt.wire = issued.wire;
                Ok((id, receipt))
            })
            .collect::<Result<OrdMap<_, _>, SnapshotProjectionError>>()?;
        let mut writer = Materializer::new(&self.receipt.frontier);
        let (root, rw) = writer.project_map_with(&self.receipt.roles, &keys.roles, operation)?;
        let roles = MaterializedMap {
            root,
            facts: maps.roles.clone(),
            codec: PhantomData,
        };
        let (root, ow) = writer.project_map_with(&self.receipt.offers, &keys.offers, operation)?;
        let offers = MaterializedMap {
            root,
            facts: maps.offers.clone(),
            codec: PhantomData,
        };
        let (root, nw) = writer.project_map_with(
            &self.receipt.native_availability,
            &keys.native_availability,
            operation,
        )?;
        let native_availability = MaterializedMap {
            root,
            facts: maps.native_availability.clone(),
            codec: PhantomData,
        };
        let descriptor = PublicationNativeDescriptor {
            version: PUBLICATION_NATIVE_VERSION,
            roles: roles.root.clone(),
            offers: offers.root.clone(),
            native_availability: native_availability.root.clone(),
        };
        projection_wire_bound(&descriptor, operation)?;
        let root = writer.materialize_value(&descriptor)?;
        let staged = writer.finish()?;
        let materialization = staged.metrics();
        operation.reserve::<Cid>(1)?;
        let (frontier, fw) = self
            .receipt
            .frontier
            .project_roots(&staged, vec![root], operation)?;
        let work = NativeFactProjectionWork {
            maps: MapProjectionWork {
                key_lookups: rw.key_lookups + ow.key_lookups + nw.key_lookups,
                reused_values: rw.reused_values + ow.reused_values + nw.reused_values,
                route_blocks: rw.route_blocks + ow.route_blocks + nw.route_blocks,
                route_bytes: rw.route_bytes + ow.route_bytes + nw.route_bytes,
            },
            frontier: fw,
            materialization,
        };
        Ok((
            Arc::new(Self {
                maps,
                offer_references,
                contribution_receipts,
                receipt: NativeFactReceipt {
                    root,
                    roles,
                    offers,
                    native_availability,
                    frontier,
                },
            }),
            work,
        ))
    }

    /// The descriptor is the only frontier block not reachable from these
    /// three map roots. A context stores the maps, whereas provenance stores
    /// the descriptor too. Derive the baseline from the roots actually used.
    fn map_blocks(&self) -> OrdMap<Cid, ReachableBlock> {
        let mut blocks = self.receipt.frontier.blocks.clone();
        blocks.remove(&self.receipt.root);
        blocks
    }

    pub(crate) fn commitment(&self) -> Cid {
        self.receipt.root
    }
    /// Shared descendants count once across all retained native maps.
    pub(crate) fn frontier_bytes(&self) -> usize {
        self.receipt
            .frontier
            .blocks()
            .fold(0usize, |total, (_, bytes)| {
                total.saturating_add(bytes.len())
            })
    }

    pub(crate) fn maintain(
        prior: Option<&Arc<Self>>,
        maps: PublicationNativeMaps,
    ) -> Result<Arc<Self>, SnapshotError> {
        Self::maintain_with_contribution_donor(prior, maps, None)
    }

    /// The primary owner alone determines the map delta. A closed donor can
    /// lend matching immutable encodings, never compiler roles or permissions.
    pub(crate) fn maintain_with_contribution_donor(
        prior: Option<&Arc<Self>>,
        maps: PublicationNativeMaps,
        donor: Option<&Self>,
    ) -> Result<Arc<Self>, SnapshotError> {
        let mut timing = crate::timing::InvocationTiming::start_scoped(
            "exact.native_facts.maintain",
            "compare_maps",
        );
        let result = (|| {
            if let Some(prior) = prior {
                if prior.roles.diff(&maps.roles).next().is_none()
                    && prior.offers.diff(&maps.offers).next().is_none()
                    && prior
                        .native_availability
                        .diff(&maps.native_availability)
                        .next()
                        .is_none()
                {
                    return Ok(Arc::clone(prior));
                }
            }
            timing.advance("maintain_native_references");
            let NativeReferenceLedgers {
                offer_references,
                mut contribution_receipts,
                pruned_receipts,
                new_contributions,
            } = Self::maintain_native_references::<SnapshotError>(prior, &maps, || Ok(()))?;
            timing.advance("borrow_contribution_receipts");
            let mut frontier = prior
                .map(|p| p.receipt.frontier.clone())
                .unwrap_or_default();
            let mut donor_work = NativeContributionDonorWork::default();
            let mut borrowed_offers = std::collections::BTreeMap::new();
            let empty = OrdMap::new();
            if let Some(donor) = donor {
                let previous = prior.map_or(&empty, |p| &p.offers);
                let mut routes = None;
                for edit in previous.diff(&maps.offers) {
                    let (key, facts) = match edit {
                        DiffItem::Add(key, facts)
                        | DiffItem::Update {
                            new: (key, facts), ..
                        } => (key, facts),
                        DiffItem::Remove(..) => continue,
                    };
                    crate::host_work::checkpoint()?;
                    // The observation digest omits proof details. Reuse only
                    // the very same selection owner and identical wire fields.
                    let Some(issued) = donor.offers.get(key) else {
                        continue;
                    };
                    if !Arc::ptr_eq(issued.selection_snapshot(), facts.selection_snapshot())
                        || issued != facts
                    {
                        continue;
                    }
                    if routes.is_none() {
                        routes = Some(
                            Hamt::<_, Cid>::load_with_config(
                                donor.receipt.offers.root.cid(),
                                &donor.receipt.frontier,
                                HAMT_CONFIG,
                            )
                            .map_err(hamt_error)?,
                        );
                    }
                    let cid = *routes
                        .as_ref()
                        .expect("loaded donor offers")
                        .get(&BytesKey(key.encode_key()?))
                        .map_err(hamt_error)?
                        .ok_or_else(|| {
                            malformed("donor native offer has no materialized receipt")
                        })?;
                    frontier.retain_donor_root(&donor.receipt.frontier, cid, &mut donor_work)?;
                    borrowed_offers.insert(*key, (facts, cid));
                    donor_work.offers += 1;
                }
                for key in new_contributions {
                    crate::host_work::checkpoint()?;
                    let Some(issued) = donor.contribution_receipts.get(&key) else {
                        continue;
                    };
                    let receipt = contribution_receipts.get_mut(&key).ok_or_else(|| {
                        malformed("required native contribution receipt is absent")
                    })?;
                    if receipt.facts != issued.facts {
                        return Err(malformed(
                            "donor native contribution key names different facts",
                        ));
                    }
                    let cid = issued.wire.ok_or_else(|| {
                        malformed("donor native contribution has no materialized receipt")
                    })?;
                    frontier.retain_donor_root(&donor.receipt.frontier, cid, &mut donor_work)?;
                    receipt.wire = Some(cid);
                    donor_work.contributions += 1;
                }
            }
            timing.advance("prepare_materializer");
            let mut writer = Materializer::new(&frontier);
            writer.native_frontier = Some(&frontier);
            writer.borrowed_offers = borrowed_offers;
            writer.native_contributions = contribution_receipts;
            writer.publication_native_base = prior.cloned();
            writer.native_availability_base = prior.map(|p| p.receipt.native_availability.clone());
            timing.advance("materialize_roles");
            let roles = writer.materialize_map_with::<_, _, CompilerRowCodec>(
                prior.map(|p| &p.receipt.roles),
                &maps.roles,
            )?;
            timing.advance("materialize_offers");
            let offers = writer.materialize_map_with::<_, _, NativeOfferCodec>(
                prior.map(|p| &p.receipt.offers),
                &maps.offers,
            )?;
            timing.advance("materialize_availability");
            let native_availability = writer
                .materialize_map_with::<_, _, NativeAvailabilityCodec>(
                    prior.map(|p| &p.receipt.native_availability),
                    &maps.native_availability,
                )?;
            timing.advance("materialize_root");
            let root = writer.materialize_value(&PublicationNativeDescriptor {
                version: PUBLICATION_NATIVE_VERSION,
                roles: roles.root.clone(),
                offers: offers.root.clone(),
                native_availability: native_availability.root.clone(),
            })?;
            timing.advance("finish_materializer");
            let contribution_receipts = writer.native_contributions.clone();
            let contribution_work = writer.contribution_work;
            let staged = writer.finish()?;
            timing.advance("replace_frontier_roots");
            let frontier = frontier.replace_roots(&staged, vec![root])?;
            timing.advance("assemble_facts");
            let metrics = staged.metrics();
            let work = frontier.work();
            tracing::debug!(target:"exomonad_harness::timing", donor_offers=donor_work.offers,donor_contributions=donor_work.contributions,donor_block_visits=donor_work.block_visits,donor_blocks=donor_work.blocks,donor_bytes=donor_work.bytes,contribution_receipts_pruned=pruned_receipts,contributions_encoded=contribution_work.encoded,contributions_imported=contribution_work.imported,contributions_reused=contribution_work.reused,contribution_nodes_encoded=contribution_work.reachable_nodes_encoded,changed_entries=metrics.changed_entries,serialized_bytes=metrics.serialized_bytes,offered_bytes=metrics.offered_bytes,cid_validation_bytes=metrics.cid_validation_bytes,link_visits=work.link_visits,unlink_visits=work.unlink_visits,frontier_verified_bytes=work.verified_bytes,frontier_decoded_bytes=work.decoded_bytes,issued_scope_leaves=work.issued_scope_leaves,issued_scope_bytes=work.issued_scope_bytes,"native fact root maintained");
            #[cfg(test)]
            NATIVE_FACT_WORK.with(|counter| {
                let mut total = counter.get();
                total.changed_entries += metrics.changed_entries;
                total.serialized_bytes += metrics.serialized_bytes;
                total.offered_bytes += metrics.offered_bytes;
                total.cid_validation_bytes += metrics.cid_validation_bytes;
                total.link_visits += work.link_visits;
                total.unlink_visits += work.unlink_visits;
                total.contributions_encoded += contribution_work.encoded;
                total.contributions_imported += contribution_work.imported;
                total.contributions_reused += contribution_work.reused;
                total.contribution_nodes_encoded += contribution_work.reachable_nodes_encoded;
                total.donor_offers += donor_work.offers;
                total.donor_contributions += donor_work.contributions;
                total.donor_block_visits += donor_work.block_visits;
                total.donor_blocks += donor_work.blocks;
                total.donor_bytes += donor_work.bytes;
                counter.set(total);
            });
            Ok(Arc::new(Self {
                maps,
                offer_references,
                contribution_receipts,
                receipt: NativeFactReceipt {
                    root,
                    roles,
                    offers,
                    native_availability,
                    frontier,
                },
            }))
        })();
        timing.finish(result.is_ok());
        result
    }
}

/// Exact compiler facts. Source-instance authority remains with the live
/// declaration/transaction owner and is deliberately absent from this snapshot.
#[derive(Clone, Debug)]
pub struct ExactContextSnapshot {
    pub(crate) native_fact_owner: Arc<PublicationNativeFacts>,
    pub(crate) producer: [u8; 32],
    pub(crate) selection: Arc<ExactSelectionSnapshot>,
    pub(crate) lexical: ExactLexicalSnapshot,
    pub(crate) source_scope: ExactLexicalSnapshot,
    pub(crate) native_components: NativeComponentRecords,
    pub(crate) native_closures: NativeAcquiredClosureRecords,
}
impl Default for ExactContextSnapshot {
    fn default() -> Self {
        Self {
            native_fact_owner: PublicationNativeFacts::maintain(
                None,
                PublicationNativeMaps {
                    roles: OrdMap::new(),
                    offers: OrdMap::new(),
                    native_availability: OrdMap::new(),
                },
            )
            .expect("empty native facts are closed"),
            producer: Default::default(),
            selection: Default::default(),
            lexical: Default::default(),
            source_scope: Default::default(),
            native_components: Default::default(),
            native_closures: Default::default(),
        }
    }
}
impl ExactContextSnapshot {
    pub(crate) fn native_offers(&self) -> impl Iterator<Item = &NativeOfferSnapshotFacts> {
        self.offers().values()
    }
    pub fn empty() -> Self {
        Self::default()
    }
    pub fn producer_sha256(&self) -> [u8; 32] {
        self.producer
    }
    pub fn selection(&self) -> &Arc<ExactSelectionSnapshot> {
        &self.selection
    }
    /// Exact product custody required by the recorded acquired occurrences.
    /// These IDs select payload references, never executable scope bindings.
    pub fn native_package_artifacts_introduced(
        &self,
        base: Option<&Self>,
    ) -> std::collections::BTreeSet<ArtifactId> {
        let empty = OrdMap::new();
        base.map(|base| &base.native_closures)
            .unwrap_or(&empty)
            .diff(&self.native_closures)
            .filter_map(|change| match change {
                DiffItem::Add(_, record)
                | DiffItem::Update {
                    new: (_, record), ..
                } => Some(record),
                DiffItem::Remove(_, _) => None,
            })
            .flat_map(|record| record.facts().package_receipts.iter())
            .flat_map(|receipt| receipt.occurrences.iter().map(|row| row.product))
            .collect()
    }
    pub fn graph_selection(&self) -> Result<ArtifactGraphSelection, SnapshotError> {
        self.selection.graph_selection()
    }
    pub fn binding_dependencies(
        &self,
    ) -> Result<
        Vec<(
            ArtifactBindingNode,
            ArtifactBindingNode,
            crate::artifact_inventory::ArtifactDependency,
        )>,
        SnapshotError,
    > {
        self.selection.binding_dependencies()
    }
    pub(crate) fn recorded_rows(&self) -> &OrdMap<ExactModuleIdentity, RecordedCompilerRow> {
        &self.native_fact_owner.roles
    }
    pub(crate) fn offers(&self) -> &OrdMap<[u8; 32], NativeOfferSnapshotFacts> {
        &self.native_fact_owner.offers
    }
    pub(crate) fn native_availability(
        &self,
    ) -> &OrdMap<ArtifactId, NativeAvailabilitySnapshotFacts> {
        &self.native_fact_owner.native_availability
    }
    pub fn lexical(&self) -> Vec<ExactLexicalNode> {
        self.lexical.to_vec()
    }
}

#[cfg(test)]
pub(crate) fn edit_snapshot_native_maps<T>(
    snapshot: &mut ExactContextSnapshot,
    edit: impl FnOnce(&mut PublicationNativeMaps) -> T,
) -> T {
    let mut maps = snapshot.native_fact_owner.maps.clone();
    let result = edit(&mut maps);
    snapshot.native_fact_owner =
        PublicationNativeFacts::maintain(Some(&snapshot.native_fact_owner), maps)
            .expect("fixture native facts remain closed");
    result
}

/// Durable row facts never contain acquired input owners or source authority.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum RecordedCompilerRow {
    InterfaceOnly {
        interface: ArtifactId,
    },
    Original {
        interface: ArtifactId,
        original: ArtifactId,
        provenance: RecordedOriginalProvenance,
        native_choices: RecordedNativeChoices,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "birth",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(crate) enum RecordedOriginalProvenance {
    Reusable,
    Published(RecordedPublicationBirth),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordedPublicationBirth {
    pub(crate) source_revision: String,
    pub(crate) original_input_identity: String,
    pub(crate) selection: crate::artifact_inventory::ExactArtifactSelection,
    pub(crate) selection_sha256: [u8; 32],
    pub(crate) native_facts: Arc<PublicationNativeFacts>,
}
impl PartialEq for RecordedPublicationBirth {
    fn eq(&self, other: &Self) -> bool {
        self.source_revision == other.source_revision
            && self.original_input_identity == other.original_input_identity
            && self.selection_sha256 == other.selection_sha256
            && self.native_facts == other.native_facts
            && (Arc::ptr_eq(self.selection.snapshot(), other.selection.snapshot())
                || self.selection.snapshot() == other.selection.snapshot())
    }
}
impl Eq for RecordedPublicationBirth {}

/// An absent choice and an issued empty choice are different recorded facts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum RecordedNativeChoices {
    Unissued,
    Issued {
        #[serde(with = "serde_ord_map")]
        groups: OrdMap<u32, crate::artifact_inventory::RecordedNativeGroup>,
    },
}

impl RecordedCompilerRow {
    fn issued_groups(
        &self,
    ) -> Option<&OrdMap<u32, crate::artifact_inventory::RecordedNativeGroup>> {
        match self.native_choices()? {
            RecordedNativeChoices::Issued { groups } => Some(groups),
            RecordedNativeChoices::Unissued => None,
        }
    }

    pub(crate) fn interface(&self) -> ArtifactId {
        match self {
            Self::InterfaceOnly { interface } | Self::Original { interface, .. } => *interface,
        }
    }
    pub(crate) fn original(&self) -> Option<ArtifactId> {
        match self {
            Self::InterfaceOnly { .. } => None,
            Self::Original { original, .. } => Some(*original),
        }
    }
    pub(crate) fn publication(&self) -> Option<&RecordedPublicationBirth> {
        match self {
            Self::Original {
                provenance: RecordedOriginalProvenance::Published(birth),
                ..
            } => Some(birth),
            _ => None,
        }
    }
    pub(crate) fn native_choices(&self) -> Option<&RecordedNativeChoices> {
        match self {
            Self::InterfaceOnly { .. } => None,
            Self::Original { native_choices, .. } => Some(native_choices),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "birth",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum OriginalProvenanceWire {
    Reusable,
    Published {
        source_revision: String,
        original_input_identity: String,
        selection: SelectionRoot,
        selection_sha256: [u8; 32],
        native_facts: Cid,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum CompilerRowWire {
    InterfaceOnly {
        interface: ArtifactId,
    },
    Original {
        interface: ArtifactId,
        original: ArtifactId,
        provenance: OriginalProvenanceWire,
        native_choices: RecordedNativeChoices,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct CompilerRowCodec;
impl SnapshotValueCodec<ExactModuleIdentity, RecordedCompilerRow> for CompilerRowCodec {
    type Wire = Cid;
    fn encode<BS: Blockstore>(
        store: &mut Materializer<'_, BS>,
        row: &RecordedCompilerRow,
    ) -> Result<Cid, SnapshotError> {
        let wire = match row {
            RecordedCompilerRow::InterfaceOnly { interface } => CompilerRowWire::InterfaceOnly {
                interface: *interface,
            },
            RecordedCompilerRow::Original {
                interface,
                original,
                provenance,
                native_choices,
            } => {
                let provenance = match provenance {
                    RecordedOriginalProvenance::Reusable => OriginalProvenanceWire::Reusable,
                    RecordedOriginalProvenance::Published(birth) => {
                        let native_facts =
                            store.materialize_publication_native(&birth.native_facts)?;
                        let base = store.selection_base.clone();
                        let selection = store
                            .materialize_selection(base.as_ref(), birth.selection.snapshot())?;
                        OriginalProvenanceWire::Published {
                            source_revision: birth.source_revision.clone(),
                            original_input_identity: birth.original_input_identity.clone(),
                            selection: selection.root,
                            selection_sha256: birth.selection_sha256,
                            native_facts,
                        }
                    }
                };
                CompilerRowWire::Original {
                    interface: *interface,
                    original: *original,
                    provenance,
                    native_choices: native_choices.clone(),
                }
            }
        };
        store.materialize_value(&wire)
    }
    fn decode<BS: Blockstore>(
        store: &SnapshotHydrator<'_, BS>,
        cid: Cid,
    ) -> Result<RecordedCompilerRow, SnapshotError> {
        Ok(match read_value::<CompilerRowWire, _>(store, &cid)? {
            CompilerRowWire::InterfaceOnly { interface } => {
                RecordedCompilerRow::InterfaceOnly { interface }
            }
            CompilerRowWire::Original {
                interface,
                original,
                provenance,
                native_choices,
            } => {
                if let RecordedNativeChoices::Issued { groups } = &native_choices {
                    if groups.iter().any(|(ordinal, group)| {
                        let group = group.binding();
                        *ordinal != group.original_ordinal || group.binding.artifact() != original
                    }) {
                        return Err(malformed(
                            "native choice differs from its recorded original row",
                        ));
                    }
                }
                let provenance = match provenance {
                    OriginalProvenanceWire::Reusable => RecordedOriginalProvenance::Reusable,
                    OriginalProvenanceWire::Published {
                        source_revision,
                        original_input_identity,
                        selection,
                        selection_sha256,
                        native_facts,
                    } => RecordedOriginalProvenance::Published(RecordedPublicationBirth {
                        source_revision,
                        original_input_identity,
                        selection: crate::artifact_inventory::ExactArtifactSelection::from_snapshot(
                            store.selection(&selection)?.snapshot,
                        ),
                        selection_sha256,
                        native_facts: hydrate_publication_native(store, &native_facts)?,
                    }),
                };
                RecordedCompilerRow::Original {
                    interface,
                    original,
                    provenance,
                    native_choices,
                }
            }
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicationNativeDescriptor {
    version: u32,
    roles: SnapshotMapRoot,
    offers: SnapshotMapRoot,
    native_availability: SnapshotMapRoot,
}
struct NativeFactReceipt {
    root: Cid,
    roles: MaterializedMap<ExactModuleIdentity, RecordedCompilerRow, CompilerRowCodec>,
    offers: MaterializedMap<[u8; 32], NativeOfferSnapshotFacts, NativeOfferCodec>,
    native_availability:
        MaterializedMap<ArtifactId, NativeAvailabilitySnapshotFacts, NativeAvailabilityCodec>,
    frontier: ReachableBlocks,
}
impl<BS: Blockstore> Materializer<'_, BS> {
    /// The actual previous context supplies the destination-store baseline.
    /// An issued frontier supplies bytes, not proof that another store has them.
    /// Contexts reference map roots directly; provenance also needs its descriptor.
    fn materialize_native_map_blocks(
        &mut self,
        facts: &PublicationNativeFacts,
    ) -> Result<(), SnapshotError> {
        let previous = self
            .publication_native_base
            .as_ref()
            .map(|base| base.map_blocks())
            .unwrap_or_default();
        let next = facts.map_blocks();
        for change in previous.diff(&next) {
            if let DiffItem::Add(cid, block)
            | DiffItem::Update {
                new: (cid, block), ..
            } = change
            {
                crate::host_work::record_host_work(
                    crate::host_work::HostWorkCounter::RecoveryNativeMapBlockOffer,
                    1,
                );
                crate::host_work::record_host_work(
                    crate::host_work::HostWorkCounter::RecoveryNativeMapByteOffer,
                    block.bytes.len() as u64,
                );
                self.stage_reachable(*cid, block)?;
            }
        }
        Ok(())
    }

    fn materialize_publication_native(
        &mut self,
        facts: &Arc<PublicationNativeFacts>,
    ) -> Result<Cid, SnapshotError> {
        let key = Arc::as_ptr(facts) as usize;
        if let Some((_, cid)) = self.publication_native.get(&key) {
            return Ok(*cid);
        }
        self.materialize_native_map_blocks(facts)?;
        // A context references the three map roots directly, so its native-domain
        // descriptor itself need not have been present in the base store.
        let descriptor = facts
            .receipt
            .frontier
            .blocks
            .get(&facts.receipt.root)
            .ok_or(SnapshotError::MissingBlock(facts.receipt.root))?;
        self.stage_reachable(facts.receipt.root, descriptor)?;
        self.publication_native
            .insert(key, (Arc::clone(facts), facts.receipt.root));
        Ok(facts.receipt.root)
    }
}
fn hydrate_publication_native<BS: Blockstore>(
    store: &SnapshotHydrator<'_, BS>,
    cid: &Cid,
) -> Result<Arc<PublicationNativeFacts>, SnapshotError> {
    if let Some(facts) = store.publication_native.borrow().get(cid) {
        return Ok(Arc::clone(facts));
    }
    let descriptor: PublicationNativeDescriptor = read_value(store, cid)?;
    if descriptor.version != PUBLICATION_NATIVE_VERSION {
        return Err(malformed(
            "publication native facts require exact recorded offer references",
        ));
    }
    let roles = hydrate_map_owned::<_, _, CompilerRowCodec, _>(store, &descriptor.roles)?;
    let offers = hydrate_map_owned::<_, _, NativeOfferCodec, _>(store, &descriptor.offers)?;
    let native_availability = hydrate_map_owned::<_, _, NativeAvailabilityCodec, _>(
        store,
        &descriptor.native_availability,
    )?;
    for (key, offer) in &offers.facts {
        if *key != offer.identity().map_err(malformed)? {
            return Err(malformed("publication native offer key differs"));
        }
    }
    for (key, row) in &native_availability.facts {
        if *key != row.original {
            return Err(malformed("publication native row key differs"));
        }
        if row
            .contributions
            .values()
            .any(|c| !offers.facts.contains_key(&c.offer))
        {
            return Err(malformed("publication native row references missing offer"));
        }
    }
    let facts = PublicationNativeFacts::maintain(
        None,
        PublicationNativeMaps {
            roles: roles.facts,
            offers: offers.facts,
            native_availability: native_availability.facts,
        },
    )?;
    if facts.commitment() != *cid {
        return Err(malformed("publication native descriptor is not canonical"));
    }
    store
        .publication_native
        .borrow_mut()
        .insert(*cid, Arc::clone(&facts));
    Ok(facts)
}

const PUBLICATION_NATIVE_VERSION: u32 = 4;
const CONTEXT_ENCODING_VERSION: u32 = 12;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextDescriptor {
    version: u32,
    producer: [u8; 32],
    selection: SelectionRoot,
    roles: SnapshotMapRoot,
    lexical: SnapshotMapRoot,
    source_scope: SnapshotMapRoot,
    offers: SnapshotMapRoot,
    native_availability: SnapshotMapRoot,
    native_components: SnapshotMapRoot,
    native_closures: SnapshotMapRoot,
}
#[derive(Clone, Debug)]
pub struct DecodedContext {
    root: ContextRoot,
    snapshot: ExactContextSnapshot,
    selection: MaterializedSelection,
    roles: MaterializedMap<ExactModuleIdentity, RecordedCompilerRow, CompilerRowCodec>,
    lexical: MaterializedMap<ExactModuleIdentity, ImmutableLexicalFactRef, LexicalFactCodec>,
    source_scope: MaterializedMap<ExactModuleIdentity, ImmutableLexicalFactRef, LexicalFactCodec>,
    offers: MaterializedMap<[u8; 32], NativeOfferSnapshotFacts, NativeOfferCodec>,
    native_availability:
        MaterializedMap<ArtifactId, NativeAvailabilitySnapshotFacts, NativeAvailabilityCodec>,
    native_components:
        MaterializedMap<[u8; 32], ImmutableNativeComponentRecordRef, NativeComponentRecordCodec>,
    native_closures: MaterializedMap<
        [u8; 32],
        ImmutableNativeAcquiredClosureRecordRef,
        NativeAcquiredClosureRecordCodec,
    >,
}
impl DecodedContext {
    pub fn root(&self) -> &ContextRoot {
        &self.root
    }
    pub fn snapshot(&self) -> &ExactContextSnapshot {
        &self.snapshot
    }
    pub(crate) fn recorded_rows(&self) -> &OrdMap<ExactModuleIdentity, RecordedCompilerRow> {
        self.snapshot.recorded_rows()
    }
}
impl<BS: Blockstore> Materializer<'_, BS> {
    pub fn materialize_context(
        &mut self,
        base: Option<&DecodedContext>,
        next: &ExactContextSnapshot,
    ) -> Result<DecodedContext, SnapshotError> {
        self.publication_native_base =
            base.map(|base| Arc::clone(&base.snapshot.native_fact_owner));
        self.selection_base = base.map(|base| base.selection.clone());
        self.native_availability_base = base.map(|base| base.native_availability.clone());
        let selection =
            self.materialize_selection(base.map(|base| &base.selection), &next.selection)?;
        self.materialize_native_map_blocks(&next.native_fact_owner)?;
        crate::host_work::record_host_work(
            crate::host_work::HostWorkCounter::RecoveryNativeMapReceiptAdoption,
            3,
        );
        let roles = next.native_fact_owner.receipt.roles.clone();
        let offers = next.native_fact_owner.receipt.offers.clone();
        let native_availability = next.native_fact_owner.receipt.native_availability.clone();
        let lexical = self.materialize_map_with::<_, _, LexicalFactCodec>(
            base.map(|base| &base.lexical),
            &next.lexical.facts,
        )?;
        let source_scope = self.materialize_map_with::<_, _, LexicalFactCodec>(
            base.map(|base| &base.source_scope),
            &next.source_scope.facts,
        )?;
        let native_components = self.materialize_map_with::<_, _, NativeComponentRecordCodec>(
            base.map(|base| &base.native_components),
            &next.native_components,
        )?;
        let native_closures = self.materialize_map_with::<_, _, NativeAcquiredClosureRecordCodec>(
            base.map(|base| &base.native_closures),
            &next.native_closures,
        )?;
        let descriptor = ContextDescriptor {
            version: CONTEXT_ENCODING_VERSION,
            producer: next.producer,
            selection: selection.root.clone(),
            roles: roles.root.clone(),
            lexical: lexical.root.clone(),
            source_scope: source_scope.root.clone(),
            offers: offers.root.clone(),
            native_availability: native_availability.root.clone(),
            native_components: native_components.root.clone(),
            native_closures: native_closures.root.clone(),
        };
        let root = if base.is_some_and(|base| {
            base.snapshot.producer == next.producer
                && base.selection.root == selection.root
                && base.roles.root == roles.root
                && base.lexical.root == lexical.root
                && base.source_scope.root == source_scope.root
                && base.offers.root == offers.root
                && base.native_availability.root == native_availability.root
                && base.native_components.root == native_components.root
                && base.native_closures.root == native_closures.root
        }) {
            base.expect("equal context implies base").root.clone()
        } else {
            ContextRoot(self.materialize_value(&descriptor)?)
        };
        Ok(DecodedContext {
            root,
            snapshot: next.clone(),
            selection,
            roles,
            lexical,
            source_scope,
            offers,
            native_availability,
            native_components,
            native_closures,
        })
    }
}
pub fn hydrate_context<BS: Blockstore>(
    store: &BS,
    root: &ContextRoot,
) -> Result<DecodedContext, SnapshotError> {
    let hydrator = SnapshotHydrator::new(store);
    hydrate_context_with(&hydrator, root)
}

/// Hydrate one demanded context set with a shared operation-local record owner.
/// Distinct roots with overlapping contents retain the same decoded records.
pub fn hydrate_contexts<BS: Blockstore>(
    store: &BS,
    roots: &[ContextRoot],
) -> Result<Vec<DecodedContext>, SnapshotError> {
    let hydrator = SnapshotHydrator::new(store);
    roots
        .iter()
        .map(|root| hydrate_context_with(&hydrator, root))
        .collect()
}

fn hydrate_context_with<BS: Blockstore>(
    store: &SnapshotHydrator<'_, BS>,
    root: &ContextRoot,
) -> Result<DecodedContext, SnapshotError> {
    let bytes = read_checked_bytes(store, root.cid())?;
    // Refuse an old schema before decoding its layout or following any links.
    #[derive(Deserialize)]
    struct ContextVersion {
        version: u32,
    }
    let version: ContextVersion = fvm_ipld_encoding::from_slice(&bytes).map_err(malformed)?;
    if version.version != CONTEXT_ENCODING_VERSION {
        return Err(SnapshotError::UnsupportedContextVersion {
            found: version.version,
            expected: CONTEXT_ENCODING_VERSION,
        });
    }
    let descriptor: ContextDescriptor = fvm_ipld_encoding::from_slice(&bytes).map_err(malformed)?;
    let selection = store.selection(&descriptor.selection)?;
    let roles = hydrate_map_owned::<_, _, CompilerRowCodec, _>(store, &descriptor.roles)?;
    let lexical: MaterializedMap<ExactModuleIdentity, ImmutableLexicalFactRef, LexicalFactCodec> =
        hydrate_map_owned::<_, _, LexicalFactCodec, _>(store, &descriptor.lexical)?;
    if lexical
        .facts
        .iter()
        .any(|(owner, fact)| owner != &fact.node.owner)
    {
        return Err(malformed("lexical key differs from fact owner"));
    }
    let source_scope: MaterializedMap<
        ExactModuleIdentity,
        ImmutableLexicalFactRef,
        LexicalFactCodec,
    > = hydrate_map_owned::<_, _, LexicalFactCodec, _>(store, &descriptor.source_scope)?;
    if source_scope
        .facts
        .iter()
        .any(|(owner, fact)| owner != &fact.node.owner)
    {
        return Err(malformed("source scope key differs from fact owner"));
    }
    let offers = hydrate_map_owned::<_, _, NativeOfferCodec, _>(store, &descriptor.offers)?;
    for (identity, fact) in offers.facts.iter() {
        if *identity != fact.identity().map_err(malformed)? {
            return Err(malformed("native offer key differs from fact identity"));
        }
    }
    let native_availability = hydrate_map_owned::<_, _, NativeAvailabilityCodec, _>(
        store,
        &descriptor.native_availability,
    )?;
    for (original, row) in &native_availability.facts {
        if *original != row.original {
            return Err(malformed("native availability key differs from original"));
        }
        for contribution in row.contributions.values() {
            if !offers.facts.contains_key(&contribution.offer) {
                return Err(malformed("native availability references a missing offer"));
            }
        }
    }
    let native_components = hydrate_map_owned::<_, _, NativeComponentRecordCodec, _>(
        store,
        &descriptor.native_components,
    )?;
    let native_closures = hydrate_map_owned::<_, _, NativeAcquiredClosureRecordCodec, _>(
        store,
        &descriptor.native_closures,
    )?;
    let native_fact_owner = PublicationNativeFacts::maintain(
        None,
        PublicationNativeMaps {
            roles: roles.facts.clone(),
            offers: offers.facts.clone(),
            native_availability: native_availability.facts.clone(),
        },
    )?;
    if native_fact_owner.receipt.roles.root != roles.root
        || native_fact_owner.receipt.offers.root != offers.root
        || native_fact_owner.receipt.native_availability.root != native_availability.root
    {
        return Err(malformed("context native map roots are not canonical"));
    }
    let snapshot = ExactContextSnapshot {
        native_fact_owner,
        producer: descriptor.producer,
        selection: selection.snapshot.clone(),
        native_components: native_components.facts.clone(),
        native_closures: native_closures.facts.clone(),
        lexical: ExactLexicalSnapshot {
            facts: lexical.facts.clone(),
            rows: Arc::new(OnceLock::new()),
        },
        source_scope: ExactLexicalSnapshot {
            facts: source_scope.facts.clone(),
            rows: Arc::new(OnceLock::new()),
        },
    };
    Ok(DecodedContext {
        root: root.clone(),
        snapshot,
        selection,
        roles,
        lexical,
        source_scope,
        offers,
        native_availability,
        native_components,
        native_closures,
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn assert_linked_snapshot_recovery(
    support: &crate::artifact_inventory::CompilerSourceSupport,
    targets: &[Arc<crate::linked_native::LinkedNativeTarget>],
) {
    native_components::tests::assert_linked_snapshot_recovery(support, targets);
}

#[cfg(test)]
mod projection_tests {
    use super::*;
    use std::collections::BTreeMap;
    use tidepool_repr::execution_schema::{InventoryDecodeLimits, InventoryOperation};

    #[test]
    fn staged_frontier_borrows_bytes_and_streams_ordered_links() {
        let empty = ReachableBlocks::default();
        let mut writer = Materializer::new(&empty);
        let a = writer.materialize_value(&1u64).unwrap();
        let b = writer.materialize_value(&2u64).unwrap();
        // An opaque HAMT key containing a complete encoded link is not an edge.
        let opaque = BytesKey(fvm_ipld_encoding::to_vec(&b).unwrap());
        let root = writer
            .materialize_value(&(
                opaque,
                BTreeMap::from([("row", [a, b, a])]),
                None::<bool>,
                -2i64,
            ))
            .unwrap();
        let bytes = Arc::clone(&writer.pending.borrow()[&root]);
        let mut expected = Vec::new();
        snapshot_links(
            &ciborium::de::from_reader(&bytes[..]).unwrap(),
            &mut expected,
        )
        .unwrap();
        assert_eq!(expected, [a, b, a]);
        assert_eq!(
            fvm_ipld_encoding::from_slice::<SnapshotLinks>(&bytes)
                .unwrap()
                .0,
            expected
        );
        let packet = writer.finish().unwrap();
        let frontier = empty.replace_roots(&packet, vec![root]).unwrap();
        assert!(Arc::ptr_eq(&frontier.blocks[&root].bytes, &bytes));
        assert_eq!(frontier.blocks[&a].incoming, 2);
        assert_eq!(frontier.blocks[&b].incoming, 1);
        assert!(frontier
            .replace_roots(&StagedBlocks::default(), vec![])
            .unwrap()
            .blocks
            .is_empty());
    }

    #[test]
    fn scope_encoding_observation_never_initializes_and_preserves_shared_bytes() {
        // Representation facts only, with no inventory/admission authority.
        let proof = ImmutableScopeProofRef::from_issued(Arc::new(ScopeProofV3 {
            kind: Default::default(),
            selection: ArtifactSelectionId([0; 32]),
            nodes: vec![],
            dependencies: vec![],
        }));
        assert!(proof.observed_encoded_bytes().is_none());
        let (_, issued) = proof.encoded().unwrap();
        let shared = proof.clone();
        assert!(Arc::ptr_eq(
            issued,
            shared.observed_encoded_bytes().unwrap()
        ));
        assert!(Arc::ptr_eq(issued, proof.observed_encoded_bytes().unwrap()));
    }

    thread_local! { static CODEC_WORK: Cell<(u64,u64)> = const { Cell::new((0,0)) }; }
    struct ObservedScopeCodec;
    impl SnapshotValueCodec<u64, ImmutableScopeProofRef> for ObservedScopeCodec {
        type Wire = Cid;
        fn encode<BS: Blockstore>(
            store: &mut Materializer<'_, BS>,
            value: &ImmutableScopeProofRef,
        ) -> Result<Cid, SnapshotError> {
            CODEC_WORK.with(|work| {
                let (e, d) = work.get();
                work.set((e + 1, d));
            });
            ScopeProofCodec::encode(store, value)
        }
        fn decode<BS: Blockstore>(
            store: &SnapshotHydrator<'_, BS>,
            value: Cid,
        ) -> Result<ImmutableScopeProofRef, SnapshotError> {
            CODEC_WORK.with(|work| {
                let (e, d) = work.get();
                work.set((e, d + 1));
            });
            ScopeProofCodec::decode(store, value)
        }
    }

    #[test]
    fn projection_reuses_only_demanded_scope_values_without_codec_work() {
        // Serializer facts only: these packets issue no inventory/native authority.
        for unrelated in [0u64, 32, 128] {
            let facts = (0..=unrelated)
                .map(|key| {
                    let mut id = [0; 32];
                    id[..8].copy_from_slice(&key.to_le_bytes());
                    let selection = ArtifactSelectionId(id);
                    let proof = ImmutableScopeProofRef::from_issued(Arc::new(ScopeProofV3 {
                        kind: Default::default(),
                        selection,
                        nodes: (0..128)
                            .map(|n| {
                                ArtifactBindingNode::Artifact(ArtifactBinding {
                                    artifact: ArtifactId([n; 32]),
                                    selection,
                                })
                            })
                            .collect(),
                        dependencies: vec![],
                    }));
                    (key, proof)
                })
                .collect::<OrdMap<_, _>>();
            let empty = ReachableBlocks::default();
            let mut cold = Materializer::new(&empty);
            let base = cold
                .materialize_map_with::<_, _, ObservedScopeCodec>(None, &facts)
                .unwrap();
            assert!(CODEC_WORK.with(|work| work.replace((0, 0))).0 > 0);
            let staged = cold.finish().unwrap();
            let frontier = empty
                .replace_roots(&staged, vec![*base.root.cid()])
                .unwrap();
            let next = [(0u64, facts[&0].clone())]
                .into_iter()
                .collect::<OrdMap<u64, _>>();
            let keys = std::collections::BTreeSet::from([0u64]);
            let operation = InventoryOperation::new(Default::default());
            let mut writer = Materializer::new(&frontier);
            let (projected, work) = writer.project_map_with(&base, &keys, &operation).unwrap();
            assert_eq!((work.key_lookups, work.reused_values), (1, 1));
            assert_eq!(CODEC_WORK.with(Cell::get), (0, 0));
            let staged = writer.finish().unwrap();
            assert_eq!(staged.metrics().changed_entries, 0);
            let (selected, fw) = frontier
                .project_roots(&staged, vec![*projected.cid()], &operation)
                .unwrap();
            assert!(fw.reused_blocks > 0 && fw.reused_bytes > 4096);
            let proof_cid = *facts[&0].encoded().unwrap().0;
            assert!(Arc::ptr_eq(
                &selected.blocks[&proof_cid].bytes,
                &frontier.blocks[&proof_cid].bytes
            ));
            let mut oracle = Materializer::new(&empty);
            let canonical = oracle
                .materialize_map_with::<_, _, ObservedScopeCodec>(None, &next)
                .unwrap();
            assert_eq!(&projected, canonical.root());
            assert!(CODEC_WORK.with(|work| work.replace((0, 0))).0 > 0);
            let exhausted = InventoryOperation::new(InventoryDecodeLimits {
                max_work: 0,
                ..Default::default()
            });
            let mut refused = Materializer::new(&frontier);
            assert!(matches!(
                refused.project_map_with(&base, &keys, &exhausted),
                Err(SnapshotProjectionError::Operation(_))
            ));
            let missing = std::collections::BTreeSet::from([unrelated + 1]);
            assert!(matches!(
                refused.project_map_with(&base, &missing, &operation),
                Err(SnapshotProjectionError::MissingFact)
            ));
            assert_eq!(CODEC_WORK.with(Cell::get), (0, 0));
            drop(frontier);
            drop(staged);
            drop(base);
            drop(facts);
            assert!(selected.get(&proof_cid).unwrap().is_some());
        }
    }

    fn block_fixture() -> (ReachableBlocks, Vec<Cid>, BTreeMap<Cid, Vec<Cid>>) {
        let empty = ReachableBlocks::default();
        let mut writer = Materializer::new(&empty);
        let leaf = writer.materialize_value(&("leaf", 0u64)).unwrap();
        let a = writer.materialize_value(&("a", vec![leaf, leaf])).unwrap();
        let b = writer.materialize_value(&("b", vec![leaf])).unwrap();
        let top = writer.materialize_value(&("top", vec![a, b])).unwrap();
        let other = writer.materialize_value(&("other", 1u64)).unwrap();
        let staged = writer.finish().unwrap();
        let frontier = empty.replace_roots(&staged, vec![top, other]).unwrap();
        (
            frontier,
            vec![leaf, a, b, top, other],
            BTreeMap::from([
                (leaf, vec![]),
                (a, vec![leaf, leaf]),
                (b, vec![leaf]),
                (top, vec![a, b]),
                (other, vec![]),
            ]),
        )
    }
    fn expected_counts(roots: &[Cid], edges: &BTreeMap<Cid, Vec<Cid>>) -> BTreeMap<Cid, u64> {
        let mut selected = std::collections::BTreeSet::new();
        let mut pending = roots.to_vec();
        while let Some(cid) = pending.pop() {
            if selected.insert(cid) {
                pending.extend(&edges[&cid]);
            }
        }
        selected
            .iter()
            .map(|cid| {
                let count = roots.iter().filter(|root| *root == cid).count()
                    + selected
                        .iter()
                        .map(|parent| edges[parent].iter().filter(|child| *child == cid).count())
                        .sum::<usize>();
                (*cid, count as u64)
            })
            .collect()
    }
    #[test]
    fn projection_frontier_recounts_edges_and_survives_owner_drop() {
        let (base, nodes, edges) = block_fixture();
        let operation = InventoryOperation::new(Default::default());
        let roots = vec![nodes[1], nodes[1], nodes[2]];
        let (next, work) = base
            .project_roots(&StagedBlocks::default(), roots.clone(), &operation)
            .unwrap();
        assert_eq!(
            next.blocks
                .iter()
                .map(|(k, v)| (*k, v.incoming))
                .collect::<BTreeMap<_, _>>(),
            expected_counts(&roots, &edges)
        );
        assert_eq!(
            (
                work.root_references,
                work.edges,
                work.reused_blocks,
                work.new_blocks
            ),
            (3, 3, 3, 0)
        );
        assert!(!next.blocks.contains_key(&nodes[3]) && !next.blocks.contains_key(&nodes[4]));
        let weak = Arc::downgrade(&base.blocks[&nodes[0]].bytes);
        let (fork, _) = base
            .project_roots(&StagedBlocks::default(), vec![nodes[0]], &operation)
            .unwrap();
        assert!(Arc::ptr_eq(
            &base.blocks[&nodes[0]].bytes,
            &next.blocks[&nodes[0]].bytes
        ));
        drop(base);
        drop(fork);
        assert!(weak.upgrade().is_some());
        assert!(next.get(&nodes[0]).unwrap().is_some());
        drop(next);
        assert!(weak.upgrade().is_none());
    }
    #[test]
    fn projection_frontier_refuses_missing_children_without_mutating_base() {
        let (base, nodes, _) = block_fixture();
        let mut broken = base.clone();
        broken.blocks.remove(&nodes[0]);
        let before = broken.blocks.clone();
        let operation = InventoryOperation::new(Default::default());
        assert!(
            matches!(broken.project_roots(&StagedBlocks::default(),vec![nodes[3]],&operation),Err(SnapshotProjectionError::Snapshot(SnapshotError::MissingBlock(cid))) if cid==nodes[0])
        );
        assert!(broken.blocks == before);
        assert!(base.get(&nodes[0]).unwrap().is_some());
        let mut writer = Materializer::new(&base);
        let new = writer.materialize_value(&("new", vec![nodes[0]])).unwrap();
        let staged = writer.finish().unwrap();
        assert!(
            matches!(ReachableBlocks::default().project_roots(&staged,vec![new],&operation),Err(SnapshotProjectionError::Snapshot(SnapshotError::MissingBlock(cid))) if cid==nodes[0])
        );
    }
    #[test]
    fn native_fact_projection_matches_cold_subset_and_refuses_missing_keys() {
        for unrelated in [0u64, 32, 128] {
            let roles = (0..=unrelated)
                .map(|index| {
                    (
                        ExactModuleIdentity {
                            unit: "unit".into(),
                            module: format!("M{index}"),
                        },
                        RecordedCompilerRow::InterfaceOnly {
                            interface: ArtifactId([index as u8; 32]),
                        },
                    )
                })
                .collect::<OrdMap<_, _>>();
            let key = ExactModuleIdentity {
                unit: "unit".into(),
                module: "M0".into(),
            };
            let cold = PublicationNativeFacts::maintain(
                None,
                PublicationNativeMaps {
                    roles: roles.clone(),
                    offers: Default::default(),
                    native_availability: Default::default(),
                },
            )
            .unwrap();
            let maps = PublicationNativeMaps {
                roles: [(key.clone(), roles[&key].clone())].into_iter().collect(),
                offers: Default::default(),
                native_availability: Default::default(),
            };
            let operation = InventoryOperation::new(Default::default());
            let keys = PublicationNativeMapKeys {
                roles: std::collections::BTreeSet::from([key.clone()]),
                ..Default::default()
            };
            let (projected, work) = cold.project(keys, &operation).unwrap();
            assert_eq!((work.maps.key_lookups, work.maps.reused_values), (1, 1));
            assert_eq!(
                projected.commitment(),
                PublicationNativeFacts::maintain(None, maps.clone())
                    .unwrap()
                    .commitment()
            );
            let missing = PublicationNativeMapKeys {
                roles: std::collections::BTreeSet::from([ExactModuleIdentity {
                    unit: "unit".into(),
                    module: "missing".into(),
                }]),
                ..Default::default()
            };
            assert!(matches!(
                cold.project(missing, &operation),
                Err(SnapshotProjectionError::MissingFact)
            ));
            let root = projected.commitment();
            drop(cold);
            assert!(projected.receipt.frontier.get(&root).unwrap().is_some());
        }
    }
    #[test]
    fn projection_staged_hash_is_bounded_before_integrity_work() {
        let (base, nodes, _) = block_fixture();
        // Intentionally wrong CID distinguishes pre-hash refusal from Integrity.
        let staged = StagedBlocks {
            blocks: vec![(nodes[0], Arc::from(vec![0u8; 65_536]))],
            metrics: Default::default(),
            issued_blocks: Default::default(),
        };
        let work_limited = InventoryOperation::new(InventoryDecodeLimits {
            max_work: 16_384,
            ..Default::default()
        });
        assert!(matches!(
            ReachableBlocks::default().project_roots(&staged, vec![nodes[0]], &work_limited),
            Err(SnapshotProjectionError::Operation(
                tidepool_repr::execution_schema::ParseError::LimitExceeded("work")
            ))
        ));
        let bytes_limited = InventoryOperation::new(InventoryDecodeLimits {
            max_bytes: 256,
            ..Default::default()
        });
        assert!(matches!(
            ReachableBlocks::default().project_roots(&staged, vec![nodes[0]], &bytes_limited),
            Err(SnapshotProjectionError::Operation(
                tidepool_repr::execution_schema::ParseError::ByteLimit { .. }
            ))
        ));
        assert!(base.get(&nodes[0]).unwrap().is_some());
    }

    fn proof_only_native_offer(extra_unselected_node: bool) -> NativeOfferSnapshotFacts {
        let scope = ArtifactSelectionId([1; 32]);
        let binding = ArtifactBinding {
            artifact: ArtifactId([2; 32]),
            selection: scope,
        };
        let node = ArtifactBindingNode::Artifact(binding);
        let mut nodes = vec![node];
        if extra_unselected_node {
            nodes.push(ArtifactBindingNode::Artifact(ArtifactBinding {
                artifact: ArtifactId([3; 32]),
                selection: scope,
            }));
        }
        let proof = ImmutableScopeProofRef::from_issued(Arc::new(ScopeProofV3 {
            kind: Default::default(),
            selection: scope,
            nodes,
            dependencies: vec![],
        }));
        let snapshot = Arc::new(ExactSelectionSnapshot {
            scopes: [(scope, proof)].into_iter().collect(),
            roots: [(node, ())].into_iter().collect(),
            namespace: [(binding.artifact, binding)].into_iter().collect(),
            custody_roots: Default::default(),
        });
        NativeOfferSnapshotFacts {
            original: binding.artifact,
            interface: ArtifactId([4; 32]),
            owner: ExactModuleIdentity {
                unit: "unit".into(),
                module: "Data".into(),
            },
            body: NativeOfferSnapshotBody::Full(
                crate::artifact_inventory::ExactArtifactSelection::from_snapshot(snapshot),
            ),
        }
    }

    #[test]
    fn native_offer_full_proof_change_matches_cold_incremental_encoding() {
        let before = proof_only_native_offer(false);
        let after = proof_only_native_offer(true);
        let (NativeOfferSnapshotBody::Full(left), NativeOfferSnapshotBody::Full(right)) =
            (&before.body, &after.body)
        else {
            unreachable!()
        };
        assert_eq!(left, right, "selected semantics stay equal");
        assert_ne!(before, after, "full durable records change");
        let key = before.identity().unwrap();
        assert_eq!(key, after.identity().unwrap());
        let maps = |fact| PublicationNativeMaps {
            roles: Default::default(),
            offers: [(key, fact)].into_iter().collect(),
            native_availability: Default::default(),
        };
        let base = PublicationNativeFacts::maintain(None, maps(before.clone())).unwrap();
        let incremental =
            PublicationNativeFacts::maintain(Some(&base), maps(after.clone())).unwrap();
        let cold = PublicationNativeFacts::maintain(None, maps(after.clone())).unwrap();
        assert_ne!(incremental.commitment(), base.commitment());
        assert_eq!(incremental.commitment(), cold.commitment());
        assert_eq!(incremental.offers[&key], after);

        let store = fvm_ipld_blockstore::MemoryBlockstore::default();
        let install = |packet: StagedBlocks| {
            for (cid, bytes) in packet.into_blocks() {
                store.put_keyed(&cid, &bytes).unwrap();
            }
        };
        let mut snapshot = ExactContextSnapshot::empty();
        edit_snapshot_native_maps(&mut snapshot, |maps| maps.offers.insert(key, before));
        let mut writer = Materializer::new(&store);
        let base = writer.materialize_context(None, &snapshot).unwrap();
        install(writer.finish().unwrap());
        edit_snapshot_native_maps(&mut snapshot, |maps| maps.offers.insert(key, after));
        let mut writer = Materializer::new(&store);
        let incremental = writer.materialize_context(Some(&base), &snapshot).unwrap();
        install(writer.finish().unwrap());
        let mut writer = Materializer::new(&store);
        let cold = writer.materialize_context(None, &snapshot).unwrap();
        assert_ne!(incremental.root(), base.root());
        assert_eq!(incremental.root(), cold.root());
        let decoded = hydrate_context(&store, incremental.root()).unwrap();
        assert_eq!(decoded.snapshot().offers(), snapshot.offers());
    }

    #[test]
    fn key_projection_keeps_full_proof_bytes_when_observations_are_equal() {
        // Passive decoded DATA may claim the same scope identity with different
        // atomic proof bytes. This is not a pair of authenticated live issuers.
        let a = proof_only_native_offer(false);
        let b: NativeOfferSnapshotFacts =
            serde_json::from_slice(&serde_json::to_vec(&proof_only_native_offer(true)).unwrap())
                .unwrap();
        assert_ne!(a, b, "durable records preserve the unselected proof node");
        let key = a.identity().unwrap();
        assert_eq!(key, b.identity().unwrap());
        let maps = |fact| PublicationNativeMaps {
            roles: Default::default(),
            offers: [(key, fact)].into_iter().collect(),
            native_availability: Default::default(),
        };
        let cold_a = PublicationNativeFacts::maintain(None, maps(a)).unwrap();
        let cold_b = PublicationNativeFacts::maintain(None, maps(b)).unwrap();
        assert_ne!(
            cold_a.commitment(),
            cold_b.commitment(),
            "complete proof encoding preserves the extra atomic node"
        );
        let wire = |facts: &PublicationNativeFacts| {
            lookup_map::<_, Cid, _>(&facts.receipt.frontier, facts.receipt.offers.root(), &key)
                .unwrap()
                .unwrap()
        };
        assert_ne!(wire(&cold_a), wire(&cold_b));
        let mismatched = PublicationNativeTransport {
            root: cold_a.commitment(),
            maps: cold_b.maps.clone(),
        };
        assert!(
            serde_json::from_slice::<PublicationNativeFacts>(
                &serde_json::to_vec(&mismatched).unwrap()
            )
            .is_err(),
            "foreign full facts cannot borrow another owner's encoded root"
        );
        let keys = PublicationNativeMapKeys {
            offers: std::collections::BTreeSet::from([key]),
            ..Default::default()
        };
        let operation = InventoryOperation::new(Default::default());
        let (projected, work) = cold_a.project(keys, &operation).unwrap();
        assert_eq!((work.maps.key_lookups, work.maps.reused_values), (1, 1));
        assert_eq!(wire(&projected), wire(&cold_a));
        let decoded: PublicationNativeFacts =
            serde_json::from_slice(&serde_json::to_vec(projected.as_ref()).unwrap()).unwrap();
        assert_eq!(decoded.commitment(), projected.commitment());
        assert_eq!(wire(&decoded), wire(&cold_a));
    }
}
