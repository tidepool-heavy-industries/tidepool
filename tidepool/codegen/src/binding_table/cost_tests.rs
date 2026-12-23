//! Bookkeeping costs use actual table operations and installed source leases.
//! Run this exact test in its own process; allocation counters cover this thread,
//! not JIT/compiler work, other threads, peak memory, or allocator metadata.

use super::*;
use crate::prepared_program::SourceBinder;
use crate::prepared_program::{
    BatchLeaseRequest, BatchProgram, DemandedImage, GroupInventory, ImageRegistry, PreparedMachine,
    PreparedMachineOptions,
};
use crate::suspension::ValueHandle;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;
use tidepool_repr::execution_schema::{
    testing, CertifiedGroup, CheckedLayout, ConstructorDecl, ConstructorId, ExprFrame, Group,
    HeapRhs, HomeCertificate, HomeCodeOwner, ResultContract, RuntimeRep, SignatureId,
    SymbolIdentity, UpdatePolicy,
};
use tidepool_repr::Generation;

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub(crate) struct AllocationCounts {
    allocations: u64,
    allocated_bytes: u64,
    reallocations: u64,
    reallocated_bytes: u64,
    deallocations: u64,
    deallocated_bytes: u64,
}

impl AllocationCounts {
    pub(crate) fn assert_nonallocating(self) {
        assert_eq!(self.allocations, 0, "publication installation allocated");
        assert_eq!(
            self.reallocations, 0,
            "publication installation reallocated"
        );
    }

    pub(crate) fn requested_bytes(self) -> u64 {
        self.allocated_bytes + self.reallocated_bytes
    }
}

thread_local! {
    static ALLOCATION_COUNTS: Cell<Option<AllocationCounts>> = const { Cell::new(None) };
}

fn count_allocation(update: impl FnOnce(&mut AllocationCounts)) {
    let _ = ALLOCATION_COUNTS.try_with(|cell| {
        if let Some(mut counts) = cell.get() {
            update(&mut counts);
            cell.set(Some(counts));
        }
    });
}

struct CountingAllocator;

// The allocator delegates ownership and layout handling to System. Its thread
// local counter uses a const Cell and never allocates or formats during a call.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            count_allocation(|counts| {
                counts.allocations += 1;
                counts.allocated_bytes += layout.size() as u64;
            });
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            count_allocation(|counts| {
                counts.allocations += 1;
                counts.allocated_bytes += layout.size() as u64;
            });
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        count_allocation(|counts| {
            counts.deallocations += 1;
            counts.deallocated_bytes += layout.size() as u64;
        });
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let pointer = unsafe { System.realloc(pointer, layout, size) };
        if !pointer.is_null() {
            count_allocation(|counts| {
                counts.reallocations += 1;
                counts.reallocated_bytes += size as u64;
            });
        }
        pointer
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn prepared_declaration_projection_cost_depends_on_delta_not_binding_inventory() {
    let mut costs = Vec::new();
    for unrelated_count in [0, 2048] {
        let mut tree = ScopeTree::new();
        let target = tree.mint_isolated();
        let unrelated_scope = tree.mint_isolated();
        let mut table = BindingTable::new();
        for generation in 0..unrelated_count {
            table
                .bind_in(
                    unrelated_scope,
                    super::promotion_tests::entry(
                        &format!("unrelated{generation}"),
                        generation + 10,
                    ),
                )
                .unwrap();
        }
        let removed = table
            .bind_in(target, super::promotion_tests::entry("removed", 1))
            .unwrap();
        let _remaining = table
            .bind_in(target, super::promotion_tests::entry("remaining", 2))
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_in(target, &[removed.var()], &["removed".into()])
            .unwrap();
        let (_, counts) = measure(|| {
            let projection = table
                .prepared_declaration_projection(&tree, None, &changes)
                .unwrap();
            black_box(projection.scope_witness());
            assert_eq!(black_box(projection.visible_changes().count()), 1);
        });
        costs.push((
            counts.allocations,
            counts.allocated_bytes,
            counts.reallocations,
            counts.reallocated_bytes,
        ));
    }
    assert_eq!(costs[0], costs[1]);
}

struct AllocationWindow;

impl AllocationWindow {
    fn start() -> Self {
        ALLOCATION_COUNTS.with(|cell| {
            assert!(cell.get().is_none(), "measurement windows cannot nest");
            cell.set(Some(AllocationCounts::default()));
        });
        Self
    }

    fn finish(self) -> AllocationCounts {
        ALLOCATION_COUNTS.with(|cell| cell.replace(None).expect("active allocation window"))
    }
}

impl Drop for AllocationWindow {
    fn drop(&mut self) {
        // A failed fixture must not contaminate subsequent test diagnostics.
        ALLOCATION_COUNTS.with(|cell| cell.set(None));
    }
}

pub(crate) fn measure(operation: impl FnOnce()) -> (u128, AllocationCounts) {
    let window = AllocationWindow::start();
    let started = Instant::now();
    operation();
    let elapsed_ns = started.elapsed().as_nanos();
    (elapsed_ns, window.finish())
}

