//! Original content custody is independent of a receiving request's roles.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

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

/// Physical transport for one immutable TYPE issuer. The memo does not keep
/// files alive; receiving Worlds and in-flight transactions own their leases.
#[derive(Debug, Default)]
pub(crate) struct TypeInputTransportMemo {
    slices: Mutex<
        Vec<(
            OriginalInputKind,
            crate::owned_input_arena::WeakOwnedInputSlice,
        )>,
    >,
}

impl TypeInputTransportMemo {
    pub(crate) fn acquire(
        &self,
        parts: &[(OriginalInputKind, &[u8])],
        max_bytes: u64,
    ) -> Result<
        Vec<(OriginalInputKind, crate::owned_input_arena::OwnedInputSlice)>,
        crate::owned_input_arena::ArenaError,
    > {
        use crate::owned_input_arena::{ArenaError, OwnedInputArenaBuilder};
        if max_bytes > i64::MAX as u64 {
            return Err(ArenaError::InvalidLimit);
        }
        let length = parts.iter().try_fold(0u64, |total, (_, bytes)| {
            total
                .checked_add(bytes.len() as u64)
                .ok_or(ArenaError::RangeOverflow)
        })?;
        if length > max_bytes {
            return Err(ArenaError::RangeOutsideArena);
        }
        // Hold through construction so concurrent cold captures share one
        // generation. Failed construction leaves the memo retryable.
        // An unwind can only leave the previous sealed memo or no memo: the
        // replacement is published after construction completes in full.
        let mut memo = self
            .slices
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !memo.is_empty() {
            if let Some(slices) = memo
                .iter()
                .map(|(kind, slice)| slice.upgrade().map(|slice| (*kind, slice)))
                .collect::<Option<Vec<_>>>()
            {
                return Ok(slices);
            }
        }
        let mut builder = OwnedInputArenaBuilder::new(max_bytes)?;
        let pending = parts
            .iter()
            .map(|(kind, bytes)| builder.append(bytes).map(|slice| (*kind, slice)))
            .collect::<Result<Vec<_>, _>>()?;
        let arena = builder.finish()?;
        let slices = pending
            .into_iter()
            .map(|(kind, pending)| arena.issue_slice(pending).map(|slice| (kind, slice)))
            .collect::<Result<Vec<_>, _>>()?;
        *memo = slices
            .iter()
            .map(|(kind, slice)| (*kind, slice.downgrade()))
            .collect();
        Ok(slices)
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
    pub transport: crate::owned_input_arena::OwnedInputSlice,
}

#[derive(Default)]
pub(crate) struct OriginalInputArenaTable(BTreeMap<PathBuf, (usize, u64)>);

impl OriginalInputArenaTable {
    fn location(
        &mut self,
        slice: &crate::owned_input_arena::OwnedInputSlice,
    ) -> Result<Value, CompileError> {
        let next = self.0.len();
        if next >= 4096 && !self.0.contains_key(slice.endpoint()) {
            return Err(super::failure("original input arena table exceeds bound"));
        }
        let (index, extent) = self
            .0
            .entry(slice.endpoint().to_owned())
            .or_insert((next, slice.arena_len()));
        if *extent != slice.arena_len() {
            return Err(super::failure("conflicting original input arena extent"));
        }
        Ok(Value::Array(vec![
            Value::Integer((*index as u64).into()),
            Value::Integer(slice.offset().into()),
        ]))
    }

    pub(crate) fn acquisition(self, images: Vec<Value>) -> Result<Value, CompileError> {
        let mut descriptors = vec![Value::Null; self.0.len()];
        for (endpoint, (index, extent)) in self.0 {
            descriptors[index] = Value::Array(vec![
                super::path_value(&endpoint)?,
                Value::Integer(extent.into()),
            ]);
        }
        Ok(Value::Array(vec![
            super::text("continue-originals"),
            Value::Array(descriptors),
            Value::Array(images),
        ]))
    }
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
) -> Result<Value, CompileError> {
    use super::{failure, hex, path_value, sha256, text};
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
    Ok(Value::Array(vec![
        text(producer),
        text(unit),
        text(module),
        text(sha256(&encoded)),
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
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    #[cfg(target_os = "linux")]
    fn type_transport_memo_serializes_misses_and_releases_last_lease() {
        use std::os::unix::fs::{FileExt, MetadataExt};
        let memo = Arc::new(TypeInputTransportMemo::default());
        let parts = [
            (OriginalInputKind::Interface, b"interface".as_slice()),
            (OriginalInputKind::Packages, b"packages".as_slice()),
        ];
        assert!(matches!(
            memo.acquire(&[(OriginalInputKind::Interface, b"".as_slice())], 17),
            Err(crate::owned_input_arena::ArenaError::EmptyPart)
        ));
        for _ in 0..3 {
            let barrier = Arc::new(std::sync::Barrier::new(8));
            let threads = (0..8)
                .map(|_| {
                    let memo = Arc::clone(&memo);
                    let barrier = Arc::clone(&barrier);
                    std::thread::spawn(move || {
                        barrier.wait();
                        memo.acquire(&parts, 17).unwrap()
                    })
                })
                .collect::<Vec<_>>();
            let batches = threads
                .into_iter()
                .map(|thread| thread.join().unwrap())
                .collect::<Vec<_>>();
            let file = batches[0][0].1.compiler_file_lease();
            let inode = file.metadata().unwrap().ino();
            assert!(batches.iter().flatten().all(|(_, slice)| {
                let other = slice.compiler_file_lease();
                Arc::ptr_eq(&file, &other) && other.metadata().unwrap().ino() == inode
            }));
            assert!(
                matches!(
                    memo.acquire(&parts, 16),
                    Err(crate::owned_input_arena::ArenaError::RangeOutsideArena)
                ),
                "reuse preserves caller byte admission"
            );
            let weak = Arc::downgrade(&file);
            drop(batches);
            // A transaction may retain only the exported file, not arena metadata.
            let reused = memo.acquire(&parts, 17).unwrap();
            assert!(Arc::ptr_eq(&file, &reused[0].1.compiler_file_lease()));
            let mut bytes = [0; 17];
            file.read_exact_at(&mut bytes, 0).unwrap();
            assert_eq!(&bytes, b"interfacepackages");
            drop(reused);
            drop(file);
            assert!(weak.upgrade().is_none());
        }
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
            let mut builder = crate::owned_input_arena::OwnedInputArenaBuilder::new(1024).unwrap();
            let pending = builder.append(&bytes).unwrap();
            let arena = builder.finish().unwrap();
            let transport = arena.issue_slice(pending).unwrap();
            let mut arenas = OriginalInputArenaTable::default();
            let part = |path: &str| OriginalInputPart {kind:OriginalInputKind::Interface,
                path:PathBuf::from(path),sha256:seal.clone(),bytes:bytes.len() as u64,transport:transport.clone()};
            let image = encode_image(&producer,"home",&module,vec![part("/original.hi")],None,&mut arenas).unwrap();
            let relocated = encode_image(&producer,"home",&module,vec![part(&format!("/receiving-{alias}.hi"))],None,&mut arenas).unwrap();
            let identity = |image: &Value| image.as_array().unwrap()[3].clone();
            prop_assert_eq!(identity(&image),identity(&relocated));
            prop_assert_ne!(&image.as_array().unwrap()[4],&relocated.as_array().unwrap()[4]);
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
