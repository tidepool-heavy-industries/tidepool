//! Foreign application must not depend on the call shapes in the owner's source.

use super::*;
use crate::suspension::RealmId;
use tidepool_repr::execution_schema::{testing, *};

fn local(id: u32) -> Atom {
    Atom::Ref(ValueRef::Local(ValueId(id)))
}

fn top(id: u32, signature: u32, parameters: Vec<ValueId>, body: usize) -> Group<TopBinding> {
    Group::NonRecursive(TopBinding {
        identity: testing::identity("ForeignApply", &format!("f{id}")),
        binding: HeapBinding {
            id: ValueId(id),
            rhs: HeapRhs::Function {
                signature: SignatureId(signature),
                parameters,
                captures: vec![],
                body,
            },
        },
    })
}

fn compile(wire: WireProgram) -> CompiledProgram {
    let linked = link_program(
        testing::prepare(wire).expect("valid fixture"),
        &MachineImports::default(),
    )
    .unwrap();
    CompiledProgram::compile(&linked).expect("fixture compiles")
}

fn install_caller(machine: &mut PreparedMachine<'_>, demand: Signature) -> ProgramId {
    let mut wire = testing::wire_program();
    let mut arguments = vec![RuntimeRep::LiftedRef];
    arguments.extend_from_slice(&demand.arguments);
    wire.signatures = vec![
        Signature {
            arguments,
            results: demand.results.clone(),
        },
        demand.clone(),
    ];
    wire.expressions.nodes = vec![ExprFrame::Call {
        callee: local(100),
        signature: SignatureId(1),
        arguments: demand
            .arguments
            .iter()
            .enumerate()
            .map(|(i, rep)| {
                if *rep == RuntimeRep::Void {
                    Atom::Void
                } else {
                    local(101 + i as u32)
                }
            })
            .collect(),
    }];
    wire.bindings = vec![top(
        0,
        0,
        (0..=demand.arguments.len())
            .map(|i| ValueId(100 + i as u32))
            .collect(),
        0,
    )];
    let linked = link_program(
        testing::prepare(wire).expect("valid fixture"),
        &MachineImports::default(),
    )
    .unwrap();
    let program = machine.compile_for_install(&linked).unwrap();
    machine
        .install_program(program, ImportBindings::new())
        .unwrap()
}

fn options() -> PreparedCallOptions {
    PreparedCallOptions {
        observation_budget: 0,
        collect_before_observation: false,
    }
}

fn managed(results: PreparedResultBatch) -> PreparedHandle {
    match results.values.as_slice() {
        [PreparedResult::Managed(handle)] => *handle,
        other => panic!("expected managed result, got {other:?}"),
    }
}

fn owner(results: ResultContract) -> WireProgram {
    let mut wire = testing::wire_program();
    wire.signatures = vec![Signature {
        arguments: vec![RuntimeRep::LiftedRef, RuntimeRep::Void, RuntimeRep::Int(64)],
        results: results.clone(),
    }];
    wire.constructors.push(token_decl("Token", 997));
    wire.expressions.nodes = match &results {
        ResultContract::CallerResult => {
            panic!("concrete foreign fixture requires an instantiated result")
        }
        ResultContract::Returns(reps) => vec![ExprFrame::Return(
            reps.iter()
                .map(|rep| match rep {
                    RuntimeRep::LiftedRef => local(100),
                    RuntimeRep::Int(64) => local(102),
                    _ => panic!("fixture result"),
                })
                .collect(),
        )],
        ResultContract::NoSuccess => {
            wire.signatures.push(Signature {
                arguments: vec![RuntimeRep::Void],
                results: ResultContract::NoSuccess,
            });
            wire.operations.push(OperationDecl {
                identity: OperationIdentity::PrimOp("raiseDivZero#".into()),
                signature: SignatureId(1),
            });
            vec![ExprFrame::Operation {
                operation: OperationId(0),
                arguments: vec![Atom::Void],
            }]
        }
    };
    // Allocate with the incoming managed parameter live; the caller and PAP
    // fields must survive a collection inside the owning program.
    for i in 0..32 {
        wire.expressions.nodes.push(ExprFrame::Let {
            bindings: Group::NonRecursive(HeapBinding {
                id: ValueId(500 + i),
                rhs: HeapRhs::Constructor {
                    constructor: ConstructorId(0),
                    fields: vec![],
                },
            }),
            body: wire.expressions.nodes.len() - 1,
        });
    }
    wire.bindings = vec![
        top(
            0,
            0,
            vec![ValueId(100), ValueId(101), ValueId(102)],
            wire.expressions.nodes.len() - 1,
        ),
        Group::NonRecursive(TopBinding {
            identity: testing::identity("ForeignApply", "token"),
            binding: HeapBinding {
                id: ValueId(1),
                rhs: HeapRhs::Constructor {
                    constructor: ConstructorId(0),
                    fields: vec![],
                },
            },
        }),
    ];
    wire
}

fn token_decl(name: &str, id: u64) -> ConstructorDecl {
    ConstructorDecl {
        identity: testing::constructor_identity(
            testing::identity("ForeignApply", name),
            testing::identity("ForeignApply", name),
        ),
        host_id: DataConId(id),
        result_rep: RuntimeRep::LiftedRef,
        tag: 1,
        family_size: 1,
        field_reps: vec![],
        strict_fields: vec![],
        layout: CheckedLayout {
            fields: vec![],
            alignment: 1,
            payload_size: 0,
            root_mask: vec![],
        },
    }
}

fn source_owner(wire: WireProgram) -> CertifiedGroupCode {
    CertifiedGroupCode::admit(
        CachedHomeOwner {
            unit: "fixture".into(),
            module: "ForeignApply".into(),
            module_version: ModuleVersion([1; 32]),
            skinny_iface_sha256: [2; 32],
            product_sha256: [3; 32],
        },
        testing::projected_group(wire, 0).unwrap(),
    )
    .unwrap()
}

fn compile_source_owner(wire: WireProgram, host_entries: HostEntries) -> CompiledProgram {
    CompiledProgram::compile_group_code_with_literals(
        &source_owner(wire),
        &package_literals::GroupPackageLiterals::default(),
        host_entries,
    )
    .unwrap()
}

fn exact_import_caller(entry: &Signature, required_evaluated: bool) -> Arc<CompiledProgram> {
    let mut wire = testing::wire_program();
    wire.signatures = vec![entry.clone()];
    wire.globals.push(GlobalDecl {
        identity: testing::identity("ForeignApply", "f0"),
        rep: RuntimeRep::LiftedRef,
        entry_signature: Some(SignatureId(0)),
        required_evaluated,
        required_generation: None,
    });
    // Pass a fresh nursery value to the allocating producer.
    wire.constructors.push(token_decl("Argument", 998));
    wire.expressions.nodes = vec![
        ExprFrame::Call {
            callee: Atom::Ref(ValueRef::Global(GlobalId(0))),
            signature: SignatureId(0),
            arguments: vec![local(110), Atom::Void, local(102)],
        },
        ExprFrame::Let {
            bindings: Group::NonRecursive(HeapBinding {
                id: ValueId(110),
                rhs: HeapRhs::Constructor {
                    constructor: ConstructorId(0),
                    fields: vec![],
                },
            }),
            body: 0,
        },
    ];
    wire.bindings = vec![top(2, 0, vec![ValueId(100), ValueId(101), ValueId(102)], 1)];
    wire.entry = ValueId(2);
    Arc::new(
        CompiledProgram::compile_prepared_definitions(&testing::prepare(wire).unwrap()).unwrap(),
    )
}

