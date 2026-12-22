use super::*;
use crate::prepared_program::RunOptions;
use std::sync::Weak;
use tidepool_repr::execution_schema::{testing, *};

const REUSED: &[u8] = b"portable-literal";
const NEW: &[u8] = b"image-only-literal";

fn linked(wire: WireProgram) -> LinkedProgram {
    link_program(testing::prepare(wire).unwrap(), &MachineImports::default()).unwrap()
}

fn byte_program(module: &str, unrelated: Option<Vec<u8>>) -> LinkedProgram {
    let mut wire = testing::wire_program();
    wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Address]);
    wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(1)))]);
    for (index, bytes) in std::iter::once(REUSED.to_vec())
        .chain(unrelated)
        .enumerate()
    {
        wire.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity(module, &format!("bytes{index}")),
            binding: HeapBinding {
                id: ValueId(index as u32 + 1),
                rhs: HeapRhs::Bytes(bytes),
            },
        }));
    }
    linked(wire)
}

fn reader_program() -> LinkedProgram {
    let mut wire = testing::wire_program();
    wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Word(64)]);
    wire.signatures.push(Signature {
        arguments: vec![RuntimeRep::Address, RuntimeRep::Int(64)],
        results: ResultContract::Returns(vec![RuntimeRep::Word(64)]),
    });
    wire.operations.push(OperationDecl {
        identity: OperationIdentity::PrimOp("indexCharOffAddr#".into()),
        signature: SignatureId(1),
    });
    wire.expressions.nodes[0] = ExprFrame::Operation {
        operation: OperationId(0),
        arguments: vec![
            Atom::Scalar(ScalarLiteral::Bytes(REUSED.to_vec())),
            Atom::Scalar(ScalarLiteral::Int {
                bits: 64,
                bytes: vec![0; 8],
            }),
        ],
    };
    wire.bindings.push(Group::NonRecursive(TopBinding {
        identity: testing::identity("PortableReader", "newBytes"),
        binding: HeapBinding {
            id: ValueId(1),
            rhs: HeapRhs::Bytes(NEW.to_vec()),
        },
    }));
    linked(wire)
}

fn options() -> PreparedMachineOptions {
    PreparedMachineOptions {
        nursery_bytes: RunOptions::default().nursery_bytes,
    }
}

fn source_and_image() -> (
    PreparedMachine<'static>,
    Arc<CompiledProgram>,
    Weak<[u8]>,
    usize,
) {
    let unrelated = vec![0xa5; 1 << 20];
    let (mut source, _) = PreparedMachine::new(
        CompiledProgram::compile(&byte_program("SourceLiterals", Some(unrelated.clone()))).unwrap(),
        options(),
    )
    .unwrap();
    let pool = source.machine.interned_bytes();
    let unrelated_owner = Arc::downgrade(pool.get(&unrelated).unwrap());
    let reused_address = pool.get(REUSED).unwrap().as_ptr() as usize;
    drop(pool);

    let image = Arc::new(source.compile_for_install(&reader_program()).unwrap());
    assert_eq!(
        image.bytes.get(REUSED).unwrap().as_ptr() as usize,
        reused_address
    );
    assert!(image.bytes.get(NEW).is_some());
    assert!(
        image.bytes.get(&unrelated).is_none(),
        "image owns only used literals"
    );
    (source, image, unrelated_owner, reused_address)
}

fn receiver() -> PreparedMachine<'static> {
    PreparedMachine::new(
        CompiledProgram::compile(&byte_program("ReceiverLiterals", None)).unwrap(),
        options(),
    )
    .unwrap()
    .0
}

fn assert_installed_reader(
    receiver: &mut PreparedMachine<'_>,
    id: ProgramId,
    image: &CompiledProgram,
    reused_address: usize,
) {
    let fresh_address = image.bytes.get(NEW).unwrap().as_ptr() as usize;
    let pool = receiver.machine.interned_bytes();
    assert_ne!(pool.get(REUSED).unwrap().as_ptr() as usize, reused_address);
    assert_eq!(pool.read_range(reused_address, REUSED.len()), Some(REUSED));
    assert_eq!(pool.read_range(fresh_address, NEW.len()), Some(NEW));
    drop(pool);
    let result = receiver
        .run_entry(
            id,
            ValueId(0),
            &[],
            PreparedCallOptions {
                observation_budget: RunOptions::default().observation_budget,
                collect_before_observation: true,
            },
            RealmId::ROOT,
        )
        .unwrap();
    assert!(matches!(result.values.as_slice(),
        [HaskellValue::Lit(tidepool_repr::Literal::LitWord(value))] if *value == u64::from(REUSED[0])));
}

#[test]
fn shared_image_admits_reused_and_new_literal_addresses_without_retaining_source_pool() {
    let (source, image, unrelated_owner, reused_address) = source_and_image();
    drop(source);
    assert!(unrelated_owner.upgrade().is_none());
    let mut receiver = receiver();
    let id = receiver
        .install_shared(Arc::clone(&image), ImportBindings::new())
        .unwrap();
    assert_installed_reader(&mut receiver, id, &image, reused_address);
    drop(image);

    let token = receiver.quiesce().unwrap();
    let retired = receiver.collect_major(token).unwrap();
    assert!(retired.programs.contains(&id));
    assert_eq!(
        receiver.machine.resolve_literal_bytes(|pool| pool
            .read_range(reused_address, REUSED.len())
            .map(<[u8]>::to_vec)),
        Some(REUSED.to_vec()),
        "escaped addresses outlive the image on the destination machine"
    );
}

