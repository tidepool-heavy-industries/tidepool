//! Compiled image projection of one issuer-owned linked target.

use super::super::admission::AuthorizedRetainedValue;
use super::*;
use tidepool_codegen::binding_table::WorldNativeSlotPermit;
use tidepool_codegen::prepared_program::{
    LiteralOwner, NativeDomainSelection, NativeExportRequest, PreparedNativeCode,
    ScopedNativeExport, SourceInstanceDomain, WorldNativeInstanceWitness,
};
use tidepool_repr::native_code::{
    NativeCodeBody, NativeCodeId, NativeCodeImport, NativeCodeRef, NativeRetainedRequirement,
};
use tidepool_toolchain::artifact_inventory::NativeGroupBinding;
use tidepool_toolchain::checked_cell::ExactCheckedItem;
use tidepool_toolchain::linked_native::{
    AcquiredNativeCode, AcquiredNativeImport, LinkedNativeTarget, LinkedNativeTargetImport,
    NativeCodeGrant, NativeOccurrenceId, RetainedSlotOwner,
};
use tidepool_toolchain::timing::{record_host_work, HostWorkCounter, InvocationTiming};

pub(in crate::session) struct RetainedNativeRequirement {
    leaf: NativeRetainedRequirement,
    owner: RetainedSlotOwner,
    global_index: u32,
    binding: tidepool_toolchain::artifact_inventory::ArtifactBinding,
    rep: RuntimeRep,
    entry_signature: Option<Signature>,
    required_evaluated: bool,
}
impl RetainedNativeRequirement {
    /// Assemble an unauthorized slot request; the linked target and checked
    /// execution must still authorize it before a value can be installed.
    pub(in crate::session) fn from_declaration(
        declaration: &tidepool_repr::execution_schema::GlobalDecl,
        signatures: &[Signature],
        leaf: NativeRetainedRequirement,
        owner: impl Into<RetainedSlotOwner>,
        global_index: u32,
        binding: tidepool_toolchain::artifact_inventory::ArtifactBinding,
    ) -> Result<Self, PreparedRuntimeError> {
        if declaration.identity != *leaf.identity()
            || declaration.required_generation != Some(leaf.generation())
        {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        Ok(Self {
            leaf,
            owner: owner.into(),
            global_index,
            binding,
            rep: declaration.rep,
            entry_signature: declaration
                .entry_signature
                .map(|id| {
                    signatures
                        .get(id.0 as usize)
                        .cloned()
                        .ok_or_else(|| PreparedRuntimeError::certified_target_owners())
                })
                .transpose()?,
            required_evaluated: declaration.required_evaluated,
        })
    }
}

/// A code-only membership loan. This cannot issue source or runtime authority.
pub(in crate::session) struct ClosedNativeDefinition<'a> {
    definitions: DefinitionsView<'a>,
}
impl ClosedNativeDefinition<'_> {
    pub(in crate::session) fn sites(&self) -> &[tidepool_repr::execution_schema::SiteRow] {
        self.definitions.sites()
    }
}
/// This loan is issued only while consuming an actual PACKAGE acquisition.
pub(in crate::session) struct ClosedPackageDefinition<'a> {
    code: &'a NativeCodeRef,
}
impl ClosedPackageDefinition<'_> {
    pub(in crate::session) fn sites(&self) -> &[tidepool_repr::execution_schema::SiteRow] {
        self.code.body().definitions().sites()
    }
}

/// Images borrow their bodies and ordered child choices from one linked owner.
/// Closed plans retain all dependencies. Checked plans start at direct imports.
/// They also hold every executable descendant, so the live permit
/// walk can stop at installed slots or expand fresh ones without compiling.
pub(in crate::session) struct NativeInstantiationPlan {
    linked: Arc<LinkedNativeTarget>,
    programs: Arc<DependencyImages>,
    preparation: ImagePreparation,
    target: Arc<CompiledProgram>,
    apply_support: ApplySupport,
}

type DependencyImages = BTreeMap<NativeCodeId, Arc<PreparedNativeCode>>;

enum ApplySupport {
    Absent,
    Pinned,
    Prepared(ApplySupportPlan),
}

impl ApplySupport {
    fn prepared(&self) -> Option<&ApplySupportPlan> {
        match self {
            Self::Prepared(plan) => Some(plan),
            Self::Absent | Self::Pinned => None,
        }
    }
}

/// The reduced compiler helpers and their exact slots in the issued target.
/// This image owns no invocation or mutable source selection.
struct ApplySupportPlan {
    image: Arc<CompiledProgram>,
    entry: ValueId,
    target_globals: Vec<usize>,
}