#[test]
fn saturated_import_dispatch_preserves_roots_and_dynamic_fallback() {
    let body = owner(ResultContract::Returns(vec![
        RuntimeRep::Int(64),
        RuntimeRep::LiftedRef,
    ]));
    let signature = body.signatures[0].clone();
    let producer = Arc::new(compile_source_owner(body, HostEntries::DefinitionsOnly));
    let mut machine =
        PreparedMachine::empty(PreparedMachineOptions { nursery_bytes: 128 }).unwrap();
    for evaluated in [true, false] {
        let caller = exact_import_caller(&signature, evaluated);
        let dispatcher = caller.dispatchers.find(&signature).is_some();
        assert_eq!(caller.root_block_words(), if evaluated { 4 } else { 2 });
        let ids = machine
            .install_shared_batch(vec![
                BatchProgram {
                    image: Arc::clone(&producer),
                    imports: vec![],
                },
                BatchProgram {
                    image: caller,
                    imports: vec![BatchImport::Source {
                        group: 0,
                        binding: ValueId(0),
                    }],
                },
            ])
            .unwrap();
        let token = machine.retain_top(ids[0], ValueId(1)).unwrap();
        // Cancel at the callee's entry following the caller's entry. Both
        // generated functions must retain polling after specialization.
        if evaluated {
            machine.fail_prepared_at(
                crate::prepared_control::PreparedSafepoint::FunctionEntry,
                2,
                crate::host_fns::RuntimeError::Cancelled,
            );
            let cancelled = machine.run_entry_retained(
                ids[1],
                ValueId(2),
                &[PreparedInput::Managed(token), PreparedInput::Scalar(42)],
                options(),
                RealmId::ROOT,
            );
            assert!(matches!(
                cancelled,
                Err(ExecutionError::Runtime(
                    crate::machine_state::MachineFailure {
                        cause: crate::host_fns::RuntimeError::Cancelled,
                        disposition: crate::machine_state::MachineDisposition::Reusable,
                    }
                ))
            ));
            assert_eq!(machine.handle_count(), 1);
        }
        RESOLVER_CALLS.set(0);
        for n in 0..16 {
            let result = machine
                .run_entry_retained(
                    ids[1],
                    ValueId(2),
                    &[PreparedInput::Managed(token), PreparedInput::Scalar(n)],
                    options(),
                    RealmId::ROOT,
                )
                .unwrap();
            assert!(result.collections > 0);
            let [PreparedResult::Scalar(value), PreparedResult::Managed(handle)] =
                result.values.as_slice()
            else {
                panic!("foreign result shape");
            };
            assert_eq!(*value, n);
            assert!(matches!(
                machine.inspect_outer(*handle, RealmId::ROOT).unwrap(),
                PreparedOuter::Constructor {
                    identity: DataConId(998),
                    ..
                }
            ));
            assert!(machine.release(*handle));
        }
        assert!(machine.release(token));
        eprintln!(
            "evaluated={evaluated} dispatcher={dispatcher} resolver_calls={} invocations=16",
            RESOLVER_CALLS.get()
        );
        assert!(dispatcher);
        assert_eq!(RESOLVER_CALLS.get(), if evaluated { 0 } else { 16 });
    }
}

#[test]
fn exact_import_uses_the_selected_installation_across_later_calls_and_retirement() {
    let mut body = owner(ResultContract::Returns(vec![RuntimeRep::LiftedRef]));
    // Return the defining installation's own static top. Equal code has
    // distinct addresses, and the caller has no such top.
    body.bindings.swap(0, 1);
    body.expressions.nodes[0] = ExprFrame::Return(vec![local(1)]);
    let signature = body.signatures[0].clone();
    let producer = native_code_tests::prepare_closed(
        tidepool_repr::native_code::NativeCodeBody::Home(source_owner(body)),
        &ImageRegistry::new(),
    );
    let caller = exact_import_caller(&signature, true);
    let mut machine =
        PreparedMachine::empty(PreparedMachineOptions { nursery_bytes: 128 }).unwrap();
    let receipt = machine
        .install_shared_batch_with_leases(
            (0..2)
                .map(|_| BatchProgram {
                    image: Arc::clone(producer.image()),
                    imports: vec![],
                })
                .collect(),
            (0..2)
                .map(|index| {
                    BatchLeaseRequest::new(
                        index,
                        producer
                            .request(SourceInstanceDomain::single(), ValueId(0))
                            .unwrap(),
                    )
                })
                .collect(),
        )
        .unwrap();
    let [left, right] = receipt.leases.as_slice() else {
        panic!("two independent leases")
    };
    let ordinary = machine.retain_top(receipt.programs[0], ValueId(0)).unwrap();
    let mut imports = ImportBindings::new();
    imports.insert(testing::identity("ForeignApply", "f0"), left.handle());
    let a = machine
        .install_shared(Arc::clone(&caller), imports)
        .unwrap();
    let later = machine
        .install_shared_batch(
            [right.handle(), ordinary]
                .into_iter()
                .map(|handle| BatchProgram {
                    image: Arc::clone(&caller),
                    imports: vec![BatchImport::Existing {
                        handle,
                        entry_signature: Some(signature.clone()),
                    }],
                })
                .collect(),
        )
        .unwrap();
    let (b, fallback) = (later[0], later[1]);
    for id in [a, b, fallback] {
        machine.pin(id).unwrap();
    }
    for handle in [left.handle(), right.handle(), ordinary] {
        assert!(machine.release(handle));
    }
    assert!(machine
        .collect_major(machine.quiesce().unwrap())
        .unwrap()
        .programs
        .is_empty());
    let addresses = receipt
        .programs
        .iter()
        .map(|&id| {
            let token = machine.retain_top(id, ValueId(1)).unwrap();
            let pointer = machine.handle_current_pointer(token).unwrap();
            assert!(machine.release(token));
            pointer
        })
        .collect::<Vec<_>>();
    assert_ne!(addresses[0], addresses[1]);
    let call = |machine: &mut PreparedMachine<'_>, id, instance, resolutions| {
        let input = machine.retain_top(id, ValueId(2)).unwrap();
        RESOLVER_CALLS.set(0);
        let answer = managed(
            machine
                .run_entry_retained(
                    id,
                    ValueId(2),
                    &[PreparedInput::Managed(input), PreparedInput::Scalar(42)],
                    options(),
                    RealmId::ROOT,
                )
                .unwrap(),
        );
        assert_eq!(
            machine.handle_current_pointer(answer),
            Some(addresses[instance])
        );
        assert_eq!(RESOLVER_CALLS.get(), resolutions);
        assert!(machine.release(answer));
        assert!(machine.release(input));
    };
    call(&mut machine, a, 0, 0);
    call(&mut machine, b, 1, 0);
    // Same callable, same image, arbitrary retained value instead of a
    // machine-issued native lease. It must use descriptor resolution.
    call(&mut machine, fallback, 0, 1);
    let entry = machine.retain_top(a, ValueId(2)).unwrap();
    let parcel = machine.export_parcel(entry).unwrap();
    assert!(machine.release(entry));
    assert!(machine.unpin(a));
    assert!(machine.unpin(fallback));
    let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
    assert!(retired.programs.contains(&receipt.programs[0]));
    assert!(!retired.programs.contains(&receipt.programs[1]));
    call(&mut machine, b, 1, 0);
    assert!(machine.unpin(b));
    let retired = machine.collect_major(machine.quiesce().unwrap()).unwrap();
    assert!(retired.programs.contains(&receipt.programs[1]));
    drop(machine);

    // The receiver has the same code and different installation addresses.
    // Parcel imports are ordinary handles on arrival.
    let (mut receiver, _) = PreparedMachine::new(
        compile(testing::wire_program()),
        PreparedMachineOptions { nursery_bytes: 128 },
    )
    .unwrap();
    let imported = receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
    let invoke = install_caller(&mut receiver, signature);
    RESOLVER_CALLS.set(0);
    let answer = managed(
        receiver
            .run_entry_retained(
                invoke,
                ValueId(0),
                &[
                    PreparedInput::Managed(imported.value),
                    PreparedInput::Managed(imported.value),
                    PreparedInput::Scalar(42),
                ],
                options(),
                RealmId::ROOT,
            )
            .unwrap(),
    );
    assert_eq!(RESOLVER_CALLS.get(), 2);
    assert_eq!(receiver.handle_current_pointer(answer), Some(addresses[0]));
    assert!(receiver.release(answer));
    for (_, handle) in imported.imports {
        assert!(receiver.release(handle));
    }
    assert!(receiver.release(imported.value));
}

