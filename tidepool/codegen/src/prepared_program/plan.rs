//! Checked binder and closure layout facts used by every emitter consumer.

use super::package_literals::LiteralImport;
use super::static_bytes::PinnedBytes;
use super::CompileError;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tidepool_heap::execution_descriptor::{EntryMetadata, ObjectDescriptor, ObjectKind};
use tidepool_repr::execution_schema::{
    AlternativePattern, Atom, CaseKind, ConstructorDecl, DefinitionsView, ExprFrame, GlobalId,
    Group, HeapBinding, HeapRhs, ResultContract, RuntimeRep, ScalarLiteral, Signature,
    StorageLayout, SymbolIdentity, TypeIdentity, ValueId, ValueRef,
};

pub(super) struct FunctionPlan<'a> {
    pub signature: &'a Signature,
    pub parameters: &'a [ValueId],
    pub captures: &'a [ValueRef],
    pub body: usize,
    pub descriptor_slot: DescriptorSlot,
}

/// A thunk has the same captured environment layout as a function, but its
/// generated body is entered by the lazy state machine. Both ordinary lazy
/// references and terminal (NoSuccess) thunks retain their checked contract.
pub(super) struct ThunkPlan<'a> {
    pub signature: &'a Signature,
    pub captures: &'a [ValueRef],
    pub body: usize,
    pub policy: tidepool_repr::execution_schema::UpdatePolicy,
    pub descriptor_slot: DescriptorSlot,
}

/// A managed root keeps its liftedness through installation and parcel
/// transfer. The live descriptor cannot recover that distinction.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum ManagedRep {
    Lifted,
    Unlifted,
}

impl ManagedRep {
    pub(super) fn from_runtime(rep: RuntimeRep) -> Option<Self> {
        match rep {
            RuntimeRep::LiftedRef => Some(Self::Lifted),
            RuntimeRep::UnliftedRef => Some(Self::Unlifted),
            _ => None,
        }
    }

    pub(super) fn runtime_rep(self) -> RuntimeRep {
        match self {
            Self::Lifted => RuntimeRep::LiftedRef,
            Self::Unlifted => RuntimeRep::UnliftedRef,
        }
    }
}

pub(super) struct ManagedImport {
    pub identity: SymbolIdentity,
    pub slot: usize,
    pub rep: ManagedRep,
    pub entry_signature: Option<Signature>,
    pub required_evaluated: bool,
}

/// Both kinds occupy one word after the local tops, in GlobalId order.
/// Only a managed word consumes a live binding and participates in GC.
/// A literal keeps its exact PACKAGE or HOME evidence with the pinned bytes.
pub(super) enum ImportSlot {
    Managed(ManagedImport),
    Literal { slot: usize, literal: LiteralImport },
}

impl ImportSlot {
    pub(super) fn slot(&self) -> usize {
        match self {
            Self::Managed(import) => import.slot,
            Self::Literal { slot, .. } => *slot,
        }
    }

    pub(super) fn identity(&self) -> &SymbolIdentity {
        match self {
            Self::Managed(import) => &import.identity,
            Self::Literal { literal, .. } => literal.identity(),
        }
    }

    pub(super) fn rep(&self) -> RuntimeRep {
        match self {
            Self::Managed(import) => import.rep.runtime_rep(),
            Self::Literal { .. } => RuntimeRep::Address,
        }
    }

    pub(super) fn managed(&self) -> Option<&ManagedImport> {
        match self {
            Self::Managed(import) => Some(import),
            Self::Literal { .. } => None,
        }
    }

    pub(super) fn literal(&self) -> Option<&LiteralImport> {
        match self {
            Self::Managed(_) => None,
            Self::Literal { literal, .. } => Some(literal),
        }
    }
}

/// Admission and emission share the same call classification. A saturated
/// import can carry this evidence into installation.
#[derive(Clone, Copy, Debug)]
pub(super) enum Callee<'a> {
    /// A function or thunk this program itself declares: its signature is
    /// authoritative, so an application `classify` cannot serve is refuted
    /// at admission.
    Known { signature: &'a Signature },
    /// An import. `entry` is the declared `GlobalDecl::entry_signature`,
    /// already proven equal to the exporter's real signature by
    /// `link_program`; `None` when the projection had no entry information
    /// for it, which leaves the decision to the runtime resolver.
    Import {
        global: GlobalId,
        entry: Option<&'a Signature>,
        required_evaluated: bool,
    },
    /// A parameter, case binder or let-bound value whose descriptor is only
    /// known at run time. Under cross-program dispatch it may be ANY
    /// installed program's callable, so nothing about this program's own
    /// callables can refute the call: only an unlowerable demand can.
    Dynamic,
}

