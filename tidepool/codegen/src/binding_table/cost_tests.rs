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
        let mut table = BindingTable::new();
        let target = table.mint_isolated();
        let unrelated_scope = table.mint_isolated();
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
        table
            .bind_in(target, super::promotion_tests::entry("removed", 1))
            .unwrap();
        table
            .bind_in(target, super::promotion_tests::entry("remaining", 2))
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_in(target, &["removed".into()])
            .unwrap();
        let (_, counts) = measure(|| {
            let projection = table
                .prepared_declaration_projection(None, &changes)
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
        self.table.bind_in(scope, entry).unwrap()
    }

    fn empty() -> Self {
        let mut table = BindingTable::new();
        let parent = table.mint_isolated();
        let unrelated = table.mint_isolated();
        let child = ScopeId::ROOT;
        Self {
            table,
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
        let (parent, unrelated) = (scenario.parent, scenario.unrelated);
        for index in 0..n {
            let id = scenario.bind(parent, format!("value_{index:03}"));
            if index == 0 {
                scenario.old = id;
            }
        }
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
            // The same export can have many physical installations in
            // custody but only one selected instance per domain.
            if index == 0 || index == n {
                scenario
                    .table
                    .register_source_instance_in(scope, lease)
                    .unwrap();
            } else {
                scenario.promote_source_custody(scope, lease);
            }
        }
        assert_eq!(instances.len(), count);
        assert_eq!(scenario.machine.handle_count(), count);
        let child = scenario.table.fork_scope(parent).unwrap();
        scenario.child = child;
        assert_eq!(
            scenario.table.resolve_in(child, "value_000").unwrap().id,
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
        if self.table.is_live(scope) {
            self.table.scope_snapshot(scope).unwrap();
        }
        let observed = self.table.source_instance_keys_in(scope);
        // Independently enumerate the three sources of exact custody.
        let mut expected = Vec::new();
        if self.table.is_live(scope) {
            if let Some(tip) = self.table.tips.get(&scope) {
                expected.extend(tip.source_instances.iter().cloned());
            }
            if let Some(owned) = self.table.source_owned.get(&scope) {
                expected.extend(
                    owned
                        .iter()
                        .filter(|key| !self.table.source_instances[*key].owner_retired)
                        .cloned(),
                );
            }
            if let Some(promoted) = self.table.promoted_source_instances.get(&scope) {
                expected.extend(promoted.iter().cloned());
            }
        }
        expected.sort();
        expected.dedup();
        assert_eq!(&*observed, expected);
        observed
    }

    fn promote_source_custody(&mut self, target: ScopeId, token: NativeInstanceLease) {
        let owner = self.table.mint_isolated();
        let key = self
            .table
            .register_source_instance_in(owner, token)
            .unwrap();
        let publish = self
            .table
            .prepare_exact_publication_in(owner, target, &[], &[key])
            .unwrap();
        self.table.reserve_promotion(publish).unwrap().commit();

        assert!(self
            .table
            .retire_scope(owner)
            .unwrap()
            .source_instances
            .is_empty());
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
            scenario.promote_source_custody(public, token);
        }
        assert_eq!(scenario.machine.handle_count(), count);
        assert!(scenario
            .table
            .selected_source_instances_in(public)
            .is_empty());
        scenario.child = scenario.table.fork_scope(public).unwrap();
        scenario
    }
}