#[test]
fn foreign_pap_partial_again_and_exact_results_survive_gc() {
    foreign_pap_history(HostEntries::All);
}

#[test]
fn definitions_only_foreign_pap_survives_gc_without_a_source_host_entry() {
    foreign_pap_history(HostEntries::DefinitionsOnly);
}

#[test]
fn definitions_only_constructor_adds_storage_without_executable_code() {
    let mut wire = owner(ResultContract::Returns(vec![RuntimeRep::LiftedRef]));
    let with_token = compile_source_owner(wire.clone(), HostEntries::DefinitionsOnly);
    wire.bindings.pop().unwrap();
    let without_token = compile_source_owner(wire, HostEntries::DefinitionsOnly);
    assert_eq!(
        with_token.root_block_words(),
        without_token.root_block_words() + 1
    );
    assert_eq!(
        with_token.pipeline.functions_defined(),
        without_token.pipeline.functions_defined()
    );
}

fn foreign_pap_history(host_entries: HostEntries) {
    for reps in [
        vec![RuntimeRep::LiftedRef],
        vec![RuntimeRep::Int(64)],
        vec![RuntimeRep::Int(64), RuntimeRep::LiftedRef],
    ] {
        let results = ResultContract::Returns(reps.clone());
        let image = compile_source_owner(owner(results.clone()), host_entries);
        assert_eq!(
            image.entries.len(),
            if host_entries == HostEntries::All {
                2
            } else {
                0
            }
        );
        let (mut machine, a) =
            PreparedMachine::new(image, PreparedMachineOptions { nursery_bytes: 128 }).unwrap();
        if host_entries == HostEntries::DefinitionsOnly {
            assert!(matches!(
                machine.run_entry_retained(a, ValueId(1), &[], options(), RealmId::ROOT),
                Err(ExecutionError::MissingEntry(ValueId(1)))
            ));
            assert_eq!(machine.handle_count(), 0);
            assert_eq!(machine.failure(), None);
        }
        let function = machine.retain_top(a, ValueId(0)).unwrap();
        let token = machine.retain_top(a, ValueId(1)).unwrap();
        let b = install_caller(
            &mut machine,
            Signature {
                arguments: vec![RuntimeRep::LiftedRef],
                results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
            },
        );
        let pap = managed(
            machine
                .run_entry_retained(
                    b,
                    ValueId(0),
                    &[
                        PreparedInput::Managed(function),
                        PreparedInput::Managed(token),
                    ],
                    options(),
                    RealmId::ROOT,
                )
                .unwrap(),
        );
        let c = install_caller(
            &mut machine,
            Signature {
                arguments: vec![RuntimeRep::Void],
                results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
            },
        );
        // Void consumes logical arity without adding a physical argument.
        let pap2 = managed(
            machine
                .run_entry_retained(
                    c,
                    ValueId(0),
                    &[PreparedInput::Managed(pap)],
                    options(),
                    RealmId::ROOT,
                )
                .unwrap(),
        );
        // The owner offers the zero-argument lift through `prepared_enter`;
        // its result is the same PAP, still applicable below.
        let z = install_caller(
            &mut machine,
            Signature {
                arguments: vec![],
                results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
            },
        );
        let lifted = managed(
            machine
                .run_entry_retained(
                    z,
                    ValueId(0),
                    &[PreparedInput::Managed(pap2)],
                    options(),
                    RealmId::ROOT,
                )
                .unwrap(),
        );
        let d = install_caller(
            &mut machine,
            Signature {
                arguments: vec![RuntimeRep::Int(64)],
                results,
            },
        );
        let result = machine
            .run_entry_retained(
                d,
                ValueId(0),
                &[PreparedInput::Managed(lifted), PreparedInput::Scalar(42)],
                options(),
                RealmId::ROOT,
            )
            .unwrap();
        assert!(
            result.collections > 0,
            "foreign body must collect with caller/PAP roots live"
        );
        for (rep, value) in reps.iter().zip(result.values) {
            match (rep, value) {
                (RuntimeRep::Int(64), PreparedResult::Scalar(42)) => {}
                (RuntimeRep::LiftedRef, PreparedResult::Managed(handle)) => {
                    assert!(matches!(
                        machine.inspect_outer(handle, RealmId::ROOT).unwrap(),
                        PreparedOuter::Constructor {
                            identity: DataConId(997),
                            ..
                        }
                    ));
                    assert!(machine.release(handle));
                }
                other => panic!("wrong result: {other:?}"),
            }
        }
        for handle in [function, token, pap, pap2, lifted] {
            assert!(machine.release(handle));
        }
        assert_eq!(machine.handle_count(), 0);
    }
}

