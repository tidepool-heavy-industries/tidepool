//! Compiler-issued declaration projections. Logical authored generations keep
//! their original native owners; lexical interfaces carry the selected groups.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tidepool_repr::Generation;
use tidepool_toolchain::declaration_join::{
    certify_publication_join, AcceptedJoin, CertifiedAuthoredDeclaration, CertifiedPublicationJoin,
    DeclarationExport, DeclarationJoinSpec, ExactDeclarationContext, ExactModuleIdentity,
    ExportIdentity, ExportNamespace, InstanceInventory, ModuleSnapshot, PublicationComposition,
    ReservedJoin,
};

use super::recovery::{RecoveryBindingId, RecoveryPublicOwner, RecoveryPublicSurface};
use super::render::AdmittedDeclarationSurface;
use super::{SessionError, SessionLib};

/// A prior machine's value winners still shadow inherited unqualified names.
/// A scope can share its entire declaration tip with an unshadowed sibling.
/// Keep the original identities so that a fresh capture can publish them again.
#[derive(Clone, Debug, Default)]
pub(super) struct UnavailableBindings(Option<imbl::OrdMap<String, RecoveryBindingId>>);

impl UnavailableBindings {
    pub(super) fn restored(surface: &RecoveryPublicSurface) -> Self {
        Self((!surface.bindings.is_empty()).then(|| surface.bindings.clone()))
    }

    pub(super) fn captured_surface(&self, owner: RecoveryPublicOwner) -> RecoveryPublicSurface {
        let mut surface = RecoveryPublicSurface::empty(owner);
        if let Some(bindings) = &self.0 {
            surface.bindings = bindings.clone();
        }
        surface
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub(super) fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |bindings| bindings.len())
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&str, RecoveryBindingId)> {
        self.0
            .iter()
            .flat_map(|bindings| bindings.iter())
            .map(|(name, id)| (name.as_str(), *id))
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &String> {
        self.0.iter().flat_map(|bindings| bindings.keys())
    }

    pub(super) fn permits_head(&self, namespace: ExportNamespace, name: &str) -> bool {
        namespace != ExportNamespace::Value
            || !self
                .0
                .as_ref()
                .is_some_and(|bindings| bindings.contains_key(name))
    }

    pub(super) fn replace<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        let Some(bindings) = &mut self.0 else { return };
        for name in names {
            if bindings.contains_key(name) {
                bindings.remove(name);
            }
        }
        if bindings.is_empty() {
            self.0 = None;
        }
    }
}

/// A compiler-certified lexical interface together with the exact original
/// implementation closure. Clones retain the same issued interface and bytes.
#[derive(Clone, Debug)]
pub struct CertifiedDeclarationProjection {
    composition: PublicationComposition,
}

impl CertifiedDeclarationProjection {
    pub fn same_selected_acquisitions(&self, other: &Self) -> bool {
        self.composition
            .same_selected_acquisitions(&other.composition)
    }

    pub fn module_name(&self) -> &str {
        &self.composition.join().reserved().module
    }
    pub fn context(&self) -> &Arc<ExactDeclarationContext> {
        self.composition.context()
    }
    pub fn receipt(&self) -> &Arc<AcceptedJoin> {
        self.composition.join()
    }
    pub fn composition(&self) -> &PublicationComposition {
        &self.composition
    }
}

/// Once-selected notebook imports. The scope's authenticated compiler context
/// retains their payload custody; these exact references select only imports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InitialDeclarationFacades {
    references: Arc<[tidepool_toolchain::declaration_join::SelectedFacadeReference]>,
}

impl InitialDeclarationFacades {
    pub(super) fn select(
        projections: &[Arc<CertifiedDeclarationProjection>],
    ) -> Result<Self, SessionError> {
        let mut references = Vec::with_capacity(projections.len());
        for projection in projections {
            references.push(projection.composition().selected_facade_reference()?);
        }
        references.sort_by(|left, right| left.owner().cmp(right.owner()));
        if references
            .windows(2)
            .any(|pair| pair[0].owner() == pair[1].owner() && pair[0] != pair[1])
        {
            return Err(SessionError::InitialNotebookFacadesChanged);
        }
        references.dedup();
        Ok(Self {
            references: references.into(),
        })
    }

    pub(super) fn recover(
        context: Option<&Arc<ExactDeclarationContext>>,
        references: Vec<tidepool_toolchain::declaration_join::SelectedFacadeReference>,
    ) -> Result<Self, SessionError> {
        if references
            .windows(2)
            .any(|pair| pair[0].owner() >= pair[1].owner())
        {
            return Err(SessionError::InitialNotebookFacadesChanged);
        }
        for reference in &references {
            reference.validate_in(context.ok_or(SessionError::InitialNotebookFacadesChanged)?)?;
        }
        Ok(Self {
            references: references.into(),
        })
    }