fn emit(
    n: usize,
    baseline: usize,
    operation: &str,
    repetitions: usize,
    measured: (u128, AllocationCounts),
) {
    eprintln!(
        "binding_table_cost {}",
        serde_json::json!({
            "schema": 1,
            "bindings": n,
            "unrelated_baseline": baseline,
            "native_source_instances": n,
            "unrelated_native_instances": baseline,
            "operation": operation,
            "repetitions": repetitions,
            "elapsed_ns": measured.0,
            "current_thread_allocations": measured.1,
        })
    );
}

fn source_image() -> (DemandedImage, SourceBinder) {
    let mut wire = testing::wire_program();
    wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
    wire.constructors.push(ConstructorDecl {
        identity: tidepool_repr::execution_schema::testing::constructor_identity(
            testing::identity("CostCaf", "Value"),
            testing::identity("CostCaf", "Value"),
        ),
        host_id: tidepool_repr::DataConId(90_091),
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
    let Group::NonRecursive(top) = &mut wire.bindings[0] else {
        panic!("one fixed native source top");
    };
    top.identity = testing::identity("CostFixture", "caf");
    top.binding.rhs = HeapRhs::Thunk {
        signature: SignatureId(0),
        update: UpdatePolicy::Memoize,
        captures: vec![],
        body: 0,
    };
    let binder = SourceBinder {
        certificate: HomeCertificate([91; 32]),
        binder: top.identity.clone(),
    };
    let group = CertifiedGroup::admit(
        HomeCodeOwner {
            unit: "fixture".into(),
            module: "CostFixture".into(),
            certificate: binder.certificate,
        },
        testing::projected_group(wire, 0).unwrap(),
        vec![],
    )
    .unwrap();
    let groups = [group];
    let demand = GroupInventory::new(&groups)
        .unwrap()
        .seal([binder.clone()])
        .unwrap();
    let mut images = demand.compile(&ImageRegistry::new()).unwrap();
    assert_eq!(images.len(), 1);
    (images.pop().unwrap(), binder)
}

struct Scenario {
    table: BindingTable,
    tree: ScopeTree,
    machine: PreparedMachine<'static>,
    parent: ScopeId,
    unrelated: ScopeId,
    child: ScopeId,
    old: SessionVarId,
    shadow: SessionVarId,
    local_ids: Vec<SessionVarId>,
    next_id: u64,
}

impl Scenario {
    fn entry(&mut self, name: String) -> BindingEntry {
        let generation = self.next_id;
        self.next_id += 1;
        BindingEntry {
            name: BindingName(name.clone()),
            id: SessionVarId::from_extract(generation),
            module: SessionModule::val(Generation(generation)),
            value: BoundValue {
                handle: crate::prepared_program::PreparedHandle::new(
                    ValueHandle(generation),
                    RuntimeRep::LiftedRef,
                ),
                identity: SymbolIdentity {
                    unit: "fixture".into(),
                    module: format!("Tidepool.Session.Val.G{generation}"),
                    namespace: "value".into(),
                    occurrence: name,
                    record_parent: None,
                },
            },
            type_display: None,
            defining_expr: None,
            scope: ScopeId::ROOT,
        }
    }

    fn bind(&mut self, scope: ScopeId, name: String) -> SessionVarId {
        let entry = self.entry(name);
        let id = entry.id;
        // Compatible with both the baseline return value and checked insertion.
        let _ = self.table.bind_in(scope, entry);
        assert!(self.table.get(id).is_some());
        id
    }

    fn empty() -> Self {
        let mut tree = ScopeTree::new();
        let parent = tree.mint_isolated();
        let unrelated = tree.mint_isolated();
        let child = tree.mint_isolated();
        Self {
            table: BindingTable::new(),
            tree,
            machine: PreparedMachine::empty(PreparedMachineOptions {
                nursery_bytes: 1 << 20,
            })
            .unwrap(),
            parent,
            unrelated,
            child,
            old: SessionVarId::from_extract(0),
            shadow: SessionVarId::from_extract(0),
            local_ids: Vec::new(),
            next_id: 1,
        }
    }

    fn new(n: usize, baseline: usize, image: &DemandedImage, binder: &SourceBinder) -> Self {
        let mut scenario = Self::empty();
        let (parent, unrelated, child) = (scenario.parent, scenario.unrelated, scenario.child);
        for index in 0..n {
            let id = scenario.bind(parent, format!("value_{index:03}"));
            if index == 0 {
                scenario.old = id;
            }
        }
        let mut alias = scenario.entry("local_alias".into());
        alias.value = scenario.table.get(scenario.old).unwrap().value.clone();
        let (_, expired) = scenario
            .table
            .bind_alias_in(parent, alias, scenario.old)
            .unwrap();
        assert!(expired.evicted.is_empty());
        scenario.shadow = scenario.bind(parent, "value_000".into());
        for index in 0..baseline {
            scenario.bind(unrelated, format!("other_{index:03}"));
        }
        let count = n + baseline;
        let leases = scenario.install_sources(count, image, binder);
        let mut instances = HashSet::new();
        for (index, lease) in leases.into_iter().enumerate() {
            assert!(
                instances.insert(lease.instance()),
                "native installations are independent"
            );
            // Source images expose their installed CAF through its lease.
            assert!(!scenario
                .machine
                .handle_is_evaluated(lease.handle())
                .unwrap());
            let result = scenario
                .machine
                .observe_handle(lease.instance().program(), lease.handle(), 1)
                .unwrap();
            assert!(matches!(&result, tidepool_bridge::HaskellValue::Con(
                tidepool_repr::DataConId(90_091), fields) if fields.is_empty()));
            assert!(scenario
                .machine
                .handle_is_evaluated(lease.handle())
                .unwrap());
            let scope = if index < n { parent } else { unrelated };
            scenario
                .table
                .register_source_instance_in(&scenario.tree, scope, lease)
                .unwrap();
        }
        assert_eq!(instances.len(), count);
        assert_eq!(scenario.machine.handle_count(), count);
        scenario
            .table
            .seed_detached_scope(&scenario.tree, parent, child);
        assert!(scenario
            .table
            .resolve_in(&scenario.tree, child, "local_alias")
            .is_none());
        assert_eq!(
            scenario
                .table
                .resolve_in(&scenario.tree, child, "value_000")
                .unwrap()
                .id,
            scenario.shadow
        );
        for index in 0..n {
            let id = scenario.bind(child, format!("value_{index:03}"));
            scenario.local_ids.push(id);
        }
        scenario
    }

    fn install_sources(
        &mut self,
        count: usize,
        image: &DemandedImage,
        binder: &SourceBinder,
    ) -> Vec<NativeInstanceLease> {
        let code = crate::prepared_program::native_code_tests::prepare_closed(
            tidepool_repr::native_code::NativeCodeBody::Home(image.group().code_identity()),
            &ImageRegistry::new(),
        );
        self.machine
            .install_shared_batch_with_leases(
                (0..count)
                    .map(|_| BatchProgram::Linked {
                        code: code.clone(),
                        imports: vec![],
                    })
                    .collect(),
                (0..count)
                    .map(|index| {
                        BatchLeaseRequest::new(
                            index,
                            code.request(
                                image.domain(),
                                image
                                    .group()
                                    .exported_values()
                                    .find(|(identity, _)| *identity == &binder.binder)
                                    .unwrap()
                                    .1,
                            )
                            .unwrap(),
                        )
                    })
                    .collect(),
            )
            .unwrap()
            .leases
    }

    fn release_sources(&mut self, sources: Vec<NativeInstanceLease>) {
        for token in sources {
            assert!(self.machine.release(token.handle()));
        }
    }

    fn checked_source_keys(&self, scope: ScopeId) -> SourceLeaseKeys {
        if self.tree.is_live(scope) {
            self.table.scope_snapshot(&self.tree, scope).unwrap();
        }
        let observed = self.table.source_instance_keys_in(&self.tree, scope);
        let mut expected: Vec<_> = self
            .table
            .source_instance_keys_in_slow(&self.tree, scope)
            .cloned()
            .collect();
        expected.sort();
        expected.dedup();
        assert_eq!(&*observed, expected);
        observed
    }

    fn with_source_custody(count: usize, image: &DemandedImage, binder: &SourceBinder) -> Self {
        let mut scenario = Self::empty();
        let public = scenario.parent;
        for index in 0..4 {
            scenario.bind(public, format!("value_{index}"));
        }
        // Install independent copies of the same native export in distinct
        // domains. Publication transfers custody without selecting any copy.
        for token in scenario.install_sources(count, image, binder) {
            let owner = scenario.tree.mint_isolated();
            let key = scenario
                .table
                .register_source_instance_in(&scenario.tree, owner, token)
                .unwrap();
            let publish = scenario
                .table
                .prepare_exact_publication_in(&scenario.tree, owner, public, &[], &[key])
                .unwrap();
            scenario
                .table
                .reserve_promotion(&scenario.tree, publish)
                .unwrap()
                .commit();
            scenario.tree.retire(owner);
            assert!(scenario
                .table
                .drain_scope_with_sources(owner)
                .source_instances
                .is_empty());
        }
        assert_eq!(scenario.machine.handle_count(), count);
        assert!(scenario
            .table
            .selected_source_instances_in(&scenario.tree, public)
            .is_empty());
        scenario
            .table
            .seed_detached_scope(&scenario.tree, public, scenario.child);
        scenario
    }
}

#[test]
fn binding_scope_cost_matrix_preserves_shadow_alias_and_native_lifetimes() {
    const REPETITIONS: usize = 128;
    // Compile once; scenario construction, native installation and first CAF
    // forcing are excluded from every timing/allocation measurement below.
    let (image, binder) = source_image();
    for n in [1, 10, 100] {
        for baseline in [0, 100] {
            let mut scenario = Scenario::new(n, baseline, &image, &binder);
            for (scope, phase) in [(scenario.parent, "parent"), (scenario.child, "captured")] {
                let expected_names = if scope == scenario.parent { n + 1 } else { n };
                assert_eq!(
                    scenario.table.iter_current_in(&scenario.tree, scope).len(),
                    expected_names
                );
                let modules = scenario
                    .table
                    .scope_reachable_modules(&scenario.tree, scope)
                    .collect::<Vec<_>>();
                assert!(!modules.is_empty());
                assert_eq!(
                    scenario
                        .table
                        .source_instance_keys_in(&scenario.tree, scope)
                        .len(),
                    n
                );
                emit(
                    n,
                    baseline,
                    &format!("{phase}_iter_current_in"),
                    REPETITIONS,
                    measure(|| {
                        for _ in 0..REPETITIONS {
                            black_box(scenario.table.iter_current_in(&scenario.tree, scope));
                        }
                    }),
                );
                emit(
                    n,
                    baseline,
                    &format!("{phase}_scope_reachable_modules"),
                    REPETITIONS,
                    measure(|| {
                        for _ in 0..REPETITIONS {
                            black_box(
                                scenario
                                    .table
                                    .scope_reachable_modules(&scenario.tree, scope)
                                    .collect::<Vec<_>>(),
                            );
                        }
                    }),
                );
                emit(
                    n,
                    baseline,
                    &format!("{phase}_source_instance_keys_in"),
                    REPETITIONS,
                    measure(|| {
                        for _ in 0..REPETITIONS {
                            black_box(
                                scenario
                                    .table
                                    .source_instance_keys_in(&scenario.tree, scope),
                            );
                        }
                    }),
                );
            }
            let grandchild = scenario.tree.mint_isolated();
            emit(
                n,
                baseline,
                "seed_detached_scope",
                1,
                measure(|| {
                    black_box(scenario.table.seed_detached_scope(
                        &scenario.tree,
                        scenario.child,
                        grandchild,
                    ));
                }),
            );
            assert!(scenario.table.lease_count(scenario.old) >= 1);
            assert_eq!(
                scenario
                    .table
                    .source_instance_keys_in(&scenario.tree, grandchild)
                    .len(),
                n
            );
            assert_eq!(
                scenario.machine.handle_count(),
                n + baseline,
                "tip shares create no native handles"
            );
            assert_eq!(
                scenario.tree.retire(scenario.unrelated),
                vec![scenario.unrelated]
            );
            let unrelated = scenario.table.drain_scope_with_sources(scenario.unrelated);
            assert_eq!(unrelated.bindings.len(), baseline);
            assert_eq!(unrelated.source_instances.len(), baseline);
            scenario.release_sources(unrelated.source_instances);
            assert_eq!(scenario.tree.retire(scenario.parent), vec![scenario.parent]);
            let parent = scenario.table.drain_scope_with_sources(scenario.parent);
            assert!(
                parent.bindings.is_empty(),
                "captured aliases retain their source generation"
            );
            assert!(parent.source_instances.is_empty());
            assert!(scenario.table.get(scenario.old).is_some());
            assert_eq!(scenario.machine.handle_count(), n);
            assert_eq!(scenario.tree.retire(scenario.child), vec![scenario.child]);
            let child = scenario.table.drain_scope_with_sources(scenario.child);
            assert!(child.bindings.is_empty());
            assert!(child.source_instances.is_empty());
            assert!(scenario.table.lease_count(scenario.old) >= 1);
            assert_eq!(
                scenario
                    .table
                    .iter_current_in(&scenario.tree, grandchild)
                    .len(),
                n
            );
            let mut last = None;
            assert_eq!(scenario.tree.retire(grandchild), vec![grandchild]);
            emit(
                n,
                baseline,
                "drain_last_detached_scope",
                1,
                measure(|| {
                    last = Some(scenario.table.drain_scope_with_sources(grandchild));
                }),
            );
            let last = last.unwrap();
            assert!(last.bindings.iter().any(|entry| entry.id == scenario.old));
            assert_eq!(last.source_instances.len(), n);
            scenario.release_sources(last.source_instances);
            assert!(scenario.table.is_empty());
            assert_eq!(scenario.machine.handle_count(), 0);
            let quiescent = scenario.machine.quiesce().unwrap();
            scenario.machine.collect_major(quiescent).unwrap();
            assert_eq!(
                scenario.machine.residency().programs,
                0,
                "final source owner releases native installations"
            );
        }
    }
}

#[test]
fn growing_prefix_captures_measure_physical_lease_work_and_independent_readers() {
    let (image, binder) = source_image();
    for n in [1, 10, 100] {
        for unrelated in [0, 100] {
            let mut scenario = Scenario::new(n, unrelated, &image, &binder);
            let mut latest = None;
            let mut reader = None;
            let mut physical_bindings = 0;
            let mut physical_sources = 0;
            let mut elapsed_ns = 0;
            let mut allocations = AllocationCounts::default();
            for index in 0..n {
                scenario.bind(scenario.child, format!("step_{index:03}"));
                let binding_before = scenario
                    .table
                    .leases
                    .values()
                    .map(|count| count.get())
                    .sum::<usize>();
                let source_before = scenario
                    .table
                    .source_instances
                    .values()
                    .map(|lease| lease.shares)
                    .sum::<usize>();
                let snapshot = scenario.tree.mint_isolated();
                let measured = measure(|| {
                    scenario
                        .table
                        .seed_detached_scope(&scenario.tree, scenario.child, snapshot);
                });
                // Read actual owner counters before releasing the preceding
                // capture; these differences count production acquisitions.
                physical_bindings += scenario
                    .table
                    .leases
                    .values()
                    .map(|count| count.get())
                    .sum::<usize>()
                    - binding_before;
                physical_sources += scenario
                    .table
                    .source_instances
                    .values()
                    .map(|lease| lease.shares)
                    .sum::<usize>()
                    - source_before;
                elapsed_ns += measured.0;
                let count = measured.1;
                allocations.allocations += count.allocations;
                allocations.allocated_bytes += count.allocated_bytes;
                allocations.reallocations += count.reallocations;
                allocations.reallocated_bytes += count.reallocated_bytes;
                allocations.deallocations += count.deallocations;
                allocations.deallocated_bytes += count.deallocated_bytes;
                if reader.is_none() {
                    reader = Some(snapshot);
                }
                if let Some(old) = latest.replace(snapshot) {
                    if Some(old) != reader {
                        scenario.tree.retire(old);
                        let drained = scenario.table.drain_scope_with_sources(old);
                        assert!(drained.bindings.is_empty());
                        assert!(drained.source_instances.is_empty());
                    }
                }
            }
            eprintln!(
                "binding_table_cost {}",
                serde_json::json!({
                    "schema": 2,
                    "bindings": n,
                    "unrelated_baseline": unrelated,
                    "native_source_instances": n,
                    "unrelated_native_instances": unrelated,
                    "operation": "growing_prefix_capture",
                    "repetitions": n,
                    "elapsed_ns": elapsed_ns,
                    "current_thread_allocations": allocations,
                    "physical_binding_acquisitions": physical_bindings,
                    "physical_native_share_acquisitions": physical_sources,
                })
            );
            let latest = latest.unwrap();
            let reader = reader.unwrap();
            assert!(scenario
                .table
                .resolve_in(&scenario.tree, reader, "step_000")
                .is_some());
            if n > 1 {
                assert!(scenario
                    .table
                    .resolve_in(&scenario.tree, reader, "step_001")
                    .is_none());
                assert!(scenario
                    .table
                    .resolve_in(&scenario.tree, latest, "step_001")
                    .is_some());
            }
            for scope in [scenario.unrelated, scenario.parent, scenario.child] {
                scenario.tree.retire(scope);
                let drained = scenario.table.drain_scope_with_sources(scope);
                scenario.release_sources(drained.source_instances);
            }
            if latest != reader {
                scenario.tree.retire(latest);
                let drained = scenario.table.drain_scope_with_sources(latest);
                assert!(
                    drained.source_instances.is_empty(),
                    "earlier reader retains native baseline"
                );
            }
            assert_eq!(scenario.machine.handle_count(), n);
            scenario.tree.retire(reader);
            let drained = scenario.table.drain_scope_with_sources(reader);
            assert_eq!(drained.source_instances.len(), n);
            scenario.release_sources(drained.source_instances);
            assert!(scenario.table.is_empty());
            assert_eq!(scenario.machine.handle_count(), 0);
            let quiescent = scenario.machine.quiesce().unwrap();
            scenario.machine.collect_major(quiescent).unwrap();
            assert_eq!(scenario.machine.residency().programs, 0);
        }
    }
}

#[test]
fn native_retraction_does_not_extend_last_owner_through_new_captures() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::with_source_custody(1, &image, &binder);
    let token = scenario.install_sources(1, &image, &binder).pop().unwrap();
    let key = scenario
        .table
        .register_source_instance_in(&scenario.tree, scenario.child, token)
        .unwrap();
    let older = scenario.tree.mint_isolated();
    scenario
        .table
        .seed_detached_scope(&scenario.tree, scenario.child, older);
    let held = scenario.checked_source_keys(older);
    let projection = Arc::downgrade(&held.0);
    assert!(held.contains(&key));
    assert!(Arc::ptr_eq(
        &held.0,
        &scenario.checked_source_keys(scenario.child).0
    ));
    assert!(scenario
        .table
        .retire_source_instances_in(scenario.child, &[key.clone()])
        .unwrap()
        .is_empty());
    let newer = scenario.tree.mint_isolated();
    scenario
        .table
        .seed_detached_scope(&scenario.tree, scenario.child, newer);
    assert!(!scenario.checked_source_keys(newer).contains(&key));
    assert!(scenario.checked_source_keys(older).contains(&key));
    assert_eq!(scenario.machine.handle_count(), 2);
    scenario.tree.retire(older);
    assert!(scenario.checked_source_keys(older).is_empty());
    let drained = scenario.table.drain_scope_with_sources(older);
    assert_eq!(
        drained.source_instances.len(),
        1,
        "new snapshot cannot prolong retracted instance"
    );
    scenario.release_sources(drained.source_instances);
    assert_eq!(scenario.machine.handle_count(), 1);
    assert!(held.contains(&key), "an observation does not own its lease");
    drop(held);
    assert!(
        projection.upgrade().is_none(),
        "no newer frame pins the prior observation"
    );
    for scope in [scenario.parent, scenario.child, scenario.unrelated, newer] {
        scenario.tree.retire(scope);
        let drained = scenario.table.drain_scope_with_sources(scope);
        scenario.release_sources(drained.source_instances);
    }
    assert!(scenario.table.is_empty());
    assert_eq!(scenario.machine.handle_count(), 0);
    let quiescent = scenario.machine.quiesce().unwrap();
    scenario.machine.collect_major(quiescent).unwrap();
    assert_eq!(scenario.machine.residency().programs, 0);
}

#[test]
fn publication_checks_one_head_without_materializing_its_dependency_history() {
    let mut scenario = Scenario::empty();
    let (source, target) = (scenario.child, scenario.parent);
    let mut head = scenario.bind(source, "original".into());
    let mut history = vec![head];
    for index in 0..128 {
        let mut alias = scenario.entry(format!("alias_{index}"));
        alias.value = scenario.table.get(head).unwrap().value.clone();
        let (next, expired) = scenario.table.bind_alias_in(source, alias, head).unwrap();
        assert!(expired.evicted.is_empty());
        head = next;
        history.push(head);
    }
    let table = &mut scenario.table;
    let tree = &scenario.tree;
    let (_, cost) = measure(|| {
        table
            .validate_exact_publication_in(tree, source, target, &[head], &[])
            .unwrap();
    });
    let prepared = table
        .prepare_exact_publication_in(tree, source, target, &[head], &[])
        .unwrap();
    assert_eq!(prepared.plan.retained, history.into_iter().collect());
    assert_eq!(
        cost.requested_bytes(),
        0,
        "admission expanded the dependency history: {cost:?}"
    );
}

#[test]
fn source_publication_preflight_reuses_frozen_membership() {
    let (image, binder) = source_image();
    // Hold the display workload's four visible bindings fixed as physical
    // source custody grows to the observed 1,606 instances.
    for count in [1_606, 4] {
        let mut scenario = Scenario::with_source_custody(count, &image, &binder);
        let public = scenario.parent;
        let source = scenario.child;
        assert_eq!(
            scenario.table.iter_current_in(&scenario.tree, source).len(),
            4
        );
        let keys = scenario.checked_source_keys(public);
        scenario
            .table
            .scope_snapshot(&scenario.tree, source)
            .unwrap();
        assert_eq!(keys.len(), count);
        let (_, cost) = measure(|| {
            let captured = scenario
                .table
                .source_instance_keys_in(&scenario.tree, source);
            assert!(Arc::ptr_eq(&keys.0, &captured.0));
            scenario
                .table
                .validate_exact_publication_in(&scenario.tree, source, public, &[], &captured)
                .unwrap();
        });
        assert_eq!(
            cost.requested_bytes(),
            0,
            "unchanged native custody expanded {count} keys: {cost:?}"
        );
        for scope in [public, source, scenario.unrelated] {
            scenario.tree.retire(scope);
            let drained = scenario.table.drain_scope_with_sources(scope);
            scenario.release_sources(drained.source_instances);
        }
        assert_eq!(scenario.machine.handle_count(), 0);
    }
}

#[test]
fn overlapping_source_captures_diverge_on_addition_and_refuse_foreign_keys() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::with_source_custody(4, &image, &binder);
    let public = scenario.parent;
    let left = scenario.child;
    let right = scenario.tree.mint_isolated();
    let common = scenario.checked_source_keys(public);
    scenario
        .table
        .seed_detached_scope(&scenario.tree, public, right);
    for (scope, lease) in [left, right]
        .into_iter()
        .zip(scenario.install_sources(2, &image, &binder))
    {
        assert!(Arc::ptr_eq(
            &common.0,
            &scenario.checked_source_keys(scope).0
        ));
        scenario
            .table
            .register_source_instance_in(&scenario.tree, scope, lease)
            .unwrap();
        let extended = scenario.checked_source_keys(scope);
        assert_eq!(extended.len(), common.len() + 1);
        assert!(common.iter().all(|key| extended.contains(key)));
    }
    assert!(Arc::ptr_eq(
        &common.0,
        &scenario.checked_source_keys(public).0
    ));
    let a = scenario.checked_source_keys(left);
    let b = scenario.checked_source_keys(right);
    assert_ne!(a, b);
    // A local frame alone is insufficient for an unseeded descendant.
    let dynamic = scenario.tree.mint_child(public).unwrap();
    let own = scenario.install_sources(1, &image, &binder).pop().unwrap();
    let local = scenario
        .table
        .register_source_instance_in(&scenario.tree, dynamic, own)
        .unwrap();
    let before = scenario.checked_source_keys(dynamic);
    assert_eq!(before.len(), common.len() + 1);
    assert!(before.contains(&local));
    assert_eq!(
        scenario
            .table
            .validate_exact_publication_in(&scenario.tree, left, public, &[], &b),
        Err(BindingPromotionError::MissingOrForeignSourceInstance)
    );
    let install = scenario
        .table
        .prepare_exact_publication_in(&scenario.tree, left, public, &[], &a)
        .unwrap();
    assert!(Arc::ptr_eq(
        &common.0,
        &scenario.checked_source_keys(public).0
    ));
    let prior_projection = Arc::downgrade(&common.0);
    drop(common);
    scenario
        .table
        .reserve_promotion(&scenario.tree, install)
        .unwrap()
        .commit();
    assert!(
        prior_projection.upgrade().is_none(),
        "frozen lease tips need no prior ordered observation"
    );
    assert_eq!(scenario.checked_source_keys(public), a);
    assert!(Arc::ptr_eq(&b.0, &scenario.checked_source_keys(right).0));
    let after = scenario.checked_source_keys(dynamic);
    assert_eq!(after.len(), a.len() + 1);
    assert!(after.contains(&local));
    assert!(a.iter().all(|key| after.contains(key)));
    for scope in [left, right, dynamic, public, scenario.unrelated] {
        scenario.tree.retire(scope);
        let drained = scenario.table.drain_scope_with_sources(scope);
        scenario.release_sources(drained.source_instances);
    }
    assert_eq!(scenario.machine.handle_count(), 0);
}

