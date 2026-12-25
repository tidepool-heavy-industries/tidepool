//! Original compiler completion belongs to its immutable output, not retained state.

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
enum OriginalInstanceCensus {
    Complete,
    MissingOwners(Arc<[ExactModuleIdentity]>),
}

/// An execution-only root observes its exact imported interfaces without
/// becoming one. Only this output's site provenance may lend it to preview.
#[derive(Clone, Debug, PartialEq, Eq)]
struct PrivateExecutionRoot {
    receipt: Arc<crate::compiler_world::PrivateWorldEntry>,
    imports: Vec<ExactModuleIdentity>,
}

/// A preview may borrow prepared support only from the source domain that
/// issued the original output. This identity retains neither a World nor its
/// physical inputs. Independent compilation has no such domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum OriginalExecutionOrigin {
    Independent,
    World(CapturedWorldOrigin),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CapturedWorldOrigin {
    domain: [u8; 32],
    private: Option<PrivateExecutionRoot>,
}

impl OriginalExecutionOrigin {
    pub(super) fn from_output(
        admission: &ExactProductAdmission<'_>,
        target: &ExactModuleIdentity,
        receipt: Option<&Arc<crate::compiler_world::PrivateWorldEntry>>,
    ) -> Result<Self, CompileError> {
        let source = admission.source();
        if source.private_world_stage() != receipt.is_some() {
            return Err(failure(
                "World entry and original source disagree about driver ownership",
            ));
        }
        let ProductCompilationBinding::World(world) = admission.compilation_binding() else {
            if receipt.is_some() {
                return Err(failure("private entry lacks its World compilation"));
            }
            return Ok(Self::Independent);
        };
        let private = receipt
            .map(|receipt| {
                if &receipt.source != source.witness().source_sha256() || target.unit != "main" {
                    return Err(failure(
                        "private entry source differs from the actual generated stage",
                    ));
                }
                let roots = source
                    .consumed_home_adjacency()
                    .get(target)
                    .ok_or_else(|| failure("private target lacks its consumed source adjacency"))?;
                Ok(PrivateExecutionRoot {
                    receipt: Arc::clone(receipt),
                    imports: roots.clone(),
                })
            })
            .transpose()?;
        Ok(Self::World(CapturedWorldOrigin {
            domain: world.captured_source_domain,
            private,
        }))
    }

    pub(super) fn private_imports(&self) -> Option<&[ExactModuleIdentity]> {
        self.private_root().map(|root| root.imports.as_slice())
    }

    fn private_root(&self) -> Option<&PrivateExecutionRoot> {
        match self {
            Self::Independent => None,
            Self::World(world) => world.private.as_ref(),
        }
    }
}

/// A program can supply canonical Core for its own partial outputs, including
/// earlier stages of that program. A carried Original remains a pinned input
/// even when the inventory holds its source. IDs name selected rows within
/// the original execution, never entries to acquire from another inventory.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct PreviewSources(BTreeSet<ArtifactId>);

impl PreviewSources {
    pub(super) fn capture(
        target: &ExactModuleIdentity,
        support: &crate::artifact_inventory::CompilerSourceSupport,
        products: &crate::certified_products::CertifiedSourceSelection,
    ) -> Result<Self, CompileError> {
        let roles = support.compiler_roles();
        let interfaces = support.selected_interfaces()?;
        let mut sources = BTreeSet::new();
        for (owner, role) in roles.iter() {
            crate::host_work::checkpoint()?;
            let Some(id) = role.original() else { continue };
            if owner == target || role.is_published_source_original() {
                continue;
            }
            let Some(row) = support.native_availability().issued_row(id) else {
                continue;
            };
            if row.mode != NativeTransportMode::IssuedGroups {
                continue;
            }
            let Some(offer) = products
                .completed_original_offer(owner, id)
                .map_err(compiler_evidence_failure)?
            else {
                continue;
            };
            if row.offers().any(|selected| selected.same_issuance(offer))
                && offer.matches_direct_canonical_binding(id, role.interface(), support.artifacts())
                && roles.original_acquisition(owner).is_some_and(|entry| entry.same_issuing_authority(offer.original_acquisition()))
                && interfaces.get(owner).is_some_and(|entry| matches!(&entry.payload,
                    ArtifactPayload::Canonical(interface) if interface.can_prepare_original_from_core()))
            {
                sources.insert(id);
            }
        }
        Ok(Self(sources))
    }

    pub(super) fn contains(&self, id: ArtifactId) -> bool {
        self.0.contains(&id)
    }
}

/// One actual output's execution custody and instance census. Native custody is
/// finalized before this owner is issued; context transformations cannot alter it.
#[derive(Debug)]
pub struct OriginalExecutionEvidence {
    context: Arc<ExactDeclarationContext>,
    target: ExactModuleIdentity,
    origin: OriginalExecutionOrigin,
    census: OriginalInstanceCensus,
    preview_sources: PreviewSources,
    identity: OnceLock<[u8; 32]>,
}

