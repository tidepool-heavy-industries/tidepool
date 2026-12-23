use super::*;
use crate::prepared_program::{
    BatchImport, BatchProgram, DemandError, DemandedImage, ExecutionError, ImageRegistry,
    PreparedCallOptions, PreparedInput, PreparedMachine, PreparedMachineOptions, PreparedResult,
};
use crate::suspension::RealmId;
use tidepool_repr::execution_schema::{
    testing, Atom, CheckedLayout, ConstructorDecl, ConstructorId, ExprFrame, FieldLayout,
    GlobalDecl, Group, HeapBinding, HeapRhs, HomeCertificate, HomeCodeOwner, ResultContract,
    Signature, SignatureId, TopBinding, ValueId, ValueRef, WireProgram,
};
use tidepool_repr::native_code::NativeCodeImport;

const DIGEST: [u8; 32] = [7; 32];
const BYTES: &[u8] = b"True\0tail";

fn identity() -> SymbolIdentity {
    let mut id = testing::identity("Package", "literal");
    id.unit = "package".into();
    id
}

fn compile_target(bytes: &[u8]) -> Arc<CompiledProgram> {
    let mut wire = testing::wire_program();
    wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Address]);
    wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(1)))]);
    wire.bindings.push(Group::NonRecursive(TopBinding {
        identity: identity(),
        binding: HeapBinding {
            id: ValueId(1),
            rhs: HeapRhs::Bytes(bytes.to_vec()),
        },
    }));
    Arc::new(
        CompiledProgram::compile_prepared_definitions(&testing::prepare(wire).unwrap()).unwrap(),
    )
}

fn tokens(target: &CompiledProgram) -> BTreeMap<SymbolIdentity, PackageLiteral> {
    target.package_literals(|unit, module| {
        (unit == "package" && module == "Package").then_some(DIGEST)
    })
}

fn group(captured: bool, digest: [u8; 32], evaluated: bool) -> CertifiedGroup {
    certify(
        group_wire(captured, evaluated),
        ImportOwner::Package {
            unit: "package".into(),
            module: "Package".into(),
            binder: identity(),
            interface_digest: digest,
        },
    )
}

fn group_wire(captured: bool, evaluated: bool) -> WireProgram {
    let mut wire = testing::wire_program();
    wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Address]);
    wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
    if let Group::NonRecursive(top) = &mut wire.bindings[0] {
        if let HeapRhs::Function { captures, .. } = &mut top.binding.rhs {
            if captured {
                captures.push(ValueRef::Global(GlobalId(0)));
            }
        }
    }
    wire.globals.push(GlobalDecl {
        identity: identity(),
        rep: RuntimeRep::Address,
        entry_signature: None,
        required_evaluated: evaluated,
        required_generation: None,
    });
    wire
}

fn certify(wire: WireProgram, owner: ImportOwner) -> CertifiedGroup {
    CertifiedGroup::admit(
        HomeCodeOwner {
            unit: "fixture".into(),
            module: "Fixture".into(),
            certificate: HomeCertificate([1; 32]),
        },
        testing::projected_group(wire, 183).unwrap(),
        vec![owner],
    )
    .unwrap()
}

#[test]
fn package_literal_source_addresses_and_generic_global_captures_stay_refused() {
    let target = compile_target(BYTES);
    let registry = ImageRegistry::new();
    let source = certify(
        group_wire(false, true),
        ImportOwner::Source {
            certificate: HomeCertificate([4; 32]),
            binder: identity(),
        },
    );
    assert!(matches!(
        DemandedImage::compile_with_package_literals(source, &registry, &tokens(&target)),
        Err(DemandError::Compile(CompileError::Unsupported(_)))
    ));
    let mut wire = group_wire(true, false);
    wire.globals[0].rep = RuntimeRep::LiftedRef;
    wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
    let source = certify(
        wire,
        ImportOwner::Source {
            certificate: HomeCertificate([4; 32]),
            binder: identity(),
        },
    );
    assert!(matches!(
        DemandedImage::compile_with_package_literals(source, &registry, &tokens(&target)),
        Err(DemandError::Compile(CompileError::Unsupported(_)))
    ));
}

fn literal_holder_wire() -> WireProgram {
    let mut wire = group_wire(false, true);
    wire.expressions.nodes.clear();
    wire.constructors.push(ConstructorDecl {
        identity: tidepool_repr::execution_schema::testing::constructor_identity(
            testing::identity("PackageLiteral", "Holder"),
            testing::identity("PackageLiteral", "Holder"),
        ),
        host_id: tidepool_repr::DataConId(90_103),
        result_rep: RuntimeRep::LiftedRef,
        field_reps: vec![RuntimeRep::Address],
        strict_fields: vec![false],
        layout: CheckedLayout {
            fields: vec![FieldLayout {
                rep: RuntimeRep::Address,
                offset: 0,
            }],
            alignment: 8,
            payload_size: 8,
            root_mask: vec![false],
        },
        tag: 1,
        family_size: 1,
    });
    wire
}

#[test]
fn package_literal_captured_by_a_heap_thunk_is_pinned_across_collection() {
    use tidepool_heap::execution_descriptor::ObjectKind;
    use tidepool_repr::execution_schema::UpdatePolicy;
    let mut wire = literal_holder_wire();
    wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
    wire.expressions.nodes.push(ExprFrame::Construct {
        constructor: ConstructorId(0),
        fields: vec![Atom::Ref(ValueRef::Global(GlobalId(0)))],
    });
    let Group::NonRecursive(top) = &mut wire.bindings[0] else {
        unreachable!()
    };
    top.binding.rhs = HeapRhs::Thunk {
        signature: SignatureId(0),
        update: UpdatePolicy::Memoize,
        captures: vec![ValueRef::Global(GlobalId(0))],
        body: 0,
    };
    let source = certify(
        wire,
        ImportOwner::Package {
            unit: "package".into(),
            module: "Package".into(),
            binder: identity(),
            interface_digest: DIGEST,
        },
    );
    let target = compile_target(BYTES);
    let demanded = DemandedImage::compile_with_package_literals(
        source,
        &ImageRegistry::new(),
        &tokens(&target),
    )
    .unwrap();
    let image = demanded.image();
    let descriptor = image
        .descriptors
        .iter()
        .find(|d| d.kind() == ObjectKind::Thunk)
        .unwrap();
    assert!(descriptor.trace_offsets().is_empty());
    let pinned = image.bytes.get(BYTES).unwrap().as_ptr() as usize;
    let mut machine = machine();
    let ids = install(&mut machine, image, &target).unwrap();
    let handle = machine.retain_top(ids[0], ValueId(0)).unwrap();
    assert!(!machine.import_slot_is_registered_root(ids[0], &identity()));
    for _ in 0..2 {
        let pointer = machine.handle_current_pointer(handle).unwrap() & !7;
        // SAFETY: the retained unentered thunk has one untraced Address capture.
        let actual = unsafe { *((pointer + descriptor.payload_base() as usize) as *const usize) };
        assert_eq!(actual, pinned);
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
    }
    assert!(machine.release(handle));
}

