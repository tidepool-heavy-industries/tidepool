//! Evacuation on a prepared machine: export the graph a handle roots into a
//! detached [`Parcel`], and import a parcel from another machine as a new
//! old-space arena rooted by a fresh handle. The heap-level copier and its
//! invariants live in `tidepool_heap::gc::evacuate`; this module supplies
//! the machine's spaces, ledger, roots and image manifest.
//!
//! What crosses: every object reachable from the handle that lives in this
//! machine's nursery or old space, copied; external payloads, copied into
//! parcel storage and re-registered on import; the images the copied
//! objects and static references belong to, named by instance identity in
//! the parcel and installed on the importer if it lacks them; and the values
//! those instances' import slots hold, copied in the same pass. An instance
//! already installed on the importer keeps its machine-local roots and
//! bindings. Static references and descriptors retain instance identity
//! across machines, while native dispatch selects the importer's local
//! environment. What never crosses: a continuation
//! or an object under evaluation (typed refusals), and identity: a MutVar
//! or an imported binding arrives as its own copy.

use super::instance::InstanceImage;
use super::machine::{PreparedHandle, PreparedMachine, ProgramId};
use super::run::runtime_error;
use super::{CompiledProgram, ExecutionError};
use crate::resource_ledger::{SiteDependencies, SiteDependency};
use crate::suspension::RealmId;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tidepool_heap::descriptor_region::DescriptorArena;
use tidepool_heap::execution_descriptor::{DescriptorTraceError, ObjectDescriptor};
use tidepool_heap::external_storage::ExternalStorageKind;
use tidepool_heap::gc::evacuate::{export_reachable, MachineSpaces, NurseryView};
use tidepool_repr::execution_schema::{ConstructorDecl, RuntimeRep};
use tidepool_repr::shared_union::{SharedUnion, SharedUnionVisitor};

/// Rollback owns only this copy. The image transaction undoes nursery and
/// collector registrations before releasing this guard. No collection or
/// callback can move these objects between the copy and publication.
struct PendingParcel<'a, 'code> {
    receiver: &'a mut PreparedMachine<'code>,
    descriptor_start: usize,
    payload_map: HashMap<usize, *mut u8>,
    added_arena: bool,
    committed: bool,
}

impl Drop for PendingParcel<'_, '_> {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let receiver = &mut *self.receiver;
        if self.added_arena {
            let arena = receiver
                .old_space
                .prepared_arenas
                .pop()
                .expect("exclusive staged arena");
            let range = arena.allocation_range();
            receiver
                .machine
                .retire_old_space_arena(range.start as *const u8, range.end as *const u8);
        }
        for &payload in self.payload_map.values() {
            let released = receiver.machine.release_external_storage(payload);
            debug_assert!(released);
        }
        for layout in receiver.descriptors.drain(self.descriptor_start..) {
            receiver
                .descriptor_registry
                .remove(&layout.initial_header_word());
        }
    }
}

struct ParcelSelection<'a> {
    programs: Vec<ProgramId>,
    missing: Vec<(ProgramId, &'a ParcelImage)>,
}

/// Logical evidence for a managed parcel root. Descriptor shape cannot tell
/// lifted and unlifted references apart; addresses travel with literal owners.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum ParcelRootRep {
    Lifted,
    Unlifted,
}

impl ParcelRootRep {
    pub(super) fn runtime_rep(self) -> RuntimeRep {
        match self {
            Self::Lifted => RuntimeRep::LiftedRef,
            Self::Unlifted => RuntimeRep::UnliftedRef,
        }
    }
}

/// One exact machine root and its retained semantic representation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct ParcelRoot {
    word: usize,
    rep: ParcelRootRep,
}

impl ParcelRoot {
    pub(super) fn new(word: usize, rep: RuntimeRep) -> Result<Self, ExecutionError> {
        let rep = match rep {
            RuntimeRep::LiftedRef => ParcelRootRep::Lifted,
            RuntimeRep::UnliftedRef => ParcelRootRep::Unlifted,
            _ => {
                return Err(ExecutionError::Invariant(
                    "export_parcel: a root has a non-managed representation",
                ))
            }
        };
        Ok(Self { word, rep })
    }
}