#[test]
fn prepared_source_promotion_installs_native_custody_without_allocation() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::new(3, 0, &image, &binder);
    let source = scenario.parent;
    let target = scenario.unrelated;
    let keys = scenario
        .table
        .source_instance_keys_in(&scenario.tree, source);
    let before = scenario
        .table
        .scope_snapshot(&scenario.tree, target)
        .unwrap();
    let prepared = scenario
        .table
        .prepare_exact_publication_in(&scenario.tree, source, target, &[], &keys)
        .unwrap();
    assert_eq!(
        before,
        scenario
            .table
            .scope_snapshot(&scenario.tree, target)
            .unwrap()
    );
    drop(prepared);
    for _ in 0..2 {
        let prepared = scenario
            .table
            .prepare_exact_publication_in(&scenario.tree, source, target, &[], &keys)
            .unwrap();
        let ready = scenario
            .table
            .reserve_promotion(&scenario.tree, prepared)
            .unwrap();
        measure(|| {
            ready.commit();
        })
        .1
        .assert_nonallocating();
    }
    assert_eq!(
        scenario
            .table
            .source_instance_keys_in(&scenario.tree, target),
        keys
    );
    let drained = scenario.table.drain_scope_with_sources(source);
    scenario.release_sources(drained.source_instances);
    assert_eq!(
        scenario
            .table
            .source_instance_keys_in(&scenario.tree, target)
            .len(),
        3
    );
    let drained = scenario.table.drain_scope_with_sources(target);
    scenario.release_sources(drained.source_instances);
}