impl<'a> Callee<'a> {
    /// A single slot can serve every exact site of one monomorphic import.
    /// Include logical Void arguments and require a concrete result contract.
    pub(super) fn exact_import(self, demand: &Signature) -> Option<GlobalId> {
        match self {
            Self::Import {
                global,
                entry: Some(entry),
                required_evaluated: true,
            } if !demand.arguments.is_empty()
                && matches!(demand.results, ResultContract::Returns(_))
                && demand == entry =>
            {
                Some(global)
            }
            _ => None,
        }
    }

    /// Whether a call of `demand` on this callee is admitted. `Known` and a
    /// signature-carrying `Import` are refuted exactly when
    /// [`super::apply::classify`] cannot split the application; `Dynamic`
    /// and an entry-less `Import` are admitted whenever `demand` itself has
    /// a native lowering (the dispatcher for it exists), because the machine
    /// resolves the actual callee at run time and reports a miss as the
    /// typed, reusable `UnresolvedCallee`. Rejecting such a call for lack of
    /// a LOCALLY shaped function was the closed-world defect the direct
    /// import-call gap and T2's coincidental admission both came from.
    pub(super) fn admits(
        &self,
        profile: &crate::entry_abi::NativeAbiProfile,
        demand: &Signature,
    ) -> bool {
        match self {
            Callee::Known { signature }
            | Callee::Import {
                entry: Some(signature),
                ..
            } => super::apply::classify(signature, 0, demand).is_some(),
            Callee::Import { entry: None, .. } | Callee::Dynamic => {
                crate::entry_abi::EntryAbi::lower_internal(
                    profile,
                    demand,
                    crate::entry_abi::EnvironmentMode::Captured,
                )
                .is_ok()
            }
        }
    }
}

/// Classify a call site's callee atom. `known` answers the signature of a
/// function or thunk THIS program declares (admission and the plan build
/// that map differently, so it is passed in). `None` for a non-reference
/// atom (a literal, `Void`, `Rubbish`), which can never be applied.
pub(super) fn callee<'a>(
    program: &DefinitionsView<'a>,
    known: &dyn Fn(ValueId) -> Option<&'a Signature>,
    atom: &Atom,
) -> Option<Callee<'a>> {
    match atom {
        Atom::Ref(ValueRef::Local(id)) => Some(match known(*id) {
            Some(signature) => Callee::Known { signature },
            None => Callee::Dynamic,
        }),
        Atom::Ref(ValueRef::Global(id)) => {
            let declaration = program.globals().get(id.0 as usize)?;
            let entry = declaration
                .entry_signature
                .and_then(|id| program.signatures().get(id.0 as usize));
            Some(Callee::Import {
                global: *id,
                entry,
                required_evaluated: declaration.required_evaluated,
            })
        }
        Atom::Scalar(_) | Atom::Void | Atom::Rubbish(_) => None,
    }
}

/// Finite concrete results served by representation-polymorphic entries.
/// Lifted results are always offered to independently compiled consumers.
pub(super) fn result_instances(program: &DefinitionsView<'_>) -> BTreeSet<ResultContract> {
    program
        .signatures()
        .iter()
        .filter_map(|signature| match &signature.results {
            results @ ResultContract::Returns(_) => Some(results.clone()),
            _ => None,
        })
        .chain([ResultContract::Returns(vec![RuntimeRep::LiftedRef])])
        .collect()
}

/// Position in the descriptor vector shared by native loads, heap objects and
/// dispatch exports. The header at this position belongs to the installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DescriptorSlot(usize);

impl DescriptorSlot {
    pub(super) fn index(self) -> usize {
        self.0
    }

    pub(super) fn append(
        descriptors: &mut Vec<Arc<ObjectDescriptor>>,
        descriptor: Arc<ObjectDescriptor>,
    ) -> Self {
        let slot = Self(descriptors.len());
        descriptors.push(descriptor);
        slot
    }
}

