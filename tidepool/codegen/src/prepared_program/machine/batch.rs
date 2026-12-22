//! Atomic installation of mutually importing native group images.

use super::super::{
    DemandedPackageImage, InheritedSourceDemand, NativeInstanceLease, PackageInstanceLease,
    PreparedNativeCode, SourceBinder, SourceInstanceLease,
};
use super::*;
use tidepool_repr::execution_schema::{CachedHomeOwner, Signature};
use tidepool_repr::native_code::{NativeCodeBody, NativeCodeId};

/// One import slot's already admitted owner. `Source` selects a top in this
/// sealed batch; it never accepts a spelling-only match.
pub enum BatchImport {
    WorldNativeLiteral {
        permit: crate::binding_table::WorldNativeSlotPermit,
        witness: super::WorldNativeInstanceWitness,
    },
    Existing {
        handle: PreparedHandle,
        entry_signature: Option<Signature>,
    },
    Source {
        group: usize,
        binding: ValueId,
    },
}

pub struct BatchProgram {
    pub image: Arc<CompiledProgram>,
    /// In the image's declared GlobalId order.
    pub imports: Vec<BatchImport>,
}

struct BatchClosureSummary {
    imports: usize,
    source_edges: usize,
    site_slots: usize,
    components: usize,
    component_edges: usize,
    largest_component: usize,
    site_graph: tidepool_repr::shared_union::SharedUnionStats,
    site_leaf_tokens: usize,
    closure_elapsed: std::time::Duration,
    generation_before_install: u64,
    installation_started: std::time::Instant,
}

impl BatchProgram {
    /// Validate a closed code-only recipe without allocating machine state.
    /// Captured live values must use the separate installation boundary.
    pub fn validate_closed(batch: &[Self]) -> Result<(), ExecutionError> {
        for (index, candidate) in batch.iter().enumerate() {
            if candidate.imports.len() != candidate.image.import_slots.len() {
                return Err(ExecutionError::Invariant(
                    "batch import count differs from image",
                ));
            }
            for (position, (slot, origin)) in candidate
                .image
                .import_slots
                .iter()
                .zip(&candidate.imports)
                .enumerate()
            {
                let BatchImport::Source { group, binding } = origin else {
                    return Err(ExecutionError::Invariant(
                        "closed native recipe contains a live import",
                    ));
                };
                Self::validate_source(batch, index, position, slot, *group, *binding)?;
            }
        }
        Ok(())
    }

    fn validate_source(
        batch: &[Self],
        index: usize,
        import_position: usize,
        slot: &super::super::plan::ImportSlot,
        group: usize,
        binding: ValueId,
    ) -> Result<(), ExecutionError> {
        let target = batch
            .get(group)
            .ok_or(ExecutionError::UnknownPreparedHandle)?;
        let export = target
            .image
            .top_exports
            .get(&binding)
            .ok_or(ExecutionError::MissingEntry(binding))?;
        if export.identity != slot.identity
            || slot
                .entry_signature
                .as_ref()
                .is_some_and(|expected| export.entry_signature.as_ref() != Some(expected))
        {
            return Err(ExecutionError::BatchImportContract(Box::new(
                super::super::BatchImportContractMismatch {
                    program: index,
                    import_position,
                    owner: None,
                    selected: super::super::BatchImportSelection::Source { group, binding },
                    required_identity: slot.identity.clone(),
                    offered_identity: Some(export.identity.clone()),
                    required_signature: slot.entry_signature.clone(),
                    offered_signature: export.entry_signature.clone(),
                },
            )));
        }
        if export.rep != slot.rep {
            return Err(ExecutionError::ImportShape {
                identity: Box::new(slot.identity.clone()),
                expected: ImportShapeFact::Representation(slot.rep),
                found: ImportShapeFact::Representation(export.rep),
            });
        }
        if slot.required_evaluated && !export.evaluated {
            return Err(ExecutionError::ImportShape {
                identity: Box::new(slot.identity.clone()),
                expected: ImportShapeFact::Evaluated(true),
                found: ImportShapeFact::Evaluated(false),
            });
        }
        Self::validate_literal_producer(&target.image, slot, binding)?;
        Ok(())
    }

    pub(super) fn validate_literal_producer(
        image: &CompiledProgram,
        slot: &super::super::plan::ImportSlot,
        binding: ValueId,
    ) -> Result<(), ExecutionError> {
        let export = image
            .top_exports
            .get(&binding)
            .ok_or(ExecutionError::MissingEntry(binding))?;
        if let Some(literal) = &slot.literal {
            if image.byte_tops.get(&binding).map(Arc::as_ref) != Some(literal.as_ref()) {
                return Err(ExecutionError::BatchSourceContract(Box::new(
                    slot.identity.clone(),
                )));
            }
        }
        if let Some(source) = &slot.literal_source {
            if image
                .source_literal_producer
                .as_ref()
                .is_none_or(|(value, producer)| *value != binding || producer != source)
                || export.identity != source.binder.binder
                || source.binder.version != source.owner.module_version
            {
                return Err(ExecutionError::BatchSourceContract(Box::new(
                    slot.identity.clone(),
                )));
            }
        }
        Ok(())
    }
}

/// One exact source binder to root as part of the atomic install. Only
/// requested binders receive a handle; unused exports acquire no lease.
pub struct BatchLeaseRequest {
    group: usize,
    export: NativeExportRequest,
}

/// One exact immutable export request, usable for a fresh batch or a sibling
/// root in an already selected physical instance.
#[derive(Clone)]
pub struct NativeExportRequest {
    pub(super) image: Arc<CompiledProgram>,
    code: Arc<PreparedNativeCode>,
    pub(super) evidence: LeaseRequestEvidence,
    pub(super) binding: ValueId,
    pub(super) domain: super::super::SourceInstanceDomain,
}

#[derive(Clone)]
pub(super) enum LeaseRequestEvidence {
    Home {
        key: NativeCodeId,
        original_ordinal: u32,
        owner: CachedHomeOwner,
        binder: SourceBinder,
    },
    Package {
        key: NativeCodeId,
        image: Arc<DemandedPackageImage>,
    },
}

impl NativeExportRequest {
    pub fn domain(&self) -> super::super::SourceInstanceDomain {
        self.domain
    }
    pub fn value(&self) -> ValueId {
        self.binding
    }
    /// The sole export constructor derives both image and identity from one
    /// prepared linked-code owner; callers cannot pair an arbitrary key/image.
    pub(in crate::prepared_program) fn from_code(
        code: Arc<PreparedNativeCode>,
        domain: super::super::SourceInstanceDomain,
        value: ValueId,
    ) -> Result<Self, ExecutionError> {
        let export = code
            .image()
            .top_exports
            .get(&value)
            .ok_or(ExecutionError::MissingEntry(value))?;
        let key = code.code().id();
        let evidence =
            match code.code().body() {
                NativeCodeBody::Home(body) => {
                    if !body.exported_values().any(|(identity, selected)| {
                        selected == value && identity == &export.identity
                    }) {
                        return Err(ExecutionError::BatchSourceContract(Box::new(
                            export.identity.clone(),
                        )));
                    }
                    LeaseRequestEvidence::Home {
                        key,
                        original_ordinal: body.original_ordinal(),
                        owner: body.owner().clone(),
                        binder: SourceBinder {
                            version: body.owner().module_version.clone(),
                            binder: export.identity.clone(),
                        },
                    }
                }
                NativeCodeBody::Package(body) => {
                    if !body.exported_values().any(|(identity, selected)| {
                        selected == value && identity == &export.identity
                    }) {
                        return Err(ExecutionError::BatchSourceContract(Box::new(
                            export.identity.clone(),
                        )));
                    }
                    let image = code.package_image().ok_or(ExecutionError::Invariant(
                        "prepared package code lacks its package image",
                    ))?;
                    LeaseRequestEvidence::Package {
                        key,
                        image: Arc::clone(image),
                    }
                }
            };
        Ok(Self {
            image: Arc::clone(code.image()),
            code,
            evidence,
            binding: value,
            domain,
        })
    }

    pub fn code(&self) -> &Arc<PreparedNativeCode> {
        &self.code
    }

    pub fn binding_key(&self) -> NativeCodeId {
        self.code.code().id()
    }
    pub(super) fn matches_image_evidence(&self, image: &CompiledProgram) -> bool {
        let Some(export) = image.top_exports.get(&self.binding) else {
            return false;
        };
        match &self.evidence {
            LeaseRequestEvidence::Home {
                key: _,
                original_ordinal,
                owner,
                binder,
            } => {
                image
                    .certified_source
                    .as_ref()
                    .is_some_and(|(actual, ordinal)| actual == owner && ordinal == original_ordinal)
                    && binder.version == owner.module_version
                    && binder.binder == export.identity
            }
            LeaseRequestEvidence::Package { image: package, .. } => {
                std::ptr::eq(image, package.image().as_ref())
            }
        }
    }
    pub(super) fn into_lease(
        self,
        instance: GroupInstanceId,
        handle: PreparedHandle,
    ) -> NativeInstanceLease {
        let export = &self.image.top_exports[&self.binding];
        match self.evidence {
            LeaseRequestEvidence::Home {
                key,
                original_ordinal,
                owner,
                binder,
            } => NativeInstanceLease::Home(SourceInstanceLease::new(
                instance,
                key,
                owner,
                original_ordinal,
                binder,
                self.binding,
                handle,
                export.entry_signature.clone(),
            )),
            LeaseRequestEvidence::Package { key, image } => {
                NativeInstanceLease::Package(PackageInstanceLease::new(
                    instance,
                    key,
                    image,
                    export.identity.clone(),
                    self.binding,
                    handle,
                    export.entry_signature.clone(),
                ))
            }
        }
    }
}

impl BatchLeaseRequest {
    pub fn new(group: usize, export: NativeExportRequest) -> Self {
        Self { group, export }
    }
}

pub struct BatchInstallReceipt {
    pub programs: Vec<ProgramId>,
    /// Exact executable dependency components, issued by this installation.
    pub dependencies: BatchDependencyGraph,
    pub leases: Vec<NativeInstanceLease>,
    pub source_attachments: Vec<super::super::NativeInstanceAttachment>,
}

/// A dependency-first condensation of the admitted nonliteral source imports.
/// Members index the receipt's programs; dependencies index earlier components.
/// This carries direct edges, never an expanded transitive membership matrix.
#[derive(Debug)]
pub struct BatchDependencyGraph {
    components: Vec<BatchDependencyComponent>,
    component_for_program: Vec<usize>,
}

#[derive(Debug)]
pub struct BatchDependencyComponent {
    members: Vec<usize>,
    dependencies: Vec<usize>,
}

impl BatchDependencyComponent {
    pub fn members(&self) -> &[usize] {
        &self.members
    }

    pub fn dependencies(&self) -> &[usize] {
        &self.dependencies
    }
}

impl BatchDependencyGraph {
    pub fn components(&self) -> &[BatchDependencyComponent] {
        &self.components
    }

    fn from_candidates(candidates: &[Candidate<'_>]) -> Self {
        Self::from_edges(
            candidates
                .iter()
                .map(|candidate| {
                    candidate
                        .program
                        .get()
                        .import_slots
                        .iter()
                        .zip(&candidate.imports)
                        .filter_map(|(slot, import)| match import {
                            BatchImport::Source { group, .. } if slot.literal.is_none() => {
                                Some(*group)
                            }
                            _ => None,
                        })
                        .collect()
                })
                .collect(),
        )
    }

    // Iterative Kosaraju traversal: both discovery and component construction
    // are stack bounded even for a long chain of admitted groups.
    fn from_edges(edges: Vec<Vec<usize>>) -> Self {
        let mut reverse = vec![Vec::new(); edges.len()];
        for (source, targets) in edges.iter().enumerate() {
            for &target in targets {
                reverse[target].push(source);
            }
        }
        let mut visited = vec![false; edges.len()];
        let mut finished = Vec::with_capacity(edges.len());
        for root in 0..edges.len() {
            if visited[root] {
                continue;
            }
            visited[root] = true;
            let mut work = vec![(root, 0)];
            while let Some((node, next)) = work.last_mut() {
                if let Some(&child) = edges[*node].get(*next) {
                    *next += 1;
                    if !visited[child] {
                        visited[child] = true;
                        work.push((child, 0));
                    }
                } else {
                    finished.push(*node);
                    work.pop();
                }
            }
        }
        visited.fill(false);
        let mut components = Vec::new();
        for root in finished.into_iter().rev() {
            if visited[root] {
                continue;
            }
            visited[root] = true;
            let mut work = vec![root];
            let mut members = Vec::new();
            while let Some(node) = work.pop() {
                members.push(node);
                for &parent in &reverse[node] {
                    if !visited[parent] {
                        visited[parent] = true;
                        work.push(parent);
                    }
                }
            }
            members.sort_unstable();
            components.push(BatchDependencyComponent {
                members,
                dependencies: Vec::new(),
            });
        }
        components.reverse();
        let mut component_for_program = vec![0; edges.len()];
        for (component, members) in components.iter().enumerate() {
            for &program in &members.members {
                component_for_program[program] = component;
            }
        }
        for (index, component) in components.iter_mut().enumerate() {
            let mut dependencies = BTreeSet::new();
            for &member in &component.members {
                for &target in &edges[member] {
                    let dependency = component_for_program[target];
                    if dependency != index {
                        debug_assert!(dependency < index);
                        dependencies.insert(dependency);
                    }
                }
            }
            component.dependencies = dependencies.into_iter().collect();
        }
        Self {
            components,
            component_for_program,
        }
    }
}

/// One non-moving view for the whole admission. The first import
/// requiring evaluatedness creates it. The borrow ends before reservation
/// for named handles, or before publication for already relocated parcels.
struct ImportChecks<'a, 'code> {
    machine: &'a PreparedMachine<'code>,
    heap: Option<super::super::observe::ObservationHeap<'a>>,
}

impl<'a, 'code> ImportChecks<'a, 'code> {
    fn new(machine: &'a PreparedMachine<'code>) -> Self {
        Self {
            machine,
            heap: None,
        }
    }

