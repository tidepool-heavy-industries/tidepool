use super::{plan::ProgramPlan, CompileError, Unsupported};
use std::collections::{BTreeMap, BTreeSet};
use std::ptr;
use std::sync::Arc;
use tidepool_heap::execution_descriptor::ObjectDescriptor;
use tidepool_heap::static_region::{StaticImage, StaticImageError, StaticRelocation};
use tidepool_repr::execution_schema::{
    Atom, HeapBinding, HeapRhs, RuntimeRep, ScalarLiteral, ValueId, ValueRef,
};

/// Reverse managed-edge closure of CAFs. A constructor or function which
/// contains a pointer to a mutable top must move with it; static code referring
/// to a top through VMContext is not a heap edge. The remaining graph is closed
/// and immutable, so the collector may continue skipping its fields.
pub(super) fn heap_top_partition(
    tops: &BTreeMap<ValueId, &HeapBinding>,
    is_literal: impl Fn(tidepool_repr::execution_schema::GlobalId) -> bool,
) -> BTreeSet<ValueId> {
    let mut reverse = BTreeMap::<ValueId, Vec<ValueId>>::new();
    let mut heap = BTreeSet::new();
    let mut pending = Vec::new();
    for (&owner, binding) in tops {
        if matches!(binding.rhs, HeapRhs::Thunk { .. }) {
            heap.insert(owner);
            pending.push(owner);
        }
        let mut has_global = false;
        let mut edge = |reference: &ValueRef| match reference {
            ValueRef::Local(target) => {
                if tops.contains_key(target) {
                    reverse.entry(*target).or_default().push(owner);
                }
            }
            ValueRef::Global(id) => has_global |= !is_literal(*id),
        };
        match &binding.rhs {
            HeapRhs::Function { captures, .. } | HeapRhs::Thunk { captures, .. } => {
                for reference in captures {
                    edge(reference);
                }
            }
            HeapRhs::Constructor { fields, .. } => {
                for atom in fields {
                    if let Atom::Ref(reference) = atom {
                        edge(reference);
                    }
                }
            }
            HeapRhs::Bytes(_) => {}
        }
        // A managed import is only known at link time. Authenticated
        // literal addresses already have pinned storage in the image.
        if has_global && heap.insert(owner) {
            pending.push(owner);
        }
    }
    while let Some(target) = pending.pop() {
        if let Some(owners) = reverse.get(&target) {
            for &owner in owners {
                if heap.insert(owner) {
                    pending.push(owner);
                }
            }
        }
    }
    heap
}

/// The complete nursery layout of one image, independent of the selected
/// instance and its current heap addresses. Offsets are relative to the image's
/// reservation. Both object and field extents come from the emitted descriptors.
#[derive(Default)]
pub(super) struct HeapTopLayout {
    pub extent: usize,
    pub objects: Vec<HeapTop>,
    pub fields: Vec<(usize, TopField<usize>)>,
}

pub(super) struct HeapTop {
    pub id: ValueId,
    pub slot: usize,
    pub descriptor_slot: usize,
    pub offset: usize,
}

/// Only managed edges depend on placement. A static image relocates these
/// edges. A nursery image stores slots that will be read after linking.
pub(super) enum TopField<R> {
    Managed(R),
    Literal(LiteralBytes),
}

pub(super) fn build_heap_layout(plan: &ProgramPlan<'_>) -> Result<HeapTopLayout, CompileError> {
    use tidepool_repr::execution_schema::LayoutError;
    let mut layout = HeapTopLayout::default();
    layout.objects.reserve_exact(plan.heap_tops.len());
    // Both this set and top_slots are ordered by ValueId, so installation
    // can walk them together even when slots followed declaration order.
    for &id in &plan.heap_tops {
        let binding = plan.top_bindings[&id];
        let descriptor = top_descriptor(plan, binding)?;
        let offset = layout.extent;
        layout.extent = offset
            .checked_add(descriptor.allocation_extent() as usize)
            .ok_or(LayoutError::Overflow)?;
        layout.objects.push(HeapTop {
            id,
            slot: plan.top_slots[&id],
            descriptor_slot: plan.descriptor_slots[&descriptor.initial_header_word()],
            offset,
        });
        visit_fields(plan, binding, descriptor, |relative, field| {
            let field = match field {
                TopField::Managed(reference) => TopField::Managed(match reference {
                    ValueRef::Local(id) => plan.top_slots[id],
                    ValueRef::Global(global) => plan.import_slots[global.0 as usize].slot,
                }),
                TopField::Literal(value) => TopField::Literal(value),
            };
            layout.fields.push((offset + relative, field));
            Ok(())
        })?;
    }
    Ok(layout)
}