pub(in crate::session) struct ClosedInstantiationPlan {
    native: Arc<NativeInstantiationPlan>,
}
impl ClosedInstantiationPlan {
    pub(in crate::session) fn native(&self) -> &Arc<NativeInstantiationPlan> {
        &self.native
    }
    pub(in crate::session) fn prepare(
        compiled: &super::super::turn::CompiledTurn,
        registry: &ImageRegistry,
    ) -> Result<Self, PreparedRuntimeError> {
        Self::prepare_for_engine(compiled, registry, None)
    }
    pub(in crate::session) fn prepare_for_engine(
        compiled: &super::super::turn::CompiledTurn,
        registry: &ImageRegistry,
        engine: Option<&PreparedEngine>,
    ) -> Result<Self, PreparedRuntimeError> {
        Self::restrict(Arc::new(NativeInstantiationPlan::prepare_for_engine(
            &compiled.code(),
            registry,
            engine,
        )?))
    }
    pub(in crate::session) fn restrict(
        native: Arc<NativeInstantiationPlan>,
    ) -> Result<Self, PreparedRuntimeError> {
        if native.is_checked()
            || native
                .linked
                .imports()
                .iter()
                .any(|import| matches!(import, LinkedNativeTargetImport::RetainedCapture(_)))
            || native.programs.values().any(|program| {
                program
                    .code()
                    .imports()
                    .any(|import| matches!(import, NativeCodeImport::Retained(_)))
            })
        {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        BatchProgram::validate_closed(&native.closed_batch()?)
            .map_err(PreparedRuntimeError::Install)?;
        Ok(Self { native })
    }
    fn target_definition(&self) -> ClosedNativeDefinition<'_> {
        ClosedNativeDefinition {
            definitions: self.native.linked.prepared().definitions(),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum ImagePreparation {
    /// Reusable startup, prototype and renderer plans carry their own helpers.
    Closed,
    /// An immediate installation can use the current engine's permanent helper.
    ClosedWithPinnedSupport,
    Checked {
        apply_pinned: bool,
    },
}

impl NativeInstantiationPlan {
    pub(in crate::session) fn prepare_code(
        code: &super::super::turn::TurnCode<'_>,
        registry: &ImageRegistry,
    ) -> Result<Self, PreparedRuntimeError> {
        Self::prepare_for_engine(code, registry, None)
    }

    pub(in crate::session) fn prepare_for_engine(
        code: &super::super::turn::TurnCode<'_>,
        registry: &ImageRegistry,
        engine: Option<&PreparedEngine>,
    ) -> Result<Self, PreparedRuntimeError> {
        let certification = code
            .certification()
            .ok_or_else(PreparedRuntimeError::certified_target_owners)?;
        let checked = matches!(
            certification.purpose(),
            super::super::turn::TurnPurpose::Execution { .. }
        );
        let linked = certification
            .linked_target()
            .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
        if !Arc::ptr_eq(linked.prepared(), code.prepared_owner()) {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        let apply_pinned = engine.is_some_and(|e| e.apply_host.is_some());
        let mode = if checked {
            ImagePreparation::Checked { apply_pinned }
        } else if apply_pinned {
            ImagePreparation::ClosedWithPinnedSupport
        } else {
            ImagePreparation::Closed
        };
        Self::prepare_linked(linked, registry, mode)
    }

    pub(super) fn prepare_linked(
        linked: &Arc<LinkedNativeTarget>,
        registry: &ImageRegistry,
        mode: ImagePreparation,
    ) -> Result<Self, PreparedRuntimeError> {
        let mut programs = BTreeMap::new();
        if matches!(mode, ImagePreparation::Checked { .. }) {
            for slot in linked.imports() {
                if let LinkedNativeTargetImport::Code { acquired, .. } = slot {
                    Self::prepare_dependency(acquired.code(), registry, &mut programs)?;
                }
            }
        } else {
            for acquired in linked.acquired() {
                Self::prepare_dependency(acquired.code(), registry, &mut programs)?;
            }
        }
        let (owners, packages, sources) = Self::literal_inputs(
            linked.prepared().globals(),
            Self::target_imports(linked),
            &programs,
        )?;
        let target = CompiledProgram::prepare_target_code(
            linked.prepared(),
            &owners,
            &packages,
            &sources,
            registry,
        )
        .map_err(PreparedRuntimeError::Compile)?;
        let pinned = match mode {
            ImagePreparation::Closed => false,
            ImagePreparation::ClosedWithPinnedSupport => true,
            ImagePreparation::Checked { apply_pinned } => {
                Self::prepare_descendants(registry, &mut programs)?;
                apply_pinned
            }
        };
        let apply_support = Self::prepare_apply_support(linked, &programs, registry, pinned)?;
        Ok(Self {
            linked: Arc::clone(linked),
            programs: Arc::new(programs),
            preparation: mode,
            target,
            apply_support,
        })
    }

    // Walk only executable links. A complete subtree held by a direct
    // dependency needs no registry work. Cyclic members stay in this request's
    // table, since they cannot retain each other through strong references.
    fn prepare_descendants(
        registry: &ImageRegistry,
        programs: &mut DependencyImages,
    ) -> Result<(), PreparedRuntimeError> {
        enum Step {
            Visit(NativeCodeRef),
            Complete(Arc<PreparedNativeCode>),
        }
        let mut pending = programs
            .values()
            .map(|p| Step::Visit(p.code().clone()))
            .collect::<Vec<_>>();
        let mut visited = BTreeSet::new();
        while let Some(step) = pending.pop() {
            match step {
                Step::Complete(program) => program.retain_complete_children(programs),
                Step::Visit(code) => {
                    if !visited.insert(code.id()) {
                        continue;
                    }
                    Self::prepare_dependency(&code, registry, programs)?;
                    let program = &programs[&code.id()];
                    if program.prepared_children().is_some() {
                        continue;
                    }
                    pending.push(Step::Complete(program.clone()));
                    pending.extend(code.imports().filter_map(|slot| match slot {
                        NativeCodeImport::Code { code, .. } => Some(Step::Visit(code)),
                        NativeCodeImport::Retained(_) => None,
                    }));
                }
            }
        }
        Ok(())
    }

    fn prepare_dependency(
        code: &NativeCodeRef,
        registry: &ImageRegistry,
        programs: &mut DependencyImages,
    ) -> Result<(), PreparedRuntimeError> {
        if programs.contains_key(&code.id()) {
            return Ok(());
        }
        record_host_work(HostWorkCounter::NativeDependencyImageRequest, 1);
        let program = match registry
            .prepare_without_literal_imports(code)
            .map_err(PreparedRuntimeError::Compile)?
        {
            Some(program) => program,
            None => {
                let globals = code.body().definitions().globals();
                // A literal is part of its consumer's immutable image. Only a
                // closed byte producer may precede the physical slot walk.
                for (global, import) in globals.iter().zip(code.imports()) {
                    if global.rep != RuntimeRep::Address {
                        continue;
                    }
                    if let NativeCodeImport::Code { code: producer, .. } = import {
                        let definitions = producer.body().definitions();
                        if definitions.globals().is_empty()
                            && matches!(definitions.bindings(), [Group::NonRecursive(top)] if matches!(top.binding.rhs, HeapRhs::Bytes(_)))
                        {
                            Self::prepare_dependency(&producer, registry, programs)?;
                        }
                    }
                }
                let (owners, packages, sources) =
                    Self::literal_inputs(globals, code.imports(), programs)?;
                Arc::new(
                    PreparedNativeCode::prepare(
                        code.clone(),
                        &owners,
                        &packages,
                        &sources,
                        registry,
                    )
                    .map_err(PreparedRuntimeError::Compile)?,
                )
            }
        };
        programs.insert(code.id(), program);
        Ok(())
    }

    fn prepare_apply_support(
        linked: &LinkedNativeTarget,
        programs: &DependencyImages,
        registry: &ImageRegistry,
        pinned: bool,
    ) -> Result<ApplySupport, PreparedRuntimeError> {
        let Some(prepared) = linked.prepared().extract_apply_support()? else {
            return Ok(ApplySupport::Absent);
        };
        let target_globals = prepared
            .globals()
            .iter()
            .map(|global| {
                linked
                    .prepared()
                    .globals()
                    .iter()
                    .position(|original| original.identity == global.identity)
                    .ok_or_else(PreparedRuntimeError::certified_target_owners)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut imports = Vec::with_capacity(target_globals.len());
        let mut pending = Vec::new();
        for index in &target_globals {
            let LinkedNativeTargetImport::Code { acquired, value } = &linked.imports()[*index]
            else {
                return Err(PreparedRuntimeError::certified_target_owners());
            };
            pending.push(acquired.clone());
            imports.push(NativeCodeImport::Code {
                code: acquired.code().clone(),
                value: *value,
            });
        }
        // A package spelling alone cannot authorize a permanent root. Check
        // the actual closed package graph selected by the installing target.
        let mut visited = BTreeSet::new();
        while let Some(acquired) = pending.pop() {
            let code = acquired.code();
            let definitions = code.body().definitions();
            if !matches!(acquired.grant(), NativeCodeGrant::Package { .. })
                || !matches!(code.body(), NativeCodeBody::Package(_))
                || !definitions.sites().is_empty()
                || !definitions
                    .constructor_replies()
                    .iter()
                    .all(|(_, reply)| matches!(reply, ConstructorReply::Static(_)))
            {
                return Err(PreparedRuntimeError::certified_target_owners());
            }
            // Intrinsic constructor type facts carry no site authority. Keep
            // every acquired occurrence's grant and selected children distinct
            // even when another occurrence has equal immutable code.
            if !visited.insert((*acquired.closure().identity(), acquired.occurrence())) {
                continue;
            }
            for import in acquired.imports() {
                match import {
                    AcquiredNativeImport::Code { acquired, .. } => pending.push(acquired),
                    AcquiredNativeImport::Retained { .. } => {
                        return Err(PreparedRuntimeError::certified_target_owners());
                    }
                }
            }
        }
        // The engine already owns a permanent helper. Still check this
        // target's helpers and package selections before omitting codegen.
        if pinned {
            record_host_work(HostWorkCounter::NativeApplySupportPinned, 1);
            return Ok(ApplySupport::Pinned);
        }
        let (owners, packages, sources) =
            Self::literal_inputs(prepared.globals(), imports.into_iter(), programs)?;
        let image =
            CompiledProgram::prepare_target_code(&prepared, &owners, &packages, &sources, registry)
                .map_err(PreparedRuntimeError::Compile)?;
        record_host_work(HostWorkCounter::NativeApplySupportPrepared, 1);
        Ok(ApplySupport::Prepared(ApplySupportPlan {
            image,
            entry: prepared.entry(),
            target_globals,
        }))
    }
    fn target_imports(
        linked: &LinkedNativeTarget,
    ) -> impl ExactSizeIterator<Item = NativeCodeImport> + '_ {
        linked.imports().iter().map(|import| match import {
            LinkedNativeTargetImport::Code { acquired, value } => NativeCodeImport::Code {
                code: acquired.code().clone(),
                value: *value,
            },
            LinkedNativeTargetImport::RetainedCapture(requirement) => {
                NativeCodeImport::Retained(requirement.requirement().clone())
            }
        })
    }
    pub(super) fn is_checked(&self) -> bool {
        matches!(self.preparation, ImagePreparation::Checked { .. })
    }
    pub(in crate::session) fn matches_code(&self, code: &super::super::turn::TurnCode<'_>) -> bool {
        Arc::ptr_eq(self.linked.prepared(), code.prepared_owner())
            && code
                .certification()
                .and_then(|certification| certification.linked_target())
                .is_some_and(|linked| Arc::ptr_eq(linked, &self.linked))
    }
    /// Only checked bundles are tied to a live machine admission. A reusable
    /// closed bundle must install on a cold machine and carry no request sites.
    pub(super) fn can_bundle(&self) -> bool {
        match self.preparation {
            ImagePreparation::Checked { .. } => true,
            ImagePreparation::ClosedWithPinnedSupport => false,
            ImagePreparation::Closed => {
                self.linked.prepared().sites().is_empty()
                    && self
                        .programs
                        .values()
                        .all(|program| program.code().body().definitions().sites().is_empty())
            }
        }
    }
    pub(in crate::session) fn target_image(&self) -> &Arc<CompiledProgram> {
        &self.target
    }
    pub(in crate::session) fn images(&self) -> impl Iterator<Item = &Arc<CompiledProgram>> {
        std::iter::once(&self.target)
            .chain(
                self.apply_support
                    .prepared()
                    .into_iter()
                    .map(|support| &support.image),
            )
            .chain(self.programs.values().map(|program| program.image()))
    }
    fn literal_inputs(
        globals: &[tidepool_repr::execution_schema::GlobalDecl],
        imports: impl ExactSizeIterator<Item = NativeCodeImport>,
        literals: &DependencyImages,
    ) -> Result<
        (
            Vec<Option<LiteralOwner>>,
            BTreeMap<SymbolIdentity, PackageLiteral>,
            BTreeMap<SourceBinder, SourceLiteral>,
        ),
        PreparedRuntimeError,
    > {
        if globals.len() != imports.len() {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        let mut owners = Vec::with_capacity(globals.len());
        let mut packages = BTreeMap::new();
        let mut sources = BTreeMap::new();
        for (global, import) in globals.iter().zip(imports) {
            let NativeCodeImport::Code { code, value } = import else {
                owners.push(None);
                continue;
            };
            match code.body() {
                NativeCodeBody::Home(body) => {
                    let source = SourceBinder {
                        certificate: body.owner().certificate,
                        binder: global.identity.clone(),
                    };
                    owners.push(Some(LiteralOwner::Source {
                        certificate: source.certificate,
                        binder: source.binder.clone(),
                    }));
                    if let Some(image) = literals.get(&code.id()) {
                        if let Some(literal) = image.image().source_literals().remove(&source) {
                            if sources
                                .insert(source.clone(), literal.clone())
                                .is_some_and(|old| old != literal)
                            {
                                return Err(DemandError::DuplicateBinder(source).into());
                            }
                        }
                    }
                }
                NativeCodeBody::Package(body) => {
                    let owner = body.owner();
                    owners.push(Some(LiteralOwner::Package {
                        unit: owner.unit.clone(),
                        module: owner.module.clone(),
                        binder: global.identity.clone(),
                        interface_digest: owner.interface_sha256,
                    }));
                    if let Some(image) = literals.get(&code.id()) {
                        if let Some(literal) = image.package_literal(value) {
                            if packages
                                .insert(global.identity.clone(), literal.clone())
                                .is_some_and(|old| old != literal)
                            {
                                return Err(PreparedRuntimeError::certified_target_owners());
                            }
                        }
                    }
                }
            }
        }
        Ok((owners, packages, sources))
    }
    fn closed_batch(&self) -> Result<Vec<BatchProgram>, PreparedRuntimeError> {
        let indices = self
            .programs
            .keys()
            .enumerate()
            .map(|(index, id)| (*id, index))
            .collect::<BTreeMap<_, _>>();
        let imports = |edges: Vec<NativeCodeImport>| {
            edges
                .into_iter()
                .map(|edge| match edge {
                    NativeCodeImport::Code { code, value } => Ok(BatchImport::Source {
                        group: *indices
                            .get(&code.id())
                            .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?,
                        binding: value,
                    }),
                    NativeCodeImport::Retained(_) => {
                        Err(PreparedRuntimeError::certified_target_owners())
                    }
                })
                .collect::<Result<Vec<_>, _>>()
        };
        let mut batch = self
            .programs
            .values()
            .map(|program| {
                Ok(BatchProgram {
                    image: program.image().clone(),
                    imports: imports(program.code().imports().collect())?,
                })
            })
            .collect::<Result<Vec<_>, PreparedRuntimeError>>()?;
        batch.push(BatchProgram {
            image: self.target.clone(),
            imports: imports(Self::target_imports(&self.linked).collect())?,
        });
        if let Some(support) = self.apply_support.prepared() {
            let target_imports = Self::target_imports(&self.linked).collect::<Vec<_>>();
            batch.push(BatchProgram {
                image: Arc::clone(&support.image),
                imports: imports(
                    support
                        .target_globals
                        .iter()
                        .map(|index| target_imports[*index].clone())
                        .collect(),
                )?,
            });
        }
        Ok(batch)
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct NativeOccurrence {
    program: NativeCodeId,
    domain: SourceInstanceDomain,
}

enum ScopedNativeSlot {
    Local {
        occurrence: NativeOccurrence,
        acquired: AcquiredNativeCode,
        value: ValueId,
    },
    Retained(AuthorizedRetainedValue),
}

fn same_import_destinations(left: &[ScopedNativeSlot], right: &[ScopedNativeSlot]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| match (left, right) {
                (
                    ScopedNativeSlot::Local {
                        occurrence: left,
                        value: left_value,
                        ..
                    },
                    ScopedNativeSlot::Local {
                        occurrence: right,
                        value: right_value,
                        ..
                    },
                ) => left == right && left_value == right_value,
                (ScopedNativeSlot::Retained(left), ScopedNativeSlot::Retained(right)) => {
                    left.value().handle == right.value().handle
                }
                _ => false,
            })
}

/// One install's selection from the actual binding view. Reusable code does
/// not retain this observation or its existing physical instance leases.
pub(in crate::session) struct NativeInstantiation {
    plan: Arc<NativeInstantiationPlan>,
    programs: Arc<DependencyImages>,
    anchors: BTreeMap<NativeOccurrence, NativeInstanceLease>,
    native_anchors: BTreeMap<NativeOccurrence, WorldNativeInstanceWitness>,
    native_permits: BTreeMap<(NativeOccurrence, ValueId), WorldNativeSlotPermit>,
    fresh: BTreeMap<NativeOccurrence, FreshNativeOccurrence>,
    target_imports: Vec<ScopedNativeSlot>,
    retained_obligations: Vec<AuthorizedRetainedValue>,
    expected_execution: Option<(ExactCheckedItem, [u8; 32])>,
}

/// Fresh physical code retains both its resolved imports and every acquisition
/// whose source grant must be checked before installation.
struct FreshNativeOccurrence {
    imports: Vec<ScopedNativeSlot>,
    acquisitions: BTreeSet<NativeOccurrenceId>,
}

/// Runtime source evidence selected from the current admitted output. Fresh
/// closed package code belongs to this installing operation; domain selection
/// does not replace the source transaction's actual prerequisite admission.
pub(in crate::session) struct NativeInstallationSources {
    target: NativeSourceCustody,
    homes: BTreeMap<NativeGroupBinding, NativeInstallationSource>,
    package_origin: super::super::resident::CapturedSourceOrigin,
}

pub(in crate::session) enum NativeInstallationSource {
    Current(NativeSourceCustody),
    Historical(super::super::resident::HistoricalNativeSourceChoice),
}

/// Only a resolved fresh selection can lend these source prerequisites.
pub(in crate::session) struct SelectedHistoricalNativeSources {
    originals: Vec<Arc<super::super::RuntimeOriginalSource>>,
}

impl SelectedHistoricalNativeSources {
    pub(in crate::session) fn is_empty(&self) -> bool {
        self.originals.is_empty()
    }

    pub(in crate::session) fn originals(
        &self,
    ) -> impl Iterator<Item = Arc<super::super::RuntimeOriginalSource>> + '_ {
        self.originals.iter().cloned()
    }
}

impl NativeInstantiation {
    pub(in crate::session) fn historical_source_admission(
        &self,
        sources: &NativeInstallationSources,
    ) -> Result<SelectedHistoricalNativeSources, PreparedRuntimeError> {
        let mut originals = Vec::new();
        for (native, occurrence) in &self.fresh {
            for acquired in &occurrence.acquisitions {
                let NativeOccurrenceId::Home(binding) = acquired else {
                    continue;
                };
                if let NativeInstallationSource::Historical(choice) = &sources.homes[binding] {
                    if choice.needs_source() {
                        let Some(source) = choice.original()? else {
                            return Err(self.missing_historical_source(native.program, *acquired));
                        };
                        if !originals.iter().any(|held| Arc::ptr_eq(held, source)) {
                            originals.push(source.clone());
                        }
                    }
                }
            }
        }
        Ok(SelectedHistoricalNativeSources { originals })
    }

    #[track_caller]
    fn missing_historical_source(
        &self,
        code: NativeCodeId,
        acquired: NativeOccurrenceId,
    ) -> PreparedRuntimeError {
        let owner = self.plan.linked.acquired().find_map(|selected| {
            if selected.occurrence() != acquired {
                return None;
            }
            match selected.grant() {
                NativeCodeGrant::Home { product, .. } => Some(product.owner().clone()),
                NativeCodeGrant::Package { .. } => None,
            }
        });
        PreparedRuntimeError::missing_historical_source(
            acquired,
            code,
            owner,
            self.programs[&code].code().body().definitions().sites(),
        )
    }
}

impl NativeInstallationSources {
    pub(in crate::session) fn current(
        plan: &NativeInstantiationPlan,
        current: &super::super::turn::CurrentNativeSources<'_>,
    ) -> Result<Self, PreparedRuntimeError> {
        let (target, package_origin) = current.target_and_package_origin(&plan.linked)?;
        // Equal executable identity never substitutes an acquired source grant.
        let homes = plan
            .linked
            .acquired_homes()
            .map(|(binding, acquired)| Ok((binding, current.group(&plan.linked, &acquired)?)))
            .collect::<Result<_, PreparedRuntimeError>>()?;
        Ok(Self {
            target,
            homes,
            package_origin,
        })
    }
    pub(in crate::session) fn closed(
        plan: &ClosedInstantiationPlan,
        origin: &super::super::resident::CapturedSourceOrigin,
    ) -> Self {
        Self {
            target: origin.for_closed_definition(plan.target_definition()),
            package_origin: origin.clone(),
            homes: plan
                .native
                .linked
                .acquired_homes()
                .map(|(binding, acquired)| {
                    (
                        binding,
                        NativeInstallationSource::Current(origin.for_closed_definition(
                            ClosedNativeDefinition {
                                definitions: acquired.code().body().definitions(),
                            },
                        )),
                    )
                })
                .collect(),
        }
    }
}

impl NativeInstantiationPlan {
    fn authorize_retained_imports(
        expected_execution: Option<(&ExactCheckedItem, [u8; 32])>,
        linked: &Arc<LinkedNativeTarget>,
        owner: &AcquiredNativeCode,
        retained: &mut impl FnMut(
            &Arc<RetainedNativeRequirement>,
        ) -> Result<AuthorizedRetainedValue, PreparedRuntimeError>,
    ) -> Result<Vec<AuthorizedRetainedValue>, PreparedRuntimeError> {
        let mut authorized = Vec::new();
        let definitions = owner.code().body().definitions();
        if definitions.globals().len() != owner.imports().len() {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        for (global_index, (declaration, import)) in definitions
            .globals()
            .iter()
            .zip(owner.imports())
            .enumerate()
        {
            if let AcquiredNativeImport::Retained {
                requirement: leaf,
                binding,
            } = import
            {
                let requirement = Arc::new(RetainedNativeRequirement::from_declaration(
                    declaration,
                    definitions.signatures(),
                    leaf,
                    owner.clone(),
                    u32::try_from(global_index)
                        .map_err(|_| PreparedRuntimeError::certified_target_owners())?,
                    binding,
                )?);
                authorized.push(Self::resolve_retained(
                    expected_execution,
                    linked,
                    &requirement,
                    retained,
                )?);
            }
        }
        Ok(authorized)
    }

    fn resolve_retained(
        expected_execution: Option<(&ExactCheckedItem, [u8; 32])>,
        linked: &Arc<LinkedNativeTarget>,
        requirement: &Arc<RetainedNativeRequirement>,
        retained: &mut impl FnMut(
            &Arc<RetainedNativeRequirement>,
        ) -> Result<AuthorizedRetainedValue, PreparedRuntimeError>,
    ) -> Result<AuthorizedRetainedValue, PreparedRuntimeError> {
        let Some((item, admission_digest)) = expected_execution else {
            return Err(PreparedRuntimeError::certified_target_owners());
        };
        let authorized = retained(requirement)?;
        if !authorized.matches_slot(item, admission_digest, linked, requirement) {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        Ok(authorized)
    }

    pub(in crate::session) fn linked(&self) -> &Arc<LinkedNativeTarget> {
        &self.linked
    }

    pub(in crate::session) fn target_constructors(
        &self,
    ) -> impl Iterator<Item = &tidepool_repr::execution_schema::ConstructorDecl> + Clone {
        self.target.constructor_declarations()
    }
    pub(in crate::session) fn dependency_constructors(
        &self,
    ) -> impl Iterator<Item = &tidepool_repr::execution_schema::ConstructorDecl> {
        self.linked.dependency_constructors()
    }
    fn scoped_slots(
        expected_execution: Option<(&ExactCheckedItem, [u8; 32])>,
        linked: &Arc<LinkedNativeTarget>,
        caller: SourceInstanceDomain,
        definitions: DefinitionsView<'_>,
        owner: &AcquiredNativeCode,
        selection: &NativeDomainSelection,
        retained: &mut impl FnMut(
            &Arc<RetainedNativeRequirement>,
        ) -> Result<AuthorizedRetainedValue, PreparedRuntimeError>,
    ) -> Result<Vec<ScopedNativeSlot>, PreparedRuntimeError> {
        let imports = owner.imports();
        if definitions.globals().len() != imports.len() {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        definitions
            .globals()
            .iter()
            .zip(imports)
            .enumerate()
            .map(|(global_index, (declaration, import))| match import {
                AcquiredNativeImport::Code { acquired, value } => {
                    Self::scoped_code(caller, acquired, value, selection)
                }
                AcquiredNativeImport::Retained {
                    requirement: leaf,
                    binding,
                } => {
                    let requirement = Arc::new(RetainedNativeRequirement::from_declaration(
                        declaration,
                        definitions.signatures(),
                        leaf,
                        owner.clone(),
                        u32::try_from(global_index)
                            .map_err(|_| PreparedRuntimeError::certified_target_owners())?,
                        binding,
                    )?);
                    let authorized =
                        Self::resolve_retained(expected_execution, linked, &requirement, retained)?;
                    Ok(ScopedNativeSlot::Retained(authorized))
                }
            })
            .collect()
    }
    fn scoped_code(
        caller: SourceInstanceDomain,
        acquired: AcquiredNativeCode,
        value: ValueId,
        selection: &NativeDomainSelection,
    ) -> Result<ScopedNativeSlot, PreparedRuntimeError> {
        let code = acquired.code();
        let domain = match acquired.home_code_owner() {
            Some(owner) => selection.domain_for_owner(caller, owner)?,
            None => caller,
        };
        Ok(ScopedNativeSlot::Local {
            occurrence: NativeOccurrence {
                program: code.id(),
                domain,
            },
            acquired,
            value,
        })
    }
    pub(in crate::session) fn instantiate(
        self: &Arc<Self>,
        expected_execution: Option<(&ExactCheckedItem, [u8; 32])>,
        selection: NativeDomainSelection,
        mut native_slot: impl FnMut(
            &NativeExportRequest,
            Option<&NativeInstanceLease>,
        ) -> Result<
            (WorldNativeSlotPermit, Option<WorldNativeInstanceWitness>),
            PreparedRuntimeError,
        >,
        mut retained: impl FnMut(
            &Arc<RetainedNativeRequirement>,
        ) -> Result<AuthorizedRetainedValue, PreparedRuntimeError>,
    ) -> Result<NativeInstantiation, PreparedRuntimeError> {
        let definitions = self.linked.prepared().definitions();
        if definitions.globals().len() != self.linked.imports().len() {
            return Err(PreparedRuntimeError::certified_target_owners());
        }
        let mut covered_entry_slots = BTreeMap::new();
        let target_imports = definitions
            .globals()
            .iter()
            .zip(self.linked.imports())
            .map(|(declaration, import)| match import {
                LinkedNativeTargetImport::Code { acquired, value } => {
                    Self::scoped_code(selection.current(), acquired.clone(), *value, &selection)
                }
                LinkedNativeTargetImport::RetainedCapture(capture) => {
                    let entry_owner = capture
                        .entry_owner()
                        .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
                    let requirement = Arc::new(RetainedNativeRequirement::from_declaration(
                        declaration,
                        definitions.signatures(),
                        capture.requirement().clone(),
                        entry_owner.owner().clone(),
                        entry_owner.global_index(),
                        entry_owner.binding(),
                    )?);
                    let authorized = Self::resolve_retained(
                        expected_execution,
                        &self.linked,
                        &requirement,
                        &mut retained,
                    )?;
                    if entry_owner.owner().home().is_some_and(|owner| {
                        Some(owner.occurrence()) == self.linked.entry_occurrence()
                    }) {
                        covered_entry_slots.insert(
                            entry_owner.global_index(),
                            (entry_owner.binding(), capture.requirement().clone()),
                        );
                    }
                    Ok(ScopedNativeSlot::Retained(authorized))
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut pending = target_imports
            .iter()
            .filter_map(|slot| match slot {
                ScopedNativeSlot::Local {
                    occurrence,
                    acquired,
                    value,
                } => Some((*occurrence, acquired.clone(), *value)),
                ScopedNativeSlot::Retained(_) => None,
            })
            .collect::<Vec<_>>();
        let mut visited = BTreeSet::new();
        let mut programs = Arc::clone(&self.programs);
        let mut anchors = BTreeMap::new();
        let mut native_anchors = BTreeMap::new();
        let mut native_permits = BTreeMap::new();
        let mut fresh = BTreeMap::<NativeOccurrence, FreshNativeOccurrence>::new();
        while let Some((occurrence, acquired, value)) = pending.pop() {
            if !visited.insert((acquired.occurrence(), occurrence.domain)) {
                continue;
            }
            let program = programs
                .get(&occurrence.program)
                .ok_or_else(PreparedRuntimeError::certified_target_owners)?;
            let binding = program.code().id();
            let anchor = selection
                .roots()
                .range(
                    ScopedNativeExport {
                        domain: occurrence.domain,
                        binding,
                        value: ValueId(0),
                    }..,
                )
                .next()
                .and_then(|(key, lease)| {
                    (key.domain == occurrence.domain && key.binding == binding).then_some(lease)
                });
            let request = program
                .request(occurrence.domain, value)
                .map_err(PreparedRuntimeError::Install)?;
            let (permit, witness) = native_slot(&request, anchor)?;
            if anchor.is_some() && witness.is_none() {
                return Err(PreparedRuntimeError::certified_target_owners());
            }
            native_permits.insert((occurrence, value), permit);
            let anchored = witness.is_some();
            if let Some(witness) = witness {
                native_anchors.insert(occurrence, witness);
            }
            if let Some(anchor) = anchor {
                anchors.insert(occurrence, anchor.clone());
            }
            if anchored {
                record_host_work(HostWorkCounter::NativeSlotAnchorHit, 1);
                continue;
            }
            let imports = Self::scoped_slots(
                expected_execution,
                &self.linked,
                occurrence.domain,
                program.code().body().definitions(),
                &acquired,
                &selection,
                &mut retained,
            )?;
            // Descend only past a vacant slot. Resolution has no image
            // registry and cannot elect or wait for a compiler.
            let parent = Arc::clone(program);
            for child in parent.prepared_children().unwrap_or_default() {
                let id = child.code().id();
                if !programs.contains_key(&id) {
                    Arc::make_mut(&mut programs).insert(id, child.clone());
                }
            }
            pending.extend(imports.iter().filter_map(|slot| match slot {
                ScopedNativeSlot::Local {
                    occurrence,
                    acquired,
                    value,
                } => Some((*occurrence, acquired.clone(), *value)),
                ScopedNativeSlot::Retained(_) => None,
            }));
            match fresh.entry(occurrence) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(FreshNativeOccurrence {
                        imports,
                        acquisitions: BTreeSet::from([acquired.occurrence()]),
                    });
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    entry.get_mut().acquisitions.insert(acquired.occurrence());
                    if !same_import_destinations(&entry.get().imports, &imports) {
                        return Err(PreparedRuntimeError::certified_target_owners());
                    }
                }
            }
        }
        // Existing physical code keeps its installed child destinations.
        // Authorizing another acquisition must not instantiate those children
        // again. The actual linked owner still supplies every retained import
        // obligation, including descendants behind an anchored parent.
        let mut bound = fresh
            .values()
            .flat_map(|occurrence| &occurrence.acquisitions)
            .copied()
            .collect::<BTreeSet<_>>();
        if let Some((entry_occurrence, entry_owner)) = self
            .linked
            .entry_occurrence()
            .and_then(|occurrence| self.linked.get(occurrence).map(|owner| (occurrence, owner)))
        {
            let expected_entry_slots = entry_owner
                .imports()
                .enumerate()
                .filter_map(|(index, import)| match import {
                    AcquiredNativeImport::Retained {
                        requirement,
                        binding,
                    } => u32::try_from(index)
                        .ok()
                        .map(|slot| (slot, (binding, requirement))),
                    AcquiredNativeImport::Code { .. } => None,
                })
                .collect::<BTreeMap<_, _>>();
            if covered_entry_slots == expected_entry_slots {
                bound.insert(entry_occurrence);
            }
        }
        let mut retained_obligations = Vec::new();
        for (_, acquired) in self
            .linked
            .acquired_homes()
            .filter(|(_, acquired)| !bound.contains(&acquired.occurrence()))
        {
            retained_obligations.extend(Self::authorize_retained_imports(
                expected_execution,
                &self.linked,
                &acquired,
                &mut retained,
            )?);
        }
        let requested = fresh
            .values()
            .flat_map(|occurrence| &occurrence.imports)
            .chain(&target_imports)
            .filter_map(|slot| match slot {
                ScopedNativeSlot::Local {
                    occurrence, value, ..
                } => Some((*occurrence, *value)),
                ScopedNativeSlot::Retained(_) => None,
            })
            .collect::<BTreeSet<_>>();
        for (occurrence, value) in requested {
            if native_permits.contains_key(&(occurrence, value)) {
                continue;
            }
            let program = &programs[&occurrence.program];
            let request = program
                .request(occurrence.domain, value)
                .map_err(PreparedRuntimeError::Install)?;
            let (permit, witness) = native_slot(&request, anchors.get(&occurrence))?;
            if witness.as_ref().map(|w| w.instance())
                != native_anchors.get(&occurrence).map(|w| w.instance())
            {
                return Err(PreparedRuntimeError::certified_target_owners());
            }
            native_permits.insert((occurrence, value), permit);
        }
        let resolved = NativeInstantiation {
            plan: self.clone(),
            programs,
            anchors,
            native_anchors,
            native_permits,
            fresh,
            target_imports,
            retained_obligations,
            expected_execution: expected_execution.map(|(item, digest)| (item.clone(), digest)),
        };
        if tracing::enabled!(target: "tidepool_runtime::prepared", tracing::Level::DEBUG) {
            resolved.trace_source_imports();
        }
        Ok(resolved)
    }
}

impl RetainedNativeRequirement {
    pub(in crate::session) fn owner(&self) -> &RetainedSlotOwner {
        &self.owner
    }
    pub(in crate::session) fn global_index(&self) -> u32 {
        self.global_index
    }
    pub(in crate::session) fn binding(
        &self,
    ) -> tidepool_toolchain::artifact_inventory::ArtifactBinding {
        self.binding
    }
    pub(in crate::session) fn leaf(&self) -> &NativeRetainedRequirement {
        &self.leaf
    }
    pub(in crate::session) fn identity(&self) -> &SymbolIdentity {
        self.leaf.identity()
    }
    pub(in crate::session) fn generation(&self) -> u64 {
        self.leaf.generation()
    }
}

impl NativeInstantiation {
    fn resolved_slots(&self) -> impl Iterator<Item = &ScopedNativeSlot> {
        self.fresh
            .values()
            .flat_map(|occurrence| &occurrence.imports)
            .chain(&self.target_imports)
    }

    /// Observe the actual resolved slots, including hits on a live instance
    /// where the image registry sees no request. This precedes installation.
    fn trace_source_imports(&self) {
        use tidepool_repr::native_code::DiagnosticDigest;

        let target_image_instance = self.plan.target.image_instance_id();
        let mut source_imports_resolved = 0u64;
        for slot in self.resolved_slots() {
            let ScopedNativeSlot::Local {
                acquired,
                occurrence,
                value,
            } = slot
            else {
                continue;
            };
            let NativeCodeBody::Home(group) = acquired.code().body() else {
                continue;
            };
            let owner = group.owner();
            tracing::debug!(target: "tidepool_runtime::prepared",
                schema = 2, target_image_instance,
                group_unit = owner.unit, group_module = owner.module,
                group_certificate_sha256 = %DiagnosticDigest(&owner.certificate.0),
                group_fragment_sha256 = %DiagnosticDigest(group.fragment_sha256()),
                original_ordinal = group.original_ordinal(),
                acquired = ?acquired.occurrence(), domain = ?occurrence.domain, value = value.0,
                "certified source import resolved");
            source_imports_resolved += 1;
        }
        tracing::debug!(target: "tidepool_runtime::prepared",
            schema = 2, target_image_instance, source_imports_resolved,
            "certified source import resolution complete");
    }

    pub(in crate::session) fn plan(&self) -> &NativeInstantiationPlan {
        &self.plan
    }

    pub(in crate::session) fn shares_plan(&self, plan: &Arc<NativeInstantiationPlan>) -> bool {
        Arc::ptr_eq(&self.plan, plan)
    }

    pub(in crate::session) fn retained_values(
        &self,
    ) -> impl Iterator<Item = &AuthorizedRetainedValue> {
        self.resolved_slots()
            .filter_map(|slot| match slot {
                ScopedNativeSlot::Retained(authorized) => Some(authorized),
                ScopedNativeSlot::Local { .. } => None,
            })
            .chain(&self.retained_obligations)
    }
}

impl PreparedEngine {
    pub(in crate::session) fn install_native_turn(
        &mut self,
        instantiation: &NativeInstantiation,
        sources: &NativeInstallationSources,
        bindings: &BindingTable,
        scopes: &tidepool_codegen::scope::ScopeTree,
        scope: tidepool_codegen::scope::ScopeId,
    ) -> Result<CertifiedTurnInstall, PreparedRuntimeError> {
        let plan = &instantiation.plan;
        if matches!(plan.apply_support, ApplySupport::Pinned) && self.apply_host.is_none() {
            return Err(PreparedRuntimeError::SourceScopeAdmission);
        }
        for authorized in instantiation.retained_values() {
            let Some((item, digest)) = &instantiation.expected_execution else {
                return Err(PreparedRuntimeError::certified_target_owners());
            };
            if !authorized.matches_slot(item, *digest, &plan.linked, authorized.requirement()) {
                return Err(PreparedRuntimeError::certified_target_owners());
            }
            let requirement = authorized.requirement();
            let capture = authorized.value();
            let entry = bindings
                .get(capture.id)
                .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
            if entry.value.identity != *requirement.identity()
                || entry.module
                    != super::super::SessionModule::val(tidepool_repr::Generation(
                        requirement.generation(),
                    ))
                || entry.value.handle != capture.handle
                || capture.identity != *requirement.identity()
                || capture.generation != requirement.generation()
                || capture.handle.rep() != requirement.rep
                || self.machine.prepared_handle_of(capture.handle.raw()) != Some(capture.handle)
                || requirement.entry_signature.is_some()
            {
                return Err(PreparedRuntimeError::certified_target_owners());
            }
            if requirement.required_evaluated
                && !self
                    .machine
                    .handle_is_evaluated(capture.handle)
                    .map_err(PreparedRuntimeError::Install)?
            {
                return Err(PreparedRuntimeError::certified_target_owners());
            }
        }
        // Resolution retains weak choices, including observed vacancies. Check
        // them under the final source/snapshot admission before staging a batch;
        // a caller cannot turn an intervening sibling install into a duplicate.
        for ((occurrence, _), permit) in &instantiation.native_permits {
            if !bindings.validate_native_slot_permit(scopes, scope, permit) {
                return Err(PreparedRuntimeError::SourceScopeAdmission);
            }
            let observed = self
                .machine
                .lookup_world_native_slot(permit, instantiation.anchors.get(occurrence))
                .map_err(PreparedRuntimeError::Install)?;
            let expected = instantiation.native_anchors.get(occurrence);
            if observed.as_ref().map(|witness| witness.instance())
                != expected.map(|witness| witness.instance())
            {
                return Err(PreparedRuntimeError::SourceScopeAdmission);
            }
            if let Some(witness) = expected {
                self.machine
                    .validate_world_native_witness(witness, permit)
                    .map_err(PreparedRuntimeError::Install)?;
            }
        }
        let fresh = instantiation.fresh.keys().copied().collect::<Vec<_>>();
        let remapped = fresh
            .iter()
            .enumerate()
            .map(|(index, occurrence)| (*occurrence, index))
            .collect::<BTreeMap<_, _>>();
        let requested = instantiation
            .resolved_slots()
            .filter_map(|slot| match slot {
                ScopedNativeSlot::Local {
                    occurrence, value, ..
                } => Some((*occurrence, *value)),
                ScopedNativeSlot::Retained(_) => None,
            })
            .collect::<BTreeSet<_>>();
        // Resolve historical source custody before acquiring any mutable native
        // resources. A retained code row cannot become current merely because
        // this target installs equal code. Anchored occurrences are absent from
        // fresh and keep their original ProgramFacts; closed installation supplies
        // its own origin.
        let source_selection =
            InvocationTiming::start_scoped("runtime.native_source_custody", "source_selection");
        let program_sources = fresh
            .iter()
            .map(|occurrence| {
                let program = &instantiation.programs[&occurrence.program];
                let mut merged = NativeSourceCustody::default();
                for acquired in &instantiation.fresh[occurrence].acquisitions {
                    let source = match acquired {
                        NativeOccurrenceId::Home(binding) => match &sources.homes[binding] {
                            NativeInstallationSource::Current(current) => Some(current.clone()),
                            NativeInstallationSource::Historical(choice) => choice.custody()?,
                        },
                        NativeOccurrenceId::Package { .. } => {
                            let selected = plan
                                .linked
                                .get(*acquired)
                                .ok_or_else(PreparedRuntimeError::certified_target_owners)?;
                            record_host_work(HostWorkCounter::NativePackageSourceSelection, 1);
                            Some(sources.package_origin.for_closed_package_definition(
                                ClosedPackageDefinition {
                                    code: selected.code(),
                                },
                            ))
                        }
                    };
                    match source {
                        Some(source) => merged.merge(&source),
                        None if program.code().body().definitions().sites().is_empty() => {}
                        None => {
                            return Err(instantiation
                                .missing_historical_source(occurrence.program, *acquired));
                        }
                    }
                }
                Ok((*occurrence, merged))
            })
            .collect::<Result<BTreeMap<_, _>, PreparedRuntimeError>>();
        source_selection.finish(program_sources.is_ok());
        let program_sources = program_sources?;
        let mut late_roots = Vec::<NativeInstanceLease>::new();
        let mut native_slots = Vec::with_capacity(instantiation.native_permits.len());
        let result = (|| {
            let mut attachments = Vec::new();
            let mut existing = BTreeMap::new();
            let mut requests = Vec::new();
            for (occurrence, value) in requested {
                let program = &instantiation.programs[&occurrence.program];
                let contract = program
                    .image()
                    .export_contract(value)
                    .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
                let permit = instantiation
                    .native_permits
                    .get(&(occurrence, value))
                    .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
                if let Some(witness) = instantiation.native_anchors.get(&occurrence) {
                    let held = self
                        .programs
                        .get(&witness.instance().program())
                        .ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
                    let Some(NativeProgramCode::Dependency { code: held_code }) = &held.code_owner
                    else {
                        return Err(PreparedRuntimeError::certified_target_owners());
                    };
                    if held_code.code().id() != program.code().id()
                        || !Arc::ptr_eq(&held.definitions, program.image().definition_facts())
                    {
                        return Err(PreparedRuntimeError::certified_target_owners());
                    }
                }
                if contract.rep == RuntimeRep::Address {
                    continue;
                }
                if let Some(witness) = instantiation.native_anchors.get(&occurrence) {
                    let attachment =
                        match bindings.retained_world_native_attachment(permit, witness) {
                            Some(held) => held,
                            None => {
                                let issued = self
                                    .machine
                                    .retain_world_native_export(witness, permit)
                                    .map_err(PreparedRuntimeError::Install)?;
                                late_roots.push(issued.lease().clone());
                                issued
                            }
                        };
                    existing.insert((occurrence, value), attachment.lease().clone());
                    attachments.push(attachment);
                } else {
                    requests.push(BatchLeaseRequest::new(
                        remapped[&occurrence],
                        permit.request().clone(),
                    ));
                }
            }
            let imports = |slots: &[ScopedNativeSlot]| -> Result<Vec<_>, PreparedRuntimeError> {
                slots
                    .iter()
                    .map(|slot| match slot {
                        ScopedNativeSlot::Local {
                            occurrence, value, ..
                        } => {
                            if let Some(lease) = existing.get(&(*occurrence, *value)) {
                                Ok(BatchImport::Existing {
                                    handle: lease.handle(),
                                    entry_signature: lease.entry_signature().cloned(),
                                })
                            } else if let Some(witness) =
                                instantiation.native_anchors.get(occurrence)
                            {
                                let permit = instantiation
                                    .native_permits
                                    .get(&(*occurrence, *value))
                                    .ok_or_else(|| {
                                        PreparedRuntimeError::certified_target_owners()
                                    })?;
                                self.machine
                                    .world_native_literal_import(witness, permit)
                                    .map_err(PreparedRuntimeError::Install)
                            } else {
                                Ok(BatchImport::Source {
                                    group: *remapped.get(occurrence).ok_or_else(|| {
                                        PreparedRuntimeError::certified_target_owners()
                                    })?,
                                    binding: *value,
                                })
                            }
                        }
                        ScopedNativeSlot::Retained(authorized) => {
                            let capture = authorized.value();
                            Ok(BatchImport::Existing {
                                handle: capture.handle,
                                entry_signature: None,
                            })
                        }
                    })
                    .collect()
            };
            let mut batch = fresh
                .iter()
                .map(|occurrence| {
                    Ok(BatchProgram {
                        image: Arc::clone(instantiation.programs[&occurrence.program].image()),
                        imports: imports(&instantiation.fresh[occurrence].imports)?,
                    })
                })
                .collect::<Result<Vec<_>, PreparedRuntimeError>>()?;
            batch.push(BatchProgram {
                image: Arc::clone(&plan.target),
                imports: imports(&instantiation.target_imports)?,
            });
            let support = self
                .apply_host
                .is_none()
                .then_some(plan.apply_support.prepared())
                .flatten();
            if let Some(support) = support {
                let slots = support
                    .target_globals
                    .iter()
                    .map(|index| {
                        imports(std::slice::from_ref(&instantiation.target_imports[*index]))
                    })
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .flatten()
                    .collect();
                batch.push(BatchProgram {
                    image: Arc::clone(&support.image),
                    imports: slots,
                });
            }
            let source_assembly =
                InvocationTiming::start_scoped("runtime.native_source_custody", "direct_facts");
            let make_facts = |occurrence: Option<NativeOccurrence>| -> Result<ProgramFacts, PreparedRuntimeError> {
                let (mut facts, imports) = match occurrence {
                    Some(occurrence) => {
                        let program = &instantiation.programs[&occurrence.program];
                        let mut facts = ProgramFacts::from_image(program.image(), None);
                        facts.native_sources = program_sources[&occurrence].clone();
                        facts.code_owner = Some(NativeProgramCode::Dependency { code: Arc::clone(program) });
                        (facts, &instantiation.fresh[&occurrence].imports)
                    }
                    None => {
                        let mut facts = ProgramFacts::from_image(&plan.target, Some(plan.linked.entry()));
                        facts.native_sources = sources.target.clone();
                        facts.code_owner = Some(NativeProgramCode::Invocation { _target: Arc::clone(&plan.linked) });
                        (facts, &instantiation.target_imports)
                    }
                };
                for import in imports {
                    match import {
                        ScopedNativeSlot::Local { occurrence, value, .. } => {
                            // Reuse retains original defining source facts,
                            // including literal imports that have no heap lease.
                            let reused = instantiation.native_anchors.get(occurrence)
                                .map(|witness| witness.instance())
                                .or_else(|| existing.get(&(*occurrence, *value)).map(|lease| lease.instance()));
                            if let Some(instance) = reused {
                                let held = self.programs.get(&instance.program()).ok_or_else(|| PreparedRuntimeError::certified_target_owners())?;
                                facts.native_sources.merge(&held.native_sources);
                            }
                        }
                        ScopedNativeSlot::Retained(authorized) => {
                            facts.native_sources.merge(&authorized.value().provenance().map_err(|_| PreparedRuntimeError::certified_target_owners())?.source_custody());
                        }
                    }
                }
                Ok(facts)
            };
            let mut facts = fresh
                .iter()
                .map(|occurrence| make_facts(Some(*occurrence)))
                .collect::<Result<Vec<_>, _>>()?;
            facts.push(make_facts(None)?);
            let settled = SettledIds::from_facts(self.programs.values().chain(facts.iter()))?;
            facts.last_mut().expect("target is final").settled = settled;
            if let Some(support) = support {
                let mut support_facts =
                    ProgramFacts::from_image(&support.image, Some(support.entry));
                support_facts.settled = settled;
                facts.push(support_facts);
            }
            let direct = facts
                .iter()
                .map(|facts| facts.native_sources.clone())
                .collect::<Vec<_>>();
            source_assembly.finish(true);
            let admitted = self.plan_batch_evidence(facts)?;
            let installed = self
                .machine
                .install_shared_batch_with_leases(batch, requests)
                .map_err(PreparedRuntimeError::Install)?;
            assert_eq!(installed.programs.len(), admitted.len());
            let mut programs = installed
                .programs
                .into_iter()
                .zip(admitted)
                .map(|(program, admitted)| AdmittedInstalledProgram { program, admitted })
                .collect::<Vec<_>>();
            let source_fold =
                InvocationTiming::start_scoped("runtime.native_source_custody", "component_fold");
            let mut component_sources = Vec::<NativeSourceCustody>::with_capacity(
                installed.dependencies.components().len(),
            );
            for component in installed.dependencies.components() {
                let sources = NativeSourceCustody::union_many(
                    component
                        .members()
                        .iter()
                        .map(|member| &direct[*member])
                        .chain(
                            component
                                .dependencies()
                                .iter()
                                .map(|dependency| &component_sources[*dependency]),
                        ),
                );
                for member in component.members() {
                    programs[*member].admitted.facts.native_sources = sources.clone();
                }
                component_sources.push(sources);
            }
            source_fold.finish(true);
            if tracing::enabled!(target: "exomonad_harness::timing", tracing::Level::DEBUG) {
                let observation = InvocationTiming::start_scoped(
                    "runtime.native_source_custody",
                    "debug_structure",
                );
                let (structure, site_facts) = NativeSourceCustody::structural_stats_many(
                    programs
                        .iter()
                        .map(|program| &program.admitted.facts.native_sources),
                );
                tracing::debug!(target: "exomonad_harness::timing",
                    programs = programs.len(), components = component_sources.len(),
                    nodes = structure.nodes, edges = structure.edges,
                    leaves = structure.leaves, stored_site_facts = site_facts,
                    "native source custody graph");
                observation.finish(true);
            }
            for program in &programs {
                self.machine
                    .pin(program.program)
                    .expect("batch returned installed program");
            }
            for ((occurrence, _), permit) in &instantiation.native_permits {
                let instance = match instantiation.native_anchors.get(occurrence) {
                    Some(witness) => witness.instance(),
                    None => programs[remapped[occurrence]].program.into(),
                };
                native_slots.push((permit.clone(), instance));
            }
            let apply_support = if support.is_some() {
                Some(programs.pop().expect("support is final"))
            } else {
                None
            };
            let target = programs.pop().expect("target follows dependency groups");
            attachments.extend(installed.source_attachments);
            Ok(CertifiedTurnInstall {
                native_sources: target.admitted.facts.native_sources.clone(),
                target,
                groups: programs,
                leases: installed.leases,
                domain_leases: attachments,
                native_slots,
                apply_support,
            })
        })();
        match result {
            Ok(mut installed) => {
                installed.leases.extend(late_roots);
                Ok(installed)
            }
            Err(error) => {
                for lease in late_roots {
                    assert!(
                        self.release(lease.handle()),
                        "failed exact install retains sibling root"
                    );
                }
                Err(error)
            }
        }
    }
}