pub(super) struct ProgramPlan<'a> {
    pub program: DefinitionsView<'a>,
    pub value_reps: BTreeMap<ValueId, RuntimeRep>,
    pub functions: BTreeMap<ValueId, FunctionPlan<'a>>,
    pub thunks: BTreeMap<ValueId, ThunkPlan<'a>>,
    pub top_bindings: BTreeMap<ValueId, &'a HeapBinding>,
    /// Pins the immutable role binding whose address JSON calls embed.
    pub json_layout: Option<Box<super::json::BoundJsonLayout>>,
    /// Stable native environment offsets for every descriptor this code emits.
    pub descriptors: Vec<Arc<ObjectDescriptor>>,
    pub instance_descriptor_slots: std::ops::RangeFrom<usize>,
    /// Each constructor family's descriptors in declaration order, for
    /// algebraic case dispatch.
    pub constructor_families: BTreeMap<TypeIdentity, Vec<Arc<ObjectDescriptor>>>,
    /// Each declaration with the descriptor it compiled against (interned or
    /// fresh), handed to the installing machine.
    pub interned_constructors: Vec<(ConstructorDecl, Arc<ObjectDescriptor>)>,
    pub boxed_array: Arc<ObjectDescriptor>,
    /// Fixed one-slot mutable cells share the boxed payload ledger, not array
    /// identity. Hosts must authenticate this distinct descriptor before access.
    pub mut_var: Arc<ObjectDescriptor>,
    pub bytes_array: Arc<ObjectDescriptor>,
    /// The three above, as the machine-shared set the installing machine
    /// adopts or checks (see [`super::interner::ExternalDescriptors`]).
    pub externals: super::interner::ExternalDescriptors,
    /// Compact block-local slots, not ValueId-indexed allocation controlled
    /// by wire IDs.
    pub top_slots: BTreeMap<ValueId, usize>,
    /// Admitted imports' slots, indexed by `GlobalId` (dense from 0, matching
    /// `program.globals()`'s own order) -- `emit.rs`'s `ValueRef::Global(id)`
    /// lowering reads `import_slots[id.0]`. Occupies the block range
    /// immediately after `top_slots`.
    pub import_slots: Vec<ImportSlot>,
    pub root_words: usize,
    /// Pinned literal payloads; emitters never embed a borrowed artifact buffer.
    pub bytes: Arc<PinnedBytes>,
    pub heap_tops: BTreeSet<ValueId>,
    /// Flattened pending argument layouts owned by the application emitter.
    /// Keys use the original function and logical (Void-inclusive) prefix
    /// length, so dispatch never infers storage slots from physical arity.
    pub pap_layouts: BTreeMap<(ValueId, usize), super::apply::PapLayout>,
}

impl<'a> ProgramPlan<'a> {
    pub(super) fn constructors(&self) -> &[Arc<ObjectDescriptor>] {
        &self.descriptors[..self.program.constructors().len()]
    }

    pub(super) fn descriptor(&self, slot: DescriptorSlot) -> &Arc<ObjectDescriptor> {
        &self.descriptors[slot.index()]
    }

    pub(super) fn binding_slot(&self, binding: &HeapBinding) -> Option<DescriptorSlot> {
        match &binding.rhs {
            HeapRhs::Constructor { constructor, .. } => {
                let index = constructor.0 as usize;
                (index < self.constructors().len()).then_some(DescriptorSlot(index))
            }
            HeapRhs::Function { .. } => Some(self.functions.get(&binding.id)?.descriptor_slot),
            HeapRhs::Thunk { .. } => Some(self.thunks.get(&binding.id)?.descriptor_slot),
            HeapRhs::Bytes(_) => None,
        }
    }