#[test]
fn interrupted_literal_parcel_keeps_images_and_releases_the_undelivered_handle() {
    let (mut source, image, _, _) = source_and_image();
    let source_id = source.install_shared(image, ImportBindings::new()).unwrap();
    let entry = source.retain_top(source_id, ValueId(0)).unwrap();
    let parcel = source.export_parcel(entry).unwrap();
    assert_eq!(parcel.images().len(), 1);
    let retry = source.export_parcel(entry).unwrap();
    drop(source);

    let mut receiver = receiver();
    interrupt_installation(|| {
        receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
    });
    assert_eq!(receiver.programs.retained.len(), 2);
    assert_eq!(receiver.handle_count(), 0);
    // The receiver's original image and the imported one are both unpinned.
    let retired = receiver.collect_major(receiver.quiesce().unwrap()).unwrap();
    assert_eq!(retired.programs.len(), 2);
    assert_eq!(receiver.handle_count(), 0);
    let imported = receiver.import_parcel(retry, RealmId::ROOT).unwrap();
    assert!(receiver.release(imported.value));
}

#[test]
fn parcel_image_admits_reused_literal_after_source_machine_drop() {
    let (mut source, image, unrelated_owner, reused_address) = source_and_image();
    let source_id = source
        .install_shared(Arc::clone(&image), ImportBindings::new())
        .unwrap();
    let entry = source.retain_top(source_id, ValueId(0)).unwrap();
    let parcel = source.export_parcel(entry).unwrap();
    assert_eq!(parcel.images().len(), 1);
    drop(source);
    assert!(unrelated_owner.upgrade().is_none());

    let mut receiver = receiver();
    let crate::prepared_program::ImportedParcel { value: arrived, .. } =
        receiver.import_parcel(parcel, RealmId::ROOT).unwrap();
    let id = receiver
        .programs
        .retained
        .iter()
        .find_map(|(&id, installed)| {
            std::ptr::eq(installed.program.get(), image.as_ref()).then_some(id)
        })
        .unwrap();
    assert_installed_reader(&mut receiver, id, &image, reused_address);
    assert!(receiver.release(arrived));
}

#[test]
fn repeated_literals_allocate_payload_once_across_plan_publish_and_snapshot() {
    use crate::binding_table::cost_tests::measure;
    use crate::machine_state::MachineState;
    use crate::prepared_program::{plan::ProgramPlan, DescriptorInterner};
    let costs = |size: usize| {
        let mut wire = testing::wire_program();
        let mut value = vec![0x41; size];
        // Distinguish embedded and trailing payload NULs from the implicit terminator.
        value[1] = 0;
        value[size - 1] = 0;
        for id in 1..=64 {
            wire.bindings.push(Group::NonRecursive(TopBinding {
                identity: testing::identity("Repeated", &format!("bytes{id}")),
                binding: HeapBinding {
                    id: ValueId(id),
                    rhs: HeapRhs::Bytes(value.clone()),
                },
            }));
        }
        let program = linked(wire);
        let machine = MachineState::new();
        let plan = |program: &LinkedProgram| {
            ProgramPlan::new(
                program.prepared().definitions(),
                &mut DescriptorInterner::default(),
                &machine.interned_bytes(),
                &Default::default(),
            )
            .unwrap()
            .bytes
        };

        let mut image = None;
        let cold = measure(|| image = Some(plan(&program))).1.requested_bytes();
        let image = image.unwrap();
        assert_eq!(image.storage_entries(), 1);
        let retained = image.get(&value).unwrap();
        let address = retained.as_ptr() as usize;
        assert_eq!(image.logical_suffix(address), Some(value.as_slice()));
        assert_eq!(retained.len(), size + 1);
        assert_eq!(retained[size], 0);
        let install = measure(|| {
            machine.absorb_interned_bytes(image.allocations());
        })
        .1
        .requested_bytes();
        let snapshot = machine.interned_bytes();
        let warm = measure(|| {
            let reused = plan(&program);
            assert!(Arc::ptr_eq(reused.get(&value).unwrap(), retained));
        })
        .1
        .requested_bytes();
        let delta = plan(&byte_program("Delta", None));
        let extend = measure(|| {
            machine.absorb_interned_bytes(delta.allocations());
        })
        .1
        .requested_bytes();
        assert!(snapshot.get(REUSED).is_none());
        assert!(machine.interned_bytes().get(REUSED).is_some());
        [cold, install, warm, extend]
    };
    // Exclude one-time initialization, then hold the binding inventory
    // fixed and grow its one distinct literal.
    costs(32);
    let [cold, install, warm, extend] = costs(32);
    let growth = 64 * 1024;
    let larger = costs(32 + growth);
    eprintln!("literal_allocated_bytes size=32 cold={cold} install={install} warm={warm} extend={extend} size=65568 phases={larger:?}");
    assert_eq!(
        larger,
        [cold + growth as u64, install, warm, extend],
        "allocated bytes for planning, publication, warm planning and snapshot extension"
    );
}
