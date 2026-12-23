//! Immutable literal imports retain their original certified producer. Package
//! literals additionally require the protected target's interface witness.

use super::{
    CompileError, CompiledProgram, DemandedImage, DemandedPackageImage, GlobalRefusalPhase,
    SourceBinder,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use tidepool_repr::execution_schema::{
    CertifiedGroup, CertifiedGroupCode, DefinitionsView, GlobalId, Group, HeapRhs, HomeCodeOwner,
    ImportOwner, RuntimeRep, SymbolIdentity, ValueId,
};

#[cfg(test)]
mod tests;

/// Owned bytes and exact import contract, rather than an authorization token.
/// The runtime's protected target/package owner supplies the interface witness.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PackageLiteral {
    identity: SymbolIdentity,
    interface_digest: [u8; 32],
    // Includes GHC's implicit final NUL; embedded NUL bytes remain distinct.
    storage: Arc<[u8]>,
}

impl PackageLiteral {
    pub(super) fn storage(&self) -> &Arc<[u8]> {
        &self.storage
    }
}

/// Storage from an actual compiled original singleton Bytes group. Its private
/// provenance cannot be supplied by a caller with an arbitrary address or handle.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SourceLiteral {
    source: Arc<SourceLiteralOwner>,
    storage: Arc<[u8]>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct SourceLiteralOwner {
    owner: HomeCodeOwner,
    original_ordinal: u32,
    fragment_sha256: [u8; 32],
    binder: SourceBinder,
}

/// A group image keeps the owner that issued its definitions. A standalone
/// target may supply package bytes under the caller's checked interface.
/// Once a producer is known, a caller cannot relabel its bytes.
pub(super) enum ImageOrigin {
    Target,
    Package {
        interface_digest: [u8; 32],
    },
    Home {
        owner: HomeCodeOwner,
        ordinal: u32,
    },
    HomeBytes {
        value: ValueId,
        source: Arc<SourceLiteralOwner>,
    },
}

impl ImageOrigin {
    pub(super) fn home(group: &CertifiedGroupCode) -> Self {
        let definitions = group.definitions();
        if let ([Group::NonRecursive(top)], [binder]) = (definitions.bindings(), group.binders()) {
            if binder == &top.identity
                && matches!(top.binding.rhs, HeapRhs::Bytes(_))
                && definitions.globals().is_empty()
            {
                return Self::HomeBytes {
                    value: top.binding.id,
                    source: Arc::new(SourceLiteralOwner {
                        owner: group.owner().clone(),
                        original_ordinal: group.original_ordinal(),
                        fragment_sha256: *group.fragment_sha256(),
                        binder: SourceBinder {
                            certificate: group.owner().certificate,
                            binder: binder.clone(),
                        },
                    }),
                };
            }
        }
        Self::Home {
            owner: group.owner().clone(),
            ordinal: group.original_ordinal(),
        }
    }

    fn permits_package(&self, digest: &[u8; 32]) -> bool {
        match self {
            Self::Target => true,
            Self::Package { interface_digest } => interface_digest == digest,
            Self::Home { .. } | Self::HomeBytes { .. } => false,
        }
    }
}