#[test]
fn declarations_and_captures_share_exact_native_handles_through_last_release() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::new(3, 0, &image, &binder);
    let parent = scenario.parent;
    let owner = HomeCodeOwner {
        unit: "fixture".into(),
        module: "Future".into(),
        certificate: HomeCertificate([4; 32]),
    };
    let keys = scenario
        .table
        .source_instance_keys_in(&scenario.tree, parent);
    let before_shares: Vec<_> = keys
        .iter()
        .map(|key| (key.clone(), scenario.table.source_instances[key].shares))
        .collect();
    let origin = scenario
        .table
        .prepare_source_owner_origin_in(&scenario.tree, parent, owner)
        .unwrap();
    let changes = scenario
        .table
        .prepare_declaration_binding_changes_in(parent, &[], &["value_000".into()])
        .unwrap();
    for (key, count) in &before_shares {
        assert_eq!(scenario.table.source_instances[key].shares, *count);
    }
    assert_eq!(scenario.machine.handle_count(), 3);
    let child = scenario.tree.mint_isolated();
    let ready = scenario
        .table
        .reserve_declaration(&scenario.tree, Some(origin), changes)
        .unwrap();
    measure(|| {
        ready.commit();
    })
    .1
    .assert_nonallocating();
    scenario
        .table
        .seed_detached_scope(&scenario.tree, parent, child);
    assert_eq!(
        scenario
            .table
            .source_instance_keys_in(&scenario.tree, child),
        keys
    );
    assert!(scenario
        .table
        .resolve_in(&scenario.tree, child, "value_000")
        .is_none());
    for scope in [scenario.parent, scenario.child] {
        let drained = scenario.table.drain_scope_with_sources(scope);
        assert!(drained.source_instances.is_empty());
        scenario.release_sources(drained.source_instances);
    }
    assert_eq!(scenario.machine.handle_count(), 3);
    let drained = scenario.table.drain_scope_with_sources(child);
    assert_eq!(drained.source_instances.len(), 3);
    scenario.release_sources(drained.source_instances);
    assert_eq!(scenario.machine.handle_count(), 0);
    assert!(scenario.table.is_empty());
}