    pub(super) fn references(
        &self,
    ) -> &[tidepool_toolchain::declaration_join::SelectedFacadeReference] {
        &self.references
    }

    pub(super) fn shared_references(
        &self,
    ) -> Arc<[tidepool_toolchain::declaration_join::SelectedFacadeReference]> {
        self.references.clone()
    }

    pub(super) fn imports(&self) -> super::SourceImports {
        super::SourceImports::from_specs(
            self.references
                .iter()
                .map(|reference| reference.owner().module.as_str()),
        )
    }
}

/// A captured declaration owner. Initial compiler context and declared receipts
/// are distinct states; neither artifact availability nor a caller-supplied
/// inventory can create their selected facts.
#[derive(Clone, Debug)]
pub(super) struct CapturedDeclarationBasis {
    kind: CapturedDeclarationBasisKind,
}

#[derive(Clone, Debug)]
enum CapturedDeclarationBasisKind {
    Initial {
        context: Option<Arc<ExactDeclarationContext>>,
        surface: AdmittedDeclarationSurface,
    },
    Declared(CapturedDeclaration),
}

/// A lexical tip with the exact context selected in its capturing scope.
#[derive(Clone, Debug)]
pub(super) struct CapturedDeclaration {
    tip: super::paired_publication::DeclarationTip,
    context: Arc<ExactDeclarationContext>,
}

impl CapturedDeclaration {
    pub(super) fn generation(&self) -> Generation {
        self.tip.generation
    }

    pub(super) fn exports(&self) -> &[DeclarationExport] {
        &self.tip.exports
    }

    fn family_closure(
        &self,
        includes: &[PathBuf],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<std::borrow::Cow<'_, [ExportIdentity]>, SessionError> {
        // The scope may have acquired more interfaces since this tip was issued.
        if self.context.same_authenticated_context(&self.tip.context) {
            Ok(std::borrow::Cow::Borrowed(&self.tip.families))
        } else {
            Ok(std::borrow::Cow::Owned(inspect_family_closure(
                Some(&self.context),
                includes,
                settlement,
            )?))
        }
    }

    pub(super) fn project(
        &self,
        exports: &[DeclarationExport],
        includes: &[PathBuf],
        root: &Path,
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<Arc<CertifiedDeclarationProjection>, SessionError> {
        let families = self.family_closure(includes, settlement)?;
        issue_projection(
            &self.context,
            &self.tip.owner,
            &self.tip.surface,
            exports,
            &self.tip.instances,
            &families,
            includes,
            root,
            settlement,
        )
    }
}

impl CapturedDeclarationBasis {
    pub(super) fn capture_private(
        lib: &SessionLib,
        scope: tidepool_codegen::scope::ScopeId,
    ) -> Result<Self, SessionError> {
        Self::capture(lib, scope, lib.scope_tip(scope))
    }

    pub(super) fn capture_public(
        lib: &SessionLib,
        snapshot: &super::PublicVisibilitySnapshot,
    ) -> Result<Self, SessionError> {
        let scope = snapshot.scope();
        let mut basis = Self::capture(lib, scope, snapshot.declaration_tip())?;
        // A public join starts a complete new selection. A private authored
        // projection still certifies its full ancestry and carries the scope's
        // unavailable winners separately, even if captured before publication.
        if let CapturedDeclarationBasisKind::Declared(declared) = &mut basis.kind {
            let unavailable = lib.unavailable_bindings_in(scope);
            if !unavailable.is_empty() {
                declared.tip.exports.retain(|export| {
                    unavailable.permits_head(export.head.namespace, &export.head.occurrence)
                });
            }
        }
        Ok(basis)
    }

    fn capture(
        lib: &SessionLib,
        scope: tidepool_codegen::scope::ScopeId,
        generation: Generation,
    ) -> Result<Self, SessionError> {
        let context = lib.current_exact_context_in(scope);
        let kind = match super::paired_publication::tip(lib, generation)? {
            Some(tip) => CapturedDeclarationBasisKind::Declared(CapturedDeclaration {
                tip,
                context: context.ok_or(SessionError::StaleStagedDeclaration)?,
            }),
            None => {
                let selected = lib
                    .initial_facades_in(scope)
                    .map_or(&[][..], |facades| facades.references());
                let surface = if selected.is_empty() {
                    AdmittedDeclarationSurface::default()
                } else {
                    AdmittedDeclarationSurface::from_selected_facades(
                        context
                            .as_ref()
                            .ok_or(SessionError::InitialNotebookFacadesChanged)?,
                        selected,
                    )?
                };
                CapturedDeclarationBasisKind::Initial { context, surface }
            }
        };
        Ok(Self { kind })
    }