/// Missing instance evidence does not invalidate executable native output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncompleteOriginalExecution {
    target: ExactModuleIdentity,
    missing_owners: Arc<[ExactModuleIdentity]>,
}

impl IncompleteOriginalExecution {
    pub fn target(&self) -> &ExactModuleIdentity {
        &self.target
    }
    pub fn missing_owners(&self) -> &[ExactModuleIdentity] {
        &self.missing_owners
    }
}
impl std::fmt::Display for IncompleteOriginalExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "original compiler execution for {}:{} lacks instance evidence for {:?}",
            self.target.unit, self.target.module, self.missing_owners
        )
    }
}
impl std::error::Error for IncompleteOriginalExecution {}
impl From<IncompleteOriginalExecution> for CompileError {
    fn from(error: IncompleteOriginalExecution) -> Self {
        CompileError::IncompleteOriginalExecution(Box::new(error))
    }
}

/// A complete view borrows the exact output owner, never a transferable flag.
#[derive(Clone, Copy, Debug)]
pub struct CompletedOriginalExecution<'a> {
    evidence: &'a Arc<OriginalExecutionEvidence>,
}

/// Original output and derived pure display have distinct issuing owners.
#[derive(Clone, Debug)]
pub enum OriginalExecutionSource {
    Original(Arc<OriginalExecutionEvidence>),
    PurePreview(Arc<crate::activation_preview::OriginalDisplayContext>),
}
impl OriginalExecutionSource {
    pub fn same_recorded_facts(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Original(left), Self::Original(right)) => left.same_recorded_facts(right),
            (Self::PurePreview(left), Self::PurePreview(right)) => left.same_recorded_facts(right),
            _ => false,
        }
    }

    pub fn same_authenticated_source(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Original(left), Self::Original(right)) => {
                left.same_authenticated_execution(right)
            }
            (Self::PurePreview(left), Self::PurePreview(right)) => {
                left.same_authenticated_display(right)
            }
            _ => false,
        }
    }

    pub fn context(&self) -> &Arc<ExactDeclarationContext> {
        match self {
            Self::Original(evidence) => evidence.context(),
            Self::PurePreview(display) => display.declarations(),
        }
    }
    pub fn identity(&self) -> [u8; 32] {
        match self {
            Self::Original(evidence) => evidence.identity(),
            Self::PurePreview(display) => display.identity(),
        }
    }
}

impl OriginalExecutionEvidence {
    pub fn context(&self) -> &Arc<ExactDeclarationContext> {
        &self.context
    }
    pub fn target(&self) -> &ExactModuleIdentity {
        &self.target
    }
    pub(crate) fn preview_source_domain(&self) -> Value {
        match &self.origin {
            OriginalExecutionOrigin::Independent => Value::Null,
            OriginalExecutionOrigin::World(world) => Value::Bytes(world.domain.to_vec()),
        }
    }
    pub(crate) fn preview_source_issuer(
        &self,
        original: ArtifactId,
    ) -> Option<&crate::artifact_inventory::CompilerSourceSupport> {
        self.preview_sources
            .contains(original)
            .then(|| self.context.compiler_source_support())
    }