/// Reserve every top object before initializing any managed edge. Function
/// captures and constructor fields use the same descriptor logical layout as
/// generated allocation. Raw byte addresses point into ProgramPlan's pinned
/// bytes, never the input artifact. Bytes tops occupy top-table slots but are
/// not fake objects in the descriptor image.
pub(super) fn build_static_image(plan: &ProgramPlan<'_>) -> Result<StaticImage, CompileError> {
    let mut objects = Vec::new();
    objects
        .try_reserve_exact(plan.top_slots.len() - plan.heap_tops.len())
        .map_err(|_| CompileError::Static(StaticImageError::Allocation))?;
    let mut top_objects = BTreeMap::new();
    let mut total_bytes = 0usize;
    for binding in super::plan::ordered_tops(plan.program) {
        let id = binding.id;
        if plan.heap_tops.contains(&id) || matches!(binding.rhs, HeapRhs::Bytes(_)) {
            continue;
        }
        let descriptor = top_descriptor(plan, binding)?;
        let offset = total_bytes;
        total_bytes = total_bytes
            .checked_add(descriptor.allocation_extent() as usize)
            .ok_or(CompileError::Static(StaticImageError::Allocation))?;
        top_objects.insert(id, (offset, descriptor.tag()));
        objects.push((binding, descriptor, offset));
    }

    if !total_bytes.is_multiple_of(std::mem::size_of::<u64>()) {
        return Err(CompileError::Static(StaticImageError::Allocation));
    }
    let word_count = total_bytes / std::mem::size_of::<u64>();
    let mut words = Vec::new();
    words
        .try_reserve_exact(word_count)
        .map_err(|_| CompileError::Static(StaticImageError::Allocation))?;
    words.resize(word_count, 0);

    let mut relocations = Vec::new();
    let relocation_capacity = objects
        .iter()
        .try_fold(0usize, |total, (_, descriptor, _)| {
            total
                .checked_add(descriptor.trace_offsets().len())
                .ok_or(CompileError::Static(StaticImageError::Allocation))
        })?;
    relocations
        .try_reserve_exact(relocation_capacity)
        .map_err(|_| CompileError::Static(StaticImageError::Allocation))?;
    for &(binding, descriptor, offset) in &objects {
        words[offset / std::mem::size_of::<u64>()] = descriptor.initial_header_word() as u64;
        visit_fields(plan, binding, descriptor, |relative, field| {
            let field_offset = offset + relative;
            match field {
                TopField::Managed(reference) => add_relocation(
                    plan,
                    &top_objects,
                    reference,
                    field_offset,
                    &mut relocations,
                ),
                TopField::Literal(value) => write_bytes(&mut words, field_offset, value.as_slice()),
            }
        })?;
    }
    let entries = top_objects
        .into_iter()
        .map(|(id, (offset, _))| (id, offset))
        .collect();
    let descriptors = plan.constructors.iter().cloned().chain(
        objects
            .into_iter()
            .map(|(_, descriptor, _)| Arc::clone(descriptor)),
    );
    Ok(StaticImage::new(words, relocations, entries, descriptors)?)
}

fn top_descriptor<'a>(
    plan: &'a ProgramPlan<'_>,
    binding: &HeapBinding,
) -> Result<&'a Arc<ObjectDescriptor>, CompileError> {
    let id = binding.id;
    match &binding.rhs {
        HeapRhs::Constructor { constructor, .. } => plan.constructors.get(constructor.0 as usize),
        HeapRhs::Function { .. } => plan.functions.get(&id).map(|function| &function.descriptor),
        HeapRhs::Thunk { .. } => plan.thunks.get(&id).map(|thunk| &thunk.descriptor),
        HeapRhs::Bytes(_) => None,
    }
    .ok_or(CompileError::MissingRepresentation(id))
}