    fn handle(
        &mut self,
        slot: &super::super::plan::ImportSlot,
        handle: PreparedHandle,
    ) -> Result<&'a SiteDependencies, ExecutionError> {
        self.require_rep(slot, handle.rep)?;
        let entry = self
            .machine
            .handles
            .handle(handle.raw)
            .ok_or(ExecutionError::UnknownPreparedHandle)?;
        self.require_value(slot, unsafe { entry.slot.current() } as usize)?;
        Ok(&entry.sites)
    }

    fn require_rep(
        &self,
        slot: &super::super::plan::ImportSlot,
        rep: RuntimeRep,
    ) -> Result<(), ExecutionError> {
        if slot.rep == rep {
            return Ok(());
        }
        Err(ExecutionError::ImportShape {
            identity: Box::new(slot.identity.clone()),
            expected: ImportShapeFact::Representation(slot.rep),
            found: ImportShapeFact::Representation(rep),
        })
    }

    fn require_value(
        &mut self,
        slot: &super::super::plan::ImportSlot,
        word: usize,
    ) -> Result<(), ExecutionError> {
        if word == 0 {
            return Err(ExecutionError::UnknownPreparedHandle);
        }
        if slot.required_evaluated {
            let heap = match &mut self.heap {
                Some(heap) => heap,
                None => self.heap.insert(self.machine.observation_heap()?),
            };
            if !heap.resolves_to_whnf_value(word)? {
                return Err(ExecutionError::ImportShape {
                    identity: Box::new(slot.identity.clone()),
                    expected: ImportShapeFact::Evaluated(true),
                    found: ImportShapeFact::Evaluated(false),
                });
            }
        }
        Ok(())
    }
}

struct Candidate<'code, I = Vec<BatchImport>> {
    id: ProgramId,
    program: ProgramCustody<'code>,
    instance: Arc<InstanceImage>,
    roots: RootWords,
    environment: Box<InstallationEnvironment>,
    imports: I,
    heap_extent: usize,
    sites: BTreeMap<usize, SiteDependencies>,
}

impl<'code, I> Candidate<'code, I> {
    fn new(
        id: ProgramId,
        program: ProgramCustody<'code>,
        instance: Arc<InstanceImage>,
        imports: I,
    ) -> Result<Self, ExecutionError> {
        let roots = RootWords::new(program.get().root_words)?;
        let environment = Box::new(InstallationEnvironment {
            roots: roots.as_mut_ptr(),
            descriptors: instance.descriptor_words.as_ptr(),
        });
        let heap_extent = heap_top_extent(&instance.heap_top_specs)?;
        Ok(Self {
            id,
            program,
            instance,
            roots,
            environment,
            imports,
            heap_extent,
            sites: BTreeMap::new(),
        })
    }
}

struct PublishedBatch<T> {
    programs: Vec<ProgramId>,
    handles: Vec<PreparedHandle>,
    heap_reserve: usize,
    result: T,
}

impl<'code> PreparedMachine<'code> {
    /// Root a newly demanded sibling binder from an exact lexical group
    /// instance already held by `anchor`. The original program's CAFs stay
    /// shared; this creates one new scoped handle without reinstalling code.
    pub fn retain_certified_source_top(
        &mut self,
        requested: &InheritedSourceDemand,
    ) -> Result<SourceInstanceLease, ExecutionError> {
        let anchor = requested.anchor();
        let binder = requested.binder();
        let mismatch = || ExecutionError::BatchSourceContract(Box::new(binder.binder.clone()));
        if anchor.owner() != requested.owner()
            || anchor.original_ordinal() != requested.original_ordinal()
            || binder.version != requested.owner().module_version
        {
            return Err(mismatch());
        }
        let value = requested.value();
        let installed = self.programs.attached(anchor.instance().program())?;
        let image = installed.program.get();
        if image.certified_source.as_ref()
            != Some(&(requested.owner().clone(), requested.original_ordinal()))
            || image
                .top_exports
                .get(&anchor.value())
                .map(|top| &top.identity)
                != Some(&anchor.binder().binder)
            || image.top_exports.get(&value).map(|top| &top.identity) != Some(&binder.binder)
        {
            return Err(mismatch());
        }
        let entry_signature = image.top_exports[&value].entry_signature.clone();
        self.handle_is_evaluated(anchor.handle())?;
        let handle = self.retain_top(anchor.instance().program(), value)?;
        self.handles
            .retain_native_instance(handle.raw, anchor.instance().program(), value);
        Ok(SourceInstanceLease::new(
            anchor.instance(),
            anchor.binding(),
            requested.owner().clone(),
            requested.original_ordinal(),
            binder.clone(),
            value,
            handle,
            entry_signature,
        ))
    }

    /// Issue a sibling attachment only from this machine's fresh rooted lease.
    pub fn retain_certified_source_attachment(
        &mut self,
        requested: &InheritedSourceDemand,
    ) -> Result<super::super::NativeInstanceAttachment, ExecutionError> {
        let lease = self.retain_certified_source_top(requested)?;
        Ok(
            super::super::NativeInstanceAttachment::inherited(requested, lease)
                .expect("machine validated exact sibling provenance"),
        )
    }

    /// Attach one staged physical sibling to another exact selected domain.
    pub fn share_certified_source_attachment(
        &self,
        requested: &InheritedSourceDemand,
        staged: &super::super::NativeInstanceAttachment,
    ) -> Result<super::super::NativeInstanceAttachment, ExecutionError> {
        let token = staged.lease();
        self.handle_is_evaluated(token.handle())?;
        self.handle_is_evaluated(requested.anchor().handle())?;
        let image = self
            .programs
            .attached(requested.anchor().instance().program())?
            .program
            .get();
        if image.certified_source.as_ref()
            != Some(&(requested.owner().clone(), requested.original_ordinal()))
            || image
                .top_exports
                .get(&requested.value())
                .map(|top| &top.identity)
                != Some(&requested.binder().binder)
        {
            return Err(ExecutionError::BatchSourceContract(Box::new(
                requested.binder().binder.clone(),
            )));
        }
        let NativeInstanceLease::Home(token) = token else {
            return Err(ExecutionError::BatchSourceContract(Box::new(
                requested.binder().binder.clone(),
            )));
        };
        super::super::NativeInstanceAttachment::inherited(requested, token.clone()).map_err(|_| {
            ExecutionError::BatchSourceContract(Box::new(requested.binder().binder.clone()))
        })
    }

    /// Validate a one-shot source attachment against this still-live machine.
    pub fn validate_source_attachment(
        &self,
        attachment: &super::super::NativeInstanceAttachment,
    ) -> Result<(), ExecutionError> {
        let lease = attachment.lease();
        if let Some((permit, witness)) = attachment.native_slot() {
            self.validate_world_native_witness(witness, permit)?;
            if lease.instance() != witness.instance()
                || lease.binding_key() != permit.request.binding_key()
                || lease.value() != permit.request.value()
            {
                return Err(Self::native_request_error(permit));
            }
        }
        self.handle_is_evaluated(lease.handle())?;
        let image = self
            .programs
            .attached(lease.instance().program())?
            .program
            .get();
        let mismatch = || ExecutionError::BatchSourceContract(Box::new(lease.export().clone()));
        match lease {
            NativeInstanceLease::Home(home) => {
                if image.certified_source.as_ref()
                    != Some(&(home.owner().clone(), home.original_ordinal()))
                    || home.binder().version != home.owner().module_version
                {
                    return Err(mismatch());
                }
            }
            NativeInstanceLease::Package(package) => {
                if !std::ptr::eq(image, package.image().image().as_ref()) {
                    return Err(mismatch());
                }
            }
        }
        let top = image.top_exports.get(&lease.value()).ok_or_else(mismatch)?;
        if &top.identity != lease.export()
            || top.entry_signature.as_ref() != lease.entry_signature()
        {
            return Err(mismatch());
        }
        Ok(())
    }

    /// Install a closed batch of independently compiled original groups as
    /// one transaction. Every candidate receives a fresh root block, static
    /// instance and mutable CAFs; source imports may point forward or form a
    /// cycle. No candidate is visible to execution or retirement until all
    /// source tops and import slots have valid pointers.
    pub fn install_shared_batch(
        &mut self,
        batch: Vec<BatchProgram>,
    ) -> Result<Vec<ProgramId>, ExecutionError> {
        self.install_shared_batch_with_leases(batch, Vec::new())
            .map(|receipt| receipt.programs)
    }