#[test]
fn promotion_install_reservation_refuses_changed_custody() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::new(1, 1, &image, &binder);
    let parent = scenario.unrelated;
    let target = scenario.tree.mint_isolated();
    let child = scenario.tree.mint_isolated();
    let tree = &scenario.tree;
    let table = &mut scenario.table;
    let keys = table.source_instance_keys_in(tree, parent);
    let stale = table
        .prepare_exact_publication_in(tree, parent, target, &[], &keys)
        .unwrap();
    table.seed_detached_scope(tree, parent, child);
    assert!(matches!(
        table.reserve_promotion(tree, stale),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(table.source_instance_keys_in(tree, target).is_empty());
    let fresh = table
        .prepare_exact_publication_in(tree, parent, target, &[], &keys)
        .unwrap();
    let ready = table.reserve_promotion(tree, fresh).unwrap();
    measure(|| {
        ready.commit();
    })
    .1
    .assert_nonallocating();
    assert!(table
        .retire_source_instances_in(parent, &keys)
        .unwrap()
        .is_empty());
    let first = table.drain_scope_with_sources(target);
    assert!(
        first.source_instances.is_empty(),
        "stale lease count lost sibling source"
    );
    for scope in [child, parent, scenario.child, scenario.parent] {
        let drained = scenario.table.drain_scope_with_sources(scope);
        scenario.release_sources(drained.source_instances);
    }
    assert_eq!(scenario.machine.handle_count(), 0);
    assert!(scenario.table.is_empty());
}

/// Materialization has already validated every export and anchor. A joined
/// visibility check needs only the unchanged lexical witness. Changing that
/// same scope must still expose two installations of a single export.
#[test]
fn selection_validation_follows_the_issuing_scope_revision() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::new(1, 0, &image, &binder);
    let scope = scenario.parent;
    let tree = &scenario.tree;
    let table = &scenario.table;
    let expected = table.native_domain_selection_in(tree, scope).unwrap();
    assert!(!expected.roots().is_empty());
    let (_, validated) = measure(|| {
        table
            .validate_source_domain_selection_in(tree, scope)
            .unwrap();
    });
    validated.assert_nonallocating();
    let first = table.scope_snapshot(tree, scope).unwrap();
    scenario.bind(scenario.unrelated, "elsewhere".into());
    assert_eq!(
        scenario
            .table
            .scope_snapshot(&scenario.tree, scope)
            .unwrap(),
        first
    );
    let conflicting = scenario.install_sources(1, &image, &binder).pop().unwrap();
    let key = scenario
        .table
        .register_source_instance_in(&scenario.tree, scope, conflicting)
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            scenario.table.scope_snapshot(&scenario.tree, scope),
            Err(BindingPromotionError::ConflictingSourceOrigin),
        );
    }
    let freed = scenario
        .table
        .retire_source_instances_in(scope, &[key])
        .unwrap();
    scenario.release_sources(freed);
    assert_eq!(
        scenario
            .table
            .scope_snapshot(&scenario.tree, scope)
            .unwrap(),
        first
    );
    // Retirement of a scope invalidates its witness immediately, even before
    // the binding table has drained the physical records.
    assert_eq!(scenario.tree.retire(scope), vec![scope]);
    assert_eq!(
        scenario.table.scope_snapshot(&scenario.tree, scope),
        Err(BindingPromotionError::UnverifiableSourceSelection),
    );
    for scope in [scenario.parent, scenario.child, scenario.unrelated] {
        let drained = scenario.table.drain_scope_with_sources(scope);
        scenario.release_sources(drained.source_instances);
    }
    assert_eq!(scenario.machine.handle_count(), 0);
}