#[test]
fn binding_scope_cost_matrix_preserves_shadowed_and_native_lifetimes() {
    const REPETITIONS: usize = 128;
    // Compile once; scenario construction, native installation and first CAF
    // forcing are excluded from every timing/allocation measurement below.
    let (image, binder) = source_image();
    for n in [1, 10, 100] {
        for baseline in [0, 100] {
            let mut scenario = Scenario::new(n, baseline, &image, &binder);
            for (scope, phase) in [(scenario.parent, "parent"), (scenario.child, "captured")] {
                assert_eq!(scenario.table.iter_current_in(scope).len(), n);
                let modules = scenario
                    .table
                    .scope_reachable_modules(scope)
                    .collect::<Vec<_>>();
                assert!(!modules.is_empty());
                assert_eq!(scenario.table.source_instance_keys_in(scope).len(), n);
                emit(
                    n,
                    baseline,
                    &format!("{phase}_iter_current_in"),
                    REPETITIONS,
                    measure(|| {
                        for _ in 0..REPETITIONS {
                            black_box(scenario.table.iter_current_in(scope));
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
                                    .scope_reachable_modules(scope)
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
                            black_box(scenario.table.source_instance_keys_in(scope));
                        }
                    }),
                );
            }
            let mut grandchild = None;
            let measured = measure(|| {
                grandchild = Some(scenario.table.fork_scope(scenario.child).unwrap());
            });
            emit(n, baseline, "fork_scope", 1, measured);
            let grandchild = grandchild.unwrap();
            assert!(scenario.table.lease_count(scenario.old) >= 1);
            assert_eq!(scenario.table.source_instance_keys_in(grandchild).len(), n);
            assert_eq!(
                scenario.machine.handle_count(),
                n + baseline,
                "tip shares create no native handles"
            );

            let unrelated = scenario.table.retire_scope(scenario.unrelated).unwrap();
            assert_eq!(unrelated.bindings.len(), baseline);
            assert_eq!(unrelated.source_instances.len(), baseline);
            scenario.release_sources(unrelated.source_instances);

            let parent = scenario.table.retire_scope(scenario.parent).unwrap();
            assert!(
                parent.bindings.is_empty(),
                "an inherited reader retains the shadowed generation"
            );
            assert!(parent.source_instances.is_empty());
            assert!(scenario.table.get(scenario.old).is_some());
            assert_eq!(scenario.machine.handle_count(), n);

            let child = scenario.table.retire_scope(scenario.child).unwrap();
            assert!(child.bindings.is_empty());
            assert!(child.source_instances.is_empty());
            assert!(scenario.table.lease_count(scenario.old) >= 1);
            assert_eq!(scenario.table.iter_current_in(grandchild).len(), n);
            let mut last = None;

            emit(
                n,
                baseline,
                "drain_last_detached_scope",
                1,
                measure(|| {
                    last = Some(scenario.table.retire_scope(grandchild).unwrap());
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
                let mut snapshot = None;
                let measured = measure(|| {
                    snapshot = Some(scenario.table.fork_scope(scenario.child).unwrap());
                });
                let snapshot = snapshot.unwrap();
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
                        let drained = scenario.table.retire_scope(old).unwrap();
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
            assert!(scenario.table.resolve_in(reader, "step_000").is_some());
            if n > 1 {
                assert!(scenario.table.resolve_in(reader, "step_001").is_none());
                assert!(scenario.table.resolve_in(latest, "step_001").is_some());
            }
            for scope in [scenario.unrelated, scenario.parent, scenario.child] {
                let drained = scenario.table.retire_scope(scope).unwrap();
                scenario.release_sources(drained.source_instances);
            }
            if latest != reader {
                let drained = scenario.table.retire_scope(latest).unwrap();
                assert!(
                    drained.source_instances.is_empty(),
                    "earlier reader retains native baseline"
                );
            }
            assert_eq!(scenario.machine.handle_count(), n);

            let drained = scenario.table.retire_scope(reader).unwrap();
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
        .register_source_instance_in(scenario.child, token)
        .unwrap();
    let older = scenario.table.fork_scope(scenario.child).unwrap();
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
    let newer = scenario.table.fork_scope(scenario.child).unwrap();
    assert!(!scenario.checked_source_keys(newer).contains(&key));
    assert!(scenario.checked_source_keys(older).contains(&key));
    assert_eq!(scenario.machine.handle_count(), 2);

    let drained = scenario.table.retire_scope(older).unwrap();
    assert!(scenario.checked_source_keys(older).is_empty());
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
        let drained = scenario.table.retire_scope(scope).unwrap();
        scenario.release_sources(drained.source_instances);
    }
    assert!(scenario.table.is_empty());
    assert_eq!(scenario.machine.handle_count(), 0);
    let quiescent = scenario.machine.quiesce().unwrap();
    scenario.machine.collect_major(quiescent).unwrap();
    assert_eq!(scenario.machine.residency().programs, 0);
}

#[test]
fn publication_checks_one_winner_without_copying_shadowed_generations() {
    let mut scenario = Scenario::empty();
    let (source, target) = (scenario.child, scenario.parent);
    for _ in 0..128 {
        scenario.bind(source, "value".into());
    }
    let head = scenario.bind(source, "value".into());
    let table = &mut scenario.table;
    let (_, cost) = measure(|| {
        table
            .validate_exact_publication_in(source, target, &[head], &[])
            .unwrap();
    });
    let prepared = table
        .prepare_exact_publication_in(source, target, &[head], &[])
        .unwrap();
    assert_eq!(prepared.plan.retained, HashSet::from([head]));
    assert_eq!(
        cost.requested_bytes(),
        0,
        "admission copied shadowed bindings: {cost:?}"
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
        assert_eq!(scenario.table.iter_current_in(source).len(), 4);
        let keys = scenario.checked_source_keys(public);
        scenario.table.scope_snapshot(source).unwrap();
        assert_eq!(keys.len(), count);
        let (_, cost) = measure(|| {
            let captured = scenario.table.source_instance_keys_in(source);
            assert!(Arc::ptr_eq(&keys.0, &captured.0));
            scenario
                .table
                .validate_exact_publication_in(source, public, &[], &captured)
                .unwrap();
        });
        assert_eq!(
            cost.requested_bytes(),
            0,
            "unchanged native custody expanded {count} keys: {cost:?}"
        );
        for scope in [public, source, scenario.unrelated] {
            let drained = scenario.table.retire_scope(scope).unwrap();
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
    let common = scenario.checked_source_keys(public);
    let right = scenario.table.fork_scope(public).unwrap();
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
            .register_source_instance_in(scope, lease)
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
    let frozen = scenario.table.fork_scope(public).unwrap();
    let own = scenario.install_sources(1, &image, &binder).pop().unwrap();
    let local = scenario
        .table
        .register_source_instance_in(frozen, own)
        .unwrap();
    let before = scenario.checked_source_keys(frozen);
    assert_eq!(before.len(), common.len() + 1);
    assert!(before.contains(&local));
    assert_eq!(
        scenario
            .table
            .validate_exact_publication_in(left, public, &[], &b),
        Err(BindingPromotionError::MissingOrForeignSourceInstance)
    );
    let install = scenario
        .table
        .prepare_exact_publication_in(left, public, &[], &a)
        .unwrap();
    assert!(Arc::ptr_eq(
        &common.0,
        &scenario.checked_source_keys(public).0
    ));
    let prior_projection = Arc::downgrade(&common.0);
    drop(common);
    scenario.table.reserve_promotion(install).unwrap().commit();
    assert!(
        prior_projection.upgrade().is_none(),
        "frozen lease tips need no prior ordered observation"
    );
    assert_eq!(scenario.checked_source_keys(public), a);
    assert!(Arc::ptr_eq(&b.0, &scenario.checked_source_keys(right).0));
    assert_eq!(scenario.checked_source_keys(frozen), before);
    let fresh = scenario.table.fork_scope(public).unwrap();
    assert_eq!(scenario.checked_source_keys(fresh), a);
    assert!(!scenario.checked_source_keys(fresh).contains(&local));
    for scope in [left, right, frozen, fresh, public, scenario.unrelated] {
        let drained = scenario.table.retire_scope(scope).unwrap();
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
    let keys = scenario.table.source_instance_keys_in(source);
    let before = scenario.table.scope_snapshot(target).unwrap();
    let prepared = scenario
        .table
        .prepare_exact_publication_in(source, target, &[], &keys)
        .unwrap();
    assert_eq!(before, scenario.table.scope_snapshot(target).unwrap());
    drop(prepared);
    for _ in 0..2 {
        let prepared = scenario
            .table
            .prepare_exact_publication_in(source, target, &[], &keys)
            .unwrap();
        let ready = scenario.table.reserve_promotion(prepared).unwrap();
        measure(|| {
            ready.commit();
        })
        .1
        .assert_nonallocating();
    }
    assert_eq!(scenario.table.source_instance_keys_in(target), keys);
    let drained = scenario.table.retire_scope(source).unwrap();
    scenario.release_sources(drained.source_instances);
    assert_eq!(scenario.table.source_instance_keys_in(target).len(), 3);
    let drained = scenario.table.retire_scope(target).unwrap();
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
    let keys = scenario.table.source_instance_keys_in(parent);
    let before_shares: Vec<_> = keys
        .iter()
        .map(|key| (key.clone(), scenario.table.source_instances[key].shares))
        .collect();
    let origin = scenario
        .table
        .prepare_source_owner_origin_in(parent, owner)
        .unwrap();
    let changes = scenario
        .table
        .prepare_declaration_binding_changes_in(parent, &["value_000".into()])
        .unwrap();
    for (key, count) in &before_shares {
        assert_eq!(scenario.table.source_instances[key].shares, *count);
    }
    assert_eq!(scenario.machine.handle_count(), 3);
    let ready = scenario
        .table
        .reserve_declaration(Some(origin), changes)
        .unwrap();
    measure(|| {
        ready.commit();
    })
    .1
    .assert_nonallocating();
    let child = scenario.table.fork_scope(parent).unwrap();
    assert_eq!(scenario.table.source_instance_keys_in(child), keys);
    assert!(scenario.table.resolve_in(child, "value_000").is_none());
    for scope in [scenario.parent, scenario.child] {
        let drained = scenario.table.retire_scope(scope).unwrap();
        assert!(drained.source_instances.is_empty());
        scenario.release_sources(drained.source_instances);
    }
    assert_eq!(scenario.machine.handle_count(), 3);
    let drained = scenario.table.retire_scope(child).unwrap();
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
    let target = scenario.table.mint_isolated();
    let table = &mut scenario.table;
    let keys = table.source_instance_keys_in(parent);
    let stale = table
        .prepare_exact_publication_in(parent, target, &[], &keys)
        .unwrap();
    let child = table.fork_scope(parent).unwrap();
    assert!(matches!(
        table.reserve_promotion(stale),
        Err(BindingPromotionError::StaleOrForeignPromotion)
    ));
    assert!(table.source_instance_keys_in(target).is_empty());
    let fresh = table
        .prepare_exact_publication_in(parent, target, &[], &keys)
        .unwrap();
    let ready = table.reserve_promotion(fresh).unwrap();
    measure(|| {
        ready.commit();
    })
    .1
    .assert_nonallocating();
    assert!(table
        .retire_source_instances_in(parent, &keys)
        .unwrap()
        .is_empty());
    let first = table.retire_scope(target).unwrap();
    assert!(
        first.source_instances.is_empty(),
        "stale lease count lost sibling source"
    );
    for scope in [child, parent, scenario.child, scenario.parent] {
        let drained = scenario.table.retire_scope(scope).unwrap();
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
    let table = &scenario.table;
    let expected = table.native_domain_selection_in(scope).unwrap();
    assert_ne!(expected.selected().len(), 0);
    let (_, validated) = measure(|| {
        table.validate_source_domain_selection_in(scope).unwrap();
    });
    validated.assert_nonallocating();
    let first = table.scope_snapshot(scope).unwrap();
    scenario.bind(scenario.unrelated, "elsewhere".into());
    assert_eq!(scenario.table.scope_snapshot(scope).unwrap(), first);
    let conflicting = scenario.install_sources(1, &image, &binder).pop().unwrap();
    let key = scenario
        .table
        .register_source_instance_in(scope, conflicting)
        .unwrap();
    let before_fork = scenario.table.scope_count();
    for _ in 0..2 {
        assert_eq!(
            scenario.table.scope_snapshot(scope),
            Err(BindingPromotionError::ConflictingSourceOrigin),
        );
        assert_eq!(
            scenario.table.fork_scope(scope),
            Err(BindingPromotionError::ConflictingSourceOrigin),
        );
        assert_eq!(scenario.table.scope_count(), before_fork);
    }
    let freed = scenario
        .table
        .retire_source_instances_in(scope, &[key])
        .unwrap();
    scenario.release_sources(freed);
    assert_eq!(scenario.table.scope_snapshot(scope).unwrap(), first);
    // Retirement invalidates the scope while captures retain their own views.
    let released = scenario.table.retire_scope(scope).unwrap();
    assert!(released.source_instances.is_empty());
    assert_eq!(
        scenario.table.scope_snapshot(scope),
        Err(BindingPromotionError::UnverifiableSourceSelection),
    );
    for scope in [scenario.child, scenario.unrelated] {
        let drained = scenario.table.retire_scope(scope).unwrap();
        scenario.release_sources(drained.source_instances);
    }
    assert_eq!(scenario.machine.handle_count(), 0);
}

#[test]
fn selection_proof_never_authorizes_a_missing_physical_instance() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::new(1, 0, &image, &binder);
    let table = &mut scenario.table;
    let child = scenario.child;
    let keys = table.source_instance_keys_in(child);
    assert_eq!(keys.len(), 1);
    let captured = table.scope_snapshot(child).unwrap();
    assert!(table
        .retire_source_instances_in(scenario.parent, &keys)
        .unwrap()
        .is_empty());
    assert_eq!(table.scope_snapshot(child).unwrap(), captured);
    let witness = table.scope_witness(child);

    // Inject loss at the physical removal boundary while keeping the
    // lexical frame unchanged. A lexical proof alone would miss this.
    let lease = table.remove_source(&keys[0]).unwrap();
    assert_eq!(table.scope_witness(child), witness);
    assert_eq!(
        table.scope_snapshot(child),
        Err(BindingPromotionError::MissingOrForeignSourceInstance)
    );
    assert!(table
        .source_instances
        .insert(keys[0].clone(), lease)
        .is_none());
    assert_eq!(table.scope_snapshot(child).unwrap(), captured);

    table.revision = 0;
    assert_eq!(
        table.scope_snapshot(child),
        Err(BindingPromotionError::UnverifiableSourceSelection)
    );
    for scope in [child, scenario.parent, scenario.unrelated] {
        let drained = scenario.table.retire_scope(scope).unwrap();
        scenario.release_sources(drained.source_instances);
    }
    assert_eq!(scenario.machine.handle_count(), 0);
    assert!(scenario.table.is_empty());
}

struct PendingWorldDeclaration {
    owner: HomeCodeOwner,
    frozen: FrozenWorldBindings,
}

impl PendingWorldDeclaration {
    fn prepare(table: &mut BindingTable, public: ScopeId, certificate: u8) -> Self {
        let owner = HomeCodeOwner {
            unit: "fixture".into(),
            module: "Declaration".into(),
            certificate: HomeCertificate([certificate; 32]),
        };
        let admitted = table.scope_snapshot(public).unwrap();
        let private = table.fork_world_execution_scope(public, &admitted).unwrap();
        let mut origin = table
            .prepare_source_owner_origin_in(private, owner.clone())
            .unwrap();
        let changes = table
            .prepare_declaration_binding_changes_with_custody_in(private, &mut origin, &[], &[])
            .unwrap();
        table
            .reserve_declaration(Some(origin), changes)
            .unwrap()
            .commit();
        let completed = table.scope_snapshot(private).unwrap();
        let frozen = table
            .freeze_world_bindings(&admitted, &completed, &[])
            .unwrap();
        Self { owner, frozen }
    }

    fn publish(self, table: &mut BindingTable) -> HomeCodeOwner {
        let private = self.frozen.completed.scope();
        let publication = table
            .prepare_world_publication(
                &self.frozen,
                WorldDeclarationChanges::Joined {
                    owners: std::slice::from_ref(&self.owner),
                    replaced: &[],
                },
            )
            .unwrap();
        table.reserve_promotion(publication).unwrap().commit();
        assert!(table
            .retire_scope(private)
            .unwrap()
            .source_instances
            .is_empty());
        self.owner
    }
}

#[test]
fn world_declarations_keep_a_linear_history_of_unchanged_origins() {
    let mut table = BindingTable::new();
    let public = table.mint_isolated();
    let mut owners = Vec::new();
    for certificate in 1..=14 {
        let next = PendingWorldDeclaration::prepare(&mut table, public, certificate);
        let owner = next.publish(&mut table);
        let view = &table.source_selection[&public];
        let count = SourceDomainRecord::distinct_records([&view.root]).count();
        assert!(
            count <= owners.len() + 2,
            "declaration {certificate} left {count} domains"
        );
        let selected = table.native_domain_selection_in(public).unwrap();
        let current = selected.current();
        let published = selected.domain_for_owner(current, &owner).unwrap();
        assert_ne!(published, current);
        for prior in &owners {
            let direct = selected.domain_for_owner(current, prior).unwrap();
            assert_ne!(direct, current);
            assert_ne!(selected.domain_for_owner(published, prior).unwrap(), direct);
            // Prior declarations do not learn about subsequently added owners.
            assert_eq!(selected.domain_for_owner(direct, &owner).unwrap(), direct);
        }
        owners.push(owner);
    }
}

#[test]
fn world_rebase_distinguishes_a_late_native_choice_from_a_frozen_origin() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::empty();
    let mut leases = scenario.install_sources(2, &image, &binder);
    let late = leases.pop().unwrap();
    let independent = leases.pop().unwrap();
    let (first, second) = (late.instance(), independent.instance());
    assert_ne!(first, second);

    let table = &mut scenario.table;
    let public = scenario.parent;
    let a = PendingWorldDeclaration::prepare(table, public, 1).publish(table);
    let sibling = table.fork_scope(public).unwrap();
    let captured = table.scope_snapshot(sibling).unwrap();
    let pending = PendingWorldDeclaration::prepare(table, public, 2);
    let before = table.native_domain_selection_in(public).unwrap();
    let old_a = before.domain_for_owner(before.current(), &a).unwrap();
    table
        .register_source_instance_in_domain(public, old_a, late)
        .unwrap();

    let b = pending.publish(table);
    let joined = table.native_domain_selection_in(public).unwrap();
    let direct_a = joined.domain_for_owner(joined.current(), &a).unwrap();
    let published_b = joined.domain_for_owner(joined.current(), &b).unwrap();
    let frozen_a = joined.domain_for_owner(published_b, &a).unwrap();
    assert_ne!(direct_a, frozen_a);
    assert_eq!(joined.selected().len(), 1);
    assert_eq!(
        joined
            .roots_in(direct_a)
            .unwrap()
            .next()
            .unwrap()
            .instance(),
        first
    );
    assert_eq!(joined.roots_in(frozen_a).unwrap().count(), 0);

    table
        .register_source_instance_in_domain(public, frozen_a, independent)
        .unwrap();
    let installed = table.native_domain_selection_in(public).unwrap();
    assert_eq!(installed.selected().len(), 2);
    for (domain, instance) in [(direct_a, first), (frozen_a, second)] {
        let choices: Vec<_> = installed
            .roots_in(domain)
            .unwrap()
            .map(NativeInstanceLease::instance)
            .collect();
        assert_eq!(choices, [instance]);
    }
    assert_eq!(table.scope_snapshot(sibling).unwrap(), captured);
    let drained = table.retire_scope(public).unwrap();
    scenario.release_sources(drained.source_instances);
    assert_eq!(scenario.machine.handle_count(), 0);
    assert_eq!(scenario.table.scope_snapshot(sibling).unwrap(), captured);
    let fork = scenario.table.native_domain_selection_in(sibling).unwrap();
    assert_ne!(
        fork.domain_for_owner(fork.current(), &a).unwrap(),
        fork.current()
    );
    assert_eq!(
        fork.domain_for_owner(fork.current(), &b).unwrap(),
        fork.current()
    );
    assert_eq!(fork.selected().len(), 0);
    scenario.table.retire_scope(sibling).unwrap();
}

#[test]
fn borrowed_selection_validation_avoids_owned_lease_allocations() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::empty();
    let public = scenario.parent;
    let leases = scenario.install_sources(16, &image, &binder);
    let table = &mut scenario.table;
    let authors: Vec<_> = (1..=16)
        .map(|n| PendingWorldDeclaration::prepare(table, public, n).publish(table))
        .collect();
    let base = table.native_domain_selection_in(public).unwrap();
    for (author, lease) in authors.iter().zip(leases) {
        let domain = base.domain_for_owner(base.current(), author).unwrap();
        table
            .register_source_instance_in_domain(public, domain, lease)
            .unwrap();
    }
    let view = &table.source_selection[&public];
    let selected = table.native_domain_selection_in(public).unwrap();
    assert_eq!(selected.selected().len(), authors.len());
    let checked = table.check_source_domains(public, view).unwrap();
    assert_eq!(checked.leases.len(), authors.len());

    // Compare the uncached verification used before capture with building
    // the complete owned demand index over the same graph.
    let borrowed = measure(|| {
        for _ in 0..32 {
            black_box(table.check_source_domains(public, view).unwrap());
        }
    });
    let owned = measure(|| {
        for _ in 0..32 {
            black_box(table.native_domain_selection_in(public).unwrap());
        }
    });
    assert!(borrowed.1.allocations < owned.1.allocations);
    assert!(borrowed.1.requested_bytes() < owned.1.requested_bytes());
    eprintln!(
        "source_selection_validation_cost={}",
        serde_json::json!({
            "selected_rows": authors.len(), "repetitions": 32,
            "measurement_scope": "current-thread graph validation versus owned demand index, excluding fixture construction and JIT",
            "owned": {"elapsed_ns": owned.0, "allocations": owned.1},
            "borrowed": {"elapsed_ns": borrowed.0, "allocations": borrowed.1},
        })
    );
    let drained = table.retire_scope(public).unwrap();
    scenario.release_sources(drained.source_instances);
    assert_eq!(scenario.machine.handle_count(), 0);
}

#[test]
fn shared_world_with_many_publications_keeps_one_physical_descriptor() {
    let (image, binder) = source_image();
    let mut scenario = Scenario::empty();
    let lease = scenario.install_sources(1, &image, &binder).pop().unwrap();
    scenario
        .table
        .register_source_instance_in(scenario.parent, lease)
        .unwrap();
    let public = scenario.parent;
    let table = &mut scenario.table;
    let original = table.native_domain_selection_in(public).unwrap();
    let first = original.selected().next().unwrap();
    let mut owners = Vec::new();
    for n in 1..=32 {
        let publication = PendingWorldDeclaration::prepare(table, public, n);
        owners.push(publication.publish(table));
    }
    let before = table.scope_snapshot(public).unwrap();
    let fork = table.fork_scope(public).unwrap();
    let other = table.scope_snapshot(fork).unwrap();
    assert!(Arc::ptr_eq(&before.selection.root, &other.selection.root));
    let mut domains = HashSet::new();
    for scope in [public, fork] {
        let selected = table.native_domain_selection_in(scope).unwrap();
        assert_eq!(selected.selected().len(), 1);
        let mut caller = selected.current();
        for owner in owners.iter().rev() {
            let next = selected.domain_for_owner(caller, owner).unwrap();
            assert_eq!(selected.domain_for_owner(next, owner).unwrap(), next);
            assert_ne!(caller, next);
            assert!(domains.insert(next));
            let anchor = selected.anchor(next, first.binding_key()).unwrap().unwrap();
            assert_eq!(anchor.handle(), first.handle());
            caller = next;
        }
    }
    // First demand can assign addresses, but cannot change captured meaning.
    assert_eq!(table.scope_snapshot(public).unwrap(), before);
    assert_eq!(table.scope_snapshot(fork).unwrap(), other);
    let key = SourceLeaseKey::of(first);
    assert!(table
        .retire_source_instances_in(public, &[key])
        .unwrap()
        .is_empty());
    assert_eq!(
        table
            .native_domain_selection_in(public)
            .unwrap()
            .selected()
            .len(),
        0
    );
    assert_eq!(table.scope_snapshot(fork).unwrap(), other);
    assert_eq!(
        table
            .native_domain_selection_in(fork)
            .unwrap()
            .selected()
            .len(),
        1
    );
    assert!(table
        .retire_scope(public)
        .unwrap()
        .source_instances
        .is_empty());
    let released = table.retire_scope(fork).unwrap().source_instances;
    assert_eq!(released.len(), 1);
    scenario.release_sources(released);
    assert_eq!(scenario.machine.handle_count(), 0);
}