#[test]
fn foreign_terminal_saturation_does_not_apply_excess_or_publish_results() {
    let (mut machine, a) = PreparedMachine::new(
        compile(owner(ResultContract::NoSuccess)),
        PreparedMachineOptions { nursery_bytes: 128 },
    )
    .unwrap();
    let function = machine.retain_top(a, ValueId(0)).unwrap();
    let token = machine.retain_top(a, ValueId(1)).unwrap();
    for excess in [false, true] {
        let mut args = vec![RuntimeRep::LiftedRef, RuntimeRep::Void, RuntimeRep::Int(64)];
        let mut inputs = vec![
            PreparedInput::Managed(function),
            PreparedInput::Managed(token),
            PreparedInput::Scalar(42),
        ];
        if excess {
            args.push(RuntimeRep::Int(64));
            inputs.push(PreparedInput::Scalar(7));
        }
        let b = install_caller(
            &mut machine,
            Signature {
                arguments: args,
                results: ResultContract::Returns(vec![
                    RuntimeRep::Float(64),
                    RuntimeRep::LiftedRef,
                ]),
            },
        );
        let error = machine
            .run_entry_retained(b, ValueId(0), &inputs, options(), RealmId::ROOT)
            .expect_err("terminal call fails");
        assert!(matches!(
            error,
            ExecutionError::Runtime(crate::machine_state::MachineFailure {
                cause: crate::host_fns::RuntimeError::DivisionByZero,
                disposition: crate::machine_state::MachineDisposition::Reusable
            })
        ));
    }
    let partial = install_caller(
        &mut machine,
        Signature {
            arguments: vec![RuntimeRep::LiftedRef],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        },
    );
    let pap = managed(
        machine
            .run_entry_retained(
                partial,
                ValueId(0),
                &[
                    PreparedInput::Managed(function),
                    PreparedInput::Managed(token),
                ],
                options(),
                RealmId::ROOT,
            )
            .unwrap(),
    );
    let complete = install_caller(
        &mut machine,
        Signature {
            arguments: vec![RuntimeRep::Void, RuntimeRep::Int(64)],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        },
    );
    assert!(matches!(
        machine.run_entry_retained(
            complete,
            ValueId(0),
            &[PreparedInput::Managed(pap), PreparedInput::Scalar(42)],
            options(),
            RealmId::ROOT
        ),
        Err(ExecutionError::Runtime(
            crate::machine_state::MachineFailure {
                cause: crate::host_fns::RuntimeError::DivisionByZero,
                disposition: crate::machine_state::MachineDisposition::Reusable,
            }
        ))
    ));
    for handle in [pap, function, token] {
        assert!(machine.release(handle));
    }
}

/// An owner whose entry `(LiftedRef) -> LiftedRef` allocates under a tiny
/// nursery and returns a closure `(Int64) -> (Int64, LiftedRef)` capturing
/// its managed argument. Only a caller over-applies it; the owner has no
/// source call at that demand.
fn closure_returning_owner() -> WireProgram {
    let mut wire = owner(ResultContract::Returns(vec![
        RuntimeRep::Int(64),
        RuntimeRep::LiftedRef,
    ]));
    // Entry returns a closure capturing its managed argument. Only the caller
    // over-applies it; the owner contains no source call at that demand.
    wire.signatures[0] = Signature {
        arguments: vec![RuntimeRep::LiftedRef],
        results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
    };
    wire.signatures.push(Signature {
        arguments: vec![RuntimeRep::Int(64)],
        results: ResultContract::Returns(vec![RuntimeRep::Int(64), RuntimeRep::LiftedRef]),
    });
    let inner_body = wire.expressions.nodes.len() - 1;
    wire.expressions
        .nodes
        .push(ExprFrame::Return(vec![local(200)]));
    wire.expressions.nodes.push(ExprFrame::Let {
        bindings: Group::NonRecursive(HeapBinding {
            id: ValueId(200),
            rhs: HeapRhs::Function {
                signature: SignatureId(1),
                parameters: vec![ValueId(102)],
                captures: vec![ValueRef::Local(ValueId(100))],
                body: inner_body,
            },
        }),
        body: wire.expressions.nodes.len() - 1,
    });
    wire.bindings[0] = top(0, 0, vec![ValueId(100)], wire.expressions.nodes.len() - 1);
    wire
}

/// The caller demand that over-applies [`closure_returning_owner`]'s entry.
fn excess_demand() -> Signature {
    Signature {
        arguments: vec![RuntimeRep::LiftedRef, RuntimeRep::Int(64)],
        results: ResultContract::Returns(vec![RuntimeRep::Int(64), RuntimeRep::LiftedRef]),
    }
}

#[test]
fn foreign_excess_probe_misses_do_not_poison_a_later_hit() {
    let wire = closure_returning_owner();
    let (mut machine, a) =
        PreparedMachine::new(compile(wire), PreparedMachineOptions { nursery_bytes: 128 }).unwrap();
    let function = machine.retain_top(a, ValueId(0)).unwrap();
    let token = machine.retain_top(a, ValueId(1)).unwrap();
    let b = install_caller(&mut machine, excess_demand());
    let result = machine
        .run_entry_retained(
            b,
            ValueId(0),
            &[
                PreparedInput::Managed(function),
                PreparedInput::Managed(token),
                PreparedInput::Scalar(42),
            ],
            options(),
            RealmId::ROOT,
        )
        .unwrap();
    assert!(result.collections > 0);
    assert!(matches!(
        result.values.as_slice(),
        [PreparedResult::Scalar(42), PreparedResult::Managed(_)]
    ));
    assert_eq!(
        machine.disposition(),
        crate::machine_state::MachineDisposition::Reusable
    );
    for result in result.values {
        if let PreparedResult::Managed(handle) = result {
            assert!(machine.release(handle));
        }
    }
    for handle in [function, token] {
        assert!(machine.release(handle));
    }
}

#[test]
fn foreign_signature_matching_preserves_void_positions_and_zero_application() {
    foreign_signature_history(HostEntries::All);
}

#[test]
fn definitions_only_foreign_signature_rejects_wrong_logical_void_positions() {
    foreign_signature_history(HostEntries::DefinitionsOnly);
}