    pub(super) fn surface(&self) -> &AdmittedDeclarationSurface {
        match &self.kind {
            CapturedDeclarationBasisKind::Initial { surface, .. } => surface,
            CapturedDeclarationBasisKind::Declared(declared) => &declared.tip.surface,
        }
    }

    pub(super) fn into_declared(self) -> Option<CapturedDeclaration> {
        match self.kind {
            CapturedDeclarationBasisKind::Initial { .. } => None,
            CapturedDeclarationBasisKind::Declared(declared) => Some(declared),
        }
    }

    pub(super) fn declaration(&self) -> Option<&super::paired_publication::DeclarationTip> {
        match &self.kind {
            CapturedDeclarationBasisKind::Initial { .. } => None,
            CapturedDeclarationBasisKind::Declared(declared) => Some(&declared.tip),
        }
    }

    pub(super) fn context(&self) -> Option<&Arc<ExactDeclarationContext>> {
        match &self.kind {
            CapturedDeclarationBasisKind::Initial { context, .. } => context.as_ref(),
            CapturedDeclarationBasisKind::Declared(declared) => Some(&declared.context),
        }
    }

    /// Resolve under the caller's existing compiler settlement owner. Complete
    /// family evidence describes the exact context, not lexical instance choice.
    pub(super) fn resolve(
        &self,
        includes: &[PathBuf],
        settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
    ) -> Result<DeclarationBasis, SessionError> {
        let (parent, surface, exports, instances, families) = match &self.kind {
            CapturedDeclarationBasisKind::Initial { context, surface } => (
                Generation(0),
                surface.clone(),
                Vec::new(),
                InstanceInventory::default(),
                inspect_family_closure(context.as_ref(), includes, settlement)?,
            ),
            CapturedDeclarationBasisKind::Declared(declared) => (
                declared.tip.generation,
                declared.tip.surface.clone(),
                declared.tip.exports.clone(),
                declared.tip.instances.clone(),
                declared.family_closure(includes, settlement)?.into_owned(),
            ),
        };
        Ok(DeclarationBasis {
            parent,
            context: self.context().cloned(),
            surface,
            exports,
            instances,
            families,
        })
    }
}

/// Resolved facts remain paired with the context that issued them. Only capture
/// resolution or an accepted projection can construct this basis.
#[derive(Clone)]
pub(super) struct DeclarationBasis {
    parent: Generation,
    context: Option<Arc<ExactDeclarationContext>>,
    surface: AdmittedDeclarationSurface,
    exports: Vec<DeclarationExport>,
    instances: InstanceInventory,
    families: Vec<ExportIdentity>,
}

impl DeclarationBasis {
    pub(super) fn context(&self) -> Option<&Arc<ExactDeclarationContext>> {
        self.context.as_ref()
    }
    pub(super) fn surface(&self) -> &AdmittedDeclarationSurface {
        &self.surface
    }
    pub(super) fn exports(&self) -> &[DeclarationExport] {
        &self.exports
    }
    pub(super) fn instances(&self) -> &InstanceInventory {
        &self.instances
    }
    pub(super) fn families(&self) -> &[ExportIdentity] {
        &self.families
    }
}

/// The immutable native declaration and its separately issued lexical view.
/// Preparation performs compiler work; adoption only validates and installs it.
#[derive(Clone, Debug)]
pub(super) struct PreparedAuthoredDeclaration {
    pub(super) generation: Generation,
    pub(super) parent: Generation,
    pub(super) evidence: Arc<CertifiedAuthoredDeclaration>,
    pub(super) projection: Arc<CertifiedDeclarationProjection>,
    pub(super) surface: AdmittedDeclarationSurface,
}

impl PreparedAuthoredDeclaration {
    pub(super) fn next_basis(&self) -> DeclarationBasis {
        DeclarationBasis {
            parent: self.generation,
            context: Some(self.projection.context().clone()),
            surface: self.surface.clone(),
            exports: self.projection.receipt().exports().to_vec(),
            instances: self.projection.receipt().instances().clone(),
            families: self.projection.receipt().family_closure().to_vec(),
        }
    }
}

pub(super) fn prepare_authored_projection(
    basis: &DeclarationBasis,
    generation: Generation,
    evidence: Arc<CertifiedAuthoredDeclaration>,
    includes: &[PathBuf],
    root: &Path,
    settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
) -> Result<Arc<PreparedAuthoredDeclaration>, SessionError> {
    let original = evidence.product().owner();
    if original.unit != "main"
        || original.module != tidepool_repr::SessionModule::lib(generation).module_name()
    {
        return Err(super::DeclarationFactsFailure::AuthoredOwner {
            generation,
            actual: ExactModuleIdentity {
                unit: original.unit.clone(),
                module: original.module.clone(),
            },
        }
        .into());
    }
    let owner = ExactModuleIdentity {
        unit: original.unit.clone(),
        module: original.module.clone(),
    };
    let mut exports = basis.exports.clone();
    super::render::extend_authored_exports(&mut exports, evidence.introduced_exports());
    let instances = super::paired_publication::merge_instances(
        root,
        basis.instances.clone(),
        evidence.instances(),
    )?;
    let mut families = basis.families.clone();
    families.extend_from_slice(evidence.family_closure());
    families.sort();
    families.dedup();
    let surface = evidence.extend_source_surface(&basis.surface)?;
    let context = basis
        .context
        .as_ref()
        .map(|context| (**context).clone())
        .unwrap_or_else(ExactDeclarationContext::empty)
        .admit_authored_publication(std::slice::from_ref(&evidence), &surface)?;
    let projection = issue_projection(
        &context, &owner, &surface, &exports, &instances, &families, includes, root, settlement,
    )?;
    Ok(Arc::new(PreparedAuthoredDeclaration {
        generation,
        parent: basis.parent,
        evidence,
        projection,
        surface,
    }))
}

/// A source-initialized scope can retain interfaces before its first notebook
/// declaration. Their families are compiler facts, separate from lexical selection.
fn inspect_family_closure(
    context: Option<&Arc<ExactDeclarationContext>>,
    includes: &[PathBuf],
    settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
) -> Result<Vec<ExportIdentity>, SessionError> {
    match context {
        Some(context) => Ok(context
            .declaration_join_inputs(Arc::new(tempfile::tempdir()?))?
            .inspect_family_closure(includes, settlement)?),
        None => Ok(Vec::new()),
    }
}

/// Both cumulative private views and selected actor membranes use this issuer.
/// The compiler verifies exact export groups and the full instance/family closure.
#[allow(clippy::too_many_arguments)]
pub(super) fn issue_projection(
    context: &ExactDeclarationContext,
    original_tip: &ExactModuleIdentity,
    surface: &AdmittedDeclarationSurface,
    exports: &[DeclarationExport],
    instances: &InstanceInventory,
    families: &[ExportIdentity],
    includes: &[PathBuf],
    root: &Path,
    settlement: &mut dyn FnMut(crate::CompilerTransactionClose),
) -> Result<Arc<CertifiedDeclarationProjection>, SessionError> {
    let mut exports = exports.to_vec();
    for export in &mut exports {
        export.children.sort();
    }
    exports.sort_by(|left, right| left.head.cmp(&right.head));
    let encoded = serde_json::to_vec(&(
        context.semantic_sha256(),
        surface.roots(),
        surface.lexical_graph(),
        &exports,
        instances,
        families,
    ))
    .expect("projection identities contain only serializable scalar fields");
    let mut hash = blake3::Hasher::new();
    hash.update(b"tidepool-certified-declaration-projection-v1\0");
    hash.update(&encoded);
    let digest = hash.finalize().to_hex().to_string();
    let module = format!("Tidepool.Actor.Surface.H{digest}");
    let scratch = Arc::new(tempfile::tempdir()?);
    let join_inputs = context.publication_join_inputs(Arc::clone(&scratch), surface)?;
    let original = join_inputs.interface(original_tip).ok_or_else(|| {
        super::DeclarationFactsFailure::MissingOriginalInterface {
            original: original_tip.clone(),
        }
    })?;
    let input = DeclarationJoinSpec {
        expected_public_version: digest,
        public_module: None,
        private_base: None,
        private_tip: Some(ModuleSnapshot {
            module: original.module.clone(),
            path: original.path.clone(),
            sha256: original.sha256.clone(),
        }),
        writes: Vec::new(),
        reserved: ReservedJoin {
            unit: "main".into(),
            module,
            path: scratch.path().join("projection.hi"),
        },
        family_closure: families.to_vec(),
        expected_exports: exports,
        expected_instances: instances.clone(),
    };
    let composition =
        match certify_publication_join(input, join_inputs, includes, root, settlement)? {
            CertifiedPublicationJoin::Accepted(composition) => composition,
            CertifiedPublicationJoin::Rejected(rejected) => {
                return Err(SessionError::Compile(crate::CompileError::ExtractFailed(
                    format!(
                        "declaration projection rejected: {:?}",
                        rejected.outcome().decision
                    ),
                )))
            }
        };
    Ok(Arc::new(CertifiedDeclarationProjection { composition }))
}