#[test]
fn package_literal_static_constructor_field_is_not_traced() {
    let mut wire = literal_holder_wire();
    let Group::NonRecursive(top) = &mut wire.bindings[0] else {
        unreachable!()
    };
    top.binding.rhs = HeapRhs::Constructor {
        constructor: ConstructorId(0),
        fields: vec![Atom::Ref(ValueRef::Global(GlobalId(0)))],
    };
    let source = certify(
        wire,
        ImportOwner::Package {
            unit: "package".into(),
            module: "Package".into(),
            binder: identity(),
            interface_digest: DIGEST,
        },
    );
    let target = compile_target(BYTES);
    let demanded = DemandedImage::compile_with_package_literals(
        source,
        &ImageRegistry::new(),
        &tokens(&target),
    )
    .unwrap();
    assert!(demanded.image().heap_tops.objects.is_empty());
    let descriptor = &demanded.image().interned_constructors[0].1;
    assert_eq!(descriptor.payload().fields()[0].rep(), RuntimeRep::Address);
    let mut machine = machine();
    let ids = install(&mut machine, demanded.image(), &target).unwrap();
    let handle = machine.retain_top(ids[0], ValueId(0)).unwrap();
    let pointer = machine.handle_current_pointer(handle).unwrap() & !7;
    // SAFETY: this retained static constructor has the admitted one-word
    // Address payload. Its descriptor marks the word untraced.
    let literal = unsafe { *((pointer + descriptor.payload_base() as usize) as *const u64) };
    assert_bytes(literal);
    assert!(!machine.import_slot_is_registered_root(ids[0], &identity()));
    machine.collect_major(machine.quiesce().unwrap()).unwrap();
    assert_bytes(literal);
    assert!(machine.release(handle));
    machine.collect_major(machine.quiesce().unwrap()).unwrap();
    assert_eq!(machine.residency().programs, 0);
}

fn machine() -> PreparedMachine<'static> {
    PreparedMachine::empty(PreparedMachineOptions {
        nursery_bytes: 4096,
    })
    .unwrap()
}

fn install(
    machine: &mut PreparedMachine<'_>,
    image: &Arc<CompiledProgram>,
    target: &Arc<CompiledProgram>,
) -> Result<Vec<crate::prepared_program::ProgramId>, ExecutionError> {
    machine.install_shared_batch(vec![
        BatchProgram::Standalone {
            image: Arc::clone(image),
            imports: vec![BatchImport::Source {
                group: 1,
                binding: ValueId(1),
            }],
        },
        BatchProgram::Standalone {
            image: Arc::clone(target),
            imports: vec![],
        },
    ])
}

fn call() -> PreparedCallOptions {
    PreparedCallOptions {
        observation_budget: 0,
        collect_before_observation: true,
    }
}

fn address(machine: &mut PreparedMachine<'_>, id: crate::prepared_program::ProgramId) -> u64 {
    let result = machine
        .run_entry_retained(id, ValueId(0), &[], call(), RealmId::ROOT)
        .unwrap();
    let [PreparedResult::Scalar(address)] = result.values.as_slice() else {
        panic!("literal reader returns one scalar address");
    };
    *address
}

fn assert_bytes(address: u64) {
    // SAFETY: the tested image/machine literal pool owns this exact admitted
    // allocation, including the implicit trailing NUL, throughout the read.
    let actual = unsafe { std::slice::from_raw_parts(address as *const u8, BYTES.len() + 1) };
    assert_eq!(&actual[..BYTES.len()], BYTES);
    assert_eq!(actual[BYTES.len()], 0);
}

#[test]
fn package_literal_dynamic_and_static_capture_are_untraced_and_owned() {
    let target = compile_target(BYTES);
    let supplied = tokens(&target);
    let registry = ImageRegistry::new();
    for captured in [false, true] {
        let source = group(captured, DIGEST, true);
        let original = source.clone();
        let demanded =
            DemandedImage::compile_with_package_literals(source, &registry, &supplied).unwrap();
        assert_eq!(
            demanded.group(),
            &original,
            "certified body and GlobalIds stay unchanged"
        );
        assert!(
            demanded.image().heap_tops.objects.is_empty(),
            "immutable literal captures use static storage"
        );
        let mut machine = machine();
        let ids = install(&mut machine, demanded.image(), &target).unwrap();
        machine.pin(ids[0]).unwrap();
        assert_eq!(
            machine.import_slot_is_registered_root(ids[0], &identity()),
            false
        );
        let before = address(&mut machine, ids[0]);
        assert_bytes(before);
        let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(
            retired.programs.contains(&ids[1]),
            "byte producer is not a managed root"
        );
        assert_eq!(address(&mut machine, ids[0]), before);
        assert!(machine.unpin(ids[0]));
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
        assert_bytes(before);
    }
}

#[test]
fn package_literal_contract_and_full_content_cache_key_are_exact() {
    let target = compile_target(BYTES);
    let supplied = tokens(&target);
    let registry = ImageRegistry::new();
    assert!(matches!(
        DemandedImage::compile(group(false, DIGEST, true), &registry),
        Err(DemandError::Compile(CompileError::Unsupported(_)))
    ));
    assert!(target.package_literals(|_, _| Some([0; 32])).is_empty());
    for (digest, evaluated) in [([8; 32], true), (DIGEST, false)] {
        assert!(matches!(
            DemandedImage::compile_with_package_literals(
                group(false, digest, evaluated),
                &registry,
                &supplied
            ),
            Err(DemandError::Compile(CompileError::PackageLiteralContract(
                _
            )))
        ));
    }
    let first = DemandedImage::compile_with_package_literals(
        group(false, DIGEST, true),
        &registry,
        &supplied,
    )
    .unwrap();
    let equal = compile_target(BYTES);
    let equal = DemandedImage::compile_with_package_literals(
        group(false, DIGEST, true),
        &registry,
        &tokens(&equal),
    )
    .unwrap();
    assert!(Arc::ptr_eq(first.image(), equal.image()));
    let different = compile_target(b"False");
    let different = DemandedImage::compile_with_package_literals(
        group(false, DIGEST, true),
        &registry,
        &tokens(&different),
    )
    .unwrap();
    assert!(
        !Arc::ptr_eq(first.image(), different.image()),
        "actual byte changes cannot reuse the image"
    );
}

#[test]
fn package_literal_batch_rejects_different_source_before_mutation() {
    let target = compile_target(BYTES);
    let registry = ImageRegistry::new();
    let demanded = DemandedImage::compile_with_package_literals(
        group(true, DIGEST, true),
        &registry,
        &tokens(&target),
    )
    .unwrap();
    let wrong = compile_target(b"False");
    let mut machine = machine();
    let before = machine.residency();
    assert!(matches!(
        install(&mut machine, demanded.image(), &wrong),
        Err(ExecutionError::BatchSourceContract(_))
    ));
    assert_eq!(machine.residency(), before);
    let ids = install(&mut machine, demanded.image(), &target).unwrap();
    machine.pin(ids[0]).unwrap();
    assert_bytes(address(&mut machine, ids[0]));
}