fn foreign_signature_history(host_entries: HostEntries) {
    let (mut machine, a) = PreparedMachine::new(
        compile_source_owner(
            owner(ResultContract::Returns(vec![RuntimeRep::Int(64)])),
            host_entries,
        ),
        PreparedMachineOptions { nursery_bytes: 128 },
    )
    .unwrap();
    let function = machine.retain_top(a, ValueId(0)).unwrap();
    let token = machine.retain_top(a, ValueId(1)).unwrap();
    let empty = install_caller(
        &mut machine,
        Signature {
            arguments: vec![],
            results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
        },
    );
    let same_function = managed(
        machine
            .run_entry_retained(
                empty,
                ValueId(0),
                &[PreparedInput::Managed(function)],
                options(),
                RealmId::ROOT,
            )
            .unwrap(),
    );
    // These demands have identical physical register shapes but different
    // logical Void positions. A native-signature-only key would accept both.
    let wrong = install_caller(
        &mut machine,
        Signature {
            arguments: vec![RuntimeRep::LiftedRef, RuntimeRep::Int(64), RuntimeRep::Void],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        },
    );
    let inputs = [
        PreparedInput::Managed(same_function),
        PreparedInput::Managed(token),
        PreparedInput::Scalar(42),
    ];
    assert!(matches!(
        machine.run_entry_retained(wrong, ValueId(0), &inputs, options(), RealmId::ROOT),
        Err(ExecutionError::Runtime(
            crate::machine_state::MachineFailure {
                cause: crate::host_fns::RuntimeError::UnresolvedCallee,
                disposition: crate::machine_state::MachineDisposition::Reusable,
            }
        ))
    ));
    let right = install_caller(
        &mut machine,
        Signature {
            arguments: vec![RuntimeRep::LiftedRef, RuntimeRep::Void, RuntimeRep::Int(64)],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        },
    );
    let result = machine
        .run_entry_retained(right, ValueId(0), &inputs, options(), RealmId::ROOT)
        .unwrap();
    assert!(matches!(
        result.values.as_slice(),
        [PreparedResult::Scalar(42)]
    ));
    for handle in [function, same_function, token] {
        assert!(machine.release(handle));
    }
}

#[test]
fn foreign_excess_can_continue_in_a_third_program() {
    let mut identity = testing::wire_program();
    identity.signatures[0] = Signature {
        arguments: vec![RuntimeRep::LiftedRef],
        results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
    };
    identity.expressions.nodes = vec![ExprFrame::Return(vec![local(100)])];
    identity.bindings = vec![top(0, 0, vec![ValueId(100)], 0)];
    let (mut machine, a) = PreparedMachine::new(
        compile(identity),
        PreparedMachineOptions { nursery_bytes: 128 },
    )
    .unwrap();
    let third_linked = link_program(
        testing::prepare(owner(ResultContract::Returns(vec![
            RuntimeRep::Int(64),
            RuntimeRep::LiftedRef,
        ])))
        .expect("valid fixture"),
        &MachineImports::default(),
    )
    .unwrap();
    let third = machine.compile_for_install(&third_linked).unwrap();
    let c = machine
        .install_program(third, ImportBindings::new())
        .unwrap();
    let identity = machine.retain_top(a, ValueId(0)).unwrap();
    let function = machine.retain_top(c, ValueId(0)).unwrap();
    let token = machine.retain_top(c, ValueId(1)).unwrap();
    let b = install_caller(
        &mut machine,
        Signature {
            arguments: vec![
                RuntimeRep::LiftedRef,
                RuntimeRep::LiftedRef,
                RuntimeRep::Void,
                RuntimeRep::Int(64),
            ],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64), RuntimeRep::LiftedRef]),
        },
    );
    let result = machine
        .run_entry_retained(
            b,
            ValueId(0),
            &[
                PreparedInput::Managed(identity),
                PreparedInput::Managed(function),
                PreparedInput::Managed(token),
                PreparedInput::Scalar(42),
            ],
            options(),
            RealmId::ROOT,
        )
        .unwrap();
    assert!(result.collections > 0);
    assert!(matches!(
        result.values.as_slice(),
        [PreparedResult::Scalar(42), PreparedResult::Managed(_)]
    ));
    for value in result.values {
        if let PreparedResult::Managed(handle) = value {
            assert!(machine.release(handle));
        }
    }
    for handle in [identity, function, token] {
        assert!(machine.release(handle));
    }
    assert_eq!(machine.handle_count(), 0);
}

/// Manual cost observation. Measures the pinned freer-resume fixture, or the
/// artifact named by `TIDEPOOL_COST_ARTIFACT` (e.g. a large
/// an immutable `<index>.prepared.cbor` from a declared corpus producer) so dispatcher cost can be recorded on
/// realistic programs, not only a small fixture.
/// Applying an object some installed program owns but that is not callable
/// (a constructor) exhausts every probe and reports the typed reusable miss;
/// it never latches the machine, which still serves a valid foreign call.
/// (A header no installed program owns cannot reach a dispatcher through the
/// host API: argument representations are checked on entry, and `Enter`
/// rejects an unowned header with `BadThunkState` before any probe runs.)
#[test]
fn foreign_application_of_an_owned_constructor_is_a_reusable_miss() {
    let (mut machine, a) = PreparedMachine::new(
        compile(owner(ResultContract::Returns(vec![RuntimeRep::Int(64)]))),
        PreparedMachineOptions {
            nursery_bytes: 4096,
        },
    )
    .unwrap();
    let function = machine.retain_top(a, ValueId(0)).unwrap();
    let token = machine.retain_top(a, ValueId(1)).unwrap();
    let wrong = install_caller(
        &mut machine,
        Signature {
            arguments: vec![RuntimeRep::Int(64)],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        },
    );
    let error = machine
        .run_entry_retained(
            wrong,
            ValueId(0),
            &[PreparedInput::Managed(token), PreparedInput::Scalar(7)],
            options(),
            RealmId::ROOT,
        )
        .expect_err("a constructor is not callable");
    assert!(matches!(
        error,
        ExecutionError::Runtime(crate::machine_state::MachineFailure {
            cause: crate::host_fns::RuntimeError::UnresolvedCallee,
            disposition: crate::machine_state::MachineDisposition::Reusable,
        })
    ));
    assert_eq!(machine.failure(), None);

    let right = install_caller(
        &mut machine,
        Signature {
            arguments: vec![RuntimeRep::LiftedRef, RuntimeRep::Void, RuntimeRep::Int(64)],
            results: ResultContract::Returns(vec![RuntimeRep::Int(64)]),
        },
    );
    let result = machine
        .run_entry_retained(
            right,
            ValueId(0),
            &[
                PreparedInput::Managed(function),
                PreparedInput::Managed(token),
                PreparedInput::Scalar(42),
            ],
            options(),
            RealmId::ROOT,
        )
        .expect("the machine still serves a valid foreign application");
    assert!(matches!(
        result.values.as_slice(),
        [PreparedResult::Scalar(42)]
    ));
    for handle in [function, token] {
        assert!(machine.release(handle));
    }
    assert_eq!(machine.handle_count(), 0);
}