    pub fn install_shared_batch_with_leases(
        &mut self,
        batch: Vec<BatchProgram>,
        requests: Vec<BatchLeaseRequest>,
    ) -> Result<BatchInstallReceipt, ExecutionError> {
        let observation =
            tracing::enabled!(target: "tidepool_codegen::image_install", tracing::Level::DEBUG)
                .then(std::time::Instant::now);
        if batch.is_empty() {
            return if requests.is_empty() {
                Ok(BatchInstallReceipt {
                    programs: Vec::new(),
                    dependencies: BatchDependencyGraph::from_edges(Vec::new()),
                    leases: Vec::new(),
                    source_attachments: Vec::new(),
                })
            } else {
                Err(ExecutionError::Invariant(
                    "source lease without batch group",
                ))
            };
        }
        let ids = self.pending_programs(batch.len())?;

        let mut requested = HashSet::new();
        for request in &requests {
            if !requested.insert((request.group, request.export.binding)) {
                return Err(ExecutionError::Invariant("duplicate source lease request"));
            }
            let candidate = batch.get(request.group).ok_or(ExecutionError::Invariant(
                "source lease selects absent batch group",
            ))?;
            let export = candidate
                .image
                .top_exports
                .get(&request.export.binding)
                .ok_or(ExecutionError::MissingEntry(request.export.binding))?;
            let valid_evidence = match &request.export.evidence {
                LeaseRequestEvidence::Home {
                    original_ordinal,
                    owner,
                    binder,
                    ..
                } => {
                    candidate.image.certified_source.as_ref()
                        == Some(&(owner.clone(), *original_ordinal))
                        && export.identity == binder.binder
                        && binder.version == owner.module_version
                        && binder.binder.unit == owner.unit
                        && binder.binder.module == owner.module
                }
                LeaseRequestEvidence::Package { image, .. } => {
                    Arc::ptr_eq(image.image(), &candidate.image)
                        && image.group().binders().contains(&export.identity)
                }
            };
            if candidate
                .image
                .byte_tops
                .contains_key(&request.export.binding)
                || !Arc::ptr_eq(&candidate.image, &request.export.image)
                || !valid_evidence
            {
                return Err(ExecutionError::BatchSourceContract(Box::new(
                    export.identity.clone(),
                )));
            }
        }

        // Validate the entire import graph and external handle shapes before
        // allocating instance state. A source top must have the exact identity
        // and representation the global names.
        let mut external = Vec::new();
        let mut checks = ImportChecks::new(self);
        let mut imported_sites = Vec::with_capacity(batch.len());
        for (index, candidate) in batch.iter().enumerate() {
            let mut sites = BTreeMap::new();
            if candidate.imports.len() != candidate.image.import_slots.len() {
                return Err(ExecutionError::Invariant(
                    "batch import count differs from image",
                ));
            }
            for (import_position, (slot, origin)) in candidate
                .image
                .import_slots
                .iter()
                .zip(&candidate.imports)
                .enumerate()
            {
                match origin {
                    BatchImport::WorldNativeLiteral { permit, witness } => {
                        self.validate_world_native_literal_import(permit, witness, slot)?;
                    }
                    BatchImport::Source { group, binding } => {
                        BatchProgram::validate_source(
                            batch.as_slice(),
                            index,
                            import_position,
                            slot,
                            *group,
                            *binding,
                        )?;
                    }
                    BatchImport::Existing {
                        handle,
                        entry_signature,
                    } => {
                        if slot.literal.is_some() {
                            return Err(ExecutionError::BatchSourceContract(Box::new(
                                slot.identity.clone(),
                            )));
                        }
                        if slot
                            .entry_signature
                            .as_ref()
                            .is_some_and(|expected| entry_signature.as_ref() != Some(expected))
                        {
                            return Err(ExecutionError::BatchImportContract(Box::new(
                                super::super::BatchImportContractMismatch {
                                    program: index,
                                    import_position,
                                    owner: None,
                                    selected: super::super::BatchImportSelection::Existing {
                                        handle: *handle,
                                    },
                                    required_identity: slot.identity.clone(),
                                    offered_identity: None,
                                    required_signature: slot.entry_signature.clone(),
                                    offered_signature: entry_signature.clone(),
                                },
                            )));
                        }
                        let retained = checks.handle(slot, *handle)?;
                        if !retained.is_empty() {
                            sites.insert(slot.slot, retained.clone());
                        }
                        external.push((index, slot.slot, *handle));
                    }
                }
            }
            imported_sites.push(sites);
        }
        drop(checks);

        // Check all images together in publication order, including conflicts
        // across images. commit_batch_metadata absorbs each admitted row once
        // after staging, leases and catalog acquisition have all succeeded.
        self.interner.check_absorb(
            batch
                .iter()
                .flat_map(|candidate| self.installation_constructors(&candidate.image)),
        )?;

        let mut candidates = Vec::with_capacity(batch.len());
        for ((id, item), sites) in ids.zip(batch).zip(imported_sites) {
            let instance = InstanceImage::new(&item.image)?;
            let mut candidate = Candidate::new(
                id,
                ProgramCustody::Shared(item.image),
                instance,
                item.imports,
            )?;
            candidate.sites = sites;
            candidates.push(candidate);
        }

        // A source top inherits the evidence of its dependency component.
        let closure_started = observation.map(|_| std::time::Instant::now());
        let dependencies = BatchDependencyGraph::from_candidates(&candidates);
        let mut component_sites =
            Vec::<SiteDependencies>::with_capacity(dependencies.components.len());
        for component in &dependencies.components {
            let roots = component
                .members
                .iter()
                .flat_map(|&member| candidates[member].sites.values())
                .chain(
                    component
                        .dependencies
                        .iter()
                        .map(|&dependency| &component_sites[dependency]),
                );
            component_sites.push(SiteDependencies::union_many(roots));
        }
        for candidate in &mut candidates {
            for (slot, import) in candidate
                .program
                .get()
                .import_slots
                .iter()
                .zip(&candidate.imports)
            {
                if let BatchImport::Source { group, .. } = import {
                    if slot.literal.is_none() {
                        // A slot keeps its target component's evidence, not the
                        // broader aggregate of the importing component.
                        candidate.sites.insert(
                            slot.slot,
                            component_sites[dependencies.component_for_program[*group]].clone(),
                        );
                    }
                }
            }
        }

        // Count the physical shared graph once. Never expand reachability or
        // enumerate repeated facts merely to report diagnostic totals.
        let closure_summary = closure_started.map(|started| {
            let closure_elapsed = started.elapsed();
            let mut site_leaf_tokens = 0;
            let site_graph = tidepool_repr::shared_union::SharedUnion::visit_leaves_many(
                component_sites.iter().map(SiteDependencies::graph),
                |leaf| site_leaf_tokens += leaf.len(),
            );
            BatchClosureSummary {
                imports: candidates
                    .iter()
                    .map(|candidate| candidate.imports.len())
                    .sum(),
                source_edges: candidates
                    .iter()
                    .map(|candidate| {
                        candidate
                            .program
                            .get()
                            .import_slots
                            .iter()
                            .zip(&candidate.imports)
                            .filter(|(slot, import)| {
                                slot.literal.is_none()
                                    && matches!(import, BatchImport::Source { .. })
                            })
                            .count()
                    })
                    .sum(),
                site_slots: candidates
                    .iter()
                    .map(|candidate| candidate.sites.len())
                    .sum(),
                components: dependencies.components.len(),
                component_edges: dependencies
                    .components
                    .iter()
                    .map(|component| component.dependencies.len())
                    .sum(),
                largest_component: dependencies
                    .components
                    .iter()
                    .map(|component| component.members.len())
                    .max()
                    .unwrap_or(0),
                site_graph,
                site_leaf_tokens,
                closure_elapsed,
                generation_before_install: self.machine.gc_generation(),
                installation_started: std::time::Instant::now(),
            }
        });

        let PublishedBatch {
            programs: ids,
            handles,
            heap_reserve,
            result: (),
        } = self.install_candidates(candidates, &requests, |machine, candidates| {
            machine.link_batch(candidates, &external)
        })?;
        let mut source_attachments = Vec::new();
        let leases = requests
            .into_iter()
            .zip(handles)
            .map(|(request, handle)| {
                let domain = request.export.domain;
                self.handles.retain_native_instance(
                    handle.raw,
                    ids[request.group],
                    request.export.binding,
                );
                let lease = request
                    .export
                    .into_lease(GroupInstanceId::from(ids[request.group]), handle);
                source_attachments.push(super::super::NativeInstanceAttachment::installed(
                    domain,
                    lease.clone(),
                ));
                lease
            })
            .collect();
        if let (Some(started), Some(summary)) = (observation, closure_summary) {
            tracing::debug!(target: "tidepool_codegen::image_install",
                candidates = ids.len(), imports = summary.imports,
                source_edges = summary.source_edges,
                components = summary.components, component_edges = summary.component_edges,
                largest_component = summary.largest_component,
                site_import_slots = summary.site_slots,
                site_graph_nodes = summary.site_graph.nodes,
                site_graph_edges = summary.site_graph.edges,
                site_graph_leaves = summary.site_graph.leaves,
                site_leaf_tokens = summary.site_leaf_tokens,
                heap_reserve_bytes = heap_reserve,
                installation_collections = self.machine.gc_generation().wrapping_sub(summary.generation_before_install),
                closure_ns = summary.closure_elapsed.as_nanos() as u64,
                post_closure_install_ns = summary.installation_started.elapsed().as_nanos() as u64,
                batch_total_ns = started.elapsed().as_nanos() as u64,
                "native batch closure summary");
        }
        Ok(BatchInstallReceipt {
            programs: ids,
            dependencies,
            leases,
            source_attachments,
        })
    }

    pub(in crate::prepared_program) fn pending_programs(
        &self,
        count: usize,
    ) -> Result<impl ExactSizeIterator<Item = ProgramId>, ExecutionError> {
        let count = u32::try_from(count)
            .map_err(|_| runtime_error_without_machine(RuntimeError::HeapOverflow))?;
        let end = self
            .next_program
            .checked_add(count)
            .ok_or_else(|| runtime_error_without_machine(RuntimeError::HeapOverflow))?;
        Ok((self.next_program..end).map(ProgramId))
    }

