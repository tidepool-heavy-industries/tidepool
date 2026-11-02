//! Original content custody is independent of a receiving request's roles.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::CompileError;
use ciborium::value::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum OriginalInputKind {
    Interface,
    Packages,
    Certificate,
    Core,
    Native,
    Census,
    Graph,
}

impl OriginalInputKind {
    pub(crate) fn wire_tag(self) -> &'static str {
        match self {
            Self::Interface => "iface",
            Self::Packages => "packages",
            Self::Certificate => "certificate",
            Self::Core => "core",
            Self::Native => "native",
            Self::Census => "census",
            Self::Graph => "graph",
        }
    }

    pub(crate) fn byte_limit(self) -> u64 {
        match self {
            Self::Packages | Self::Certificate => 4 * 1024 * 1024,
            Self::Graph | Self::Native => 64 * 1024 * 1024,
            _ => 32 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct OriginalInputOrigin {
    pub kind: OriginalInputKind,
    pub path: PathBuf,
    pub sha256: [u8; 32],
    pub bytes: u64,
}

/// Issued from authenticated acquisition paths, never reconstructed from a
/// later inventory or a materialized filename. The payload owner keeps this
/// fact through detached selections; receiving offers select their own aliases.
#[derive(Clone, Debug)]
pub(crate) struct OwnedOriginalInputOrigins(Arc<[OriginalInputOrigin]>);

impl OwnedOriginalInputOrigins {
    pub(crate) fn origins(&self) -> &[OriginalInputOrigin] {
        &self.0
    }
}

/// Receiving aliases come from the retained writer. Protected origins come
/// only from authenticated acquisition; disposable producer scratch is absent.
pub(crate) struct OriginalInputPart {
    pub kind: OriginalInputKind,
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
    pub transport: crate::owned_input_arena::OwnedInputPayload,
}

/// Transport-neutral offsets into bounded request arenas. Allocation keys
/// deduplicate bytes only; image, row and selection identities stay separate.
pub(crate) struct OriginalInputArenaTable {
    offsets: BTreeMap<usize, (u64, u64)>,
    arenas: Vec<PlannedInputArena>,
    extent: u64,
    byte_limit: Option<u64>,
    arena_limit: u64,
}
#[derive(Clone, Debug, Default)]
struct PlannedInputArena {
    payloads: Vec<crate::owned_input_arena::OwnedInputPayload>,
    extent: u64,
}
impl Default for OriginalInputArenaTable {
    fn default() -> Self {
        Self {
            offsets: BTreeMap::new(),
            arenas: Vec::new(),
            extent: 0,
            byte_limit: None,
            arena_limit: tidepool_repr::execution_schema::InventoryDecodeLimits::default().max_bytes
                as u64,
        }
    }
}
#[derive(Clone, Debug)]
pub(crate) struct OriginalInputAcquisition {
    arenas: Vec<PlannedInputArena>,
    arena_limit: u64,
    images: Vec<Value>,
    #[cfg(test)]
    durable: bool,
}
impl OriginalInputArenaTable {
    /// Preserve the caller's aggregate acquisition budget independently of the
    /// per-arena allocation bound. Exact inherited custody may span arenas.
    pub(crate) fn with_byte_limit(limit: u64) -> Self {
        Self {
            byte_limit: Some(limit),
            ..Self::default()
        }
    }
    fn location(
        &mut self,
        payload: &crate::owned_input_arena::OwnedInputPayload,
    ) -> Result<Value, CompileError> {
        let (index, offset) = match self.offsets.get(&payload.allocation()) {
            Some(location) => *location,
            None => {
                let attempted = self
                    .extent
                    .checked_add(payload.len())
                    .ok_or_else(|| super::failure("original input acquisition size overflow"))?;
                if let Some(limit) = self.byte_limit {
                    if attempted > limit {
                        return Err(super::failure(format!("original input acquisition exceeds byte budget: observed {attempted}, limit {limit}")));
                    }
                }
                if payload.len() > self.arena_limit {
                    return Err(super::failure(format!(
                        "original input payload exceeds arena byte budget: observed {}, limit {}",
                        payload.len(),
                        self.arena_limit
                    )));
                }
                if self
                    .arenas
                    .last()
                    .is_none_or(|arena| arena.extent > self.arena_limit - payload.len())
                {
                    self.arenas.push(PlannedInputArena::default());
                }
                let index = (self.arenas.len() - 1) as u64;
                let arena = self.arenas.last_mut().expect("new arena for payload");
                let offset = arena.extent;
                arena.extent += payload.len();
                arena.payloads.push(payload.clone());
                self.extent = attempted;
                self.offsets.insert(payload.allocation(), (index, offset));
                (index, offset)
            }
        };
        Ok(Value::Array(vec![
            Value::Integer(index.into()),
            Value::Integer(offset.into()),
        ]))
    }
    pub(crate) fn acquisition(
        self,
        images: Vec<Value>,
    ) -> Result<OriginalInputAcquisition, CompileError> {
        Ok(OriginalInputAcquisition {
            arenas: self.arenas,
            arena_limit: self.arena_limit,
            images,
            #[cfg(test)]
            durable: false,
        })
    }
}
impl OriginalInputAcquisition {
    #[cfg(test)]
    pub(crate) fn durable_files() -> Self {
        Self {
            arenas: Vec::new(),
            arena_limit: tidepool_repr::execution_schema::InventoryDecodeLimits::default().max_bytes
                as u64,
            images: Vec::new(),
            durable: true,
        }
    }
    pub(crate) fn materialize(
        &self,
        resources: &mut tidepool_extract_cmd::CompilerInputResources,
    ) -> Result<Value, CompileError> {
        #[cfg(test)]
        if self.durable {
            return Ok(Value::Array(vec![super::text("fresh-files")]));
        }
        let mut descriptors = Vec::with_capacity(self.arenas.len());
        for planned in &self.arenas {
            let mut builder =
                crate::owned_input_arena::OwnedInputArenaBuilder::new(self.arena_limit)?;
            let mut first = None;
            for payload in &planned.payloads {
                crate::host_work::checkpoint()?;
                let pending = payload.append_to(&mut builder)?;
                if first.is_none() {
                    first = Some(pending);
                }
            }
            let arena = builder.finish()?;
            crate::host_work::record_host_work(
                crate::host_work::HostWorkCounter::InputArenaMaterialization,
                1,
            );
            crate::host_work::record_host_work(
                crate::host_work::HostWorkCounter::InputArenaPayloadByte,
                planned.extent,
            );
            let first = arena.issue_slice(first.expect("nonempty acquisition arena"))?;
            descriptors.push(Value::Array(vec![
                super::path_value(first.endpoint())?,
                Value::Integer(arena.len().into()),
            ]));
            resources.add_file(first.compiler_file_lease());
        }
        Ok(Value::Array(vec![
            super::text("continue-originals"),
            Value::Array(descriptors),
            Value::Array(self.images.clone()),
        ]))
    }
}

/// A descriptor's immutable semantic fields surround the acquisition slot.
/// Physical paths are emitted only for one compiler request.
#[derive(Clone, Debug)]
pub(crate) struct OriginalInputDescriptor {
    before: Vec<Value>,
    acquisition: OriginalInputAcquisition,
    after: Vec<Value>,
}
pub(crate) struct MaterializedInputDescriptor {
    pub path: PathBuf,
    pub sha256: String,
    pub digest: [u8; 32],
}
impl OriginalInputDescriptor {
    pub(crate) fn new(
        before: Vec<Value>,
        acquisition: OriginalInputAcquisition,
        after: Vec<Value>,
    ) -> Self {
        Self {
            before,
            acquisition,
            after,
        }
    }
    pub(crate) fn materialize(
        &self,
        name: &str,
        resources: &mut tidepool_extract_cmd::CompilerInputResources,
    ) -> Result<MaterializedInputDescriptor, CompileError> {
        let directory = Arc::new(crate::artifacts::compiler_scratch_directory()?);
        let mut fields = self.before.clone();
        fields.push(self.acquisition.materialize(resources)?);
        fields.extend(self.after.iter().cloned());
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(&Value::Array(fields), &mut bytes).map_err(super::failure)?;
        let path = directory.path().join(name);
        std::fs::write(&path, &bytes)?;
        resources.add_directory(directory);
        let digest = <sha2::Sha256 as sha2::Digest>::digest(&bytes).into();
        Ok(MaterializedInputDescriptor {
            path,
            sha256: super::hex(&digest),
            digest,
        })
    }
}

pub(crate) struct EncodedOriginalInputImage {
    value: Value,
    id: [u8; 32],
}
impl EncodedOriginalInputImage {
    pub(crate) fn image_id(&self) -> [u8; 32] {
        self.id
    }
    pub(crate) fn into_value(self) -> Value {
        self.value
    }
}

pub(crate) fn entry_payloads_owned(
    entry: &crate::artifact_inventory::ArtifactEntry,
) -> Result<
    Vec<(
        OriginalInputKind,
        crate::owned_input_arena::OwnedInputPayload,
    )>,
    CompileError,
> {
    use crate::artifact_inventory::ArtifactPayload;
    let mut parts = match &entry.payload {
        ArtifactPayload::PackageCode(_) => return Ok(Vec::new()),
        ArtifactPayload::Original(product) => product
            .module_interface()
            .compiler_type_transport(u64::MAX)?,
        ArtifactPayload::Canonical(interface) => interface.compiler_type_transport(u64::MAX)?,
        ArtifactPayload::Interface(interface, _) => interface.compiler_type_transport(u64::MAX)?,
    };
    if let ArtifactPayload::Original(product) = &entry.payload {
        let anchors = product.original_byte_anchors();
        for (kind, bytes) in [
            (OriginalInputKind::Native, anchors[1]),
            (OriginalInputKind::Census, anchors[3]),
        ] {
            let seal = match kind {
                OriginalInputKind::Native => product.owner().product_sha256,
                _ => <sha2::Sha256 as sha2::Digest>::digest(bytes.as_ref()).into(),
            };
            parts.push((
                kind,
                crate::owned_input_arena::OwnedInputPayload::from_verified_bytes(
                    Arc::clone(bytes),
                    seal,
                )?,
            ));
        }
    }
    Ok(parts)
}

pub(crate) fn entry_payloads(
    entry: &crate::artifact_inventory::ArtifactEntry,
) -> Vec<(OriginalInputKind, &[u8])> {
    use crate::artifact_inventory::ArtifactPayload;
    let (interface, packages, canonical) = match &entry.payload {
        ArtifactPayload::PackageCode(_) => return Vec::new(),
        ArtifactPayload::Original(product) => (
            product.interface_bytes(),
            product.package_imports_bytes(),
            Some(product.module_interface()),
        ),
        ArtifactPayload::Canonical(interface) => (
            interface.interface_bytes(),
            interface.package_imports_bytes(),
            Some(interface),
        ),
        ArtifactPayload::Interface(interface, _) => (
            interface.interface_bytes(),
            interface.package_imports_bytes(),
            None,
        ),
    };
    let mut parts = vec![
        (OriginalInputKind::Interface, interface),
        (OriginalInputKind::Packages, packages),
    ];
    if let Some(canonical) = canonical {
        parts.push((
            OriginalInputKind::Certificate,
            canonical.certificate_bytes(),
        ));
        if let Some(core) = canonical.core_bytes() {
            parts.push((OriginalInputKind::Core, core));
        }
    }
    if let ArtifactPayload::Original(product) = &entry.payload {
        parts.push((OriginalInputKind::Native, product.product_bytes()));
        parts.push((OriginalInputKind::Census, product.certification_bytes()));
    }
    parts
}

pub(crate) fn encode_image(
    producer: &str,
    unit: &str,
    module: &str,
    mut parts: Vec<OriginalInputPart>,
    origins: Option<&OwnedOriginalInputOrigins>,
    arenas: &mut OriginalInputArenaTable,
) -> Result<EncodedOriginalInputImage, CompileError> {
    use super::{failure, hex, path_value, text};
    parts.sort_by(|a, b| (a.kind, &a.sha256).cmp(&(b.kind, &b.sha256)));
    if parts.is_empty()
        || parts
            .windows(2)
            .any(|pair| (pair[0].kind, &pair[0].sha256) == (pair[1].kind, &pair[1].sha256))
    {
        return Err(failure("ambiguous original input image parts"));
    }
    for part in &parts {
        if !part.path.is_absolute()
            || part.bytes == 0
            || part.bytes > part.kind.byte_limit()
            || part.bytes != part.transport.len()
            || part.sha256 != hex(&part.transport.sha256())
        {
            return Err(failure("invalid original input image part"));
        }
    }
    let identity = Value::Array(vec![
        text("TPORIGINALINPUT1"),
        text(producer),
        text(unit),
        text(module),
        Value::Array(
            parts
                .iter()
                .map(|part| {
                    Value::Array(vec![
                        text(part.kind.wire_tag()),
                        text(&part.sha256),
                        Value::Integer(part.bytes.into()),
                    ])
                })
                .collect(),
        ),
    ]);
    let mut encoded = Vec::new();
    ciborium::ser::into_writer(&identity, &mut encoded).map_err(failure)?;
    let id: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(&encoded).into();
    Ok(EncodedOriginalInputImage {
        id,
        value: Value::Array(vec![
            text(producer),
            text(unit),
            text(module),
            text(hex(&id)),
            Value::Array(
                parts
                    .into_iter()
                    .map(|part| {
                        let protected = origins
                            .into_iter()
                            .flat_map(OwnedOriginalInputOrigins::origins)
                            .filter(|origin| {
                                origin.kind == part.kind
                                    && hex(&origin.sha256) == part.sha256
                                    && origin.bytes == part.bytes
                            })
                            .map(|origin| path_value(&origin.path))
                            .collect::<Result<Vec<_>, _>>()?;
                        Ok(Value::Array(vec![
                            text(part.kind.wire_tag()),
                            path_value(&part.path)?,
                            text(part.sha256),
                            Value::Integer(part.bytes.into()),
                            Value::Array(protected),
                            arenas.location(&part.transport)?,
                        ]))
                    })
                    .collect::<Result<Vec<_>, CompileError>>()?,
            ),
        ]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn request_arenas_partition_without_restricting_inherited_aggregate() {
        use crate::owned_input_arena::OwnedInputPayload;
        let payload = |bytes: &[u8]| OwnedInputPayload::from_bytes(Arc::from(bytes)).unwrap();
        let a = payload(b"first");
        let b = payload(b"second");
        let mut table = OriginalInputArenaTable {
            arena_limit: 8,
            ..Default::default()
        };
        assert_eq!(
            table.location(&a).unwrap(),
            Value::Array(vec![0u64.into(), 0u64.into()])
        );
        assert_eq!(
            table.location(&b).unwrap(),
            Value::Array(vec![1u64.into(), 0u64.into()])
        );
        assert_eq!(
            table.location(&a).unwrap(),
            Value::Array(vec![0u64.into(), 0u64.into()])
        );
        let acquisition = table.acquisition(vec![]).unwrap();
        let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
        let value = acquisition.materialize(&mut resources).unwrap();
        let arenas = value.as_array().unwrap()[1].as_array().unwrap();
        assert_eq!(arenas.len(), 2);
        assert_eq!(resources.file_count(), 2);
        let endpoints = arenas
            .iter()
            .map(|arena| PathBuf::from(arena.as_array().unwrap()[0].as_text().unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(std::fs::read(&endpoints[0]).unwrap(), a.bytes());
        assert_eq!(std::fs::read(&endpoints[1]).unwrap(), b.bytes());
        drop(resources);
        assert!(endpoints.iter().all(|endpoint| !endpoint.exists()));
        let mut limited = OriginalInputArenaTable {
            arena_limit: 8,
            ..OriginalInputArenaTable::with_byte_limit(10)
        };
        limited.location(&a).unwrap();
        let error = limited.location(&b).unwrap_err().to_string();
        assert!(error.contains("observed 11, limit 10"));
        assert_eq!(
            limited.extent, 5,
            "refused bytes never enter the request plan"
        );
        assert_eq!(limited.arenas.len(), 1);
        // Allocation sharing alone permits byte reuse; it never combines the
        // separate original image rows or their exact authority.
        limited.location(&a).unwrap();
        assert_eq!(limited.extent, 5);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn immutable_inputs_pack_once_per_request_and_release_with_resources() {
        use crate::owned_input_arena::OwnedInputPayload;
        fn owned_fds() -> usize {
            std::fs::read_dir("/proc/self/fd")
                .unwrap()
                .filter_map(Result::ok)
                .filter_map(|entry| std::fs::read_link(entry.path()).ok())
                .filter(|path| {
                    path.to_string_lossy()
                        .contains("memfd:tidepool-owned-compiler-inputs")
                })
                .count()
        }
        let baseline = owned_fds();
        let bytes: Arc<[u8]> = Arc::from(b"interface".as_slice());
        let payload = OwnedInputPayload::from_bytes(bytes.clone()).unwrap();
        let mut table = OriginalInputArenaTable::default();
        let make = |path: &str| OriginalInputPart {
            kind: OriginalInputKind::Interface,
            path: path.into(),
            sha256: super::super::hex(payload.sha256()),
            bytes: payload.len(),
            transport: payload.clone(),
        };
        let first = encode_image(
            &"01".repeat(32),
            "unit",
            "First",
            vec![make("/first.hi")],
            None,
            &mut table,
        )
        .unwrap();
        let second = encode_image(
            &"01".repeat(32),
            "unit",
            "Second",
            vec![make("/second.hi")],
            None,
            &mut table,
        )
        .unwrap();
        let ids = [first.image_id(), second.image_id()];
        assert_ne!(ids[0], ids[1], "byte sharing does not merge image owners");
        let plan = table
            .acquisition(vec![first.into_value(), second.into_value()])
            .unwrap();
        let retained = (0..1024).map(|_| plan.clone()).collect::<Vec<_>>();
        assert_eq!(owned_fds(), baseline, "retained facts have no descriptor");
        for plan in &retained {
            let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
            let value = plan.materialize(&mut resources).unwrap();
            assert_eq!(resources.file_count(), 1);
            assert_eq!(owned_fds(), baseline + 1);
            let fields = value.as_array().unwrap();
            let arena = fields[1].as_array().unwrap()[0].as_array().unwrap();
            let endpoint = arena[0].as_text().unwrap();
            assert_eq!(std::fs::read(endpoint).unwrap(), bytes.as_ref());
            assert_eq!(
                fields[2].as_array().unwrap()[0].as_array().unwrap()[3],
                super::super::text(super::super::hex(&ids[0]))
            );
            drop(resources);
            assert_eq!(
                owned_fds(),
                baseline,
                "request lease does not survive in the retained plan"
            );
        }
        assert_eq!(payload.bytes(), b"interface");
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]
        #[test]
        fn image_identity_tracks_content_and_owner_independently_of_receiving_paths(
            bytes in proptest::collection::vec(any::<u8>(),1..128),
            module in "[A-Z][A-Za-z]{0,12}",
            alias in "[a-z]{1,12}",
        ) {
            let seal = super::super::sha256(&bytes);
            let producer = "07".repeat(32);
            let transport = crate::owned_input_arena::OwnedInputPayload::from_bytes(bytes.clone().into()).unwrap();
            let mut arenas = OriginalInputArenaTable::default();
            let part = |path: &str| OriginalInputPart {kind:OriginalInputKind::Interface,
                path:PathBuf::from(path),sha256:seal.clone(),bytes:bytes.len() as u64,transport:transport.clone()};
            let image = encode_image(&producer,"home",&module,vec![part("/original.hi")],None,&mut arenas).unwrap();
            let relocated = encode_image(&producer,"home",&module,vec![part(&format!("/receiving-{alias}.hi"))],None,&mut arenas).unwrap();
            let identity = |image: &EncodedOriginalInputImage| image.image_id();
            prop_assert_eq!(identity(&image),identity(&relocated));
            prop_assert_ne!(&image.value.as_array().unwrap()[4],&relocated.value.as_array().unwrap()[4]);
            let other_owner = encode_image(&producer,"other-home",&module,vec![part("/original.hi")],None,&mut arenas).unwrap();
            prop_assert_ne!(identity(&image),identity(&other_owner));
            let other_producer = encode_image(&"08".repeat(32),"home",&module,vec![part("/original.hi")],None,&mut arenas).unwrap();
            prop_assert_ne!(identity(&image),identity(&other_producer));
            let mut changed = part("/original.hi");
            changed.bytes += 1;
            prop_assert!(encode_image(&producer,"home",&module,vec![changed],None,&mut arenas).is_err());
            let mut changed = part("/original.hi");
            changed.sha256 = "ff".repeat(32);
            prop_assert!(encode_image(&producer,"home",&module,vec![changed],None,&mut arenas).is_err());
            let mut changed = part("/original.hi");
            changed.kind = OriginalInputKind::Core;
            let other_kind = encode_image(&producer,"home",&module,vec![changed],None,&mut arenas).unwrap();
            prop_assert_ne!(identity(&image),identity(&other_kind));
        }
    }
}