/// Cancellation at every poll of each kind during a cross-program
/// over-application (caller entry and dispatcher, probe misses, the owner's
/// allocating body, the returned closure, the caller's suffix dispatcher)
/// settles as a reusable `Cancelled`, publishes no result, leaves exactly the
/// caller's handles, and a retry on the same machine completes. Each
/// occurrence uses a fresh machine because an unfired injection stays armed.
#[test]
fn cancellation_at_every_poll_of_a_foreign_excess_call_is_reusable_and_retries() {
    use crate::prepared_control::PreparedSafepoint;
    for point in [
        PreparedSafepoint::FunctionEntry,
        PreparedSafepoint::Allocation,
        PreparedSafepoint::ThunkEntry,
    ] {
        let mut fired = 0;
        let mut completed = false;
        for occurrence in 1..=512 {
            let (mut machine, a) = PreparedMachine::new(
                compile(closure_returning_owner()),
                PreparedMachineOptions { nursery_bytes: 128 },
            )
            .unwrap();
            let function = machine.retain_top(a, ValueId(0)).unwrap();
            let token = machine.retain_top(a, ValueId(1)).unwrap();
            let caller = install_caller(&mut machine, excess_demand());
            let inputs = [
                PreparedInput::Managed(function),
                PreparedInput::Managed(token),
                PreparedInput::Scalar(42),
            ];
            machine.fail_prepared_at(point, occurrence, crate::host_fns::RuntimeError::Cancelled);
            let outcome =
                machine.run_entry_retained(caller, ValueId(0), &inputs, options(), RealmId::ROOT);
            let retry = match outcome {
                Ok(result) => {
                    // Past the last poll of this kind: the injection never fired.
                    completed = true;
                    result
                }
                Err(error) => {
                    assert!(
                        matches!(
                            error,
                            ExecutionError::Runtime(crate::machine_state::MachineFailure {
                                cause: crate::host_fns::RuntimeError::Cancelled,
                                disposition: crate::machine_state::MachineDisposition::Reusable,
                            })
                        ),
                        "{point:?} #{occurrence}: {error:?}"
                    );
                    assert_eq!(machine.failure(), None, "{point:?} #{occurrence}");
                    assert_eq!(
                        machine.handle_count(),
                        2,
                        "{point:?} #{occurrence}: a cancelled call publishes no result"
                    );
                    fired += 1;
                    machine
                        .run_entry_retained(caller, ValueId(0), &inputs, options(), RealmId::ROOT)
                        .unwrap_or_else(|error| {
                            panic!("{point:?} #{occurrence}: retry failed: {error:?}")
                        })
                }
            };
            assert!(
                matches!(
                    retry.values.as_slice(),
                    [PreparedResult::Scalar(42), PreparedResult::Managed(_)]
                ),
                "{point:?} #{occurrence}"
            );
            for value in retry.values {
                if let PreparedResult::Managed(handle) = value {
                    assert!(machine.release(handle));
                }
            }
            for handle in [function, token] {
                assert!(machine.release(handle));
            }
            assert_eq!(machine.handle_count(), 0);
            if completed {
                break;
            }
        }
        assert!(completed, "{point:?}: more than 512 polls of one kind");
        if point != PreparedSafepoint::ThunkEntry {
            assert!(fired > 0, "{point:?} must be polled on the foreign path");
        }
    }
}

#[cfg(test)]
mod measurements {
    use super::*;

