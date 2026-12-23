//! Immutable literal imports retain their original certified producer. Package
//! literals additionally require the protected target's interface witness.

use super::{
    CompileError, CompiledProgram, DemandedImage, DemandedPackageImage, GlobalRefusalPhase,
    PreparedNativeCode, SourceBinder,
};
use std::collections::BTreeMap;
use std::sync::Arc;
use tidepool_repr::execution_schema::{
    CertifiedGroup, CertifiedGroupCode, DefinitionsView, GlobalDecl, GlobalId, Group, HeapRhs,
    HomeCodeOwner, ImportOwner, RuntimeRep, SymbolIdentity, ValueId,
};

use super::native_code::NativeInput;
use tidepool_repr::native_code::{NativeCodeBody, NativeCodeId};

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

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub(super) struct LiteralBindings(BTreeMap<GlobalId, LiteralImport>);

impl LiteralBindings {
    pub(super) fn select(
        group: &CertifiedGroup,
        supplied: &BTreeMap<SymbolIdentity, PackageLiteral>,
        sources: &BTreeMap<SourceBinder, SourceLiteral>,
    ) -> Result<Self, CompileError> {
        Self::select_definitions(&group.definitions(), group.imports(), supplied, sources)
    }

    /// Bind address slots directly to their selected code and value. The
    /// immutable link has already chosen a producer; its name cannot select
    /// another image, even if the two exports have identical storage.
    pub(super) fn select_linked(
        definitions: &DefinitionsView<'_>,
        imports: impl ExactSizeIterator<Item = NativeInput>,
        images: &BTreeMap<NativeCodeId, Arc<PreparedNativeCode>>,
    ) -> Result<Self, CompileError> {
        Self::select_slots(definitions, imports, |_, import| {
            let NativeInput::Code { id, value } = import else {
                return Ok(None);
            };
            let Some(image) = images.get(&id).filter(|image| image.code().id() == id) else {
                return Ok(None);
            };
            Ok(match image.code().body() {
                NativeCodeBody::Home(_) => image
                    .image()
                    .source_literal_export()
                    .filter(|(binding, _)| *binding == value)
                    .map(|(_, literal)| LiteralImport::Source(literal)),
                NativeCodeBody::Package(_) => {
                    image.package_literal(value).map(LiteralImport::Package)
                }
            })
        })
    }

    pub(super) fn select_definitions(
        definitions: &DefinitionsView<'_>,
        owners: &[ImportOwner],
        supplied: &BTreeMap<SymbolIdentity, PackageLiteral>,
        sources: &BTreeMap<SourceBinder, SourceLiteral>,
    ) -> Result<Self, CompileError> {
        Self::select_slots(
            definitions,
            owners.iter(),
            |declaration, owner| match owner {
                ImportOwner::Source {
                    certificate,
                    binder,
                } => {
                    let key = SourceBinder {
                        certificate: *certificate,
                        binder: binder.clone(),
                    };
                    let Some(literal) = sources.get(&key) else {
                        return Ok(None);
                    };
                    if literal.source.binder != key
                        || literal.source.owner.certificate != *certificate
                        || literal.source.owner.unit != binder.unit
                        || literal.source.owner.module != binder.module
                    {
                        return Err(CompileError::SourceLiteralContract(Box::new(key)));
                    }
                    Ok(Some(LiteralImport::Source(literal.clone())))
                }
                ImportOwner::Package {
                    unit,
                    module,
                    binder,
                    interface_digest,
                } => {
                    let Some(literal) = supplied.get(&declaration.identity) else {
                        return Ok(None);
                    };
                    if &binder.unit != unit
                        || &binder.module != module
                        || literal.identity != *binder
                        || literal.interface_digest != *interface_digest
                        || *interface_digest == [0; 32]
                    {
                        return Err(CompileError::PackageLiteralContract(Box::new(
                            declaration.identity.clone(),
                        )));
                    }
                    Ok(Some(LiteralImport::Package(literal.clone())))
                }
                ImportOwner::Retained { .. } => Ok(None),
            },
        )
    }

    fn select_slots<I: ExactSizeIterator>(
        definitions: &DefinitionsView<'_>,
        inputs: I,
        mut resolve: impl FnMut(&GlobalDecl, I::Item) -> Result<Option<LiteralImport>, CompileError>,
    ) -> Result<Self, CompileError> {
        let globals = definitions.globals();
        if globals.len() != inputs.len() {
            return Err(CompileError::LiteralImportCount {
                globals: globals.len(),
                owners: inputs.len(),
            });
        }
        // Avoid advancing a linked iterator (and cloning its ordered edges)
        // when no address is needed.
        if !globals
            .iter()
            .any(|global| global.rep == RuntimeRep::Address)
        {
            return Ok(Self::default());
        }
        let mut selected = BTreeMap::new();
        for (index, (global, input)) in globals.iter().zip(inputs).enumerate() {
            if global.rep != RuntimeRep::Address {
                continue;
            }
            let id = GlobalId(index as u32);
            let literal = resolve(global, input)?.ok_or_else(|| {
                super::unsupported_global(
                    definitions,
                    id,
                    GlobalRefusalPhase::NonReferenceRepresentation,
                )
            })?;
            if global.entry_signature.is_some()
                || !global.required_evaluated
                || global.required_generation.is_some()
                || literal.identity() != &global.identity
            {
                return Err(match literal {
                    LiteralImport::Source(literal) => {
                        CompileError::SourceLiteralContract(Box::new(literal.source.binder.clone()))
                    }
                    LiteralImport::Package(_) => {
                        CompileError::PackageLiteralContract(Box::new(global.identity.clone()))
                    }
                });
            }
            selected.insert(id, literal);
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

    fn source_literal_export(&self) -> Option<(ValueId, SourceLiteral)> {
        let ImageOrigin::HomeBytes { value, source } = &self.origin else {
            return None;
        };
        let export = self.top_exports.get(value)?;
        let storage = self.byte_tops.get(value)?;
        if export.identity != source.binder.binder
            || export.rep != RuntimeRep::Address
            || export.entry_signature.is_some()
            || !export.evaluated
            || storage.last() != Some(&0)
        {
            return None;
        }
        Some((
            *value,
            SourceLiteral {
                source: Arc::clone(source),
                storage: Arc::clone(storage),
            },
        ))
    }

    /// Literal storage issued by compilation of a validated original Bytes group.
    pub fn source_literals(&self) -> BTreeMap<SourceBinder, SourceLiteral> {
        self.source_literal_export()
            .into_iter()
            .map(|(_, literal)| (literal.source.binder.clone(), literal))
            .collect()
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