/// One exact installation. The immutable image already identifies and orders
/// its managed slots. Only their contiguous range in the dependencies that
/// follow the exported value travels with this instance.
pub struct ParcelImage {
    pub image: Arc<CompiledProgram>,
    pub(super) instance: Arc<InstanceImage>,
    pub(super) imports: std::ops::Range<usize>,
}

#[cfg(test)]
impl ParcelImage {
    pub(super) fn names_instance(&self, instance: &Arc<InstanceImage>) -> bool {
        Arc::ptr_eq(&self.instance, instance)
    }
}

/// A constructor descriptor the copied objects use. Interned constructors
/// belong to no image (an image that declares one shares the process-wide
/// descriptor, and retiring that image leaves it), so a parcel carries them
/// itself, with the complete declaration the importer admits.
pub struct ParcelConstructor {
    pub descriptor: Arc<ObjectDescriptor>,
    pub declaration: ConstructorDecl,
}

/// A previously issued declaring-row dependency bound to the parcel's exact
/// instance manifest. Its old machine-local owner is never used on import.
#[derive(Clone, Copy, Debug)]
struct ParcelSiteDependency {
    image: usize,
    site: SiteDependency,
}

/// A detached copy of one value together with everything a machine that
/// never saw its sender needs to hold and run it. Root 0 is the value; the
/// remaining roots are the import-slot values of the images in `images`.
pub struct Parcel {
    heap: tidepool_heap::gc::evacuate::Parcel,
    /// In heap-root order; the heap owner alone retains relocated words.
    root_reps: Vec<ParcelRootRep>,
    images: Vec<ParcelImage>,
    constructors: Vec<ParcelConstructor>,
    sites: Vec<SharedUnion<Vec<ParcelSiteDependency>>>,
}

/// Successful import of a value and its exact native instance owners. The
/// program report follows the parcel image order, including already installed
/// instances, so session metadata can admit those same image declarations.
pub struct ImportedParcel {
    pub value: PreparedHandle,
    pub programs: Vec<(ProgramId, Arc<CompiledProgram>)>,
}

impl Parcel {
    pub fn bytes(&self) -> usize {
        self.heap.bytes()
    }

    pub fn constructors(&self) -> &[ParcelConstructor] {
        &self.constructors
    }

    pub fn root(&self) -> usize {
        self.heap.root()
    }

    pub fn images(&self) -> &[ParcelImage] {
        &self.images
    }

    #[cfg(test)]
    pub(super) fn images_mut(&mut self) -> &mut [ParcelImage] {
        &mut self.images
    }
}