    fn cpu_measurement_program(allocate: bool) -> CompiledProgram {
        let int = RuntimeRep::Int(64);
        let integer = |value: i64| {
            Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: value.to_be_bytes().to_vec(),
            })
        };
        let mut wire = testing::wire_program();
        wire.signatures = vec![
            Signature {
                arguments: vec![int],
                results: ResultContract::Returns(vec![int]),
            },
            Signature {
                arguments: vec![int, int],
                results: ResultContract::Returns(vec![int]),
            },
        ];
        wire.operations.push(OperationDecl {
            identity: OperationIdentity::PrimOp("-#".into()),
            signature: SignatureId(1),
        });
        wire.expressions.nodes = vec![
            ExprFrame::Return(vec![integer(42)]),
            ExprFrame::Operation {
                operation: OperationId(0),
                arguments: vec![local(if allocate { 22 } else { 10 }), integer(1)],
            },
            ExprFrame::Jump {
                join: JoinId(0),
                arguments: vec![local(11)],
            },
            ExprFrame::Case {
                scrutinee: 1,
                binder: ValueId(11),
                scrutinee_results: ResultContract::Returns(vec![int]),
                kind: CaseKind::Primitive(int),
                alternatives: vec![Alternative {
                    pattern: AlternativePattern::Default,
                    binders: vec![],
                    body: 2,
                }],
            },
        ];
        let next_iteration = if allocate {
            let family = testing::identity("CpuMeasurement", "Counter");
            wire.constructors.push(ConstructorDecl {
                identity: testing::constructor_identity(family.clone(), family.clone()),
                host_id: DataConId(999),
                result_rep: RuntimeRep::LiftedRef,
                tag: 1,
                family_size: 1,
                field_reps: vec![int],
                strict_fields: vec![true],
                layout: CheckedLayout {
                    fields: vec![FieldLayout {
                        rep: int,
                        offset: 0,
                    }],
                    alignment: 8,
                    payload_size: 8,
                    root_mask: vec![false],
                },
            });
            wire.expressions.nodes.extend([
                ExprFrame::Return(vec![local(20)]),
                ExprFrame::Case {
                    scrutinee: 4,
                    binder: ValueId(21),
                    scrutinee_results: ResultContract::Returns(vec![RuntimeRep::LiftedRef]),
                    kind: CaseKind::Algebraic(testing::type_identity(family)),
                    alternatives: vec![Alternative {
                        pattern: AlternativePattern::Constructor(ConstructorId(0)),
                        binders: vec![ValueId(22)],
                        body: 3,
                    }],
                },
                ExprFrame::Let {
                    bindings: Group::NonRecursive(HeapBinding {
                        id: ValueId(20),
                        rhs: HeapRhs::Constructor {
                            constructor: ConstructorId(0),
                            fields: vec![local(10)],
                        },
                    }),
                    body: 5,
                },
            ]);
            6
        } else {
            3
        };
        // The wire requires child-before-parent order even for branches. Join
        // references provide the backedge without cyclic expression indices.
        let counter = wire.expressions.nodes.len();
        wire.expressions
            .nodes
            .push(ExprFrame::Return(vec![local(10)]));
        let loop_body = wire.expressions.nodes.len();
        wire.expressions.nodes.push(ExprFrame::Case {
            scrutinee: counter,
            binder: ValueId(12),
            scrutinee_results: ResultContract::Returns(vec![int]),
            kind: CaseKind::Primitive(int),
            alternatives: vec![
                Alternative {
                    pattern: AlternativePattern::Literal(ScalarLiteral::Int {
                        bits: 64,
                        bytes: 0_i64.to_be_bytes().to_vec(),
                    }),
                    binders: vec![],
                    body: 0,
                },
                Alternative {
                    pattern: AlternativePattern::Default,
                    binders: vec![],
                    body: next_iteration,
                },
            ],
        });
        let initial_jump = wire.expressions.nodes.len();
        wire.expressions.nodes.push(ExprFrame::Jump {
            join: JoinId(0),
            arguments: vec![local(1)],
        });
        let entry_body = wire.expressions.nodes.len();
        wire.expressions.nodes.push(ExprFrame::LetJoins {
            bindings: Group::Recursive(vec![JoinBinding {
                id: JoinId(0),
                signature: SignatureId(0),
                parameters: vec![ValueId(10)],
                body: loop_body,
            }]),
            body: initial_jump,
        });
        wire.bindings = vec![top(0, 0, vec![ValueId(1)], entry_body)];
        compile(wire)
    }

    fn measurement_thread_cpu_ns() -> u64 {
        let mut value = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // An independent observation, not the accounting budget's own meter.
        let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut value) };
        assert_eq!(
            status,
            0,
            "thread CPU clock unavailable: {}",
            std::io::Error::last_os_error()
        );
        u64::try_from(value.tv_sec)
            .unwrap()
            .checked_mul(1_000_000_000)
            .unwrap()
            .checked_add(u64::try_from(value.tv_nsec).unwrap())
            .unwrap()
    }

    fn measured_cpu_call(
        machine: &mut PreparedMachine<'_>,
        program: ProgramId,
        iterations: u64,
    ) -> (u64, u64, u64) {
        let wall = std::time::Instant::now();
        let cpu = measurement_thread_cpu_ns();
        let result = machine
            .run_entry(
                program,
                ValueId(0),
                &[iterations],
                PreparedCallOptions {
                    observation_budget: 10,
                    collect_before_observation: false,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let cpu_ns = measurement_thread_cpu_ns().checked_sub(cpu).unwrap();
        let wall_ns = u64::try_from(wall.elapsed().as_nanos()).unwrap();
        assert!(matches!(
            result.values.as_slice(),
            [tidepool_bridge::HaskellValue::Lit(
                tidepool_repr::Literal::LitInt(42)
            )]
        ));
        (wall_ns, cpu_ns, result.collections)
    }

    fn measure_cpu_cutoff(
        code: &std::sync::Arc<CompiledProgram>,
        machine_options: PreparedMachineOptions,
        fixture: &str,
        interval: u16,
        iterations: u64,
    ) {
        use crate::execution_cpu::{CpuAccountingFailure, ExecutionCpuBudget};
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let mut overshoots = Vec::new();
        for repetition in 0..3 {
            let (mut machine, id) =
                PreparedMachine::new_shared(code.clone(), machine_options).unwrap();
            let state = machine.machine.clone();
            state.with_test_cpu_poll_interval(interval, || {
                let _ = measured_cpu_call(&mut machine, id, iterations);
                let budget = Arc::new(ExecutionCpuBudget::new(Duration::from_millis(10)).unwrap());
                machine.set_invocation_cpu_budget(Some(budget.clone()));
                let wall = Instant::now();
                let cpu = measurement_thread_cpu_ns();
                let result = machine.run_entry(id, ValueId(0), &[iterations], PreparedCallOptions {
                    observation_budget: 10, collect_before_observation: false,
                }, RealmId::ROOT);
                let cpu_ns = measurement_thread_cpu_ns().checked_sub(cpu).unwrap();
                let wall_ns = u64::try_from(wall.elapsed().as_nanos()).unwrap();
                let Err(ExecutionError::Runtime(failure)) = result else {
                    panic!("finite measured workload must exceed the short CPU allowance");
                };
                assert_eq!(failure.disposition, crate::machine_state::MachineDisposition::Reusable);
                let crate::host_fns::RuntimeError::CpuAccounting(CpuAccountingFailure::Exceeded(first)) = failure.cause else {
                    panic!("cutoff must be the typed CPU refusal");
                };
                let total = budget.snapshot();
                let overshoot = total.consumed_ns.checked_sub(total.limit_ns).unwrap();
                assert!(total.consumed_ns >= first.consumed_ns);
                assert_eq!(machine.handle_count(), 0);
                overshoots.push(overshoot);
                // A short next entry has far fewer polls than every sweep
                // cadence: mandatory entry/final sampling must still charge it.
                let next_budget = Arc::new(ExecutionCpuBudget::new(Duration::from_secs(3600)).unwrap());
                machine.set_invocation_cpu_budget(Some(next_budget.clone()));
                let _ = measured_cpu_call(&mut machine, id, 1);
                let next = next_budget.snapshot();
                assert!(next.consumed_ns > 0);
                assert_eq!(next_budget.failure(), None);
                eprintln!("cpu-budget-cutoff fixture={fixture} interval={interval} repetition={repetition} iterations={iterations} limit_ns={} first_cutoff_ns={} charged_after_unwind_ns={} overshoot_ns={overshoot} wall_ns={wall_ns} thread_cpu_ns={cpu_ns} next_result=42 next_charged_ns={}",
                    total.limit_ns, first.consumed_ns, total.consumed_ns, next.consumed_ns);
            });
        }
        overshoots.sort_unstable();
        eprintln!("cpu-budget-cutoff-summary fixture={fixture} interval={interval} repetitions=3 overshoot_median_ns={} overshoot_max_ns={}", overshoots[1], overshoots[2]);
        // Observed cooperative overshoot is not a hard latency bound; an
        // indivisible native operation or collector can finish between samples.
    }

    #[test]
    #[ignore = "manual CPU-accounting overhead observation; run with --run-ignored only --no-capture"]
    fn execution_cpu_budget_paired_overhead() {
        measure_cpu_budget_intervals(&[256], 9, true, false);
    }

    #[test]
    #[ignore = "manual CPU-accounting cadence sweep; run with --run-ignored only --no-capture"]
    fn execution_cpu_budget_interval_sweep() {
        measure_cpu_budget_intervals(&[256, 4096, 32768], 5, false, true);
    }

    fn measure_cpu_budget_intervals(
        intervals: &[u16],
        pairs: usize,
        diagnostics: bool,
        cutoff: bool,
    ) {
        use crate::execution_cpu::{test_cpu_clock_reads, with_test_cpu_clock, ExecutionCpuBudget};
        use std::sync::Arc;
        use std::time::Duration;
        fn median(mut values: Vec<f64>) -> f64 {
            values.sort_by(f64::total_cmp);
            values[values.len() / 2]
        }
        for allocate in [false, true] {
            let fixture = if allocate {
                "allocating_countdown"
            } else {
                "scalar_countdown"
            };
            let code = Arc::new(cpu_measurement_program(allocate));
            let machine_options = PreparedMachineOptions {
                nursery_bytes: 64 * 1024,
            };
            // Calibration, installation and warmup are outside every reported interval.
            let (mut calibration, id) =
                PreparedMachine::new_shared(code.clone(), machine_options).unwrap();
            let mut iterations = if allocate { 10_000 } else { 1_000_000 };
            for _ in 0..4 {
                let (_, cpu_ns, _) = measured_cpu_call(&mut calibration, id, iterations);
                if cpu_ns >= 150_000_000 || iterations == 100_000_000 {
                    break;
                }
                iterations = ((u128::from(iterations) * 200_000_000)
                    .div_ceil(u128::from(cpu_ns.max(1))))
                .min(100_000_000) as u64;
            }
            drop(calibration);
            for &interval in intervals {
                let mut off_wall = Vec::new();
                let mut on_wall = Vec::new();
                let mut off_cpu = Vec::new();
                let mut on_cpu = Vec::new();
                let mut pair_cpu_percent = Vec::new();
                let mut pair_wall_percent = Vec::new();
                let mut synthetic_wall = Vec::new();
                let mut synthetic_cpu = Vec::new();
                let mut synthetic_minus_off_percent = Vec::new();
                let mut real_minus_synthetic_percent = Vec::new();
                for pair in 0..pairs {
                    let mut times = [(0, 0); 2];
                    for active in if pair % 2 == 0 {
                        [false, true]
                    } else {
                        [true, false]
                    } {
                        let (mut machine, id) =
                            PreparedMachine::new_shared(code.clone(), machine_options).unwrap();
                        if active {
                            machine.set_invocation_cpu_budget(Some(Arc::new(
                                ExecutionCpuBudget::new(Duration::from_secs(3600)).unwrap(),
                            )));
                        }
                        let state = machine.machine.clone();
                        let (wall_ns, cpu_ns, collections) =
                            state.with_test_cpu_poll_interval(interval, || {
                                let _ = measured_cpu_call(&mut machine, id, iterations);
                                measured_cpu_call(&mut machine, id, iterations)
                            });
                        if allocate {
                            assert!(collections > 0, "allocating fixture must execute actual GC");
                        }
                        times[usize::from(active)] = (wall_ns, cpu_ns);
                        eprintln!("cpu-budget-sample fixture={fixture} interval={interval} pair={pair} active={active} iterations={iterations} result=42 wall_ns={wall_ns} thread_cpu_ns={cpu_ns} collections={collections}");
                    }
                    let [(wall_off, cpu_off), (wall_on, cpu_on)] = times;
                    off_wall.push(wall_off as f64);
                    on_wall.push(wall_on as f64);
                    off_cpu.push(cpu_off as f64);
                    on_cpu.push(cpu_on as f64);
                    pair_cpu_percent.push(100.0 * (cpu_on as f64 / cpu_off as f64 - 1.0));
                    pair_wall_percent.push(100.0 * (wall_on as f64 / wall_off as f64 - 1.0));

                    if diagnostics {
                        // Keep the real off/on pair adjacent and unchanged. This third
                        // arm diagnoses its cost; it is never an acceptance baseline.
                        let (mut machine, id) =
                            PreparedMachine::new_shared(code.clone(), machine_options).unwrap();
                        let diagnostic_budget =
                            Arc::new(ExecutionCpuBudget::new(Duration::from_secs(3600)).unwrap());
                        machine.set_invocation_cpu_budget(Some(diagnostic_budget.clone()));
                        let ((wall_ns, cpu_ns, collections), clock_reads) = machine
                            .machine
                            .clone()
                            .with_test_cpu_poll_interval(interval, || {
                                with_test_cpu_clock(&[Ok(0)], || {
                                    let _ = measured_cpu_call(&mut machine, id, iterations);
                                    let before = test_cpu_clock_reads();
                                    let observed = measured_cpu_call(&mut machine, id, iterations);
                                    (observed, test_cpu_clock_reads() - before)
                                })
                            });
                        assert!(clock_reads > 0);
                        assert_eq!(diagnostic_budget.snapshot().consumed_ns, 0);
                        if allocate {
                            assert!(collections > 0, "diagnostic fixture must execute actual GC");
                        }
                        synthetic_wall.push(wall_ns as f64);
                        synthetic_cpu.push(cpu_ns as f64);
                        synthetic_minus_off_percent
                            .push(100.0 * (cpu_ns as f64 / cpu_off as f64 - 1.0));
                        real_minus_synthetic_percent
                            .push(100.0 * (cpu_on as f64 - cpu_ns as f64) / cpu_off as f64);
                        eprintln!("cpu-budget-diagnostic fixture={fixture} interval={interval} pair={pair} clock=constant_zero iterations={iterations} result=42 wall_ns={wall_ns} thread_cpu_ns={cpu_ns} collections={collections} accounting_clock_reads={clock_reads}");
                    }
                }
                eprintln!("cpu-budget-summary fixture={fixture} interval={interval} pairs={pairs} iterations={iterations} off_wall_median_ns={} on_wall_median_ns={} off_cpu_median_ns={} on_cpu_median_ns={} paired_cpu_median_percent={} paired_wall_median_percent={}",
                median(off_wall), median(on_wall), median(off_cpu), median(on_cpu), median(pair_cpu_percent), median(pair_wall_percent));
                if diagnostics {
                    eprintln!("cpu-budget-diagnostic-summary fixture={fixture} interval={interval} pairs={pairs} iterations={iterations} synthetic_wall_median_ns={} synthetic_cpu_median_ns={} synthetic_minus_off_cpu_median_percent={} real_minus_synthetic_cpu_median_percent={}",
                median(synthetic_wall), median(synthetic_cpu), median(synthetic_minus_off_percent), median(real_minus_synthetic_percent));
                }
                if cutoff {
                    measure_cpu_cutoff(&code, machine_options, fixture, interval, iterations);
                }
            }
        }
        // This isolates enabled accounting from disabled accounting in CURRENT
        // code, not overhead against prechange code without the poll/depth branch.
        // The synthetic arm retains countdown/sample/atomic-check work but adds
        // its test-clock branch and charges zero deltas. Its meter is independent
        // libc thread CPU time; real-minus-synthetic is only a clock-path estimate,
        // not exact syscall attribution or evidence of a production optimization.
        // Neither an ordinary-test threshold nor an end-to-end performance claim.
    }

    #[test]
    #[ignore = "manual compilation cost observation; run with --run-ignored only --no-capture"]
    fn foreign_dispatch_cost_on_freer_artifact() {
        let pinned = tidepool_test_data::prepared_resources::read_target(
            "TIDEPOOL_FREER_RESUME_FIXTURE_DIR",
            "freerResumeEntries",
        );
        let (label, owned) = match std::env::var_os("TIDEPOOL_COST_ARTIFACT") {
            Some(path) => (
                path.to_string_lossy().into_owned(),
                Some(std::fs::read(&path).expect("read TIDEPOOL_COST_ARTIFACT")),
            ),
            None => ("freer-resume".to_owned(), None),
        };
        let bytes = owned.as_deref().unwrap_or(&pinned);
        let envelope = testing::envelope();
        let requirements = ProgramRequirements {
            schema_version: envelope.schema_version,
            projection_profile: envelope.projection_profile,
            toolchain: envelope.toolchain,
            execution_abi_version: envelope.execution_abi_version,
            target: envelope.target,
        };
        let prepared = parse_program(bytes, &requirements, DecodeLimits::default()).unwrap();
        let linked = link_program(prepared, &MachineImports::default()).unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_test_writer()
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let started = std::time::Instant::now();
            let program = CompiledProgram::compile(&linked).unwrap();
            eprintln!(
                "{label}: {} callable offers, total compile {:?}",
                program.callables.len(),
                started.elapsed()
            );
        });
    }
}