    pub(crate) fn preview_root(&self) -> Value {
        let Some(root) = self.origin.private_root() else {
            return module_value(&self.target);
        };
        let modules = |owners: &[ExactModuleIdentity]| {
            Value::Array(owners.iter().map(module_value).collect())
        };
        Value::Array(vec![
            text("TPCWPRIVATE1"),
            module_value(&self.target),
            Value::Bytes(root.receipt.source.to_vec()),
            modules(&root.imports),
            modules(&root.receipt.orphans),
            modules(&root.receipt.families),
        ])
    }
    pub(crate) fn preview_graph(
        &self,
        context: &ExactDeclarationContext,
    ) -> Result<BTreeMap<ExactModuleIdentity, TemplateInterfaceNode>, CompileError> {
        let Some(root) = self.origin.private_root() else {
            return context.preview_interface_graph_for_target(&self.target);
        };
        let graph = context.preview_interface_graph()?;
        if graph.contains_key(&self.target)
            || root.imports.iter().any(|owner| !graph.contains_key(owner))
        {
            return Err(failure("private preview root changed its sealed imports"));
        }
        Ok(graph)
    }
    pub fn missing_owners(&self) -> &[ExactModuleIdentity] {
        match &self.census {
            OriginalInstanceCensus::Complete => &[],
            OriginalInstanceCensus::MissingOwners(owners) => owners,
        }
    }
    pub fn completed(
        self: &Arc<Self>,
    ) -> Result<CompletedOriginalExecution<'_>, IncompleteOriginalExecution> {
        match &self.census {
            OriginalInstanceCensus::Complete => Ok(CompletedOriginalExecution { evidence: self }),
            OriginalInstanceCensus::MissingOwners(owners) => Err(IncompleteOriginalExecution {
                target: self.target.clone(),
                missing_owners: Arc::clone(owners),
            }),
        }
    }
    pub fn identity(&self) -> [u8; 32] {
        *self.identity.get_or_init(|| {
            use sha2::{Digest, Sha256};
            let census = match &self.census {
                OriginalInstanceCensus::Complete => Value::Array(vec![text("complete")]),
                OriginalInstanceCensus::MissingOwners(owners) => Value::Array(vec![
                    text("missing"),
                    Value::Array(owners.iter().map(module_value).collect()),
                ]),
            };
            let facts = Value::Array(vec![
                text("TPEXACTEXECUTION4"),
                Value::Bytes(self.context.authenticated_observation_identity().to_vec()),
                self.preview_source_domain(),
                Value::Array(
                    self.preview_sources
                        .0
                        .iter()
                        .map(|id| Value::Bytes(id.0.to_vec()))
                        .collect(),
                ),
                match self.origin.private_root() {
                    None => module_value(&self.target),
                    Some(root) => Value::Array(vec![
                        self.preview_root(),
                        Value::Bytes(root.receipt.target.to_vec()),
                        Value::Array(
                            root.receipt
                                .instances
                                .iter()
                                .map(|row| {
                                    let names = |xs: &[String]| {
                                        Value::Array(xs.iter().map(|name| text(name)).collect())
                                    };
                                    Value::Array(vec![
                                        module_value(&row.owner),
                                        names(&row.classes),
                                        names(&row.families),
                                    ])
                                })
                                .collect(),
                        ),
                    ]),
                },
                census,
            ]);
            let mut bytes = Vec::new();
            ciborium::ser::into_writer(&facts, &mut bytes).expect("owned execution observations");
            Sha256::digest(bytes).into()
        })
    }
    /// Compare completed output observations without substituting acquisitions.
    pub fn same_recorded_facts(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self.target == other.target
                && self.origin == other.origin
                && self.preview_sources == other.preview_sources
                && self.census == other.census
                && self.context.same_recorded_facts(&other.context))
    }

    pub fn same_authenticated_execution(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self.target == other.target
                && self.origin == other.origin
                && self.preview_sources == other.preview_sources
                && self.census == other.census
                && self.context.same_authenticated_context(&other.context))
    }

    /// Every origin authenticates its own driver before contributing its
    /// instance environment. This comparison never issues a new execution.
    pub fn agrees_on_private_preview<'a>(
        &self,
        others: impl Iterator<Item = &'a Self>,
        input: &SelectedTypeInterfaces,
    ) -> Result<bool, CompileError> {
        let Some((domain, root)) = self.complete_private_root() else {
            return Ok(false);
        };
        let baseline = self.context.display_projection_for_target(input, self)?;
        let instances = root
            .receipt
            .instances
            .iter()
            .map(|row| row.owner.clone())
            .collect::<BTreeSet<_>>();
        for other in others {
            let Some((other_domain, other_root)) = other.complete_private_root() else {
                return Ok(false);
            };
            if domain != other_domain
                || root.receipt.orphans != other_root.receipt.orphans
                || root.receipt.families != other_root.receipt.families
                || root.receipt.instances != other_root.receipt.instances
                || self.context.owner.facts.producer != other.context.owner.facts.producer
                || self.preview_sources != other.preview_sources
            {
                return Ok(false);
            }
            let candidate = other.context.display_projection_for_target(input, other)?;
            if !baseline.same_preview_environment(&candidate, input, &instances)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn complete_private_root(&self) -> Option<([u8; 32], &PrivateExecutionRoot)> {
        match (&self.census, &self.origin) {
            (OriginalInstanceCensus::Complete, OriginalExecutionOrigin::World(world)) => {
                Some((world.domain, world.private.as_ref()?))
            }
            _ => None,
        }
    }

    pub(crate) fn issue_ordinary_output(
        producer: &[u8],
        admission: &crate::artifacts::SourceEvidenceAdmission<'_>,
        issued: &crate::artifacts::AdmittedNativeTargetProducts,
    ) -> Result<Arc<Self>, CompileError> {
        let output = issued.output();
        if admission.exact().is_some() {
            return Err(failure(
                "ordinary execution evidence received exact source admission",
            ));
        }
        let evidence = admission.completed().view();
        let generated = evidence
            .modules
            .iter()
            .filter(|row| !row.boot && row.source == Path::new(crate::cache::GENERATED_SOURCE))
            .map(|row| identity(&row.unit, &row.module))
            .collect::<Vec<_>>();
        let [original_target] = generated.as_slice() else {
            return Err(failure(
                "ordinary execution evidence lacks its unique generated target",
            ));
        };
        let required = evidence
            .modules
            .iter()
            .filter(|row| !row.boot)
            .map(|row| identity(&row.unit, &row.module))
            .collect::<Vec<_>>();
        ExactDeclarationContext::prepare_issued_output(
            CanonicalProducerIdentity::from_producer_bytes(producer).sha256(),
            output,
            admission,
            original_target.clone(),
            &required,
        )?
        .finalize_native_target(issued)
    }
}

impl<'a> CompletedOriginalExecution<'a> {
    pub fn evidence(&self) -> &'a Arc<OriginalExecutionEvidence> {
        self.evidence
    }
    pub fn context(&self) -> &'a Arc<ExactDeclarationContext> {
        self.evidence.context()
    }
    pub fn target(&self) -> &'a ExactModuleIdentity {
        self.evidence.target()
    }
    pub(crate) fn original_display_projection(
        &self,
        input: &super::SelectedTypeInterfaces,
    ) -> Result<OriginalDisplayProjection, CompileError> {
        self.context()
            .display_projection_for_target(input, self.evidence)
    }
}