#[test]
fn package_literal_batch_rejects_managed_source_and_existing_handle() {
    let target = compile_target(BYTES);
    let registry = ImageRegistry::new();
    let demanded = DemandedImage::compile_with_package_literals(
        group(false, DIGEST, true),
        &registry,
        &tokens(&target),
    )
    .unwrap();
    let mut wire = testing::wire_program();
    wire.expressions
        .nodes
        .push(wire.expressions.nodes[0].clone());
    wire.bindings.push(Group::NonRecursive(TopBinding {
        identity: identity(),
        binding: HeapBinding {
            id: ValueId(1),
            rhs: HeapRhs::Function {
                signature: SignatureId(0),
                parameters: vec![],
                captures: vec![],
                body: 1,
            },
        },
    }));
    let managed = Arc::new(
        CompiledProgram::compile_prepared_definitions(&testing::prepare(wire).unwrap()).unwrap(),
    );
    let mut machine = machine();
    let before = machine.residency();
    assert!(install(&mut machine, demanded.image(), &managed).is_err());
    assert_eq!(machine.residency(), before);
    let ids = machine
        .install_shared_batch(vec![BatchProgram::Standalone {
            image: managed,
            imports: vec![],
        }])
        .unwrap();
    let handle = machine.retain_top(ids[0], ValueId(1)).unwrap();
    let before = machine.residency();
    assert!(matches!(
        machine.install_shared_batch(vec![BatchProgram::Standalone {
            image: Arc::clone(demanded.image()),
            imports: vec![BatchImport::Retained {
                handle,
                entry_signature: None
            }],
        }]),
        Err(ExecutionError::BatchSourceContract(_))
    ));
    assert_eq!(machine.residency(), before);
    assert!(machine.release(handle));
    machine.collect_major(machine.quiesce().unwrap()).unwrap();
    assert_eq!(machine.residency().programs, 0);
}

fn closure_caller(results: Vec<RuntimeRep>) -> Arc<CompiledProgram> {
    let mut wire = testing::wire_program();
    wire.signatures[0] = Signature {
        arguments: vec![RuntimeRep::LiftedRef],
        results: ResultContract::Returns(results.clone()),
    };
    wire.signatures.push(Signature {
        arguments: vec![],
        results: ResultContract::Returns(results),
    });
    wire.expressions.nodes[0] = ExprFrame::Call {
        callee: Atom::Ref(ValueRef::Local(ValueId(1))),
        signature: SignatureId(1),
        arguments: vec![],
    };
    if let Group::NonRecursive(top) = &mut wire.bindings[0] {
        if let HeapRhs::Function { parameters, .. } = &mut top.binding.rhs {
            *parameters = vec![ValueId(1)];
        }
    }
    Arc::new(
        CompiledProgram::compile_prepared_definitions(&testing::prepare(wire).unwrap()).unwrap(),
    )
}

#[test]
fn package_literal_specialization_does_not_admit_address_pointer_equality() {
    use tidepool_repr::execution_schema::{OperationDecl, OperationId, OperationIdentity};
    let mut wire = group_wire(false, true);
    wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Int(64)]);
    wire.signatures.push(Signature {
        arguments: vec![RuntimeRep::Address, RuntimeRep::Address],
        results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
    });
    wire.operations.push(OperationDecl {
        identity: OperationIdentity::PrimOp("eqAddr#".into()),
        signature: SignatureId(1),
    });
    wire.expressions.nodes[0] = ExprFrame::Operation {
        operation: OperationId(0),
        arguments: vec![Atom::Ref(ValueRef::Global(GlobalId(0))); 2],
    };
    let source = certify(
        wire,
        ImportOwner::Package {
            unit: "package".into(),
            module: "Package".into(),
            binder: identity(),
            interface_digest: DIGEST,
        },
    );
    let target = compile_target(BYTES);
    assert!(matches!(
        DemandedImage::compile_with_package_literals(
            source,
            &ImageRegistry::new(),
            &tokens(&target)
        ),
        Err(DemandError::Compile(CompileError::Unsupported(
            crate::prepared_program::Unsupported::Operation { .. }
        )))
    ));
}

#[test]
fn package_literal_parcel_keeps_image_bytes_after_sender_drop() {
    let target = compile_target(BYTES);
    let registry = ImageRegistry::new();
    let supplied = tokens(&target);
    let demanded = DemandedImage::compile_with_package_literals(
        group(true, DIGEST, true),
        &registry,
        &supplied,
    )
    .unwrap();
    let mut sender = machine();
    let ids = install(&mut sender, demanded.image(), &target).unwrap();
    let entry = sender.retain_top(ids[0], ValueId(0)).unwrap();
    let parcel = sender.export_parcel(entry).unwrap();
    assert_eq!(parcel.images().len(), 1);
    assert!(
        parcel.images()[0].imports.is_empty(),
        "internal literal slots issue no parcel handles"
    );
    drop(sender);
    drop(demanded);
    drop(supplied);
    drop(target);
    let mut receiver = machine();
    let ids = receiver
        .install_shared_batch(vec![BatchProgram::Standalone {
            image: closure_caller(vec![RuntimeRep::Address]),
            imports: vec![],
        }])
        .unwrap();
    receiver.pin(ids[0]).unwrap();
    let crate::prepared_program::ImportedParcel { value: arrived, .. } =
        receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
    let result = receiver
        .run_entry_retained(
            ids[0],
            ValueId(0),
            &[PreparedInput::Managed(arrived)],
            call(),
            RealmId::ROOT,
        )
        .unwrap();
    let [PreparedResult::Scalar(address)] = result.values.as_slice() else {
        panic!("imported closure returns its byte address");
    };
    assert_bytes(*address);
    assert!(receiver.release(arrived));
    assert!(receiver.unpin(ids[0]));
    receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
    assert_eq!(receiver.residency().programs, 0);
    assert_bytes(*address);
}