    /// Slots are block-local: every program owns its own root block, so no
    /// machine-wide base exists and two programs never share a slot range.
    pub fn new(
        program: DefinitionsView<'a>,
        interner: &mut super::DescriptorInterner,
        existing_bytes: &Arc<PinnedBytes>,
        literals: &super::package_literals::GroupPackageLiterals,
    ) -> Result<Self, CompileError> {
        // wave4:LAYOUT_PLAN — collect top/local RHS types, function and join
        // parameter reps, case binder/alternative reps from checked signatures
        // and ConstructorDecl. Multi-component case binder is non-value Void.
        // Use authoritative captures, not a second free-variable analysis.
        // Only after all IDs have reps, construct pinned function layouts from
        // capture reps and constructor layouts from their owning declarations.
        let mut values = BTreeMap::new();
        let mut top_bindings = BTreeMap::new();
        let mut top_slots = BTreeMap::new();
        let mut bytes = PinnedBytes::empty();

        for binding in ordered_tops(program) {
            top_bindings.insert(binding.id, binding);
            let slot = top_slots.len();
            top_slots.insert(binding.id, slot);
            binding_rep(&program, binding, &mut values);
            collect_binding_literals(binding, &mut bytes, existing_bytes);
        }

        let mut import_slots = Vec::with_capacity(program.globals().len());
        for (index, declaration) in program.globals().iter().enumerate() {
            let id = GlobalId(index as u32);
            let slot = top_slots.len() + index;
            let import = match literals.get(id) {
                Some(literal) => ImportSlot::Literal {
                    slot,
                    literal: bytes.pin_import(literal, existing_bytes),
                },
                None => ImportSlot::Managed(ManagedImport {
                    slot,
                    identity: declaration.identity.clone(),
                    rep: ManagedRep::from_runtime(declaration.rep).ok_or_else(|| {
                        super::unsupported_global(
                            &program,
                            id,
                            super::GlobalRefusalPhase::NonReferenceRepresentation,
                        )
                    })?,
                    entry_signature: declaration
                        .entry_signature
                        .map(|signature| program.signatures()[signature.0 as usize].clone()),
                    required_evaluated: declaration.required_evaluated,
                }),
            };
            import_slots.push(import);
        }

        for frame in &program.expressions().nodes {
            match frame {
                ExprFrame::Return(atoms)
                | ExprFrame::Jump {
                    arguments: atoms, ..
                } => {
                    collect_atoms(atoms, &mut bytes, existing_bytes);
                }
                ExprFrame::Enter { callee, .. } => collect_atom(callee, &mut bytes, existing_bytes),
                ExprFrame::Call {
                    callee, arguments, ..
                } => {
                    collect_atom(callee, &mut bytes, existing_bytes);
                    collect_atoms(arguments, &mut bytes, existing_bytes);
                }
                ExprFrame::Operation { arguments, .. }
                | ExprFrame::Construct {
                    fields: arguments, ..
                } => collect_atoms(arguments, &mut bytes, existing_bytes),
                ExprFrame::Case {
                    binder,
                    scrutinee_results,
                    kind,
                    alternatives,
                    ..
                } => {
                    let scrutinee_reps = scrutinee_results.returned_reps().unwrap_or(&[]);
                    let binder_rep = if *kind == CaseKind::MultiValue {
                        Some(RuntimeRep::Void)
                    } else if let [rep] = scrutinee_reps {
                        Some(*rep)
                    } else {
                        None
                    };
                    if let Some(binder_rep) = binder_rep {
                        values.insert(*binder, binder_rep);
                    }
                    for alternative in alternatives {
                        if let AlternativePattern::Literal(literal) = &alternative.pattern {
                            collect_literal(literal, &mut bytes, existing_bytes);
                        }
                        let reps: &[RuntimeRep] = match (&alternative.pattern, kind) {
                            (_, CaseKind::MultiValue) => scrutinee_reps,
                            (AlternativePattern::Constructor(id), _) => {
                                &program.constructors()[id.0 as usize].field_reps
                            }
                            _ => &[],
                        };
                        for (id, rep) in alternative.binders.iter().zip(reps) {
                            values.insert(*id, *rep);
                        }
                    }
                }
                ExprFrame::Let { bindings, .. } => {
                    for binding in group_items(bindings) {
                        binding_rep(&program, binding, &mut values);
                        collect_binding_literals(binding, &mut bytes, existing_bytes);
                    }
                }
                ExprFrame::LetJoins { bindings, .. } => {
                    for binding in group_items(bindings) {
                        let signature = signature(program, binding.signature);
                        for (id, rep) in binding.parameters.iter().zip(&signature.arguments) {
                            values.insert(*id, *rep);
                        }
                    }
                }
            }
        }

        let target = &program.envelope().target;
        let bindings = all_bindings(program);
        let mut owned_capacity = 0;
        for binding in &bindings {
            if let HeapRhs::Function {
                signature: signature_id,
                parameters,
                ..
            } = &binding.rhs
            {
                let signature = signature(program, *signature_id);
                // One function and one PAP per nonempty unsaturated prefix.
                owned_capacity += signature.arguments.len().max(1);
                for (id, rep) in parameters.iter().zip(&signature.arguments) {
                    values.insert(*id, *rep);
                }
            } else if matches!(binding.rhs, HeapRhs::Thunk { .. }) {
                owned_capacity += 1;
            }
        }

        // Constructor IDs index the shared prefix directly. External wrappers
        // complete the prefix before any instance-owned slots are issued.
        let externals = interner.externals(target)?;
        let mut descriptors = Vec::with_capacity(
            program.constructors().len() + externals.descriptors().len() + owned_capacity,
        );
        let mut interned_constructors = Vec::with_capacity(program.constructors().len());
        let mut constructor_families: BTreeMap<TypeIdentity, Vec<Arc<ObjectDescriptor>>> =
            BTreeMap::new();
        for declaration in program.constructors() {
            let descriptor = interner.intern(target, declaration)?;
            interned_constructors.push((declaration.clone(), Arc::clone(&descriptor)));
            constructor_families
                .entry(declaration.family().clone())
                .or_default()
                .push(Arc::clone(&descriptor));
            descriptors.push(descriptor);
        }

        descriptors.extend(externals.descriptors().into_iter().cloned());
        let instance_descriptor_slots = descriptors.len()..;

        let mut functions = BTreeMap::new();
        let mut thunks = BTreeMap::new();
        for binding in bindings {
            match &binding.rhs {
                HeapRhs::Function {
                    signature: signature_id,
                    parameters,
                    captures,
                    body,
                } => {
                    let signature = signature(program, *signature_id);
                    let capture_reps = captures
                        .iter()
                        .map(|capture| value_ref_rep(&program, &values, capture))
                        .collect::<Result<Vec<_>, _>>()?;
                    let layout = StorageLayout::for_reps(target, &capture_reps)?;
                    let descriptor = Arc::new(ObjectDescriptor::new(
                        ObjectKind::Function,
                        layout,
                        Some(EntryMetadata::new(
                            signature.clone(),
                            u64::from(binding.id.0),
                        )),
                    )?);
                    functions.insert(
                        binding.id,
                        FunctionPlan {
                            signature,
                            parameters,
                            captures,
                            body: *body,
                            descriptor_slot: DescriptorSlot::append(&mut descriptors, descriptor),
                        },
                    );
                }
                HeapRhs::Thunk {
                    signature: signature_id,
                    update,
                    captures,
                    body,
                } => {
                    let signature = signature(program, *signature_id);
                    let valid_result = matches!(
                        &signature.results,
                        ResultContract::Returns(reps) if reps.as_slice() == [RuntimeRep::LiftedRef]
                    ) || signature.results == ResultContract::NoSuccess;
                    if !signature.arguments.is_empty() || !valid_result {
                        return Err(CompileError::Unsupported(
                            super::Unsupported::ThunkSignature(binding.id),
                        ));
                    }
                    let capture_reps = captures
                        .iter()
                        .map(|capture| value_ref_rep(&program, &values, capture))
                        .collect::<Result<Vec<_>, _>>()?;
                    let layout = StorageLayout::for_reps(target, &capture_reps)?;
                    let descriptor = Arc::new(ObjectDescriptor::new(
                        ObjectKind::Thunk,
                        layout,
                        Some(EntryMetadata::new(
                            signature.clone(),
                            u64::from(binding.id.0),
                        )),
                    )?);
                    thunks.insert(
                        binding.id,
                        ThunkPlan {
                            signature,
                            captures,
                            body: *body,
                            policy: *update,
                            descriptor_slot: DescriptorSlot::append(&mut descriptors, descriptor),
                        },
                    );
                }
                _ => {}
            }
        }

        let root_words = top_slots.len() + import_slots.len();

        let heap_tops = super::image::heap_top_partition(&top_bindings, |id| {
            import_slots[id.0 as usize].literal().is_some()
        });
        let pap_layouts = super::apply::layouts(
            target,
            functions
                .iter()
                .map(|(&id, function)| (id, function.signature)),
            &mut descriptors,
        )?;
        let json_layout =
            super::json::bind_layout(&program, &descriptors[..program.constructors().len()])?;
        Ok(Self {
            program,
            functions,
            thunks,
            value_reps: values,
            top_bindings,
            json_layout,
            descriptors,
            instance_descriptor_slots,
            constructor_families,
            boxed_array: Arc::clone(&externals.boxed_array),
            bytes_array: Arc::clone(&externals.bytes_array),
            mut_var: Arc::clone(&externals.mut_var),
            externals,
            top_slots,
            import_slots,
            root_words,
            interned_constructors,
            bytes: Arc::new(bytes),
            heap_tops,
            pap_layouts,
        })
    }
}