/// Private assembly under the actual ordinary or exact output issuer. This
/// draft cannot escape as completed evidence before native target finalization.
pub(super) struct OriginalExecutionDraft {
    pub(super) context: ExactDeclarationContext,
    target: ExactModuleIdentity,
    origin: OriginalExecutionOrigin,
    census: OriginalInstanceCensus,
}
impl OriginalExecutionDraft {
    pub(super) fn new(
        context: ExactDeclarationContext,
        target: ExactModuleIdentity,
        missing: Vec<ExactModuleIdentity>,
        origin: OriginalExecutionOrigin,
    ) -> Self {
        let missing = missing.into_iter().collect::<BTreeSet<_>>();
        let census = if missing.is_empty() {
            OriginalInstanceCensus::Complete
        } else {
            OriginalInstanceCensus::MissingOwners(missing.into_iter().collect::<Vec<_>>().into())
        };
        Self {
            context,
            target,
            origin,
            census,
        }
    }
    #[cfg(test)]
    pub(super) fn missing_owners(&self) -> &[ExactModuleIdentity] {
        match &self.census {
            OriginalInstanceCensus::Complete => &[],
            OriginalInstanceCensus::MissingOwners(owners) => owners,
        }
    }

    pub(super) fn finalize_native_target(
        self,
        issued: &crate::artifacts::AdmittedNativeTargetProducts,
    ) -> Result<Arc<OriginalExecutionEvidence>, CompileError> {
        let output = issued.output();
        let target = issued.target();
        if !target.matches_original_output(output) {
            return Err(failure(
                "original execution target belongs to another physical compiler output",
            ));
        }
        let completed = target.linked_native_target().ok_or_else(|| {
            failure("original execution target lacks its issued native completion")
        })?;
        let context = Arc::new(
            self.context
                .retain_native_target_custody(target)?
                .retain_linked_native_target(completed)?,
        );
        target
            .resolve()?
            .ensure_original_execution_custody(&context)?;
        let preview_sources = PreviewSources::capture(
            &self.target,
            context.compiler_source_support(),
            output.source_selection(),
        )?;
        Ok(Arc::new(OriginalExecutionEvidence {
            preview_sources,
            context,
            target: self.target,
            origin: self.origin,
            census: self.census,
            identity: OnceLock::new(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_census_canonicalizes_missing_obligations_without_issuing_evidence() {
        let a = identity("fixture", "A");
        let z = identity("fixture", "Z");
        let draft = OriginalExecutionDraft::new(
            ExactDeclarationContext::empty(),
            identity("fixture", "Target"),
            vec![z.clone(), a.clone(), z.clone()],
            OriginalExecutionOrigin::Independent,
        );
        assert_eq!(draft.missing_owners(), &[a, z]);
        assert!(draft
            .context
            .same_recorded_facts(&ExactDeclarationContext::empty()));
    }

    #[test]
    fn incomplete_error_retains_typed_target_and_census_through_classification() {
        let target = identity("fixture", "Target");
        let missing = vec![identity("fixture", "Missing")];
        let error = CompileError::from(IncompleteOriginalExecution {
            target: target.clone(),
            missing_owners: missing.clone().into(),
        });
        assert!(
            matches!(&error, CompileError::IncompleteOriginalExecution(cause)
            if cause.target() == &target && cause.missing_owners() == missing)
        );
        let envelope = crate::failclass::classify_compile(&error);
        assert!(
            matches!(envelope.cause, Some(crate::failclass::CompileFailureCause::IncompleteOriginalExecution {
            target: actual, missing_owners,
        }) if actual == target && missing_owners == missing)
        );
    }
}