#[test]
fn mixed_imports_share_bytes_but_only_trace_and_transfer_the_managed_slot() {
    let registry = ImageRegistry::new();
    let package = compile_target(BYTES);
    let source = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let managed = compile_target(b"managed");
    let entry = testing::identity("Fixture", "entry");
    let binder = source_literal_identity();
    let mut wire = group_wire(false, true);
    let Group::NonRecursive(top) = &mut wire.bindings[0] else {
        unreachable!()
    };
    top.identity = testing::identity("Consumer", "mixed");
    wire.globals.push(GlobalDecl {
        identity: entry.clone(),
        rep: RuntimeRep::LiftedRef,
        entry_signature: None,
        required_evaluated: true,
        required_generation: None,
    });
    wire.globals.push(GlobalDecl {
        identity: binder.clone(),
        ..wire.globals[0].clone()
    });
    let results = vec![
        RuntimeRep::Address,
        RuntimeRep::LiftedRef,
        RuntimeRep::Address,
    ];
    wire.signatures[0].results = ResultContract::Returns(results.clone());
    wire.expressions.nodes[0] = ExprFrame::Return(
        (0..3)
            .map(|id| Atom::Ref(ValueRef::Global(GlobalId(id))))
            .collect(),
    );
    let target = CompiledProgram::prepare_target_code(
        &testing::prepare(wire).unwrap(),
        &[
            ImportOwner::Package {
                unit: "package".into(),
                module: "Package".into(),
                binder: identity(),
                interface_digest: DIGEST,
            },
            ImportOwner::Source {
                certificate: literal_owner().certificate,
                binder: entry.clone(),
            },
            ImportOwner::Source {
                certificate: literal_owner().certificate,
                binder: binder.clone(),
            },
        ],
        &tokens(&package),
        &source.source_literals(),
        &registry,
    )
    .unwrap();
    assert_eq!(target.authenticated_source_literal(GlobalId(0)), None);
    assert_eq!(
        target
            .authenticated_source_literal(GlobalId(2))
            .unwrap()
            .binder,
        binder
    );
    let mut batch = vec![BatchProgram::Standalone {
        image: target.clone(),
        imports: vec![
            BatchImport::Source {
                group: 1,
                binding: ValueId(1),
            },
            BatchImport::Source {
                group: 2,
                binding: ValueId(0),
            },
            BatchImport::Source {
                group: 3,
                binding: ValueId(0),
            },
        ],
    }];
    for image in [package, managed, source.image().clone()] {
        batch.push(BatchProgram::Standalone {
            image,
            imports: vec![],
        });
    }
    BatchProgram::validate_closed(&batch).unwrap();
    let mut sender = machine();
    let receipt = sender
        .install_shared_batch_with_leases(batch, vec![])
        .unwrap();
    let components = receipt.dependencies.components();
    let caller = components
        .iter()
        .find(|part| part.members() == [0])
        .unwrap();
    let [edge] = caller.dependencies() else {
        panic!("only the managed import creates a dependency")
    };
    assert_eq!(components[*edge].members(), [2]);
    let id = receipt.programs[0];
    assert!(!sender.import_slot_is_registered_root(id, &identity()));
    assert!(sender.import_slot_is_registered_root(id, &entry));
    assert!(!sender.import_slot_is_registered_root(id, &binder));
    let closure = sender.retain_top(id, ValueId(0)).unwrap();
    let retired = sender.collect_major(sender.quiesce().unwrap()).unwrap();
    assert!(retired.programs.contains(&receipt.programs[1]));
    assert!(retired.programs.contains(&receipt.programs[3]));
    assert!(!retired.programs.contains(&receipt.programs[2]));
    let parcel = sender.export_parcel(closure).unwrap();
    let manifest = parcel
        .images()
        .iter()
        .find(|image| Arc::ptr_eq(&image.image, &target))
        .unwrap();
    assert_eq!(manifest.imports.len(), 1);
    drop((sender, target, source));
    let mut receiver = machine();
    let caller = receiver
        .install_shared(closure_caller(results), Default::default())
        .unwrap();
    receiver.pin(caller).unwrap();
    let arrived = receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
    let result = receiver
        .run_entry_retained(
            caller,
            ValueId(0),
            &[PreparedInput::Managed(arrived.value)],
            call(),
            RealmId::ROOT,
        )
        .unwrap();
    let [PreparedResult::Scalar(left), PreparedResult::Managed(handle), PreparedResult::Scalar(right)] =
        result.values.as_slice()
    else {
        panic!("both addresses and the intervening managed import must survive")
    };
    assert_eq!(left, right);
    assert_bytes(*left);
    assert!(receiver.release(*handle));
    assert!(receiver.release(arrived.value));
    assert!(receiver.unpin(caller));
}

fn literal_owner() -> HomeCodeOwner {
    HomeCodeOwner {
        unit: "main".into(),
        module: "Tidepool.Duration".into(),
        certificate: HomeCertificate([4; 32]),
    }
}

fn source_literal_identity() -> SymbolIdentity {
    let mut identity = testing::identity("Tidepool.Duration", "milliseconds11");
    identity.unit = "main".into();
    identity
}

fn source_literal_producer(
    owner: HomeCodeOwner,
    ordinal: u32,
    bytes: &[u8],
    registry: &ImageRegistry,
) -> DemandedImage {
    let mut wire = testing::wire_program();
    wire.expressions.nodes.clear();
    wire.bindings = vec![Group::NonRecursive(TopBinding {
        identity: source_literal_identity(),
        binding: HeapBinding {
            id: ValueId(0),
            rhs: HeapRhs::Bytes(bytes.to_vec()),
        },
    })];
    let group = CertifiedGroup::admit(
        owner,
        testing::projected_group(wire, ordinal).unwrap(),
        vec![],
    )
    .unwrap();
    DemandedImage::compile(group, registry).unwrap()
}

fn source_literal_consumer(captured: bool, certificate: HomeCertificate) -> CertifiedGroup {
    let mut wire = group_wire(captured, true);
    wire.globals[0].identity = source_literal_identity();
    certify(
        wire,
        ImportOwner::Source {
            certificate,
            binder: source_literal_identity(),
        },
    )
}

fn install_source_literal(
    machine: &mut PreparedMachine<'_>,
    consumer: &DemandedImage,
    producer: &DemandedImage,
) -> Result<Vec<crate::prepared_program::ProgramId>, ExecutionError> {
    machine.install_shared_batch(vec![
        BatchProgram::Standalone {
            image: Arc::clone(consumer.image()),
            imports: vec![BatchImport::Source {
                group: 1,
                binding: ValueId(0),
            }],
        },
        BatchProgram::Standalone {
            image: Arc::clone(producer.image()),
            imports: vec![],
        },
    ])
}