impl PreparedMachine<'_> {
    /// Export the graph `handle` roots into a parcel. The machine is
    /// unchanged afterwards: every forwarding word the copy wrote is
    /// restored before this returns, on success and on failure alike.
    ///
    /// The parcel names every image its objects or static references belong
    /// to, and carries the current value of each such image's import slots
    /// as extra roots. A finite read-only worklist discovers that closure;
    /// the physical heap copier runs once after discovery finishes.
    pub fn export_parcel(&mut self, handle: PreparedHandle) -> Result<Parcel, ExecutionError> {
        self.ensure_handle_access()?;
        let _quiescent = self.quiesce()?;
        let (value, retained_sites) = {
            let entry = self
                .handles
                .handle(handle.raw())
                .filter(|entry| entry.rep == handle.rep())
                .ok_or(ExecutionError::UnknownPreparedHandle)?;
            // SAFETY: the ledger keeps the slot registered while the handle
            // is live, and the machine is quiescent.
            (
                ParcelRoot::new(unsafe { entry.slot.current() } as usize, entry.rep)?,
                entry.sites.clone(),
            )
        };
        let mut roots = vec![value];
        let mut sites = vec![retained_sites];
        let mut images = Vec::new();
        let mut constructors = Vec::new();
        let mut image_ids = HashMap::new();
        let mut image_work = Vec::new();
        let mut constructor_headers = HashSet::new();
        let mut capacity = 0usize;
        {
            let heap = self.observation_heap()?;
            let mut site_visitor = SharedUnionVisitor::new();
            site_visitor.visit_many(
                [self
                    .handles
                    .handle(handle.raw())
                    .ok_or(ExecutionError::UnknownPreparedHandle)?
                    .sites
                    .graph()],
                |leaf| {
                    image_work.extend(leaf.iter().map(|site| site.owner()));
                },
            );
            let mut work = vec![value.word];
            let mut visited = HashSet::new();
            while !work.is_empty() || !image_work.is_empty() {
                let id = if let Some(id) = image_work.pop() {
                    id
                } else {
                    let word = work.pop().expect("nonempty traversal work");
                    if word == 0 {
                        continue;
                    }
                    if !visited.insert(tidepool_heap::managed_reference::untag(word)) {
                        continue;
                    }
                    let step = heap.trace_parcel_step(word)?;
                    let owner = match step {
                        super::observe::ParcelTraceStep::Updated { target } => {
                            work.push(target);
                            continue;
                        }
                        super::observe::ParcelTraceStep::Static { region_start } => {
                            Some(self.owner_of_static_region(region_start).ok_or(
                                ExecutionError::Invariant(
                                    "export_parcel: a static reference names no installed program",
                                ),
                            )?)
                        }
                        super::observe::ParcelTraceStep::Object {
                            header,
                            bytes,
                            children,
                        } => {
                            capacity =
                                capacity
                                    .checked_add(bytes)
                                    .ok_or(ExecutionError::Evacuation(
                                        DescriptorTraceError::InvalidRange,
                                    ))?;
                            work.extend(children);
                            if let Some(id) = self.owner_of_header(header) {
                                Some(id)
                            } else {
                                let entry = self.descriptor_registry.get(&header).ok_or(
                                    ExecutionError::Evacuation(
                                        DescriptorTraceError::UnknownDescriptor { address: header },
                                    ),
                                )?;
                                match &entry.meaning {
                                    super::DescriptorMeaning::External => {}
                                    super::DescriptorMeaning::Constructor(observation) => {
                                        if constructor_headers.insert(header) {
                                            let (declaration, descriptor) = self.interner.by_host(observation.identity).ok_or(
                                                ExecutionError::Invariant("export_parcel: constructor has no admitted declaration"),
                                            )?;
                                            if !Arc::ptr_eq(descriptor, &entry.descriptor)
                                                || declaration.field_reps != observation.fields
                                            {
                                                return Err(ExecutionError::Invariant("export_parcel: constructor declaration disagrees with its exact descriptor"));
                                            }
                                            constructors.push(ParcelConstructor {
                                                descriptor: Arc::clone(&entry.descriptor),
                                                declaration: declaration.clone(),
                                            });
                                        }
                                    }
                                    super::DescriptorMeaning::Callable { .. }
                                    | super::DescriptorMeaning::Pap => {
                                        return Err(ExecutionError::Invariant(
                                        "export_parcel: a callable's header belongs to no installed image",
                                    ));
                                    }
                                }
                                None
                            }
                        }
                    };
                    let Some(id) = owner else {
                        continue;
                    };
                    id
                };
                if image_ids.contains_key(&id) {
                    continue;
                }
                image_ids.insert(id, images.len());
                let start = roots.len() - 1;
                let (image, instance) = self.visit_image_imports(id, |root, retained_sites| {
                    // Evidence belongs to this import occurrence, even when
                    // another slot points at the same value. The heap copier
                    // preserves physical sharing across these separate roots.
                    roots.push(root);
                    sites.push(retained_sites.cloned().unwrap_or_default());
                    work.push(root.word);
                    site_visitor.visit_many(
                        retained_sites.into_iter().map(SiteDependencies::graph),
                        |leaf| {
                            image_work.extend(leaf.iter().map(|site| site.owner()));
                        },
                    );
                })?;
                images.push(ParcelImage {
                    image,
                    instance,
                    imports: start..roots.len() - 1,
                });
            }
        }
        let sites =
            SharedUnion::try_map_roots(sites.iter().map(SiteDependencies::graph), |leaf| {
                leaf.iter()
                    .map(|&site| {
                        let image =
                            *image_ids
                                .get(&site.owner())
                                .ok_or(ExecutionError::Invariant(
                                    "export_parcel: declaring site has no carried image",
                                ))?;
                        if images[image]
                            .image
                            .definition_facts()
                            .sites
                            .get(site.row())
                            .is_none()
                        {
                            return Err(ExecutionError::Invariant(
                                "export_parcel: declaring site row is absent",
                            ));
                        }
                        Ok(ParcelSiteDependency { image, site })
                    })
                    .collect::<Result<Vec<_>, ExecutionError>>()
            })?;
        let words: Vec<_> = roots.iter().map(|root| root.word).collect();
        let heap = self.export_roots(&words, capacity)?;
        Ok(Parcel {
            heap,
            root_reps: roots.into_iter().map(|root| root.rep).collect(),
            images,
            constructors,
            sites,
        })
    }

    /// One physical copy over the discovered roots; the source is restored.
    fn export_roots(
        &mut self,
        roots: &[usize],
        capacity: usize,
    ) -> Result<tidepool_heap::gc::evacuate::Parcel, ExecutionError> {
        let mut state = self
            .machine
            .take_gc_state()
            .ok_or_else(|| runtime_error(&self.machine, crate::host_fns::bad_pointer()))?;
        let outcome = (|| {
            let used = (self.vmctx.alloc_ptr as usize)
                .checked_sub(state.active_start as usize)
                .filter(|used| *used <= state.active_size && used % 8 == 0)
                .ok_or_else(|| runtime_error(&self.machine, crate::host_fns::bad_pointer()))?;
            let prepared = state
                .prepared
                .as_mut()
                .ok_or_else(|| runtime_error(&self.machine, crate::host_fns::bad_pointer()))?;
            // SAFETY: quiescent machine; `used` is the initialized nursery
            // prefix and `prepared.space` pins every layout in it.
            let (nursery, nursery_externals) =
                unsafe { NurseryView::walk(&prepared.space, state.active_start, used) }
                    .map_err(ExecutionError::Evacuation)?;
            let mut arena_externals = 0;
            for arena in &self.old_space.prepared_arenas {
                arena
                    .walk_sealed(|_, descriptor| {
                        arena_externals += usize::from(descriptor.external_kind().is_some());
                        Ok(())
                    })
                    .map_err(ExecutionError::Evacuation)?;
            }
            let spaces = MachineSpaces {
                nursery,
                arenas: &self.old_space.prepared_arenas,
            };
            // SAFETY: the machine is quiescent and exclusively borrowed for
            // the whole export; the ledger describes and owns every payload.
            unsafe {
                export_reachable(
                    roots,
                    capacity,
                    &spaces,
                    nursery_externals + arena_externals,
                    &mut prepared.space,
                    &self.descriptors,
                    &*self.machine,
                )
            }
            .map_err(ExecutionError::Evacuation)
        })();
        self.machine.put_gc_state(state);
        outcome
    }

    fn select_parcel_images<'p>(
        &self,
        images: &'p [ParcelImage],
    ) -> Result<ParcelSelection<'p>, ExecutionError> {
        let selected = self.match_instances(images.iter().map(|image| &image.instance))?;
        let mut ids = self.pending_programs(selected.iter().filter(|id| id.is_none()).count())?;
        let mut missing = Vec::with_capacity(ids.len());
        let programs = images
            .iter()
            .zip(selected)
            .map(|(image, id)| {
                id.unwrap_or_else(|| {
                    let id = ids.next().expect("one ID for every missing image");
                    missing.push((id, image));
                    id
                })
            })
            .collect();
        Ok(ParcelSelection { programs, missing })
    }

    /// Import a parcel exported by another machine: its objects become one
    /// new old-space arena, its payloads become ledger allocations, every
    /// image it names that this machine lacks is installed (bound to the
    /// copies of its import slots), and the returned handle roots the value
    /// in the destination realm. An installed dependency is owned by its
    /// native slot. Only the payload gets an independently transferable handle.
    pub fn import_parcel(
        &mut self,
        parcel: Parcel,
        realm: RealmId,
    ) -> Result<ImportedParcel, ExecutionError> {
        self.ensure_handle_access()?;
        let _quiescent = self.quiesce()?;
        let Parcel {
            heap: mut parcel,
            root_reps,
            images,
            constructors,
            sites,
        } = parcel;
        if parcel.root() == 0 {
            return Err(ExecutionError::Evacuation(
                DescriptorTraceError::TaggedNull { value: 0 },
            ));
        }
        // Validate the sealed dependency manifest before admitting descriptors,
        // allocating roots or installing native images.
        if sites.len() != parcel.roots().len() || root_reps.len() != sites.len() {
            return Err(ExecutionError::Invariant(
                "import_parcel: root dependency count differs",
            ));
        }
        let [rep, import_reps @ ..] = root_reps.as_slice() else {
            return Err(ExecutionError::Invariant("import_parcel: missing payload"));
        };
        let ParcelSelection {
            programs: image_programs,
            missing,
        } = self.select_parcel_images(&images)?;
        // The reservation fixes every instance ID. Validate and translate each
        // shared dependency just once, before touching the receiving machine.
        let mapped_sites = SharedUnion::try_map_roots(sites.iter(), |leaf| {
            leaf.iter()
                .map(|dependency| {
                    let program =
                        image_programs
                            .get(dependency.image)
                            .ok_or(ExecutionError::Invariant(
                                "import_parcel: declaring site image is absent",
                            ))?;
                    images[dependency.image]
                        .image
                        .definition_facts()
                        .sites
                        .get(dependency.site.row())
                        .ok_or(ExecutionError::Invariant(
                            "import_parcel: declaring site row is absent",
                        ))?;
                    Ok(dependency.site.remap(*program))
                })
                .collect::<Result<std::collections::BTreeSet<_>, ExecutionError>>()
        })?
        .into_iter()
        .map(SiteDependencies::from_graph)
        .collect::<Vec<_>>();
        // Check the complete admission, including ownerless constructors and
        // conflicts between different incoming images, before any registration.
        self.interner.check_absorb(
            constructors.iter().map(|entry| &entry.declaration).chain(
                missing
                    .iter()
                    .flat_map(|(_, entry)| self.installation_constructors(&entry.image)),
            ),
        )?;
        let new_constructors: Vec<&ParcelConstructor> = constructors
            .iter()
            .filter(|entry| {
                !self
                    .descriptor_registry
                    .contains_key(&entry.descriptor.initial_header_word())
            })
            .collect();
        let headers = parcel.headers().map_err(ExecutionError::Evacuation)?;
        self.handles.try_reserve_handles(1).map_err(|_| {
            runtime_error(&self.machine, crate::host_fns::RuntimeError::HeapOverflow)
        })?;
        let mut pending = PendingParcel {
            descriptor_start: self.descriptors.len(),
            receiver: self,
            payload_map: HashMap::with_capacity(parcel.payloads().len()),
            added_arena: false,
            committed: false,
        };
        let PendingParcel {
            receiver,
            payload_map,
            added_arena,
            ..
        } = &mut pending;
        let payload = receiver.install_parcel_images(
            &missing,
            import_reps,
            &mapped_sites[1..],
            |receiver| {
                receiver.descriptors.reserve(new_constructors.len());
                for entry in &new_constructors {
                    let header = entry.descriptor.initial_header_word();
                    receiver.descriptors.push(Arc::clone(&entry.descriptor));
                    receiver.descriptor_registry.insert(
                        header,
                        super::DescriptorMetadata {
                            descriptor: Arc::clone(&entry.descriptor),
                            meaning: super::DescriptorMeaning::Constructor(
                                super::ConstructorObservation {
                                    identity: entry.declaration.host_id,
                                    fields: entry.declaration.field_reps.clone(),
                                },
                            ),
                        },
                    );
                }

                // Observation of evaluated imports needs the pending layouts.
                // Native dispatch and constructor identities stay unpublished.
                for (_, entry) in &missing {
                    for (&header, metadata) in &entry.instance.descriptor_registry {
                        if let std::collections::btree_map::Entry::Vacant(slot) =
                            receiver.descriptor_registry.entry(header)
                        {
                            receiver.descriptors.push(Arc::clone(&metadata.descriptor));
                            slot.insert(metadata.clone());
                        }
                    }
                }
                // The arena only owns descriptors that occur in this copy.
                let layouts = headers
                    .into_iter()
                    .map(|header| {
                        receiver
                            .descriptor_registry
                            .get(&header)
                            .map(|metadata| Arc::clone(&metadata.descriptor))
                            .ok_or(ExecutionError::Evacuation(
                                DescriptorTraceError::UnknownDescriptor { address: header },
                            ))
                    })
                    .collect::<Result<Vec<_>, _>>()?;

                // Payloads first: the copier expands them through this machine's
                // ledger, so the parcel must already point at ledger allocations.
                for payload in parcel.payloads() {
                    let shape = payload.shape();
                    let published = match shape.kind {
                        ExternalStorageKind::Bytes => receiver
                            .machine
                            .allocate_external_bytes(shape.logical_len, shape.align),
                        ExternalStorageKind::BoxedArray => receiver
                            .machine
                            .allocate_external_storage(shape.kind, shape.logical_len),
                    }
                    .map_err(|error| {
                        ExecutionError::Evacuation(DescriptorTraceError::ExternalPayload(error))
                    })?;
                    let data = payload.data();
                    // SAFETY: the ledger allocated `logical_len` bytes (or slots)
                    // after the length prefix at `published`.
                    unsafe {
                        std::ptr::copy_nonoverlapping(data.as_ptr(), published.add(8), data.len())
                    };
                    payload_map.insert(payload.published() as usize, published);
                }
                // SAFETY: the parcel is sealed and owned; no copy is in progress.
                unsafe { parcel.rewrite_payloads(payload_map) }
                    .map_err(ExecutionError::Evacuation)?;

                let mut state = receiver.machine.take_gc_state().ok_or_else(|| {
                    runtime_error(&receiver.machine, crate::host_fns::bad_pointer())
                })?;
                let outcome = (|| {
                    let prepared = state.prepared.as_mut().ok_or_else(|| {
                        runtime_error(&receiver.machine, crate::host_fns::bad_pointer())
                    })?;
                    // Image layouts and static regions entered the collector as a
                    // single reservation. Add only ownerless constructors here.
                    prepared
                        .space
                        .extend_descriptors(
                            new_constructors
                                .iter()
                                .map(|entry| Arc::clone(&entry.descriptor)),
                        )
                        .map_err(ExecutionError::Evacuation)?;
                    if parcel.bytes() == 0 {
                        return Ok(parcel.roots().to_vec());
                    }
                    let mut arena = DescriptorArena::reserve(parcel.bytes(), layouts)
                        .map_err(ExecutionError::Evacuation)?;
                    receiver
                        .old_space
                        .prepared_arenas
                        .try_reserve(1)
                        .map_err(|_| {
                            runtime_error(
                                &receiver.machine,
                                crate::host_fns::RuntimeError::HeapOverflow,
                            )
                        })?;
                    // SAFETY: quiescent, exclusively borrowed machine; the parcel
                    // already points at this ledger's payloads.
                    let (relocated, _) = unsafe {
                        parcel.import_into(
                            &mut arena,
                            &mut prepared.space,
                            None,
                            &*receiver.machine,
                        )
                    }
                    .map_err(ExecutionError::Evacuation)?;
                    let visited: Vec<_> = prepared.space.visited_external_payloads().collect();
                    receiver
                        .machine
                        .retain_external_payloads(&visited)
                        .map_err(|error| {
                            ExecutionError::Evacuation(DescriptorTraceError::ExternalPayload(error))
                        })?;
                    let range = arena.allocation_range();
                    receiver
                        .machine
                        .register_old_space_arena(range.start as *const u8, range.end as *const u8);
                    receiver.old_space.prepared_arenas.push(arena);
                    *added_arena = true;
                    Ok(relocated)
                })();
                receiver.machine.put_gc_state(state);
                outcome
            },
        )?;

        if *added_arena {
            receiver.machine.arm_write_barrier();
        }
        receiver
            .machine
            .register_prepared_constructors(new_constructors.iter().map(|entry| {
                (
                    entry.descriptor.initial_header_word(),
                    entry.declaration.host_id,
                )
            }));
        for entry in &constructors {
            receiver
                .interner
                .commit_declaration(&entry.declaration, &entry.descriptor);
        }
        let rep = rep.runtime_rep();
        let raw = receiver.handles.insert_handle(payload, realm, rep);
        receiver
            .handles
            .extend_handle_sites(raw, mapped_sites[0].clone());
        pending.committed = true;
        let programs = image_programs
            .into_iter()
            .zip(images.into_iter().map(|image| image.image))
            .collect();
        Ok(ImportedParcel {
            value: PreparedHandle::new(raw, rep),
            programs,
        })
    }
}