/// The descriptor already accounts for Void erasure, payload padding, and
/// the logical positions of captures and constructor fields. Every stored
/// field lies in the allocation extent checked by descriptor construction.
fn visit_fields(
    plan: &ProgramPlan<'_>,
    binding: &HeapBinding,
    descriptor: &ObjectDescriptor,
    mut visit: impl FnMut(usize, TopField<&ValueRef>) -> Result<(), CompileError>,
) -> Result<(), CompileError> {
    for storage in descriptor.payload().fields() {
        let logical = storage.logical_index() as usize;
        let atom = match &binding.rhs {
            HeapRhs::Constructor { fields, .. } => &fields[logical],
            HeapRhs::Function { captures, .. } | HeapRhs::Thunk { captures, .. } => {
                &Atom::Ref(captures[logical].clone())
            }
            HeapRhs::Bytes(_) => unreachable!(),
        };
        let size = storage.size() as usize;
        let field = match (storage.rep(), atom) {
            (RuntimeRep::LiftedRef | RuntimeRep::UnliftedRef, Atom::Ref(reference)) => {
                if size != std::mem::size_of::<u64>() {
                    return Err(CompileError::MissingRepresentation(binding.id));
                }
                TopField::Managed(reference)
            }
            (RuntimeRep::Address, Atom::Ref(reference)) => TopField::Literal(
                LiteralBytes::address(resolve_address(plan, reference)?, size)?,
            ),
            (rep, Atom::Scalar(literal)) => {
                TopField::Literal(literal_bytes(plan, rep, size, literal)?)
            }
            _ => return Err(invalid_top_value(plan)),
        };
        visit(
            descriptor.payload_base() as usize + storage.offset() as usize,
            field,
        )?;
    }
    Ok(())
}

fn add_relocation(
    plan: &ProgramPlan<'_>,
    top_objects: &BTreeMap<ValueId, (usize, u8)>,
    value: &ValueRef,
    slot_offset: usize,
    relocations: &mut Vec<StaticRelocation>,
) -> Result<(), CompileError> {
    let ValueRef::Local(id) = value else {
        return Err(CompileError::Unsupported(super::unsupported_global(
            &plan.program,
            match value {
                ValueRef::Global(id) => *id,
                ValueRef::Local(_) => unreachable!(),
            },
            super::GlobalRefusalPhase::StaticManagedCapture,
        )));
    };
    let Some(&(target_offset, tag)) = top_objects.get(id) else {
        if plan.heap_tops.contains(id) {
            return Err(CompileError::Unsupported(Unsupported::StaticHeapEdge(*id)));
        }
        return Err(CompileError::MissingRepresentation(*id));
    };
    relocations.push(StaticRelocation {
        slot_offset,
        target_offset,
        tag,
    });
    Ok(())
}

fn resolve_address(plan: &ProgramPlan<'_>, value: &ValueRef) -> Result<usize, CompileError> {
    let bytes = match value {
        ValueRef::Local(id) => {
            let binding = plan
                .top_bindings
                .get(id)
                .ok_or(CompileError::MissingRepresentation(*id))?;
            let HeapRhs::Bytes(value) = &binding.rhs else {
                return Err(invalid_top_value(plan));
            };
            plan.bytes
                .get(value)
                .ok_or(CompileError::MissingRepresentation(*id))?
        }
        ValueRef::Global(id) => plan
            .import_slots
            .get(id.0 as usize)
            .and_then(|slot| slot.literal.as_ref())
            .ok_or_else(|| {
                CompileError::Unsupported(super::unsupported_global(
                    &plan.program,
                    *id,
                    super::GlobalRefusalPhase::StaticAddressCapture,
                ))
            })?,
    };
    Ok(bytes.as_ptr() as usize)
}

/// A native scalar is at most one word. Pinned addresses here refer to
/// the exact allocation retained by the compiled program's literal pool.
pub(super) struct LiteralBytes {
    bytes: [u8; 8],
    size: u8,
}