#[test]
fn literal_source_host_entry_modes_never_share_a_native_key() {
    let registry = ImageRegistry::new();
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let source_producer = DemandedImage::compile_source_with_literals(
        producer.group().clone(),
        &registry,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .unwrap();
    assert!(source_producer.image().entries.is_empty());
    assert!(!Arc::ptr_eq(source_producer.image(), producer.image()));
    let literals = source_producer.source_literals();
    assert_eq!(literals, producer.source_literals());
    let group = source_literal_consumer(false, literal_owner().certificate);
    let source = DemandedImage::compile_source_with_literals(
        group.clone(),
        &registry,
        &BTreeMap::new(),
        &literals,
    )
    .unwrap();
    assert!(source.image().entries.is_empty());
    assert!(matches!(
        DemandedImage::lookup_with_literals(group.clone(), &registry, &BTreeMap::new(), &literals),
        Err(DemandError::MissingPreparedNativeImage)
    ));
    let all =
        DemandedImage::compile_with_literals(group.clone(), &registry, &BTreeMap::new(), &literals)
            .unwrap();
    assert!(!Arc::ptr_eq(source.image(), all.image()));
    assert_eq!(all.image().entries.len(), 1);
    let ready =
        DemandedImage::lookup_source_with_literals(group, &registry, &BTreeMap::new(), &literals)
            .unwrap();
    assert!(Arc::ptr_eq(source.image(), ready.image()));
    // Both images embed the same authenticated byte storage despite distinct entry products.
    assert_eq!(
        source.image().authenticated_source_literal(GlobalId(0)),
        all.image().authenticated_source_literal(GlobalId(0))
    );
    let mut machine = machine();
    let ids = install_source_literal(&mut machine, &ready, &source_producer).unwrap();
    assert!(matches!(
        machine.run_entry_retained(ids[0], ValueId(0), &[], call(), RealmId::ROOT),
        Err(ExecutionError::MissingEntry(ValueId(0)))
    ));
    assert_eq!(machine.handle_count(), 0);
    let ids = install_source_literal(&mut machine, &all, &source_producer).unwrap();
    assert_bytes(address(&mut machine, ids[0]));
}

#[test]
fn source_literal_original_group_executes_without_a_managed_address_handle() {
    let registry = ImageRegistry::new();
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let supplied = producer.source_literals();
    let key = SourceBinder {
        certificate: literal_owner().certificate,
        binder: source_literal_identity(),
    };
    assert_eq!(supplied.len(), 1);
    for captured in [false, true] {
        let consumer = DemandedImage::compile_with_literals(
            source_literal_consumer(captured, key.certificate),
            &registry,
            &BTreeMap::new(),
            &supplied,
        )
        .unwrap();
        assert_eq!(
            consumer.image().authenticated_source_literal(GlobalId(0)),
            Some(&key)
        );
        let before = CompiledProgram::successful_image_compilations();
        let looked_up = DemandedImage::lookup_with_literals(
            consumer.group().clone(),
            &registry,
            &BTreeMap::new(),
            &supplied,
        )
        .unwrap();
        assert!(Arc::ptr_eq(consumer.image(), looked_up.image()));
        assert_eq!(CompiledProgram::successful_image_compilations(), before);
        let consumer = looked_up;
        let mut machine = machine();
        let ids = install_source_literal(&mut machine, &consumer, &producer).unwrap();
        machine.pin(ids[0]).unwrap();
        assert_bytes(address(&mut machine, ids[0]));
        assert!(!machine.import_slot_is_registered_root(ids[0], &key.binder));
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_bytes(address(&mut machine, ids[0]));
        assert!(machine.unpin(ids[0]));
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }
}

#[test]
fn source_literal_missing_or_wrong_certificate_stays_refused() {
    let registry = ImageRegistry::new();
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let registry_counts = (registry.hits(), registry.misses());
    for supplied in [BTreeMap::new(), producer.source_literals()] {
        let certificate = if supplied.is_empty() {
            HomeCertificate([4; 32])
        } else {
            HomeCertificate([9; 32])
        };
        let group = source_literal_consumer(false, certificate);
        let owner = (group.owner().clone(), group.original_ordinal());
        let declaration = group.definitions().globals()[0].clone();
        let error = match DemandedImage::compile_with_literals(
            group,
            &registry,
            &BTreeMap::new(),
            &supplied,
        ) {
            Ok(_) => panic!("absent or wrong-certificate literal proof admitted"),
            Err(error) => error,
        };
        let DemandError::Compile(CompileError::Unsupported(super::super::Unsupported::Global(
            refusal,
        ))) = error
        else {
            panic!("expected original global refusal, got {error:?}");
        };
        assert_eq!(refusal.id, GlobalId(0));
        assert_eq!(
            refusal.phase,
            super::super::GlobalRefusalPhase::NonReferenceRepresentation
        );
        assert_eq!(refusal.declaration, Some(declaration));
        assert_eq!(refusal.source_group, Some(owner));
        assert_eq!((registry.hits(), registry.misses()), registry_counts);
    }
}

#[test]
fn source_literal_batch_refuses_equal_bytes_from_another_original_producer() {
    let registry = ImageRegistry::new();
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let consumer = DemandedImage::compile_with_literals(
        source_literal_consumer(false, literal_owner().certificate),
        &registry,
        &BTreeMap::new(),
        &producer.source_literals(),
    )
    .unwrap();
    for difference in 0..2 {
        let mut owner = literal_owner();
        let mut ordinal = 1;
        match difference {
            0 => owner.certificate = HomeCertificate([7; 32]),
            _ => ordinal = 2,
        }
        let wrong = source_literal_producer(owner, ordinal, BYTES, &registry);
        let mut machine = machine();
        let before = machine.residency();
        assert!(matches!(
            install_source_literal(&mut machine, &consumer, &wrong),
            Err(ExecutionError::BatchSourceContract(_))
        ));
        assert_eq!(machine.residency(), before);
        let ids = install_source_literal(&mut machine, &consumer, &producer).unwrap();
        machine.pin(ids[0]).unwrap();
        assert_bytes(address(&mut machine, ids[0]));
    }
}

#[test]
fn source_literal_registry_keys_keep_exact_producer_and_bytes() {
    let registry = ImageRegistry::new();
    let compile = |producer: &DemandedImage| {
        DemandedImage::compile_with_literals(
            source_literal_consumer(false, producer.group().owner().certificate),
            &registry,
            &BTreeMap::new(),
            &producer.source_literals(),
        )
        .unwrap()
    };
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let first = compile(&producer);
    let equal = compile(&producer);
    assert!(Arc::ptr_eq(first.image(), equal.image()));
    let different_bytes = source_literal_producer(literal_owner(), 1, b"False", &registry);
    assert!(!Arc::ptr_eq(
        first.image(),
        compile(&different_bytes).image()
    ));
    let mut owner = literal_owner();
    owner.certificate = HomeCertificate([7; 32]);
    let different_owner = source_literal_producer(owner, 1, BYTES, &registry);
    assert!(!Arc::ptr_eq(
        first.image(),
        compile(&different_owner).image()
    ));
}

#[test]
fn source_literal_inventory_excludes_mixed_original_groups() {
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &ImageRegistry::new());
    let mut wire = group_wire(false, true);
    wire.globals.clear();
    wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(1)))]);
    wire.bindings.push(Group::NonRecursive(TopBinding {
        identity: testing::identity("Fixture", "literal"),
        binding: HeapBinding {
            id: ValueId(1),
            rhs: HeapRhs::Bytes(BYTES.to_vec()),
        },
    }));
    // This schema shape is valid but cannot recover literal storage by replaying
    // an original group that also owns callable or mutable state.
    let mixed = CertifiedGroup::admit(
        HomeCodeOwner {
            unit: "fixture".into(),
            module: "Fixture".into(),
            ..literal_owner()
        },
        testing::projected_group(wire, 2).unwrap(),
        vec![],
    )
    .unwrap();
    let mixed = DemandedImage::compile(mixed, &ImageRegistry::new()).unwrap();
    assert!(mixed.source_literals().is_empty());
    assert_eq!(producer.source_literals().len(), 1);
}