    /// Stage every image in one reservation. Linking runs after the last
    /// possible collection and before any image can become callable.
    fn install_candidates<I, T>(
        &mut self,
        candidates: Vec<Candidate<'code, I>>,
        requests: &[BatchLeaseRequest],
        link: impl FnOnce(&mut Self, &[Candidate<'code, I>]) -> Result<T, ExecutionError>,
    ) -> Result<PublishedBatch<T>, ExecutionError> {
        let heap_reserve = candidates.iter().try_fold(0usize, |total, candidate| {
            total
                .checked_add(candidate.heap_extent)
                .ok_or_else(|| runtime_error_without_machine(RuntimeError::HeapOverflow))
        })?;
        self.handles
            .try_reserve_handles(requests.len())
            .map_err(|_| runtime_error_without_machine(RuntimeError::HeapOverflow))?;
        self.machine
            .begin_prepared_call()
            .map_err(ExecutionError::Runtime)?;
        let owners = self.machine.mark_prepared_descriptor_owners();
        let stack_maps = self.machine.stack_map_link_count();
        let mut transaction = InstallTransaction {
            machine: self,
            owners,
            stack_maps,
            candidate_alloc_start: None,
            provisional_handles: Vec::with_capacity(requests.len()),
            committed: false,
        };
        let result = transaction.machine.stage_batch(
            &candidates,
            heap_reserve,
            &mut transaction.candidate_alloc_start,
            link,
        )?;
        transaction.machine.stage_batch_leases(
            &candidates,
            requests,
            &mut transaction.provisional_handles,
        )?;
        let catalog = transaction.machine.install_catalog_after_stage()?;
        let roots = candidates.iter().try_fold(0usize, |total, candidate| {
            total
                .checked_add(candidate.program.get().root_slots().count())
                .ok_or_else(|| runtime_error_without_machine(RuntimeError::HeapOverflow))
        })?;
        transaction
            .machine
            .machine
            .try_reserve_persistent_roots(roots)
            .map_err(|cause| runtime_error(&transaction.machine.machine, cause))?;
        transaction.machine.commit_batch_metadata(&candidates);
        transaction.committed = true;
        let handles = std::mem::take(&mut transaction.provisional_handles);
        drop(transaction);
        if let Some(catalog) = catalog {
            self.static_catalog = Some(catalog);
        }

        // Everything below is infallible publication of fully initialized
        // candidates. The machine's descriptor owner mark is committed.
        let mut ids = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let id = candidate.id;
            debug_assert_eq!(id.0, self.next_program);
            self.next_program += 1;
            let shared: HashSet<_> = candidate
                .program
                .get()
                .interned_constructors
                .iter()
                .map(|(_, descriptor)| descriptor.initial_header_word())
                .chain(candidate.program.get().externals.headers())
                .collect();
            let owned_headers: Vec<_> = candidate
                .instance
                .descriptors
                .iter()
                .map(|descriptor| descriptor.initial_header_word())
                .filter(|header| !shared.contains(header))
                .collect();
            self.header_owners
                .extend(owned_headers.iter().map(|&header| (header, id)));
            if !candidate.instance.statics.is_empty() {
                self.region_owners
                    .insert(candidate.instance.statics.address_range().start, id);
            }
            if candidate.program.get().charge_codegen_once() {
                self.compiled_functions += candidate.program.get().pipeline.functions_defined();
                self.compiled_code_bytes += candidate.program.get().pipeline.code_bytes();
            }
            let image_instance = candidate.program.get().image_instance_id();
            self.programs.retained.insert(
                id,
                InstalledProgram {
                    attachment: RootAttachment::Attached,
                    program: candidate.program,
                    instance: candidate.instance,
                    roots: candidate.roots,
                    environment: candidate.environment,
                    owned_headers,
                    sites: candidate.sites,
                },
            );
            tracing::info!(target: "tidepool_codegen::image_install", image_instance, process_id = std::process::id(), machine_owner = self as *const Self as usize, program = id.0, outcome = "machine_published", "native image install");
            ids.push(id);
        }
        Ok(PublishedBatch {
            programs: ids,
            handles,
            heap_reserve,
            result,
        })
    }

    /// The ledger keeps each handle rooted
    /// through any reservation collection. Read its current address once
    /// the batch can no longer move it.
    fn link_handles<I>(
        &self,
        candidates: &[Candidate<'code, I>],
        external: &[(usize, usize, PreparedHandle)],
    ) -> Result<(), ExecutionError> {
        for &(index, slot, handle) in external {
            let current = self
                .handles
                .handle(handle.raw)
                .ok_or(ExecutionError::UnknownPreparedHandle)?;
            candidates[index]
                .roots
                .write(slot, unsafe { current.slot.current() } as u64)?;
        }
        Ok(())
    }

    pub(super) fn install(
        &mut self,
        program: ProgramCustody<'code>,
        instance: Arc<InstanceImage>,
        bindings: &ImportBindings,
    ) -> Result<ProgramId, ExecutionError> {
        self.ensure_handle_access()?;
        let id = self
            .pending_programs(1)?
            .next()
            .expect("one pending installation");
        let compiled = program.get();

        self.interner
            .check_absorb(self.installation_constructors(compiled))?;
        let mut candidate = Candidate::new(id, program, instance, ())?;
        let compiled = candidate.program.get();
        let mut external = Vec::new();
        let mut checks = ImportChecks::new(self);
        for slot in &compiled.import_slots {
            if let Some(literal) = &slot.literal {
                candidate.roots.write(slot.slot, literal.as_ptr() as u64)?;
                continue;
            }
            let handle = *bindings
                .get(&slot.identity)
                .ok_or(ExecutionError::UnknownPreparedHandle)?;
            let sites = checks.handle(slot, handle)?;
            if !sites.is_empty() {
                candidate.sites.insert(slot.slot, sites.clone());
            }
            external.push((0, slot.slot, handle));
        }
        drop(checks);
        bind_exact_imports(compiled, &candidate.roots, |_, slot| {
            self.native_export(*bindings.get(&slot.identity)?)
        })?;
        self.install_candidates(vec![candidate], &[], |machine, candidates| {
            machine.link_handles(candidates, &external)
        })?;
        Ok(id)
    }

    fn link_batch(
        &self,
        candidates: &[Candidate<'_>],
        external: &[(usize, usize, PreparedHandle)],
    ) -> Result<(), ExecutionError> {
        self.link_handles(candidates, external)?;
        for candidate in candidates {
            for (slot, origin) in candidate
                .program
                .get()
                .import_slots
                .iter()
                .zip(&candidate.imports)
            {
                if let BatchImport::WorldNativeLiteral { .. } = origin {
                    let literal = slot
                        .literal
                        .as_ref()
                        .expect("validated PACKAGE literal import");
                    candidate.roots.write(slot.slot, literal.as_ptr() as u64)?;
                    continue;
                }
                if let BatchImport::Source { group, binding } = origin {
                    if let Some(literal) = &slot.literal {
                        candidate.roots.write(slot.slot, literal.as_ptr() as u64)?;
                        continue;
                    }
                    let target = &candidates[*group];
                    let top = target.program.get().top_slots[binding];
                    candidate.roots.write(
                        slot.slot,
                        target
                            .roots
                            .read(top)
                            .map_err(|error| runtime_error(&self.machine, error))?,
                    )?;
                }
            }
        }
        for candidate in candidates {
            bind_exact_imports(candidate.program.get(), &candidate.roots, |global, _| {
                match &candidate.imports[global] {
                    BatchImport::Source { group, binding } => {
                        let source = &candidates[*group];
                        Some(ExactExport {
                            image: source.program.get(),
                            environment: &source.environment,
                            binding: *binding,
                        })
                    }
                    BatchImport::Existing { handle, .. } => self.native_export(*handle),
                    BatchImport::WorldNativeLiteral { .. } => None,
                }
            })?;
        }
        Ok(())
    }

    /// Parcel roots follow each specific instance's managed slots. They
    /// are copied once, after reservation, so their addresses remain stable
    /// until the initialized candidate blocks have entered the root set.
    pub(in crate::prepared_program) fn install_parcel_images(
        &mut self,
        missing: &[(ProgramId, &super::super::ParcelImage)],
        reps: &[super::super::evacuation::ParcelRootRep],
        sites: &[SiteDependencies],
        copy: impl FnOnce(&mut Self) -> Result<Vec<usize>, ExecutionError>,
    ) -> Result<crate::old_space::OwnedRootCell, ExecutionError> {
        let mut candidates = Vec::with_capacity(missing.len());
        for &(id, image) in missing {
            let range = image.imports.clone();
            let imports = sites.get(range.clone()).ok_or(ExecutionError::Invariant(
                "import_parcel: an image import names a root the parcel lacks",
            ))?;
            let mut candidate = Candidate::new(
                id,
                ProgramCustody::Shared(Arc::clone(&image.image)),
                Arc::clone(&image.instance),
                range,
            )?;
            for (slot, dependencies) in image.image.managed_imports().zip(imports) {
                if !dependencies.is_empty() {
                    candidate.sites.insert(slot.slot, dependencies.clone());
                }
            }
            candidates.push(candidate);
        }
        let installed = self.install_candidates(candidates, &[], |machine, candidates| {
            let relocated = copy(machine)?;
            let [value, dependencies @ ..] = relocated.as_slice() else {
                return Err(ExecutionError::Invariant("import_parcel: missing payload"));
            };
            if dependencies.len() != reps.len() {
                return Err(ExecutionError::Invariant(
                    "import_parcel: root dependency count differs",
                ));
            }
            let mut checks = ImportChecks::new(machine);
            for candidate in candidates {
                let mut imports = candidate.imports.clone();
                for slot in &candidate.program.get().import_slots {
                    if let Some(literal) = &slot.literal {
                        candidate.roots.write(slot.slot, literal.as_ptr() as u64)?;
                        continue;
                    }
                    let index = imports.next().ok_or(ExecutionError::Invariant(
                        "import_parcel: missing managed import",
                    ))?;
                    checks.require_rep(slot, reps[index].runtime_rep())?;
                    let word = dependencies[index];
                    checks.require_value(slot, word)?;
                    candidate.roots.write(slot.slot, word as u64)?;
                }
                if !imports.is_empty() {
                    return Err(ExecutionError::Invariant(
                        "import_parcel: extra managed import",
                    ));
                }
            }
            crate::old_space::OwnedRootCell::new(&machine.machine, *value as *mut u8)
                .map_err(|cause| runtime_error(&machine.machine, cause))
        })?;
        Ok(installed.result)
    }

    fn stage_batch_leases<I>(
        &mut self,
        candidates: &[Candidate<'code, I>],
        requests: &[BatchLeaseRequest],
        provisional: &mut Vec<PreparedHandle>,
    ) -> Result<(), ExecutionError> {
        for request in requests {
            let candidate = &candidates[request.group];
            let export = &candidate.program.get().top_exports[&request.export.binding];
            let slot = candidate.program.get().top_slots[&request.export.binding];
            let word = candidate
                .roots
                .read(slot)
                .map_err(|cause| runtime_error(&self.machine, cause))?;
            if word == 0 {
                return Err(ExecutionError::MissingEntry(request.export.binding));
            }
            // Candidate objects are fully initialized. No collection runs
            // before commit or rollback, and rollback releases this root.
            let root = crate::old_space::OwnedRootCell::new(&self.machine, word as *mut u8)
                .map_err(|cause| runtime_error(&self.machine, cause))?;
            let sites = SiteDependencies::union_many(candidate.sites.values());
            let raw = self
                .handles
                .insert_handle_with_sites(root, RealmId::ROOT, export.rep, sites);
            provisional.push(PreparedHandle {
                raw,
                rep: export.rep,
            });
        }
        Ok(())
    }

    fn stage_batch<I, T>(
        &mut self,
        candidates: &[Candidate<'code, I>],
        heap_reserve: usize,
        candidate_alloc_start: &mut Option<*mut u8>,
        link: impl FnOnce(&mut Self, &[Candidate<'code, I>]) -> Result<T, ExecutionError>,
    ) -> Result<T, ExecutionError> {
        let base = self.reserve_heap_tops(
            candidates
                .iter()
                .map(|candidate| (candidate.program.get(), candidate.instance.as_ref())),
            heap_reserve,
        )?;
        *candidate_alloc_start = Some(base);
        let mut offsets = Vec::with_capacity(candidates.len());
        let mut used = 0usize;
        for candidate in candidates {
            offsets.push(used);
            let mut local = 0usize;
            let heap_tops: BTreeMap<_, _> = candidate
                .instance
                .heap_top_specs
                .iter()
                .map(|spec| {
                    let offset = local;
                    local += spec.descriptor.allocation_extent() as usize;
                    (spec.id, (offset, &spec.descriptor))
                })
                .collect();
            for (&id, &slot) in &candidate.program.get().top_slots {
                let address = if let Some(&(offset, descriptor)) = heap_tops.get(&id) {
                    (unsafe { base.add(used + offset) } as usize) + usize::from(descriptor.tag())
                } else {
                    candidate
                        .instance
                        .statics
                        .entry(id)
                        .or_else(|| {
                            candidate
                                .program
                                .get()
                                .byte_tops
                                .get(&id)
                                .map(|v| v.as_ptr() as usize)
                        })
                        .ok_or(ExecutionError::MissingEntry(id))?
                };
                candidate.roots.write(slot, address as u64)?;
            }
            used += candidate.heap_extent;
        }
        let result = link(self, candidates)?;
        for (index, candidate) in candidates.iter().enumerate() {
            let object_start = unsafe { base.add(offsets[index]) };
            initialize_heap_tops(
                object_start,
                candidate.heap_extent,
                &candidate.instance.heap_top_specs,
                &candidate.program.get().top_slots,
                &candidate.roots,
                &candidate.instance.statics,
                &candidate.program.get().byte_tops,
                &candidate.program.get().bytes,
                &candidate.program.get().import_slots,
            )
            .map_err(|error| runtime_error(&self.machine, error))?;
        }
        self.vmctx.alloc_ptr = unsafe { base.add(heap_reserve) };
        Ok(result)
    }

    /// No fallible work remains after catalog acquisition. In particular,
    /// raw code/environment pointers must not enter the dispatch table while
    /// an installation error can still drop their owners.
    fn commit_batch_metadata<I>(&mut self, candidates: &[Candidate<'code, I>]) {
        for candidate in candidates {
            // Every dynamic top and import slot was just initialized in
            // this private block. Registration cannot move the heap.
            for slot in candidate.program.get().root_slots() {
                let address = candidate
                    .roots
                    .slot_address(slot)
                    .expect("each initialized slot is within the candidate block");
                self.machine.register_persistent_root(address);
            }
            self.commit_install_metadata(
                candidate.program.get(),
                &candidate.instance,
                &candidate.environment,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prepared_program::{DemandedHomeImage, DemandedImage};
    use crate::prepared_program::{GroupInventory, ImageRegistry};
    use tidepool_repr::execution_schema::{
        testing, Atom, CachedHomeOwner, CertifiedGroup, CheckedLayout, ConstructorDecl,
        ConstructorId, ExprFrame, FieldLayout, GlobalDecl, GlobalId, Group, HeapBinding, HeapRhs,
        ImportOwner, ModuleVersion, Signature, SignatureId, TopBinding, UpdatePolicy, ValueRef,
    };

    // Independent worklist oracle used only by bounded test graphs.
    fn reachable(edges: &[Vec<usize>], root: usize) -> BTreeSet<usize> {
        let mut result = BTreeSet::new();
        let mut work = vec![root];
        while let Some(node) = work.pop() {
            if result.insert(node) {
                work.extend(&edges[node]);
            }
        }
        result
    }

    fn receipt_reachability(graph: &BatchDependencyGraph) -> Vec<BTreeSet<usize>> {
        let edges = graph
            .components
            .iter()
            .map(|component| component.dependencies.clone())
            .collect::<Vec<_>>();
        graph
            .component_for_program
            .iter()
            .map(|&component| {
                reachable(&edges, component)
                    .into_iter()
                    .flat_map(|index| graph.components[index].members.iter().copied())
                    .collect()
            })
            .collect()
    }

    proptest::proptest! {
        #[test]
        fn dependency_components_match_independent_graph_reachability(
            n in 1usize..12,
            input in proptest::collection::vec((0usize..24, 0usize..24), 0..80),
        ) {
            let mut edges = vec![Vec::new(); n];
            for (from, to) in input { edges[from % n].push(to % n); }
            let expected = (0..n).map(|root| reachable(&edges, root)).collect::<Vec<_>>();
            let graph = BatchDependencyGraph::from_edges(edges);
            proptest::prop_assert_eq!(receipt_reachability(&graph), expected.clone());
            proptest::prop_assert_eq!(graph.components.iter().map(|component| component.members.len()).sum::<usize>(), n);
            for (index, component) in graph.components.iter().enumerate() {
                proptest::prop_assert!(component.dependencies.iter().all(|dependency| *dependency < index));
            }
            for a in 0..n { for b in 0..n {
                proptest::prop_assert_eq!(graph.component_for_program[a] == graph.component_for_program[b],
                    expected[a].contains(&b) && expected[b].contains(&a));
            }}
        }
    }

    fn linked_home(
        code: tidepool_repr::execution_schema::CertifiedGroupCode,
        registry: &ImageRegistry,
    ) -> Arc<PreparedNativeCode> {
        crate::prepared_program::native_code_tests::prepare_closed(
            NativeCodeBody::Home(code),
            registry,
        )
    }

    fn group(name: &str, ordinal: u32, other: &str) -> Arc<CompiledProgram> {
        group_with_imports(name, ordinal, &[other])
    }

    fn group_with_imports(name: &str, ordinal: u32, others: &[&str]) -> Arc<CompiledProgram> {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        if let tidepool_repr::execution_schema::Group::NonRecursive(top) = &mut wire.bindings[0] {
            top.identity = testing::identity("Fixture", name);
        }
        let imports = others
            .iter()
            .map(|other| {
                let imported = testing::identity("Fixture", other);
                wire.globals.push(GlobalDecl {
                    identity: imported.clone(),
                    rep: RuntimeRep::LiftedRef,
                    entry_signature: Some(SignatureId(0)),
                    required_evaluated: false,
                    required_generation: None,
                });
                ImportOwner::Source {
                    version: ModuleVersion([1; 32]),
                    binder: imported,
                }
            })
            .collect();
        let group = CertifiedGroup::admit(
            CachedHomeOwner {
                unit: "fixture".into(),
                module: "Fixture".into(),
                module_version: ModuleVersion([1; 32]),
                skinny_iface_sha256: [2; 32],
                product_sha256: [3; 32],
            },
            testing::projected_group(wire, ordinal).unwrap(),
            imports,
        )
        .unwrap();
        Arc::new(CompiledProgram::compile_certified_group(&group).unwrap())
    }

    fn cyclic_heap_top(name: &str, ordinal: u32, other: &str) -> Arc<CompiledProgram> {
        let mut wire = testing::wire_program();
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("Cycle", "Node"),
                testing::identity("Cycle", "Node"),
            ),
            host_id: tidepool_repr::DataConId(90_003),
            result_rep: RuntimeRep::LiftedRef,
            field_reps: vec![RuntimeRep::LiftedRef],
            strict_fields: vec![false],
            layout: CheckedLayout {
                fields: vec![FieldLayout {
                    rep: RuntimeRep::LiftedRef,
                    offset: 0,
                }],
                alignment: 8,
                payload_size: 8,
                root_mask: vec![true],
            },
            tag: 1,
            family_size: 1,
        });
        wire.expressions.nodes.clear();
        if let tidepool_repr::execution_schema::Group::NonRecursive(top) = &mut wire.bindings[0] {
            top.identity = testing::identity("Fixture", name);
            top.binding.rhs = HeapRhs::Constructor {
                constructor: ConstructorId(0),
                fields: vec![Atom::Ref(ValueRef::Global(GlobalId(0)))],
            };
        }
        let imported = testing::identity("Fixture", other);
        wire.globals.push(GlobalDecl {
            identity: imported.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            required_generation: None,
        });
        let certified = CertifiedGroup::admit(
            CachedHomeOwner {
                unit: "fixture".into(),
                module: "Fixture".into(),
                module_version: ModuleVersion([1; 32]),
                skinny_iface_sha256: [2; 32],
                product_sha256: [3; 32],
            },
            testing::projected_group(wire, ordinal).unwrap(),
            vec![ImportOwner::Source {
                version: ModuleVersion([1; 32]),
                binder: imported,
            }],
        )
        .unwrap();
        Arc::new(CompiledProgram::compile_certified_group(&certified).unwrap())
    }

    fn static_group() -> Arc<CompiledProgram> {
        let mut wire = testing::wire_program();
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("Static", "Tag"),
                testing::identity("Static", "Tag"),
            ),
            host_id: tidepool_repr::DataConId(90_001),
            result_rep: RuntimeRep::LiftedRef,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
            tag: 1,
            family_size: 1,
        });
        if let tidepool_repr::execution_schema::Group::NonRecursive(top) = &mut wire.bindings[0] {
            top.identity = testing::identity("Fixture", "static");
            top.binding.rhs = HeapRhs::Constructor {
                constructor: ConstructorId(0),
                fields: vec![],
            };
        }
        wire.expressions.nodes.clear();
        let group = CertifiedGroup::admit(
            CachedHomeOwner {
                unit: "fixture".into(),
                module: "Fixture".into(),
                module_version: ModuleVersion([1; 32]),
                skinny_iface_sha256: [2; 32],
                product_sha256: [3; 32],
            },
            testing::projected_group(wire, 11).unwrap(),
            vec![],
        )
        .unwrap();
        Arc::new(CompiledProgram::compile_certified_group(&group).unwrap())
    }

    fn caf_group() -> Arc<CompiledProgram> {
        Arc::new(CompiledProgram::compile_certified_group(&certified_caf_group()).unwrap())
    }

    fn certified_caf_group() -> CertifiedGroup {
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("Caf", "Value"),
                testing::identity("Caf", "Value"),
            ),
            host_id: tidepool_repr::DataConId(90_002),
            result_rep: RuntimeRep::LiftedRef,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
            tag: 1,
            family_size: 1,
        });
        wire.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        if let tidepool_repr::execution_schema::Group::NonRecursive(top) = &mut wire.bindings[0] {
            top.identity = testing::identity("Fixture", "caf");
            top.binding.rhs = HeapRhs::Thunk {
                signature: SignatureId(0),
                update: UpdatePolicy::Memoize,
                captures: vec![],
                body: 0,
            };
        }
        CertifiedGroup::admit(
            CachedHomeOwner {
                unit: "fixture".into(),
                module: "Fixture".into(),
                module_version: ModuleVersion([1; 32]),
                skinny_iface_sha256: [2; 32],
                product_sha256: [3; 32],
            },
            testing::projected_group(wire, 12).unwrap(),
            vec![],
        )
        .unwrap()
    }

    #[test]
    fn batch_literal_tops_survive_promotion_and_retirement() {
        const LITERAL: &[u8] = b"batch literal\0";
        let mut producer = testing::wire_program();
        producer.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        producer.constructors.push(ConstructorDecl {
            identity: tidepool_repr::execution_schema::testing::constructor_identity(
                testing::identity("Literal", "Value"),
                testing::identity("Literal", "Value"),
            ),
            host_id: tidepool_repr::DataConId(90_004),
            result_rep: RuntimeRep::LiftedRef,
            field_reps: vec![],
            strict_fields: vec![],
            layout: CheckedLayout {
                fields: vec![],
                alignment: 1,
                payload_size: 0,
                root_mask: vec![],
            },
            tag: 1,
            family_size: 1,
        });
        producer.expressions.nodes[0] = ExprFrame::Construct {
            constructor: ConstructorId(0),
            fields: vec![],
        };
        producer.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("Fixture", "literal"),
            binding: HeapBinding {
                id: ValueId(1),
                rhs: HeapRhs::Bytes(LITERAL.to_vec()),
            },
        }));
        producer.signatures.push(Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::Address]),
        });
        producer
            .expressions
            .nodes
            .push(ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(
                ValueId(1),
            ))]));
        producer.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("Fixture", "readLiteral"),
            binding: HeapBinding {
                id: ValueId(2),
                rhs: HeapRhs::Function {
                    signature: SignatureId(1),
                    parameters: vec![],
                    captures: vec![],
                    body: 1,
                },
            },
        }));
        let producer = Arc::new(
            CompiledProgram::compile_prepared_definitions(&testing::prepare(producer).unwrap())
                .unwrap(),
        );
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let ids = machine
            .install_shared_batch(vec![BatchProgram {
                image: producer,
                imports: vec![],
            }])
            .unwrap();
        machine.pin(ids[0]).unwrap();
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: false,
        };
        // The result starts in the nursery. Retention promotes it and fixes
        // sibling roots while the byte top is live.
        let result = machine
            .run_entry_retained(ids[0], ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(value)] = result.values.as_slice() else {
            panic!("producer must return a managed constructor");
        };
        assert!(matches!(
            machine.inspect_outer(*value, RealmId::ROOT).unwrap(),
            PreparedOuter::Constructor { .. }
        ));
        assert!(machine.release(*value));
        let literal_before = machine
            .run_entry_retained(ids[0], ValueId(2), &[], call, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Scalar(address)] = literal_before.values.as_slice() else {
            panic!("accessor must return the raw literal address");
        };
        let address = *address;
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(retired.programs.is_empty());
        let literal_after = machine
            .run_entry_retained(ids[0], ValueId(2), &[], call, RealmId::ROOT)
            .unwrap();
        assert_eq!(literal_after.values, vec![PreparedResult::Scalar(address)]);
        assert!(machine.unpin(ids[0]));
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(retired.programs, vec![ids[0]]);
        // SAFETY: this address came from the admitted Bytes top; the machine's
        // permanent literal pool retains its allocation after producer retirement.
        assert_eq!(
            unsafe { std::slice::from_raw_parts(address as *const u8, LITERAL.len()) },
            LITERAL
        );
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn batch_source_descendants_retain_only_admitted_declaring_site_dependencies() {
        use tidepool_repr::execution_schema::{SiteDelivery, SiteRow, TypeNodeId};
        let options = PreparedMachineOptions {
            nursery_bytes: 4096,
        };
        let producer_code = Arc::new(super::super::tests::boxed_shape_program(930, 931));
        let (mut machine, producer) = PreparedMachine::new_shared(producer_code, options).unwrap();
        let mut wire = testing::wire_program();
        wire.types = testing::closed_type_graph(
            testing::identity("BatchSites", "Reply"),
            tidepool_repr::type_graph::DeclarationForm::Text,
        );
        wire.sites.push(SiteRow {
            site: 601,
            origin: "BatchSites.hs:1".into(),
            ordinal: 0,
            delivery: SiteDelivery::HostAnswer,
            wire: TypeNodeId(0),
            inputs: vec![TypeNodeId(0)],
        });
        let issuer_code = Arc::new(
            CompiledProgram::compile(
                &tidepool_repr::execution_schema::link_program(
                    testing::prepare(wire).unwrap(),
                    &Default::default(),
                )
                .unwrap(),
            )
            .unwrap(),
        );
        let issuer = machine
            .install_shared(issuer_code.clone(), ImportBindings::new())
            .unwrap();
        let unrelated = machine
            .install_shared(issuer_code, ImportBindings::new())
            .unwrap();
        let payload = machine.retain_top(producer, ValueId(0)).unwrap();
        let token = super::super::tests::claim_declaring_site(
            &mut machine,
            issuer,
            producer,
            payload,
            false,
        );
        let offered_signature = machine.programs.retained[&producer]
            .program
            .get()
            .top_exports[&ValueId(0)]
            .entry_signature
            .clone();
        let receipt = machine
            .install_shared_batch_with_leases(
                vec![
                    BatchProgram {
                        image: group("a", 0, "old"),
                        imports: vec![BatchImport::Existing {
                            handle: token,
                            entry_signature: offered_signature,
                        }],
                    },
                    BatchProgram {
                        image: group("b", 1, "a"),
                        imports: vec![BatchImport::Source {
                            group: 0,
                            binding: ValueId(0),
                        }],
                    },
                    BatchProgram {
                        image: group("c", 2, "a"),
                        imports: vec![BatchImport::Source {
                            group: 0,
                            binding: ValueId(0),
                        }],
                    },
                ],
                vec![],
            )
            .unwrap();
        assert_eq!(
            receipt_reachability(&receipt.dependencies),
            vec![
                BTreeSet::from([0]),
                BTreeSet::from([0, 1]),
                BTreeSet::from([0, 2]),
            ]
        );
        let programs = receipt.programs;
        let retained = machine.retain_top(programs[1], ValueId(0)).unwrap();
        let sibling = machine.retain_top(programs[2], ValueId(0)).unwrap();
        for handle in [retained, sibling] {
            let sites = machine.handles.handle(handle.raw()).unwrap().sites.to_set();
            assert_eq!(sites.len(), 1);
            assert_eq!(sites.iter().next().unwrap().owner(), issuer);
        }
        assert!(machine.release(sibling));
        assert!(machine.release(token));
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(retired.programs.contains(&programs[2]));
        assert!(retired.programs.contains(&unrelated));
        assert!(!retired.programs.contains(&issuer));
        assert!(!retired.programs.contains(&programs[0]));
        let returned = machine
            .run_entry_retained(
                programs[1],
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 100,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(returned)] = returned.values.as_slice() else {
            panic!("source closure")
        };
        assert_eq!(
            machine
                .handles
                .handle(returned.raw())
                .unwrap()
                .sites
                .to_set()
                .iter()
                .next()
                .unwrap()
                .owner(),
            issuer
        );
        assert!(machine.release(*returned));
        let parcel = machine.export_parcel(retained).unwrap();
        assert_eq!(parcel.images().len(), 4);
        drop(machine);
        let (mut receiver, _) = PreparedMachine::new_shared(
            Arc::new(super::super::tests::boxed_shape_program(930, 931)),
            options,
        )
        .unwrap();
        let imported = receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
        receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
        let repeated = receiver.export_parcel(imported.value).unwrap();
        assert_eq!(repeated.images().len(), 4);
        assert!(receiver.release(imported.value));
        receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
        assert_eq!(receiver.handle_count(), 0);
        assert_eq!(receiver.residency().root_cells, 0);
    }

    #[test]
    fn shared_site_chain_keeps_target_slots_and_parcel_graph_linear() {
        use tidepool_repr::shared_union::SharedUnion;
        let options = PreparedMachineOptions {
            nursery_bytes: 4096,
        };
        let producer_code = Arc::new(super::super::tests::boxed_shape_program(930, 931));
        let issuer_code = super::super::tests::declaring_site_image(602);
        let chain_code = group_with_imports("a", 22, &["old", "a"]);
        for (n, payload_classes) in [8usize, 16, 32, 64]
            .into_iter()
            .flat_map(|n| [1, 2].map(|classes| (n, classes)))
        {
            let (mut machine, producer) =
                PreparedMachine::new_shared(producer_code.clone(), options).unwrap();
            let mut producers = vec![producer];
            for _ in 1..payload_classes {
                producers.push(
                    machine
                        .install_shared(producer_code.clone(), ImportBindings::new())
                        .unwrap(),
                );
            }
            let offered_signature = machine.programs.retained[&producer]
                .program
                .get()
                .top_exports[&ValueId(0)]
                .entry_signature
                .clone();
            let mut issuers = Vec::new();
            let mut tokens = Vec::new();
            for index in 0..=n {
                let issuer = machine
                    .install_shared(issuer_code.clone(), ImportBindings::new())
                    .unwrap();
                let producer = producers[index % payload_classes];
                let payload = machine.retain_top(producer, ValueId(0)).unwrap();
                tokens.push(super::super::tests::claim_declaring_site(
                    &mut machine,
                    issuer,
                    producer,
                    payload,
                    false,
                ));
                issuers.push(issuer);
            }
            // Equal compiled rows are independently installed, exact physical owners.
            assert_eq!(issuers.iter().collect::<BTreeSet<_>>().len(), n + 1);
            let receipt = machine
                .install_shared_batch_with_leases(
                    (0..=n)
                        .map(|index| BatchProgram {
                            image: chain_code.clone(),
                            imports: vec![
                                BatchImport::Existing {
                                    handle: tokens[index],
                                    entry_signature: offered_signature.clone(),
                                },
                                BatchImport::Source {
                                    group: if index == n {
                                        n
                                    } else {
                                        index.saturating_sub(1)
                                    },
                                    binding: ValueId(0),
                                },
                            ],
                        })
                        .collect(),
                    vec![],
                )
                .unwrap();
            assert_eq!(receipt.dependencies.components.len(), n + 1);
            assert_eq!(
                receipt
                    .dependencies
                    .components
                    .iter()
                    .map(|component| component.dependencies.len())
                    .sum::<usize>(),
                n - 1
            );
            let own_slot = chain_code.import_slots[0].slot;
            let target_slot = chain_code.import_slots[1].slot;
            for index in 0..n {
                let slots = &machine.programs.retained[&receipt.programs[index]].sites;
                assert_eq!(
                    slots[&own_slot]
                        .to_set()
                        .iter()
                        .map(|site| site.owner())
                        .collect::<BTreeSet<_>>(),
                    BTreeSet::from([issuers[index]])
                );
                let expected = issuers[..index.max(1)]
                    .iter()
                    .copied()
                    .collect::<BTreeSet<_>>();
                assert_eq!(
                    slots[&target_slot]
                        .to_set()
                        .iter()
                        .map(|site| site.owner())
                        .collect::<BTreeSet<_>>(),
                    expected
                );
            }
            let retained = machine
                .retain_top(receipt.programs[n - 1], ValueId(0))
                .unwrap();
            let unrelated_program = receipt.programs[n];
            let unrelated_instance =
                Arc::downgrade(&machine.programs.retained[&unrelated_program].instance);
            let original_owners = issuers[..n].iter().copied().collect::<BTreeSet<_>>();
            assert_eq!(
                machine
                    .handles
                    .handle(retained.raw())
                    .unwrap()
                    .sites
                    .to_set()
                    .iter()
                    .map(|site| site.owner())
                    .collect::<BTreeSet<_>>(),
                original_owners
            );
            for token in tokens {
                assert!(machine.release(token));
            }
            let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
            assert!(retired.programs.contains(&unrelated_program));
            assert!(retired.programs.contains(&issuers[n]));
            assert!(unrelated_instance.upgrade().is_none());
            let graph_stats = |machine: &PreparedMachine<'_>| {
                let roots = machine.handles.site_dependency_roots().chain(
                    machine
                        .programs
                        .retained
                        .values()
                        .flat_map(|program| program.sites.values()),
                );
                let mut direct_tokens = 0;
                let stats =
                    SharedUnion::visit_leaves_many(roots.map(SiteDependencies::graph), |leaf| {
                        direct_tokens += leaf.len()
                    });
                (stats, direct_tokens)
            };
            let (before, direct_tokens) = graph_stats(&machine);
            assert_eq!(before.leaves, n);
            assert_eq!(direct_tokens, n);
            assert!(before.nodes <= 2 * n + 2, "shared chain: {before:?}");
            assert!(before.edges <= 2 * n + 2, "shared chain: {before:?}");
            // Remember physical instances independently of parcel indices and
            // destination ProgramIds. Equal compiled rows cannot identify the
            // correct issuer for an individual imported slot.
            let chain_instances = receipt.programs[..n]
                .iter()
                .map(|program| Arc::downgrade(&machine.programs.retained[program].instance))
                .collect::<Vec<_>>();
            let issuer_instances = issuers[..n]
                .iter()
                .map(|program| Arc::downgrade(&machine.programs.retained[program].instance))
                .collect::<Vec<_>>();
            let parcel = machine.export_parcel(retained).unwrap();
            assert!(machine.release(retained));
            drop(machine);
            let (mut receiver, _) =
                PreparedMachine::new_shared(producer_code.clone(), options).unwrap();
            // Real unrelated installations offset the destination's physical IDs.
            for _ in 0..(3 * n) {
                receiver
                    .install_shared(producer_code.clone(), ImportBindings::new())
                    .unwrap();
            }
            let imported = receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
            assert_eq!(receiver.handle_count(), 1);
            receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
            let mapped = receiver
                .handles
                .handle(imported.value.raw())
                .unwrap()
                .sites
                .to_set();
            assert_eq!(mapped.len(), n);
            assert!(mapped
                .iter()
                .all(|site| !original_owners.contains(&site.owner())));
            for site in &mapped {
                assert_eq!(
                    receiver.programs.retained[&site.owner()]
                        .program
                        .get()
                        .definition_facts()
                        .sites[site.row()]
                    .site,
                    602
                );
            }
            let destination_for = |instance: &std::sync::Weak<InstanceImage>| {
                let matches = receiver
                    .programs
                    .retained
                    .iter()
                    .filter(|(_, program)| {
                        std::sync::Weak::ptr_eq(instance, &Arc::downgrade(&program.instance))
                    })
                    .map(|(program, _)| *program)
                    .collect::<Vec<_>>();
                assert_eq!(matches.len(), 1, "one destination per physical instance");
                matches[0]
            };
            let mapped_issuers = issuer_instances
                .iter()
                .map(destination_for)
                .collect::<Vec<_>>();
            let mut own_words = BTreeSet::new();
            for (index, instance) in chain_instances.iter().enumerate() {
                let program = &receiver.programs.retained[&destination_for(instance)];
                let own_word = program.roots.read(own_slot).unwrap();
                own_words.insert(own_word);
                let slots = &program.sites;
                assert_eq!(
                    slots[&own_slot]
                        .to_set()
                        .iter()
                        .map(|site| site.owner())
                        .collect::<BTreeSet<_>>(),
                    BTreeSet::from([mapped_issuers[index]]),
                    "own slot must retain its exact mapped issuer"
                );
                assert_eq!(
                    slots[&target_slot]
                        .to_set()
                        .iter()
                        .map(|site| site.owner())
                        .collect::<BTreeSet<_>>(),
                    mapped_issuers[..index.max(1)].iter().copied().collect(),
                    "target slot must retain its exact mapped dependency prefix"
                );
            }
            assert_eq!(
                own_words.len(),
                payload_classes,
                "payload aliases survive copying"
            );
            receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
            let (after, direct_tokens) = graph_stats(&receiver);
            assert_eq!(after.leaves, n, "parcel roots share one remapping memo");
            assert_eq!(direct_tokens, n);
            assert!(after.nodes <= 6 * n + 4, "remapped shared chain: {after:?}");
            assert!(after.edges <= 8 * n + 4, "remapped shared chain: {after:?}");
            println!("shared site graph n={n}, payload_classes={payload_classes}: before={before:?}, after={after:?}, direct_tokens={direct_tokens}");
            let repeated = receiver.export_parcel(imported.value).unwrap();
            drop(repeated);
            assert!(receiver.release(imported.value));
            receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
            assert_eq!(receiver.handle_count(), 0);
            assert_eq!(receiver.residency().root_cells, 0);
        }
    }

    #[test]
    fn batch_dependency_components_exclude_unrelated_instances_and_close_cycles() {
        #[derive(Clone)]
        struct TraceBytes(Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for TraceBytes {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let trace = TraceBytes(Arc::new(std::sync::Mutex::new(Vec::new())));
        let writer = trace.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .without_time()
            .with_env_filter("tidepool_codegen::image_install=debug")
            .with_writer(move || writer.clone())
            .finish();
        let guard = tracing::subscriber::set_default(subscriber);
        let a = group("a", 2, "b");
        let b = group("b", 7, "a");
        let c = group("c", 9, "c");
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let batch = || {
            vec![
                BatchProgram {
                    image: Arc::clone(&a),
                    imports: vec![BatchImport::Source {
                        group: 1,
                        binding: ValueId(0),
                    }],
                },
                BatchProgram {
                    image: Arc::clone(&b),
                    imports: vec![BatchImport::Source {
                        group: 0,
                        binding: ValueId(0),
                    }],
                },
                BatchProgram {
                    image: Arc::clone(&c),
                    imports: vec![BatchImport::Source {
                        group: 2,
                        binding: ValueId(0),
                    }],
                },
            ]
        };
        let first = machine
            .install_shared_batch_with_leases(batch(), vec![])
            .unwrap();
        let _checks = CollectionOverrides::disabled();
        crate::host_fns::set_gc_poison(true);
        let second = machine
            .install_shared_batch_with_leases(batch(), vec![])
            .unwrap();
        let expected = vec![
            BTreeSet::from([0, 1]),
            BTreeSet::from([0, 1]),
            BTreeSet::from([2]),
        ];
        assert_eq!(receipt_reachability(&first.dependencies), expected);
        assert_eq!(receipt_reachability(&second.dependencies), expected);
        for (first, second) in first.programs.iter().zip(&second.programs) {
            assert_ne!(first, second);
        }
        drop(guard);
        let output = String::from_utf8(trace.0.lock().unwrap().clone()).unwrap();
        let summaries = output
            .lines()
            .filter(|line| line.contains("native batch closure summary"))
            .collect::<Vec<_>>();
        assert_eq!(summaries.len(), 2, "one summary per actual batch");
        for (collections, summary) in summaries.into_iter().enumerate() {
            for field in [
                "candidates=3",
                "imports=3",
                "source_edges=3",
                "components=2",
                "component_edges=0",
                "largest_component=2",
                "site_import_slots=3",
                "site_graph_nodes=0",
                "site_graph_edges=0",
                "site_graph_leaves=0",
                "site_leaf_tokens=0",
            ] {
                assert!(
                    summary.split_whitespace().any(|token| token == field),
                    "missing exact {field}: {summary}"
                );
            }
            let value = |field: &str| {
                summary
                    .split_whitespace()
                    .filter_map(|token| token.split_once('='))
                    .find_map(|(key, value)| (key == field).then_some(value))
                    .unwrap_or_else(|| panic!("missing {field}: {summary}"))
                    .parse::<u64>()
                    .expect("numeric field")
            };
            assert_eq!(value("installation_collections"), collections as u64);
            assert_eq!(
                value("heap_reserve_bytes"),
                [&a, &b, &c]
                    .iter()
                    .map(|image| heap_top_extent(&image.heap_top_specs).unwrap() as u64)
                    .sum::<u64>()
            );
            assert!(
                value("closure_ns") + value("post_closure_install_ns") <= value("batch_total_ns")
            );
        }
    }

    #[test]
    fn cyclic_batch_installs_atomically_and_retires_after_final_pin() {
        let a = group("a", 2, "b");
        let b = group("b", 7, "a");
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let batch = || {
            vec![
                BatchProgram {
                    image: Arc::clone(&a),
                    imports: vec![BatchImport::Source {
                        group: 1,
                        binding: ValueId(0),
                    }],
                },
                BatchProgram {
                    image: Arc::clone(&b),
                    imports: vec![BatchImport::Source {
                        group: 0,
                        binding: ValueId(0),
                    }],
                },
            ]
        };
        let ids = machine.install_shared_batch(batch()).unwrap();
        assert_eq!(ids.len(), 2);
        let second = machine.install_shared_batch(batch()).unwrap();
        let first_b = machine.retain_top(ids[1], ValueId(0)).unwrap();
        let second_b = machine.retain_top(second[1], ValueId(0)).unwrap();
        assert_ne!(
            machine.handle_current_pointer(first_b),
            machine.handle_current_pointer(second_b)
        );
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: true,
        };
        let first_a = machine
            .run_entry_retained(ids[0], ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(returned_b)] = first_a.values.as_slice() else {
            panic!("group a must return imported group b's closure");
        };
        assert_eq!(
            machine.handle_current_pointer(*returned_b),
            machine.handle_current_pointer(first_b)
        );
        assert!(machine.release(*returned_b));
        let second_a = machine
            .run_entry_retained(second[0], ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(returned_second_b)] = second_a.values.as_slice() else {
            panic!("second group a must return its own group b's closure");
        };
        assert_eq!(
            machine.handle_current_pointer(*returned_second_b),
            machine.handle_current_pointer(second_b)
        );
        assert!(machine.release(*returned_second_b));
        assert!(machine.release(first_b));
        assert!(machine.release(second_b));
        machine.pin(ids[0]).unwrap();
        let first = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(first.programs.len(), 2);
        assert_eq!(machine.residency().programs, 2);
        assert!(machine.unpin(ids[0]));
        let last = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(last.programs.len(), 2);
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn cross_group_heap_top_cycle_survives_collection_and_retires() {
        let a = cyclic_heap_top("a", 21, "b");
        let b = cyclic_heap_top("b", 22, "a");
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let ids = machine
            .install_shared_batch(vec![
                BatchProgram {
                    image: a,
                    imports: vec![BatchImport::Source {
                        group: 1,
                        binding: ValueId(0),
                    }],
                },
                BatchProgram {
                    image: b,
                    imports: vec![BatchImport::Source {
                        group: 0,
                        binding: ValueId(0),
                    }],
                },
            ])
            .unwrap();
        let first = machine.retain_top(ids[0], ValueId(0)).unwrap();
        let second = machine.retain_top(ids[1], ValueId(0)).unwrap();
        for id in &ids {
            machine.pin(*id).unwrap();
        }
        let first_collection = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(first_collection.programs.is_empty(), "{first_collection:?}");
        assert_eq!(machine.residency().programs, 2);
        let PreparedOuter::Constructor {
            fields: first_fields,
            ..
        } = machine.inspect_outer(first, RealmId::ROOT).unwrap();
        let [PreparedResult::Managed(first_peer)] = first_fields.as_slice() else {
            panic!("first heap top must point to its peer");
        };
        assert_eq!(
            machine.handle_current_pointer(*first_peer),
            machine.handle_current_pointer(second)
        );
        let PreparedOuter::Constructor {
            fields: second_fields,
            ..
        } = machine.inspect_outer(second, RealmId::ROOT).unwrap();
        let [PreparedResult::Managed(second_peer)] = second_fields.as_slice() else {
            panic!("second heap top must point back to its peer");
        };
        assert_eq!(
            machine.handle_current_pointer(*second_peer),
            machine.handle_current_pointer(first)
        );
        for handle in [*first_peer, *second_peer, first, second] {
            assert!(machine.release(handle));
        }
        assert_eq!(machine.residency().programs, 2);
        for id in &ids {
            assert!(machine.unpin(*id));
        }
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(retired.programs.len(), 2);
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn target_and_reachable_source_group_share_one_atomic_install() {
        let groups = [certified_caf_group()];
        let binder = SourceBinder {
            version: ModuleVersion([1; 32]),
            binder: testing::identity("Fixture", "caf"),
        };
        let demand = GroupInventory::new(&groups)
            .unwrap()
            .seal([binder.clone()])
            .unwrap();
        let registry = ImageRegistry::new();
        let images = demand.compile(&registry).unwrap();
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        wire.globals.push(GlobalDecl {
            identity: binder.binder.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            required_generation: None,
        });
        let prepared = testing::prepare(wire).unwrap();
        let target = registry
            .get_or_compile_prepared(&prepared, || {
                CompiledProgram::compile_prepared_definitions(&prepared).map(Arc::new)
            })
            .unwrap();
        let code = linked_home(images[0].group().code_identity(), &registry);
        let lease =
            BatchLeaseRequest::new(0, code.request(images[0].domain(), ValueId(0)).unwrap());
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let installed = machine
            .install_shared_batch_with_leases(
                vec![
                    BatchProgram {
                        image: Arc::clone(code.image()),
                        imports: vec![],
                    },
                    BatchProgram {
                        image: target,
                        imports: vec![BatchImport::Source {
                            group: 0,
                            binding: ValueId(0),
                        }],
                    },
                ],
                vec![lease],
            )
            .unwrap();
        assert_eq!(installed.programs.len(), 2);
        let [source_lease] = installed.leases.as_slice() else {
            panic!("one requested source binder must be materialized");
        };
        assert_eq!(source_lease.instance().program(), installed.programs[0]);
        assert_eq!(source_lease.export(), &binder.binder);
        let target_result = machine
            .run_entry_retained(
                installed.programs[1],
                prepared.entry(),
                &[],
                PreparedCallOptions {
                    observation_budget: 0,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(returned)] = target_result.values.as_slice() else {
            panic!("target must return its certified source CAF");
        };
        assert_eq!(
            machine.handle_current_pointer(*returned),
            machine.handle_current_pointer(source_lease.handle())
        );
        assert!(machine.release(*returned));
        assert!(machine.release(source_lease.handle()));
    }

    #[test]
    fn recursive_home_exports_preserve_nonsequential_value_ids() {
        let mut wire = testing::wire_program();
        let Group::NonRecursive(template) = wire.bindings[0].clone() else {
            unreachable!()
        };
        let expected = [("z", ValueId(8)), ("a", ValueId(3)), ("m", ValueId(12))];
        let tops = expected
            .iter()
            .enumerate()
            .map(|(index, (name, id))| {
                let mut top = template.clone();
                top.identity = testing::identity("Fixture", name);
                top.binding.id = *id;
                let HeapRhs::Function { body, .. } = &mut top.binding.rhs else {
                    unreachable!()
                };
                *body = index;
                top
            })
            .collect();
        wire.expressions.nodes = vec![wire.expressions.nodes[0].clone(); expected.len()];
        wire.bindings = vec![Group::Recursive(tops)];
        let group = CertifiedGroup::admit(
            CachedHomeOwner {
                unit: "fixture".into(),
                module: "Fixture".into(),
                module_version: ModuleVersion([1; 32]),
                skinny_iface_sha256: [2; 32],
                product_sha256: [3; 32],
            },
            testing::projected_group(wire, 9).unwrap(),
            vec![],
        )
        .unwrap();
        let registry = ImageRegistry::new();
        let image = DemandedHomeImage::prepare(
            group.code_identity(),
            &[],
            &BTreeMap::new(),
            &BTreeMap::new(),
            &registry,
        )
        .unwrap();
        let code = linked_home(group.code_identity(), &registry);
        let domain = super::super::super::SourceInstanceDomain::single();
        let requests = expected
            .iter()
            .map(|(_, value)| BatchLeaseRequest::new(0, code.request(domain, *value).unwrap()))
            .collect();
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let installed = machine
            .install_shared_batch_with_leases(
                vec![BatchProgram {
                    image: Arc::clone(image.image()),
                    imports: vec![],
                }],
                requests,
            )
            .unwrap();
        assert_eq!(installed.programs.len(), 1);
        assert_eq!(installed.leases.len(), expected.len());
        for (name, value) in expected {
            let lease = installed
                .leases
                .iter()
                .find(|lease| lease.export() == &testing::identity("Fixture", name))
                .unwrap();
            assert_eq!(lease.value(), value);
            let direct = machine.retain_top(installed.programs[0], value).unwrap();
            assert_eq!(
                machine.handle_current_pointer(direct),
                machine.handle_current_pointer(lease.handle())
            );
            assert!(machine.release(direct));
            assert!(machine.release(lease.handle()));
        }
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn neutral_home_image_installs_exact_root_and_executes_without_live_import_ids() {
        let groups = [certified_caf_group()];
        let binder = SourceBinder {
            version: ModuleVersion([1; 32]),
            binder: testing::identity("Fixture", "caf"),
        };
        let registry = ImageRegistry::new();
        let neutral = DemandedHomeImage::prepare(
            groups[0].code_identity(),
            &[],
            &BTreeMap::new(),
            &BTreeMap::new(),
            &registry,
        )
        .unwrap();
        let legacy = DemandedImage::compile_source_with_literals(
            groups[0].clone(),
            &registry,
            &BTreeMap::new(),
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(Arc::ptr_eq(neutral.image(), legacy.image()));
        let mut wire = testing::wire_program();
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.expressions.nodes[0] = ExprFrame::Enter {
            callee: Atom::Ref(ValueRef::Global(GlobalId(0))),
            signature: SignatureId(0),
        };
        wire.globals.push(GlobalDecl {
            identity: binder.binder.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            required_generation: None,
        });
        let prepared = testing::prepare(wire).unwrap();
        let target = registry
            .get_or_compile_prepared(&prepared, || {
                CompiledProgram::compile_prepared_definitions(&prepared).map(Arc::new)
            })
            .unwrap();
        let code = linked_home(neutral.code().clone(), &registry);
        let domain = super::super::super::SourceInstanceDomain::single();
        let lease = BatchLeaseRequest::new(0, code.request(domain, ValueId(0)).unwrap());
        assert!(matches!(
            code.request(domain, ValueId(999)),
            Err(ExecutionError::MissingEntry(ValueId(999)))
        ));
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let installed = machine
            .install_shared_batch_with_leases(
                vec![
                    BatchProgram {
                        image: Arc::clone(neutral.image()),
                        imports: vec![],
                    },
                    BatchProgram {
                        image: target,
                        imports: vec![BatchImport::Source {
                            group: 0,
                            binding: ValueId(0),
                        }],
                    },
                ],
                vec![lease],
            )
            .unwrap();
        assert_eq!(installed.programs.len(), 2);
        let [source_lease] = installed.leases.as_slice() else {
            panic!("one requested source binder must be materialized");
        };
        assert_eq!(source_lease.instance().program(), installed.programs[0]);
        assert_eq!(source_lease.export(), &binder.binder);
        assert!(!machine.handle_is_evaluated(source_lease.handle()).unwrap());
        let target_result = machine
            .run_entry_retained(
                installed.programs[1],
                prepared.entry(),
                &[],
                PreparedCallOptions {
                    observation_budget: 0,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(returned)] = target_result.values.as_slice() else {
            panic!("target must return its certified source CAF");
        };
        assert_eq!(
            machine.handle_current_pointer(*returned),
            machine.handle_current_pointer(source_lease.handle())
        );
        assert!(machine.handle_is_evaluated(source_lease.handle()).unwrap());
        assert!(machine.release(*returned));
        assert!(machine.release(source_lease.handle()));
    }

    #[test]
    fn bad_source_edge_keeps_existing_machine_unchanged() {
        let image = group("a", 2, "b");
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let before = machine.residency();
        assert!(machine
            .install_shared_batch(vec![BatchProgram {
                image,
                imports: vec![BatchImport::Source {
                    group: 1,
                    binding: ValueId(0),
                }],
            }])
            .is_err());
        assert_eq!(machine.residency(), before);
    }

    #[test]
    fn source_signature_mismatch_rejects_entire_batch() {
        let mut a = group("a", 2, "b");
        let b = group("b", 7, "a");
        Arc::get_mut(&mut a).unwrap().import_slots[0].entry_signature = Some(Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        });
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let result = machine.install_shared_batch(vec![
            BatchProgram {
                image: a,
                imports: vec![BatchImport::Source {
                    group: 1,
                    binding: ValueId(0),
                }],
            },
            BatchProgram {
                image: b,
                imports: vec![BatchImport::Source {
                    group: 0,
                    binding: ValueId(0),
                }],
            },
        ]);
        let Err(ExecutionError::BatchImportContract(evidence)) = result else {
            panic!("wrong source signature must refuse the whole batch");
        };
        assert_eq!((evidence.program, evidence.import_position), (0, 0));
        assert_eq!(
            evidence.required_identity,
            testing::identity("Fixture", "b")
        );
        assert_eq!(
            evidence.offered_identity,
            Some(evidence.required_identity.clone())
        );
        assert_eq!(
            evidence.required_signature,
            Some(Signature {
                arguments: vec![],
                results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
            })
        );
        assert_eq!(
            evidence.offered_signature,
            Some(Signature {
                arguments: vec![],
                results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
            })
        );
        assert!(matches!(
            evidence.selected,
            super::super::super::BatchImportSelection::Source {
                group: 1,
                binding: ValueId(0)
            }
        ));
        assert_eq!(evidence.owner, None);
        assert_eq!(machine.residency(), ResidencyCounts::default());
    }

    #[test]
    fn batch_copies_static_regions_per_installation() {
        let image = static_group();
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let first = machine
            .install_shared_batch(vec![BatchProgram {
                image: Arc::clone(&image),
                imports: vec![],
            }])
            .unwrap()[0];
        let second = machine
            .install_shared_batch(vec![BatchProgram {
                image,
                imports: vec![],
            }])
            .unwrap()[0];
        let first_top = machine.retain_top(first, ValueId(0)).unwrap();
        let second_top = machine.retain_top(second, ValueId(0)).unwrap();
        assert_ne!(
            machine.handle_current_pointer(first_top),
            machine.handle_current_pointer(second_top)
        );
        assert!(machine.release(first_top));
        assert!(machine.release(second_top));
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(retired.programs.len(), 2);
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn collection_after_final_program_retirement_keeps_machine_reusable() {
        let image = static_group();
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        machine
            .install_shared_batch(vec![BatchProgram {
                image: Arc::clone(&image),
                imports: vec![],
            }])
            .unwrap();
        assert_eq!(
            machine
                .collect_major(machine.quiesce().unwrap())
                .unwrap()
                .programs
                .len(),
            1
        );
        assert_eq!(machine.machine.stack_map_link_count(), 0);
        assert!(machine
            .collect_major(machine.quiesce().unwrap())
            .unwrap()
            .programs
            .is_empty());
        assert_eq!(machine.machine.stack_map_link_count(), 0);
        let second = machine
            .install_shared_batch(vec![BatchProgram {
                image,
                imports: vec![],
            }])
            .unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(machine.residency().programs, 1);
    }

    struct CollectionOverrides;

    impl CollectionOverrides {
        fn disabled() -> Self {
            crate::host_fns::set_gc_poison(false);
            crate::host_fns::set_heap_verify(false);
            Self
        }
    }

    impl Drop for CollectionOverrides {
        fn drop(&mut self) {
            crate::host_fns::clear_gc_poison_override();
            crate::host_fns::clear_heap_verify_override();
            crate::host_fns::clear_max_heap_bytes_override();
        }
    }

    #[test]
    fn installations_collect_only_when_the_heap_tops_do_not_fit() {
        let _checks = CollectionOverrides::disabled();
        let image = caf_group();
        let extent = heap_top_extent(&image.heap_top_specs).unwrap();
        assert!(extent > 0);
        let batch = || {
            vec![BatchProgram {
                image: Arc::clone(&image),
                imports: vec![],
            }]
        };
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 3 * extent,
        })
        .unwrap();
        let first = machine.install_shared_batch(batch()).unwrap()[0];
        let before = machine.machine.gc_generation();
        let walks = machine.machine.native_frame_walks.get();
        machine
            .install_shared(Arc::clone(&image), ImportBindings::new())
            .unwrap();
        machine.install_shared_batch(batch()).unwrap();
        assert_eq!(machine.machine.gc_generation(), before);
        assert_eq!(
            machine.vmctx.alloc_ptr.cast_const(),
            machine.vmctx.alloc_limit
        );
        // A static-only installation fits even a completely full nursery.
        let statics = static_group();
        assert!(statics.heap_top_specs.is_empty());
        machine
            .install_shared(statics, ImportBindings::new())
            .unwrap();
        assert_eq!(machine.machine.gc_generation(), before);
        assert_eq!(machine.machine.native_frame_walks.get(), walks);
        machine.install_shared_batch(batch()).unwrap();
        assert_eq!(machine.machine.gc_generation(), before + 1);
        assert_eq!(machine.machine.native_frame_walks.get(), walks + 1);
        let root = machine.retain_top(first, ValueId(0)).unwrap();
        assert!(machine.release(root));
    }

    #[test]
    fn installations_respect_a_heap_ceiling_below_the_nursery_size() {
        let _checks = CollectionOverrides::disabled();
        let image = caf_group();
        let extent = heap_top_extent(&image.heap_top_specs).unwrap();
        let (mut machine, first) = PreparedMachine::new_shared(
            Arc::clone(&image),
            PreparedMachineOptions {
                nursery_bytes: 4 * extent,
            },
        )
        .unwrap();
        let before = machine.residency();
        let generation = machine.machine.gc_generation();
        // The second top fits the physical nursery and is individually below
        // the limit. The live first top plus the reservation exceeds it.
        crate::host_fns::set_max_heap_bytes_for_test(2 * extent - 8);
        assert!(matches!(
            machine.install_shared(Arc::clone(&image), ImportBindings::new()),
            Err(ExecutionError::Runtime(MachineFailure {
                cause: RuntimeError::HeapOverflow,
                disposition: MachineDisposition::Reusable,
            }))
        ));
        assert_eq!(machine.machine.gc_generation(), generation + 1);
        assert_eq!(machine.residency(), before);
        crate::host_fns::clear_max_heap_bytes_override();
        machine
            .install_shared(image, ImportBindings::new())
            .unwrap();
        let root = machine.retain_top(first, ValueId(0)).unwrap();
        assert!(machine.release(root));
    }

    #[test]
    fn batch_installs_independent_mutable_cafs() {
        let image = caf_group();
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let first = machine
            .install_shared_batch(vec![BatchProgram {
                image: Arc::clone(&image),
                imports: vec![],
            }])
            .unwrap()[0];
        let second = machine
            .install_shared_batch(vec![BatchProgram {
                image,
                imports: vec![],
            }])
            .unwrap()[0];
        let first_caf = machine.retain_top(first, ValueId(0)).unwrap();
        let second_caf = machine.retain_top(second, ValueId(0)).unwrap();
        assert_ne!(
            machine.handle_current_pointer(first_caf),
            machine.handle_current_pointer(second_caf)
        );
        let call = PreparedCallOptions {
            observation_budget: 0,
            collect_before_observation: false,
        };
        let first_value = machine
            .run_entry_retained(first, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let second_value = machine
            .run_entry_retained(second, ValueId(0), &[], call, RealmId::ROOT)
            .unwrap();
        let [PreparedResult::Managed(first_result)] = first_value.values.as_slice() else {
            panic!("first CAF must return a managed constructor");
        };
        let [PreparedResult::Managed(second_result)] = second_value.values.as_slice() else {
            panic!("second CAF must return a managed constructor");
        };
        assert_ne!(
            machine.handle_current_pointer(*first_result),
            machine.handle_current_pointer(*second_result)
        );
        assert!(machine.release(*first_result));
        assert!(machine.release(*second_result));
        assert!(machine.release(first_caf));
        assert!(machine.release(second_caf));
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(retired.programs.len(), 2);
    }

    fn caf_export() -> NativeExportRequest {
        let groups = [certified_caf_group()];
        let demand = GroupInventory::new(&groups)
            .unwrap()
            .seal([SourceBinder {
                version: ModuleVersion([1; 32]),
                binder: testing::identity("Fixture", "caf"),
            }])
            .unwrap();
        let images = demand.compile(&ImageRegistry::new()).unwrap();
        let selected = &images[0];
        let code = linked_home(selected.group().code_identity(), &ImageRegistry::new());
        code.request(selected.domain(), ValueId(0)).unwrap()
    }

    #[test]
    fn installations_poll_and_rollback_across_a_moving_import() {
        let export = caf_export();
        let node = cyclic_heap_top("node", 20, "caf");
        let import = testing::identity("Fixture", "caf");
        for batch in [false, true] {
            let _checks = CollectionOverrides::disabled();
            let mut machine = PreparedMachine::empty(PreparedMachineOptions {
                nursery_bytes: 4096,
            })
            .unwrap();
            // Unlike retain_top, the issued lease roots a movable nursery object.
            let source = machine
                .install_shared_batch_with_leases(
                    vec![BatchProgram {
                        image: Arc::clone(&export.image),
                        imports: vec![],
                    }],
                    vec![BatchLeaseRequest::new(0, export.clone())],
                )
                .unwrap();
            let handle = source.leases[0].handle();
            let install = |machine: &mut PreparedMachine<'_>| {
                if batch {
                    machine
                        .install_shared_batch(vec![BatchProgram {
                            image: Arc::clone(&node),
                            imports: vec![BatchImport::Existing {
                                handle,
                                entry_signature: None,
                            }],
                        }])
                        .map(|ids| ids[0])
                } else {
                    machine.install_shared(
                        Arc::clone(&node),
                        ImportBindings::from([(import.clone(), handle)]),
                    )
                }
            };
            let before = machine.residency();
            let cursor = machine.vmctx.alloc_ptr;
            let address = machine.handle_current_pointer(handle).unwrap();
            let generation = machine.machine.gc_generation();
            machine.machine.fail_prepared_at(
                crate::prepared_control::PreparedSafepoint::Allocation,
                1,
                RuntimeError::Cancelled,
            );
            assert!(matches!(
                install(&mut machine),
                Err(ExecutionError::Runtime(MachineFailure {
                    cause: RuntimeError::Cancelled,
                    disposition: MachineDisposition::Reusable,
                }))
            ));
            assert_eq!(machine.residency(), before);
            assert_eq!(machine.vmctx.alloc_ptr, cursor);
            assert_eq!(machine.machine.gc_generation(), generation);

            // A late failure must rewind just the failed top. The moved
            // source and its updated cursor survive.
            crate::host_fns::set_gc_poison(true);
            machine.fail_catalog_after_stage = true;
            assert!(matches!(
                install(&mut machine),
                Err(ExecutionError::Invariant("injected static catalog failure"))
            ));
            assert_eq!(machine.residency(), before);
            assert_eq!(machine.machine.gc_generation(), generation + 1);
            let moved = machine.handle_current_pointer(handle).unwrap();
            assert_ne!(moved, address);
            assert_eq!(machine.top_words(source.programs[0])[0], moved as u64);
            assert_eq!(
                machine.installation_cursor().unwrap().0,
                heap_top_extent(&export.image.heap_top_specs).unwrap()
            );

            crate::host_fns::set_gc_poison(false);
            crate::host_fns::set_heap_verify(true);
            machine.fail_catalog_after_stage = false;
            let id = install(&mut machine).unwrap();
            assert_eq!(machine.machine.gc_generation(), generation + 2);
            assert_ne!(machine.handle_current_pointer(handle).unwrap(), moved);
            assert!(machine.import_slot_is_registered_root(id, &import));
            let root = machine.retain_top(id, ValueId(0)).unwrap();
            let PreparedOuter::Constructor { fields, .. } =
                machine.inspect_outer(root, RealmId::ROOT).unwrap();
            let [PreparedResult::Managed(child)] = fields.as_slice() else {
                panic!("node must contain its imported CAF")
            };
            assert_eq!(
                machine.handle_current_pointer(*child),
                machine.handle_current_pointer(handle)
            );
            for handle in [*child, root, handle] {
                assert!(machine.release(handle));
            }
        }
    }

    #[test]
    fn installations_refuse_an_invalid_cursor_before_initializing_tops() {
        let image = caf_group();
        let (mut machine, _) = PreparedMachine::new_shared(
            Arc::clone(&image),
            PreparedMachineOptions {
                nursery_bytes: 4096,
            },
        )
        .unwrap();
        let before = machine.residency();
        let (start, _) = machine.machine.gc_active_range().unwrap();
        machine.vmctx.alloc_ptr = start.wrapping_sub(8);
        assert!(matches!(
            machine.install_shared_batch(vec![BatchProgram {
                image,
                imports: vec![]
            }]),
            Err(ExecutionError::Runtime(MachineFailure {
                cause: RuntimeError::BadPointer { .. },
                disposition: MachineDisposition::Unavailable,
            }))
        ));
        assert_eq!(machine.residency(), before);
        assert_eq!(machine.disposition(), MachineDisposition::Unavailable);
    }

    #[test]
    fn late_failure_releases_provisional_source_lease() {
        let export = caf_export();
        let request = || BatchLeaseRequest::new(0, export.clone());
        let batch = || {
            vec![BatchProgram {
                image: Arc::clone(&export.image),
                imports: vec![],
            }]
        };
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let mut mislabeled = request();
        let LeaseRequestEvidence::Home { owner, .. } = &mut mislabeled.export.evidence else {
            panic!("HOME fixture");
        };
        owner.product_sha256 = [9; 32];
        assert!(matches!(
            machine.install_shared_batch_with_leases(batch(), vec![mislabeled]),
            Err(ExecutionError::BatchSourceContract(_))
        ));
        assert_eq!(machine.residency(), ResidencyCounts::default());
        machine.fail_catalog_after_stage = true;
        assert!(machine
            .install_shared_batch_with_leases(batch(), vec![request()])
            .is_err());
        assert_eq!(machine.residency(), ResidencyCounts::default());
        assert_eq!(machine.handle_count(), 0);
        assert_eq!(machine.machine.root_cell_allocation_counts(), (0, 1));
        assert!(machine.descriptor_registry.is_empty());

        machine.fail_catalog_after_stage = false;
        let installed = machine
            .install_shared_batch_with_leases(batch(), vec![request()])
            .unwrap();
        assert_eq!(installed.programs.len(), 1);
        assert_eq!(installed.leases.len(), 1);
        assert_eq!(
            installed.leases[0].instance().program(),
            installed.programs[0]
        );
        assert_eq!(machine.handle_count(), 1);
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 1);
        machine.fail_catalog_after_stage = true;
        assert!(machine
            .install_shared_batch_with_leases(batch(), vec![request()])
            .is_err());
        assert_eq!(machine.handle_count(), 1);
        assert_eq!(machine.machine.root_cell_allocation_counts(), (1, 3));
        assert_eq!(machine.residency().programs, 1);
        machine.fail_catalog_after_stage = false;
        assert!(machine.release(installed.leases[0].handle()));
        assert_eq!(machine.machine.root_cell_allocation_counts(), (0, 3));
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(retired.programs, installed.programs);
    }

    #[test]
    fn late_catalog_failure_rolls_back_batch_and_single_install() {
        let a = group("a", 2, "b");
        let b = group("b", 7, "a");
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        machine.fail_catalog_after_stage = true;
        let batch = || {
            vec![
                BatchProgram {
                    image: Arc::clone(&a),
                    imports: vec![BatchImport::Source {
                        group: 1,
                        binding: ValueId(0),
                    }],
                },
                BatchProgram {
                    image: Arc::clone(&b),
                    imports: vec![BatchImport::Source {
                        group: 0,
                        binding: ValueId(0),
                    }],
                },
            ]
        };
        assert!(machine.install_shared_batch(batch()).is_err());
        assert_eq!(machine.residency(), ResidencyCounts::default());
        assert!(machine.descriptor_registry.is_empty());
        machine.fail_catalog_after_stage = false;
        let ids = machine.install_shared_batch(batch()).unwrap();
        machine.pin(ids[0]).unwrap();
        let before = machine.residency();
        machine.fail_catalog_after_stage = true;
        assert!(machine.install_shared_batch(batch()).is_err());
        assert_eq!(machine.residency(), before);
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 2);
        machine.fail_catalog_after_stage = false;

        let prepared = testing::prepare(testing::wire_program()).unwrap();
        let linked = tidepool_repr::execution_schema::link_program(
            prepared,
            &tidepool_repr::execution_schema::MachineImports::default(),
        )
        .unwrap();
        let single = Arc::new(CompiledProgram::compile(&linked).unwrap());
        machine.fail_catalog_after_stage = true;
        let before = machine.residency();
        assert!(machine
            .install_shared(Arc::clone(&single), ImportBindings::new())
            .is_err());
        assert_eq!(machine.residency(), before);
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        machine.fail_catalog_after_stage = false;
        machine
            .install_shared(single, ImportBindings::new())
            .unwrap();
    }
}