impl CompiledProgram {
    pub(super) fn certified_source(&self) -> Option<(&HomeCodeOwner, u32)> {
        match &self.origin {
            ImageOrigin::Home { owner, ordinal } => Some((owner, *ordinal)),
            ImageOrigin::HomeBytes { source, .. } => Some((&source.owner, source.original_ordinal)),
            ImageOrigin::Target | ImageOrigin::Package { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum LiteralImport {
    Package(PackageLiteral),
    Source(SourceLiteral),
}

impl LiteralImport {
    pub(super) fn storage(&self) -> &Arc<[u8]> {
        match self {
            Self::Package(literal) => literal.storage(),
            Self::Source(literal) => &literal.storage,
        }
    }

    pub(super) fn logical_bytes(&self) -> &[u8] {
        let storage = self.storage();
        &storage[..storage.len() - 1]
    }

    pub(super) fn identity(&self) -> &SymbolIdentity {
        match self {
            Self::Package(literal) => &literal.identity,
            Self::Source(literal) => &literal.source.binder.binder,
        }
    }

    /// Keep the resolved contract when another literal already owns these
    /// bytes in the receiving pool. Generated addresses must use that storage.
    pub(super) fn pinned(&self, storage: Arc<[u8]>) -> Self {
        match self {
            Self::Package(literal) => Self::Package(PackageLiteral {
                storage,
                identity: literal.identity.clone(),
                interface_digest: literal.interface_digest,
            }),
            Self::Source(literal) => Self::Source(SourceLiteral {
                storage,
                source: Arc::clone(&literal.source),
            }),
        }
    }

    pub(super) fn matches_producer(&self, image: &CompiledProgram, binding: ValueId) -> bool {
        let valid_owner = match self {
            Self::Package(literal) => image.origin.permits_package(&literal.interface_digest),
            Self::Source(literal) => matches!(
                &image.origin,
                ImageOrigin::HomeBytes { value, source }
                    if *value == binding && source == &literal.source
            ),
        };
        valid_owner && image.byte_tops.get(&binding) == Some(self.storage())
    }
}

/// Immutable storage selection facts, never machine-local binding authority.
#[derive(Clone, Debug)]
pub enum LiteralOwner {
    Source {
        certificate: tidepool_repr::execution_schema::HomeCertificate,
        binder: SymbolIdentity,
    },
    Package {
        unit: String,
        module: String,
        binder: SymbolIdentity,
        interface_digest: [u8; 32],
    },
}

impl LiteralOwner {
    fn from_import(owner: &ImportOwner) -> Option<Self> {
        match owner {
            ImportOwner::Source {
                certificate,
                binder,
            } => Some(Self::Source {
                certificate: *certificate,
                binder: binder.clone(),
            }),
            ImportOwner::Package {
                unit,
                module,
                binder,
                interface_digest,
            } => Some(Self::Package {
                unit: unit.clone(),
                module: module.clone(),
                binder: binder.clone(),
                interface_digest: *interface_digest,
            }),
            ImportOwner::Retained { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub(super) struct GroupPackageLiterals(BTreeMap<GlobalId, LiteralImport>);

impl GroupPackageLiterals {
    pub(super) fn select(
        group: &CertifiedGroup,
        supplied: &BTreeMap<SymbolIdentity, PackageLiteral>,
        sources: &BTreeMap<SourceBinder, SourceLiteral>,
    ) -> Result<Self, CompileError> {
        Self::select_definitions(&group.definitions(), group.imports(), supplied, sources)
    }

    pub(super) fn select_definitions(
        definitions: &DefinitionsView<'_>,
        owners: &[ImportOwner],
        supplied: &BTreeMap<SymbolIdentity, PackageLiteral>,
        sources: &BTreeMap<SourceBinder, SourceLiteral>,
    ) -> Result<Self, CompileError> {
        let owners = owners
            .iter()
            .map(LiteralOwner::from_import)
            .collect::<Vec<_>>();
        Self::select_immutable(definitions, &owners, supplied, sources)
    }

    pub(super) fn select_immutable(
        definitions: &DefinitionsView<'_>,
        owners: &[Option<LiteralOwner>],
        supplied: &BTreeMap<SymbolIdentity, PackageLiteral>,
        sources: &BTreeMap<SourceBinder, SourceLiteral>,
    ) -> Result<Self, CompileError> {
        if definitions.globals().len() != owners.len() {
            return Err(CompileError::LiteralImportCount {
                globals: definitions.globals().len(),
                owners: owners.len(),
            });
        }
        let mut selected = BTreeMap::new();
        for (index, (declaration, owner)) in definitions.globals().iter().zip(owners).enumerate() {
            if declaration.rep != RuntimeRep::Address {
                continue;
            }
            let id = GlobalId(index as u32);
            let missing = || {
                super::unsupported_global(
                    definitions,
                    id,
                    GlobalRefusalPhase::NonReferenceRepresentation,
                )
            };
            if let Some(LiteralOwner::Source {
                certificate,
                binder,
            }) = owner
            {
                let key = SourceBinder {
                    certificate: *certificate,
                    binder: binder.clone(),
                };
                let literal = sources.get(&key).ok_or_else(missing)?;
                if declaration.entry_signature.is_some()
                    || !declaration.required_evaluated
                    || declaration.required_generation.is_some()
                    || binder != &declaration.identity
                    || literal.source.binder != key
                    || literal.source.owner.certificate != *certificate
                    || literal.source.owner.unit != binder.unit
                    || literal.source.owner.module != binder.module
                {
                    return Err(CompileError::SourceLiteralContract(Box::new(key)));
                }
                selected.insert(id, LiteralImport::Source(literal.clone()));
                continue;
            }
            let literal = supplied.get(&declaration.identity).ok_or_else(missing)?;
            let Some(LiteralOwner::Package {
                unit,
                module,
                binder,
                interface_digest,
            }) = owner
            else {
                return Err(missing().into());
            };
            if declaration.entry_signature.is_some()
                || !declaration.required_evaluated
                || declaration.required_generation.is_some()
                || binder != &declaration.identity
                || &binder.unit != unit
                || &binder.module != module
                || literal.identity != *binder
                || literal.interface_digest != *interface_digest
                || *interface_digest == [0; 32]
            {
                return Err(CompileError::PackageLiteralContract(Box::new(
                    declaration.identity.clone(),
                )));
            }
            selected.insert(id, LiteralImport::Package(literal.clone()));
        }
        Ok(Self(selected))
    }

    pub(super) fn get(&self, id: GlobalId) -> Option<&LiteralImport> {
        self.0.get(&id)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&GlobalId, &LiteralImport)> {
        self.0.iter()
    }
}

impl DemandedImage {
    /// Inventory only the original binder of an independent singleton Bytes
    /// group. Mixed groups need their live managed instance, never a recompile
    /// of its mutable CAFs to recover an address.
    pub fn source_literals(&self) -> BTreeMap<SourceBinder, SourceLiteral> {
        if self
            .image()
            .certified_source()
            .is_none_or(|(owner, ordinal)| {
                owner != self.group().owner() || ordinal != self.group().original_ordinal()
            })
        {
            return BTreeMap::new();
        }
        self.image().source_literals()
    }
}

impl CompiledProgram {
    /// Whether this actual import slot is supplied by admitted immutable bytes.
    /// This observes native installation storage; it grants no source authority.
    pub fn import_is_literal(&self, id: GlobalId) -> Option<bool> {
        self.import_slots
            .get(id.0 as usize)
            .map(|slot| slot.literal().is_some())
    }

    /// Literal storage issued by compilation of a validated original Bytes group.
    pub fn source_literals(&self) -> BTreeMap<SourceBinder, SourceLiteral> {
        let image = self;
        let ImageOrigin::HomeBytes { value, source } = &image.origin else {
            return BTreeMap::new();
        };
        let Some(export) = image.top_exports.get(value) else {
            return BTreeMap::new();
        };
        let Some(storage) = image.byte_tops.get(value) else {
            return BTreeMap::new();
        };
        if export.identity != source.binder.binder
            || export.rep != RuntimeRep::Address
            || export.entry_signature.is_some()
            || !export.evaluated
            || storage.last() != Some(&0)
        {
            return BTreeMap::new();
        }
        BTreeMap::from([(
            source.binder.clone(),
            SourceLiteral {
                source: Arc::clone(source),
                storage: Arc::clone(storage),
            },
        )])
    }
}

impl CompiledProgram {
    /// The exact source binder authenticated for this immutable import slot.
    /// Address representation alone never exempts a managed source lease.
    pub fn authenticated_source_literal(&self, id: GlobalId) -> Option<&SourceBinder> {
        match self.import_slots.get(id.0 as usize)?.literal()? {
            LiteralImport::Source(literal) => Some(&literal.source.binder),
            LiteralImport::Package(_) => None,
        }
    }

    /// Inventory actual immutable byte tops under caller-supplied interface
    /// facts. The runtime must first validate its protected same-target package
    /// certificate; this native storage capsule does not issue that authority.
    /// It does not issue machine handles or advertise managed code exports.
    pub fn package_literals(
        &self,
        digest_for: impl Fn(&str, &str) -> Option<[u8; 32]>,
    ) -> BTreeMap<SymbolIdentity, PackageLiteral> {
        self.byte_tops
            .keys()
            .filter_map(|value| {
                let export = self.top_exports.get(value)?;
                if export.identity.namespace != "value" {
                    return None;
                }
                let digest = digest_for(&export.identity.unit, &export.identity.module)?;
                self.package_literal_export(*value, &export.identity, digest)
                    .map(|literal| (literal.identity.clone(), literal))
            })
            .collect()
    }

    fn package_literal_export(
        &self,
        value: ValueId,
        identity: &SymbolIdentity,
        digest: [u8; 32],
    ) -> Option<PackageLiteral> {
        let export = self.top_exports.get(&value)?;
        let storage = self.byte_tops.get(&value)?;
        if digest == [0; 32]
            || !self.origin.permits_package(&digest)
            || export.identity != *identity
            || export.rep != RuntimeRep::Address
            || export.entry_signature.is_some()
            || !export.evaluated
            || storage.last() != Some(&0)
        {
            return None;
        }
        Some(PackageLiteral {
            identity: identity.clone(),
            interface_digest: digest,
            storage: Arc::clone(storage),
        })
    }
}

impl DemandedPackageImage {
    /// Lend bytes for this exact export of the paired package code and image.
    /// Compiler-generated local binders remain private to their selected product;
    /// this storage observation grants neither a machine handle nor source authority.
    pub fn package_literal(&self, value: ValueId) -> Option<PackageLiteral> {
        let identity = self
            .group()
            .exported_values()
            .find_map(|(identity, selected)| (selected == value).then_some(identity))?;
        let owner = self.group().owner();
        if identity.unit != owner.unit || identity.module != owner.module {
            return None;
        }
        self.image()
            .package_literal_export(value, identity, owner.interface_sha256)
    }
}