#[test]
fn source_literal_batch_refuses_a_mixed_producer_with_matching_bytes_and_owner() {
    let registry = ImageRegistry::new();
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let consumer = DemandedImage::compile_with_literals(
        source_literal_consumer(false, literal_owner().certificate),
        &registry,
        &BTreeMap::new(),
        &producer.source_literals(),
    )
    .unwrap();
    let mut wire = testing::wire_program();
    wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Address]);
    wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(0)))]);
    let Group::NonRecursive(top) = &mut wire.bindings[0] else {
        unreachable!()
    };
    top.identity = source_literal_identity();
    top.identity.occurrence = "extraCallable".into();
    top.binding.id = ValueId(1);
    wire.bindings.insert(
        0,
        Group::NonRecursive(TopBinding {
            identity: source_literal_identity(),
            binding: HeapBinding {
                id: ValueId(0),
                rhs: HeapRhs::Bytes(BYTES.to_vec()),
            },
        }),
    );
    let mixed = CertifiedGroup::admit(
        literal_owner(),
        testing::projected_group(wire, 1).unwrap(),
        vec![],
    )
    .unwrap();
    let mixed = DemandedImage::compile(mixed, &registry).unwrap();
    assert!(mixed.source_literals().is_empty());
    let mut machine = machine();
    let before = machine.residency();
    assert!(matches!(
        install_source_literal(&mut machine, &consumer, &mixed),
        Err(ExecutionError::BatchSourceContract(_))
    ));
    assert_eq!(machine.residency(), before);
    assert!(install_source_literal(&mut machine, &consumer, &producer).is_ok());
}

fn source_literal_target(captured: bool) -> tidepool_repr::execution_schema::PreparedProgram {
    let mut wire = group_wire(captured, true);
    wire.globals[0].identity = source_literal_identity();
    testing::prepare(wire).unwrap()
}

#[test]
fn source_literal_target_executes_with_exact_batch_producer_and_no_managed_address() {
    let registry = ImageRegistry::new();
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let key = SourceBinder {
        certificate: literal_owner().certificate,
        binder: source_literal_identity(),
    };
    for captured in [false, true] {
        let target = CompiledProgram::compile_prepared_with_source_literals(
            &source_literal_target(captured),
            &[ImportOwner::Source {
                certificate: key.certificate,
                binder: key.binder.clone(),
            }],
            &producer.source_literals(),
            &registry,
        )
        .unwrap();
        assert_eq!(target.authenticated_source_literal(GlobalId(0)), Some(&key));
        let install = |machine: &mut PreparedMachine<'_>, producer: &DemandedImage| {
            machine.install_shared_batch(vec![
                BatchProgram::Standalone {
                    image: Arc::clone(&target),
                    imports: vec![BatchImport::Source {
                        group: 1,
                        binding: ValueId(0),
                    }],
                },
                BatchProgram::Standalone {
                    image: Arc::clone(producer.image()),
                    imports: vec![],
                },
            ])
        };
        // Equal bytes do not substitute another original producer.
        for difference in 0..2 {
            let mut owner = literal_owner();
            let mut ordinal = 1;
            match difference {
                0 => owner.certificate = HomeCertificate([7; 32]),
                _ => ordinal = 2,
            }
            let wrong = source_literal_producer(owner, ordinal, BYTES, &registry);
            let mut machine = machine();
            let before = machine.residency();
            assert!(matches!(
                install(&mut machine, &wrong),
                Err(ExecutionError::BatchSourceContract(_))
            ));
            assert_eq!(machine.residency(), before);
        }
        let mut machine = machine();
        let ids = install(&mut machine, &producer).unwrap();
        machine.pin(ids[0]).unwrap();
        assert_bytes(address(&mut machine, ids[0]));
        assert!(!machine.import_slot_is_registered_root(ids[0], &key.binder));
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_bytes(address(&mut machine, ids[0]));
        assert!(machine.unpin(ids[0]));
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }
}

#[test]
fn source_literal_target_refuses_missing_certificate_owner_and_count_before_cache_lookup() {
    let registry = ImageRegistry::new();
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let prepared = source_literal_target(false);
    let owners = vec![ImportOwner::Source {
        certificate: literal_owner().certificate,
        binder: source_literal_identity(),
    }];
    let counts = (registry.hits(), registry.misses());
    for supplied in [BTreeMap::new(), producer.source_literals()] {
        let mut requested = owners.clone();
        if !supplied.is_empty() {
            let ImportOwner::Source { certificate, .. } = &mut requested[0] else {
                unreachable!()
            };
            *certificate = HomeCertificate([9; 32]);
        }
        assert!(matches!(
            CompiledProgram::compile_prepared_with_source_literals(
                &prepared, &requested, &supplied, &registry,
            ),
            Err(CompileError::Unsupported(
                super::super::Unsupported::Global(_)
            ))
        ));
    }
    let mut wire = group_wire(false, true);
    wire.globals[0].identity = testing::identity("Other", "literal");
    assert!(matches!(
        CompiledProgram::compile_prepared_with_source_literals(
            &testing::prepare(wire).unwrap(),
            &owners,
            &producer.source_literals(),
            &registry,
        ),
        Err(CompileError::SourceLiteralContract(_))
    ));
    for requested in [vec![], vec![owners[0].clone(), owners[0].clone()]] {
        assert!(matches!(
            CompiledProgram::compile_prepared_with_source_literals(
                &prepared, &requested, &producer.source_literals(), &registry,
            ),
            Err(CompileError::LiteralImportCount { globals: 1, owners })
                if owners == requested.len()
        ));
    }
    assert_eq!((registry.hits(), registry.misses()), counts);
}