impl LiteralBytes {
    fn address(address: usize, size: usize) -> Result<Self, CompileError> {
        if size != std::mem::size_of::<usize>() {
            return Err(CompileError::Layout(
                tidepool_repr::execution_schema::LayoutError::InvalidPointerWidth(
                    u8::try_from(size.saturating_mul(8)).unwrap_or(u8::MAX),
                ),
            ));
        }
        let mut bytes = [0; 8];
        bytes[..size].copy_from_slice(&address.to_ne_bytes());
        Ok(Self {
            bytes,
            size: size as u8,
        })
    }

    pub(super) fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.size as usize]
    }
}

fn literal_bytes(
    plan: &ProgramPlan<'_>,
    rep: RuntimeRep,
    size: usize,
    literal: &ScalarLiteral,
) -> Result<LiteralBytes, CompileError> {
    use tidepool_repr::execution_schema::{Endianness, LayoutError};
    let mut bytes = [0; 8];
    match (rep, literal) {
        (RuntimeRep::Address, literal) => {
            let address = match literal {
                ScalarLiteral::NullAddress => 0,
                ScalarLiteral::Bytes(value) => plan
                    .bytes
                    .get(value)
                    .ok_or(CompileError::MissingRepresentation(
                        plan.diagnostic_binding(),
                    ))?
                    .as_ptr() as usize,
                _ => return Err(invalid_top_value(plan)),
            };
            return LiteralBytes::address(address, size);
        }
        (
            RuntimeRep::Int(_) | RuntimeRep::Word(_) | RuntimeRep::Float(_),
            ScalarLiteral::Int { bytes: input, .. }
            | ScalarLiteral::Word { bytes: input, .. }
            | ScalarLiteral::Float { bytes: input, .. },
        ) => {
            if input.len() != size || size > bytes.len() {
                return Err(CompileError::Layout(LayoutError::Overflow));
            }
            bytes[..size].copy_from_slice(input);
            if matches!(
                plan.program.envelope().target.endianness,
                Endianness::Little
            ) {
                bytes[..size].reverse();
            }
        }
        _ => return Err(invalid_top_value(plan)),
    }
    Ok(LiteralBytes {
        bytes,
        size: size as u8,
    })
}

fn write_bytes(words: &mut [u64], offset: usize, bytes: &[u8]) -> Result<(), CompileError> {
    let end = offset
        .checked_add(bytes.len())
        .ok_or(CompileError::Static(StaticImageError::Allocation))?;
    let total = words
        .len()
        .checked_mul(std::mem::size_of::<u64>())
        .ok_or(CompileError::Static(StaticImageError::Allocation))?;
    if end > total {
        return Err(CompileError::Static(StaticImageError::Allocation));
    }
    unsafe {
        ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            words.as_mut_ptr().cast::<u8>().add(offset),
            bytes.len(),
        );
    }
    Ok(())
}

fn invalid_top_value(plan: &ProgramPlan<'_>) -> CompileError {
    CompileError::Unsupported(Unsupported::Expression {
        binding: plan.diagnostic_binding(),
        node: 0,
    })
}

#[cfg(test)]
mod partition_tests {
    use super::*;
    use tidepool_repr::execution_schema::{ConstructorId, SignatureId, UpdatePolicy};

    #[test]
    fn w5_a1_caf_partition_moves_reverse_closure_only() {
        let caf = HeapBinding {
            id: ValueId(0),
            rhs: HeapRhs::Thunk {
                signature: SignatureId(0),
                update: UpdatePolicy::Memoize,
                captures: vec![],
                body: 0,
            },
        };
        let container = HeapBinding {
            id: ValueId(1),
            rhs: HeapRhs::Constructor {
                constructor: ConstructorId(0),
                fields: vec![Atom::Ref(ValueRef::Local(caf.id))],
            },
        };
        let closure = HeapBinding {
            id: ValueId(2),
            rhs: HeapRhs::Function {
                signature: SignatureId(0),
                parameters: vec![],
                captures: vec![ValueRef::Local(container.id)],
                body: 0,
            },
        };
        let independent = HeapBinding {
            id: ValueId(3),
            rhs: HeapRhs::Constructor {
                constructor: ConstructorId(0),
                fields: vec![],
            },
        };
        let tops = [&caf, &container, &closure, &independent]
            .into_iter()
            .map(|binding| (binding.id, binding))
            .collect();
        assert_eq!(
            heap_top_partition(&tops, |_| false),
            BTreeSet::from([caf.id, container.id, closure.id])
        );
    }
}