impl<'a> ProgramPlan<'a> {
    pub(super) fn diagnostic_binding(&self) -> ValueId {
        *self
            .top_bindings
            .keys()
            .next()
            .expect("validated definitions have a top binding")
    }

    /// [`callee`] against this plan's own function/thunk tables.
    pub(super) fn callee(&self, atom: &Atom) -> Option<Callee<'a>> {
        callee(
            &self.program,
            &|id| {
                self.functions
                    .get(&id)
                    .map(|function| function.signature)
                    .or_else(|| self.thunks.get(&id).map(|thunk| thunk.signature))
            },
            atom,
        )
    }
}

fn group_items<T>(group: &Group<T>) -> &[T] {
    match group {
        Group::NonRecursive(item) => std::slice::from_ref(item),
        Group::Recursive(items) => items,
    }
}

/// Declaration order is also the dense root slot order.
pub(super) fn ordered_tops(program: DefinitionsView<'_>) -> impl Iterator<Item = &HeapBinding> {
    program
        .bindings()
        .iter()
        .flat_map(group_items)
        .map(|top| &top.binding)
}

fn all_bindings<'a>(program: DefinitionsView<'a>) -> Vec<&'a HeapBinding> {
    let mut bindings: Vec<_> = ordered_tops(program).collect();
    for frame in &program.expressions().nodes {
        if let ExprFrame::Let {
            bindings: group, ..
        } = frame
        {
            bindings.extend(group_items(group));
        }
    }
    bindings
}