#[test]
fn source_literal_target_registry_keys_keep_exact_producer_ordinal_certificate_and_bytes() {
    let registry = ImageRegistry::new();
    let prepared = source_literal_target(false);
    let compile = |producer: &DemandedImage| {
        CompiledProgram::compile_prepared_with_source_literals(
            &prepared,
            &[ImportOwner::Source {
                certificate: producer.group().owner().certificate,
                binder: source_literal_identity(),
            }],
            &producer.source_literals(),
            &registry,
        )
        .unwrap()
    };
    let producer = source_literal_producer(literal_owner(), 1, BYTES, &registry);
    let first = compile(&producer);
    assert!(Arc::ptr_eq(&first, &compile(&producer)));
    let lookup = |producer: &DemandedImage| {
        CompiledProgram::lookup_prepared_with_source_literals(
            &prepared,
            &[ImportOwner::Source {
                certificate: producer.group().owner().certificate,
                binder: source_literal_identity(),
            }],
            &producer.source_literals(),
            &registry,
        )
        .unwrap()
    };
    assert!(Arc::ptr_eq(&first, &lookup(&producer).unwrap()));
    for difference in 0..3 {
        let mut owner = literal_owner();
        let mut ordinal = 1;
        let mut bytes = BYTES;
        match difference {
            0 => owner.certificate = HomeCertificate([7; 32]),
            1 => ordinal = 2,
            _ => bytes = b"False",
        }
        let different = source_literal_producer(owner, ordinal, bytes, &registry);
        let before = CompiledProgram::successful_image_compilations();
        assert!(
            lookup(&different).is_none(),
            "lookup uses exact owner/certificate/ordinal/bytes identity"
        );
        assert_eq!(CompiledProgram::successful_image_compilations(), before);
        assert!(!Arc::ptr_eq(&first, &compile(&different)));
    }
    // A target with no literal imports retains the ordinary shared key.
    let plain = testing::prepare(testing::wire_program()).unwrap();
    let first = CompiledProgram::compile_prepared_with_source_literals(
        &plain,
        &[],
        &BTreeMap::new(),
        &registry,
    )
    .unwrap();
    let ordinary = registry
        .get_or_compile_prepared(&plain, || {
            CompiledProgram::compile_prepared_definitions(&plain).map(Arc::new)
        })
        .unwrap();
    assert!(Arc::ptr_eq(&first, &ordinary));
}

#[test]
fn code_only_literal_preparation_matches_scoped_native_keys() {
    for (ordinal, bytes) in [
        (1, b"".as_slice()),
        (2, b"plain".as_slice()),
        (3, b"embedded\0byte".as_slice()),
        (31, b"\xff\x80".as_slice()),
    ] {
        let registry = ImageRegistry::new();
        let producer = source_literal_producer(literal_owner(), ordinal, &bytes, &registry);
        let code = producer.group().code_identity();
        let selected = crate::prepared_program::native_code_tests::prepare_closed(
            NativeCodeBody::Home(code.clone()),
            &registry,
        );
        let prepared = source_literal_target(false);
        let owners = [ImportOwner::Source {
            certificate: code.owner().certificate,
            binder: source_literal_identity(),
        }];
        let literals = selected.image().source_literals();
        let scoped = CompiledProgram::compile_prepared_with_source_literals(
            &prepared, &owners, &literals, &registry,
        )
        .unwrap();
        let linked = crate::prepared_program::PreparedNativeTarget::prepare(
            &prepared,
            std::iter::once(NativeCodeImport::Code {
                code: selected.code().clone(),
                value: ValueId(0),
            }),
            &BTreeMap::from([(selected.code().id(), selected.clone())]),
            &registry,
        )
        .unwrap();
        assert!(Arc::ptr_eq(linked.image(), &scoped));
        let weak = Arc::downgrade(linked.image());
        drop(linked);
        drop(scoped);
        assert!(
            weak.upgrade().is_none(),
            "weak registry cannot retain target storage after last code owner"
        );
    }
}

#[test]
fn linked_literal_rechecks_exact_producer_and_value_before_warm_lookup() {
    let registry = ImageRegistry::new();
    let target = source_literal_target(false);
    let producer = |certificate, ordinal| {
        let owner = HomeCodeOwner {
            certificate: HomeCertificate([certificate; 32]),
            ..literal_owner()
        };
        let group = source_literal_producer(owner, ordinal, BYTES, &registry);
        crate::prepared_program::native_code_tests::prepare_closed(
            NativeCodeBody::Home(group.group().code_identity()),
            &registry,
        )
    };
    let actual = producer(1, 0);
    let other_issuance = producer(2, 0);
    let other_ordinal = producer(1, 1);
    let lookup = |image: &Arc<PreparedNativeCode>, value| {
        crate::prepared_program::PreparedNativeTarget::prepare(
            &target,
            std::iter::once(NativeCodeImport::Code {
                code: actual.code().clone(),
                value,
            }),
            &BTreeMap::from([(actual.code().id(), Arc::clone(image))]),
            &registry,
        )
    };
    let reader = lookup(&actual, ValueId(0)).unwrap();
    let before = registry.misses();
    assert!(lookup(&actual, ValueId(1)).is_err());
    for other in [&other_issuance, &other_ordinal] {
        assert!(lookup(other, ValueId(0)).is_err());
    }
    assert_eq!(registry.misses(), before);
    assert!(Arc::ptr_eq(
        reader.image(),
        lookup(&actual, ValueId(0)).unwrap().image()
    ));

    let mut machine = machine();
    let installed = machine
        .install_shared_batch(vec![
            BatchProgram::Target {
                target: reader,
                imports: vec![BatchImport::Source {
                    group: 1,
                    binding: ValueId(0),
                }],
            },
            BatchProgram::Linked {
                code: actual.clone(),
                imports: vec![],
            },
        ])
        .unwrap();
    machine.pin(installed[0]).unwrap();
    assert_bytes(address(&mut machine, installed[0]));
    assert!(machine.unpin(installed[0]));
}

#[test]
fn target_package_literals_require_exact_storage_and_import_contract() {
    let registry = ImageRegistry::new();
    let mut wire = testing::wire_program();
    wire.bindings = vec![Group::NonRecursive(TopBinding {
        identity: identity(),
        binding: HeapBinding {
            id: ValueId(1),
            rhs: HeapRhs::Bytes(BYTES.to_vec()),
        },
    })];
    wire.expressions.nodes.clear();
    let code = tidepool_repr::execution_schema::PackageGroupCode::admit(
        tidepool_repr::execution_schema::PackageCodeOwner {
            unit: "package".into(),
            module: "Package".into(),
            compiler_sha256: [1; 32],
            profile_sha256: [2; 32],
            interface_sha256: DIGEST,
            defining_version_sha256: [4; 32],
        },
        testing::projected_group(wire, 7).unwrap(),
    )
    .unwrap();
    let package = crate::prepared_program::native_code_tests::prepare_closed(
        NativeCodeBody::Package(code),
        &registry,
    );
    let producer = package.image();
    let prepared = testing::prepare(group_wire(false, true)).unwrap();
    let owner = |digest| ImportOwner::Package {
        unit: "package".into(),
        module: "Package".into(),
        binder: identity(),
        interface_digest: digest,
    };
    let supplied = tokens(producer);
    let prepare = |digest, packages: &BTreeMap<SymbolIdentity, PackageLiteral>| {
        CompiledProgram::prepare_target_code(
            &prepared,
            &[owner(digest)],
            packages,
            &BTreeMap::new(),
            &registry,
        )
    };
    assert!(matches!(
        prepare(DIGEST, &BTreeMap::new()),
        Err(CompileError::Unsupported(_))
    ));
    assert!(matches!(
        prepare([8; 32], &supplied),
        Err(CompileError::PackageLiteralContract(_))
    ));
    let target = prepare(DIGEST, &supplied).unwrap();
    assert!(Arc::ptr_eq(&target, &prepare(DIGEST, &supplied).unwrap()));
    assert!(
        target.byte_tops.is_empty(),
        "the target imports the package bytes"
    );
    let wrong = compile_target(b"False");
    let mut machine = machine();
    let before = machine.residency();
    assert!(matches!(
        install(&mut machine, &target, &wrong),
        Err(ExecutionError::BatchSourceContract(_))
    ));
    assert_eq!(machine.residency(), before);
    let ids = install(&mut machine, &target, producer).unwrap();
    machine.pin(ids[0]).unwrap();
    assert_bytes(address(&mut machine, ids[0]));
}