#[test]
fn selection_proof_never_authorizes_a_missing_physical_instance() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::new(1, 0, &image, &binder);
    let table = &mut scenario.table;
    let tree = &scenario.tree;
    let child = scenario.child;
    let keys = table.source_instance_keys_in(tree, child);
    assert_eq!(keys.len(), 1);
    let captured = table.scope_snapshot(tree, child).unwrap();
    assert!(table
        .retire_source_instances_in(scenario.parent, &keys)
        .unwrap()
        .is_empty());
    assert_eq!(table.scope_snapshot(tree, child).unwrap(), captured);
    let witness = table.scope_witness(tree, child);

    // Inject loss at the physical removal boundary while keeping the
    // lexical frame unchanged. A lexical proof alone would miss this.
    let lease = table.remove_source(&keys[0]).unwrap();
    assert_eq!(table.scope_witness(tree, child), witness);
    assert_eq!(
        table.scope_snapshot(tree, child),
        Err(BindingPromotionError::MissingOrForeignSourceInstance)
    );
    assert!(table
        .source_instances
        .insert(keys[0].clone(), lease)
        .is_none());
    assert_eq!(table.scope_snapshot(tree, child).unwrap(), captured);

    table.revision = 0;
    assert_eq!(
        table.scope_snapshot(tree, child),
        Err(BindingPromotionError::UnverifiableSourceSelection)
    );
    for scope in [child, scenario.parent, scenario.unrelated] {
        let drained = scenario.table.drain_scope_with_sources(scope);
        scenario.release_sources(drained.source_instances);
    }
    assert_eq!(scenario.machine.handle_count(), 0);
    assert!(scenario.table.is_empty());
}