fn signature<'a>(
    program: DefinitionsView<'a>,
    id: tidepool_repr::execution_schema::SignatureId,
) -> &'a Signature {
    &program.signatures()[id.0 as usize]
}

fn binding_rep(
    program: &DefinitionsView<'_>,
    binding: &HeapBinding,
    values: &mut BTreeMap<ValueId, RuntimeRep>,
) {
    let rep = match &binding.rhs {
        HeapRhs::Bytes(_) => RuntimeRep::Address,
        HeapRhs::Function { .. } | HeapRhs::Thunk { .. } => RuntimeRep::LiftedRef,
        HeapRhs::Constructor { constructor, .. } => {
            program.constructors()[constructor.0 as usize].result_rep
        }
    };
    values.insert(binding.id, rep);
}

/// A capture/field's representation for layout purposes -- called for every
/// function/thunk binding's capture list (heap top, static top, or a local
/// `Let` binding alike), well before [`super::image::heap_top_partition`]
/// decides which tops end up static vs. heap. A `Global` reference here
/// needs only the import's DECLARED representation (already checked by
/// `link_program` before this program reached `admission`) to size the
/// capture slot -- not its runtime pointer, which is unknown until install.
/// So this resolves through `program.globals()` (indexed by `GlobalId`,
/// exactly as `import_slots` is later) rather than rejecting the reference.
fn value_ref_rep(
    program: &DefinitionsView<'_>,
    values: &BTreeMap<ValueId, RuntimeRep>,
    value: &ValueRef,
) -> Result<RuntimeRep, CompileError> {
    match value {
        ValueRef::Local(id) => values
            .get(id)
            .copied()
            .ok_or(CompileError::MissingRepresentation(*id)),
        ValueRef::Global(id) => program
            .globals()
            .get(id.0 as usize)
            .map(|declaration| declaration.rep)
            .ok_or_else(|| {
                CompileError::Unsupported(super::unsupported_global(
                    program,
                    *id,
                    super::GlobalRefusalPhase::MissingCaptureDeclaration,
                ))
            }),
    }
}

fn collect_binding_literals(
    binding: &HeapBinding,
    bytes: &mut PinnedBytes,
    existing: &PinnedBytes,
) {
    match &binding.rhs {
        HeapRhs::Bytes(value) => bytes.pin_local(value, existing),
        HeapRhs::Constructor { fields, .. } => collect_atoms(fields, bytes, existing),
        HeapRhs::Function { .. } | HeapRhs::Thunk { .. } => {}
    }
}

fn collect_atoms(atoms: &[Atom], bytes: &mut PinnedBytes, existing: &PinnedBytes) {
    for atom in atoms {
        collect_atom(atom, bytes, existing);
    }
}

fn collect_atom(atom: &Atom, bytes: &mut PinnedBytes, existing: &PinnedBytes) {
    if let Atom::Scalar(literal) = atom {
        collect_literal(literal, bytes, existing);
    }
}

fn collect_literal(literal: &ScalarLiteral, bytes: &mut PinnedBytes, existing: &PinnedBytes) {
    if let ScalarLiteral::Bytes(value) = literal {
        bytes.pin_local(value, existing);
    }
}