#[test]
fn neutral_home_image_preserves_literal_contracts_without_runtime_import_owners() {
    let producer = compile_target(BYTES);
    let registry = ImageRegistry::new();
    let code = tidepool_repr::execution_schema::CertifiedGroupCode::admit(
        HomeCodeOwner {
            unit: "fixture".into(),
            module: "Fixture".into(),
            certificate: HomeCertificate([1; 32]),
        },
        testing::projected_group(group_wire(false, true), 183).unwrap(),
    )
    .unwrap();
    let prepare = |digest, packages: &BTreeMap<SymbolIdentity, PackageLiteral>| {
        CompiledProgram::prepare_source_group_code(
            &code,
            &[ImportOwner::Package {
                unit: "package".into(),
                module: "Package".into(),
                binder: identity(),
                interface_digest: digest,
            }],
            packages,
            &BTreeMap::new(),
            &registry,
        )
    };
    assert!(matches!(
        prepare(DIGEST, &BTreeMap::new()),
        Err(CompileError::Unsupported(_))
    ));
    assert!(matches!(
        prepare([8; 32], &tokens(&producer)),
        Err(CompileError::PackageLiteralContract(_))
    ));
    let image = prepare(DIGEST, &tokens(&producer)).unwrap();
    let existing = DemandedImage::compile_source_with_literals(
        group(false, DIGEST, true),
        &registry,
        &tokens(&producer),
        &BTreeMap::new(),
    )
    .unwrap();
    assert!(Arc::ptr_eq(&image, existing.image()));
}

#[test]
fn paired_package_local_bytes_keep_exact_export_and_storage() {
    use tidepool_repr::execution_schema::{PackageCodeOwner, PackageGroupCode};

    let registry = ImageRegistry::new();
    let mut local = identity();
    local.namespace = "local".into();
    local.occurrence = "$tp.package.0.2".into();
    let code = |wire, unit: &str, module: &str| {
        PackageGroupCode::admit(
            PackageCodeOwner {
                unit: unit.into(),
                module: module.into(),
                compiler_sha256: [1; 32],
                profile_sha256: [2; 32],
                interface_sha256: DIGEST,
                defining_version_sha256: [3; 32],
            },
            testing::projected_group(wire, 0).unwrap(),
        )
        .unwrap()
    };
    let producer = |bytes: &[u8]| {
        let mut wire = testing::wire_program();
        wire.expressions.nodes.clear();
        wire.bindings = vec![Group::NonRecursive(TopBinding {
            identity: local.clone(),
            binding: HeapBinding {
                id: ValueId(0),
                rhs: HeapRhs::Bytes(bytes.to_vec()),
            },
        })];
        crate::prepared_program::native_code_tests::prepare_closed(
            NativeCodeBody::Package(code(wire, "package", "Package")),
            &registry,
        )
    };
    let original = producer(BYTES);
    assert!(
        original
            .image()
            .package_literals(|_, _| Some(DIGEST))
            .is_empty(),
        "the generic external inventory still excludes local names"
    );
    assert!(
        original.package_literal(ValueId(1)).is_none(),
        "an absent export is not storage"
    );
    let supplied = BTreeMap::from([(local.clone(), original.package_literal(ValueId(0)).unwrap())]);
    let mut consumer = group_wire(false, true);
    consumer.globals[0].identity = local.clone();
    let mut retained = consumer.clone();
    retained.globals[0].required_generation = Some(7);
    let retained = testing::prepare(retained).unwrap();
    let consumer = testing::prepare(consumer).unwrap();
    let owner = |binder, digest| ImportOwner::Package {
        unit: "package".into(),
        module: "Package".into(),
        binder,
        interface_digest: digest,
    };
    let before = (registry.hits(), registry.misses());
    assert!(
        matches!(
            CompiledProgram::prepare_target_code(
                &retained,
                &[ImportOwner::Retained {
                    id: tidepool_repr::SessionVarId::from_extract(1),
                    generation: 7
                }],
                &supplied,
                &BTreeMap::new(),
                &registry,
            ),
            Err(CompileError::Unsupported(_))
        ),
        "an actual retained-generation Address declaration is not immutable package storage"
    );
    assert!(matches!(
        CompiledProgram::prepare_target_code(
            &consumer,
            &[owner(local.clone(), [8; 32])],
            &supplied,
            &BTreeMap::new(),
            &registry,
        ),
        Err(CompileError::PackageLiteralContract(_))
    ));
    let mut wrong_binder = local.clone();
    wrong_binder.occurrence = "other".into();
    assert!(matches!(
        CompiledProgram::prepare_target_code(
            &consumer,
            &[owner(wrong_binder, DIGEST)],
            &supplied,
            &BTreeMap::new(),
            &registry,
        ),
        Err(CompileError::PackageLiteralContract(_))
    ));
    assert_eq!(
        (registry.hits(), registry.misses()),
        before,
        "wrong exact binding facts refuse before image admission"
    );
    let reader = CompiledProgram::prepare_target_code(
        &consumer,
        &[owner(local.clone(), DIGEST)],
        &supplied,
        &BTreeMap::new(),
        &registry,
    )
    .unwrap();
    let batch = |source: &PreparedNativeCode, value| {
        vec![
            BatchProgram::Standalone {
                image: Arc::clone(&reader),
                imports: vec![BatchImport::Source {
                    group: 1,
                    binding: value,
                }],
            },
            BatchProgram::Standalone {
                image: Arc::clone(source.image()),
                imports: vec![],
            },
        ]
    };
    let mut machine = machine();
    let before = machine.residency();
    assert!(machine
        .install_shared_batch(batch(&original, ValueId(1)))
        .is_err());
    assert_eq!(machine.residency(), before);
    let different = producer(b"other");
    assert!(matches!(
        machine.install_shared_batch(batch(&different, ValueId(0))),
        Err(ExecutionError::BatchSourceContract(_))
    ));
    assert_eq!(machine.residency(), before);
    let ids = machine
        .install_shared_batch(batch(&original, ValueId(0)))
        .unwrap();
    machine.pin(ids[0]).unwrap();
    assert_bytes(address(&mut machine, ids[0]));
    assert!(
        !machine.import_slot_is_registered_root(ids[0], &local),
        "literal bytes are not a heap root"
    );
    assert!(machine.unpin(ids[0]));
    machine.collect_major(machine.quiesce().unwrap()).unwrap();
    assert_eq!(machine.residency().programs, 0);
}
