use ciborium::value::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tidepool_repr::execution_schema::ModuleOfferEligibility::{FinalStage, IntermediateStage};
use tidepool_repr::execution_schema::{
    testing, DecodeLimits, InventoryDecodeLimits, InventoryOperation, ModuleProductBodyCache,
    ModuleProductOffer, ParseError, ProgramRequirements,
};

fn requirements() -> ProgramRequirements {
    let envelope = testing::envelope();
    ProgramRequirements {
        schema_version: envelope.schema_version,
        projection_profile: envelope.projection_profile,
        toolchain: envelope.toolchain,
        execution_abi_version: envelope.execution_abi_version,
        target: envelope.target,
    }
}

fn row(unit: &str, module: &str, interface: &[u8], groups: &[Vec<u8>]) -> Value {
    Value::Array(vec![
        Value::Text(unit.into()),
        Value::Text(module.into()),
        Value::Bytes(interface.into()),
        Value::Array(groups.iter().cloned().map(Value::Bytes).collect()),
    ])
}

fn inventory(rows: Vec<Value>) -> Vec<u8> {
    let mut bytes = Vec::new();
    ciborium::ser::into_writer(
        &(
            "TPMOD",
            tidepool_repr::execution_schema::MODULE_PRODUCTS_VERSION,
            rows,
        ),
        &mut bytes,
    )
    .unwrap();
    bytes
}

fn singleton_size(row: &Value) -> usize {
    inventory(vec![row.clone()]).len()
}

fn limits(max_bytes: usize, max_module_bytes: usize) -> InventoryDecodeLimits {
    InventoryDecodeLimits {
        max_bytes,
        max_module_bytes,
        program: DecodeLimits::default(),
        max_work: 1 << 20,
    }
}

#[test]
fn several_original_owners_can_exceed_one_module_bound() {
    let first = row("unit", "First", &[1; 8], &[]);
    let second = row("unit", "Second", &[2; 8], &[]);
    let max_module_bytes = singleton_size(&first).max(singleton_size(&second));
    let bytes = inventory(vec![first, second]);
    assert!(bytes.len() > max_module_bytes);

    let products = InventoryOperation::new(limits(bytes.len(), max_module_bytes))
        .parse_module_products(&bytes, &requirements())
        .unwrap();
    assert_eq!(products.len(), 2);
    assert_eq!(products[0].module, "First");
    assert_eq!(products[1].module, "Second");
}

#[test]
fn singleton_module_limit_applies_to_plain_and_framed_decoding() {
    let owner = row("unit", "Large", &[0x42; 32], &[]);
    let bytes = inventory(vec![owner.clone()]);
    let max_module_bytes = singleton_size(&owner) - 1;
    let limits = limits(bytes.len(), max_module_bytes);

    assert!(matches!(
        InventoryOperation::new(limits).parse_module_products(&bytes, &requirements()),
        Err(ParseError::ModuleByteLimit { limit, .. }) if limit == max_module_bytes
    ));
    assert!(matches!(
        InventoryOperation::new(limits)
            .parse_module_products_with_framing(&bytes, &requirements()),
        Err(ParseError::ModuleByteLimit { limit, .. }) if limit == max_module_bytes
    ));
}

#[test]
fn inventory_group_and_operation_limits_refuse_independently() {
    let wire = testing::wire_program();
    let group = testing::projected_group(wire, 0).unwrap();
    let group_bytes = tidepool_test_data::prepared_encode::encode_projected_group(&group);
    let bytes = inventory(vec![row(
        "fixture",
        "Fixture",
        &[0x42],
        std::slice::from_ref(&group_bytes),
    )]);

    let mut group_limited = limits(bytes.len(), bytes.len());
    group_limited.program.max_bytes = group_bytes.len() - 1;
    assert!(matches!(
        InventoryOperation::new(group_limited).parse_module_products(&bytes, &requirements()),
        Err(ParseError::ByteLimit { .. })
    ));

    assert!(matches!(
        InventoryOperation::new(limits(bytes.len() - 1, bytes.len()))
            .parse_module_products(&bytes, &requirements()),
        Err(ParseError::InventoryByteLimit { .. })
    ));

    let mut operation_limited = limits(bytes.len(), bytes.len());
    operation_limited.max_work = 0;
    assert!(matches!(
        InventoryOperation::new(operation_limited).parse_module_products(&bytes, &requirements()),
        Err(ParseError::LimitExceeded("work"))
    ));
}

#[test]
fn inventory_operation_budget_is_cumulative_and_fresh_operations_reset_it() {
    let bytes = inventory(vec![row("unit", "Small", &[0x42], &[])]);
    let requirements = requirements();
    let mut low = 0;
    let mut high = 1 << 20;
    InventoryOperation::new(InventoryDecodeLimits {
        max_bytes: bytes.len(),
        max_module_bytes: bytes.len(),
        max_work: high,
        ..InventoryDecodeLimits::default()
    })
    .parse_module_products(&bytes, &requirements)
    .expect("generous bounded fixture budget must admit");
    while low + 1 < high {
        let middle = low + (high - low) / 2;
        match InventoryOperation::new(InventoryDecodeLimits {
            max_bytes: bytes.len(),
            max_module_bytes: bytes.len(),
            program: DecodeLimits::default(),
            max_work: middle,
        })
        .parse_module_products(&bytes, &requirements)
        {
            Ok(_) => high = middle,
            Err(ParseError::LimitExceeded("work")) => low = middle,
            Err(error) => panic!("unexpected threshold refusal: {error}"),
        }
    }

    let limits = InventoryDecodeLimits {
        max_bytes: bytes.len(),
        max_module_bytes: bytes.len(),
        program: DecodeLimits::default(),
        max_work: high,
    };
    let operation = InventoryOperation::new(limits);
    operation
        .parse_module_products(&bytes, &requirements)
        .unwrap();
    assert!(matches!(
        operation.parse_module_products(&bytes, &requirements),
        Err(ParseError::LimitExceeded("work"))
    ));
    InventoryOperation::new(limits)
        .parse_module_products(&bytes, &requirements)
        .unwrap();
}

#[test]
fn many_real_rows_validate_and_duplicate_owners_or_group_ordinals_fail() {
    let rows: Vec<_> = (0..129)
        .map(|index| {
            let module = format!("Module{index}");
            let mut wire = testing::wire_program();
            if let tidepool_repr::execution_schema::Group::NonRecursive(top) = &mut wire.bindings[0]
            {
                top.identity.unit = "unit".into();
                top.identity.module = module.clone();
            }
            let group = testing::projected_group(wire, index).unwrap();
            let group_bytes = tidepool_test_data::prepared_encode::encode_projected_group(&group);
            row(
                "unit",
                &module,
                &[index as u8],
                std::slice::from_ref(&group_bytes),
            )
        })
        .collect();
    for count in [127, 128, 129] {
        let bytes = inventory(rows[..count].to_vec());
        let mut policy = limits(bytes.len(), bytes.len());
        // This fixture probes owner cardinality rather than cumulative work.
        // Keep a generous finite budget for all three complete inventories.
        policy.max_work = 32 << 20;
        let products = InventoryOperation::new(policy)
            .parse_module_products(&bytes, &requirements())
            .unwrap();
        assert_eq!(products.len(), count);
    }

    let duplicate_owner = inventory(vec![
        row("unit", "Same", &[1], &[]),
        row("unit", "Same", &[2], &[]),
    ]);
    assert!(matches!(
        InventoryOperation::new(limits(duplicate_owner.len(), duplicate_owner.len()))
            .parse_module_products(&duplicate_owner, &requirements()),
        Err(ParseError::DuplicateDefinition(_))
    ));

    let group = testing::projected_group(testing::wire_program(), 7).unwrap();
    let group_bytes = tidepool_test_data::prepared_encode::encode_projected_group(&group);
    let duplicate_ordinal = inventory(vec![row(
        "fixture",
        "Fixture",
        &[1],
        &[group_bytes.clone(), group_bytes],
    )]);
    assert!(matches!(
        InventoryOperation::new(limits(duplicate_ordinal.len(), duplicate_ordinal.len()))
            .parse_module_products(&duplicate_ordinal, &requirements()),
        Err(ParseError::DuplicateDefinition(reason)) if reason == "original group ordinal"
    ));
}

struct ManifestRow {
    unit: &'static str,
    module: &'static str,
    body: Vec<u8>,
    interface: Vec<u8>,
    groups: Vec<Vec<u8>>,
    coverage: &'static str,
}

fn key(body: &[u8]) -> ([u8; 32], u64) {
    (Sha256::digest(body).into(), body.len() as u64)
}

impl ManifestRow {
    fn new(unit: &'static str, module: &'static str, interface: &[u8], groups: &[Vec<u8>]) -> Self {
        Self {
            unit,
            module,
            body: inventory(vec![row(unit, module, interface, groups)]),
            interface: interface.to_vec(),
            groups: groups.to_vec(),
            coverage: "complete",
        }
    }

    fn key(&self) -> ([u8; 32], u64) {
        key(&self.interface)
    }

    fn descriptor_fields(&self) -> Vec<Value> {
        let (hash, len) = self.key();
        vec![
            Value::Text(self.unit.into()),
            Value::Text(self.module.into()),
            self.coverage.into(),
            Value::Array(vec![len.into(), Value::Bytes(hash.to_vec())]),
            Value::Array(
                self.groups
                    .iter()
                    .map(|body| {
                        let (hash, len) = key(body);
                        let ordinal = ciborium::de::from_reader::<Value, _>(body.as_slice())
                            .ok()
                            .and_then(|v| v.as_array()?.get(2).cloned())
                            .unwrap_or(0.into());
                        Value::Array(vec![ordinal, len.into(), Value::Bytes(hash.to_vec())])
                    })
                    .collect(),
            ),
        ]
    }
}

fn packet(tag: &str, rows: Vec<Value>) -> Vec<u8> {
    let mut bytes = Vec::new();
    ciborium::ser::into_writer(&(tag, 1u64, rows), &mut bytes).unwrap();
    bytes
}

fn manifest(rows: &[&ManifestRow]) -> Vec<u8> {
    packet(
        "TPFRAGMAN",
        rows.iter()
            .map(|row| Value::Array(row.descriptor_fields()))
            .collect(),
    )
}

fn pack(rows: &[&ManifestRow]) -> Vec<u8> {
    let mut seen = std::collections::BTreeSet::new();
    packet(
        "TPFRAGPACK",
        rows.iter()
            .flat_map(|row| std::iter::once(&row.interface).chain(&row.groups))
            .filter(|bytes| seen.insert(key(bytes)))
            .cloned()
            .map(Value::Bytes)
            .collect(),
    )
}

fn operation(policy: InventoryDecodeLimits) -> Arc<InventoryOperation> {
    Arc::new(InventoryOperation::new(policy))
}

#[test]
fn manifest_order_and_pinned_offers_survive_branch_publication() {
    let req = requirements();
    let policy = InventoryDecodeLimits::default();
    let op = || operation(policy);
    let cache = ModuleProductBodyCache::default();
    let offer = || cache.offer(&req, policy, 16).unwrap();
    let group = testing::projected_group(testing::wire_program(), 7).unwrap();
    let group = tidepool_test_data::prepared_encode::encode_projected_group(&group);
    let stable = ManifestRow::new("fixture", "Fixture", &[1], &[group]);
    let left = ManifestRow::new("unit", "Other", &[3], &[]);
    let right = ManifestRow::new("unit", "Other", &[4], &[]);
    let first = [&stable, &left];
    let cold = offer();
    assert_eq!(cold.offered_fragments().len(), 0);
    let base = cold
        .resolve(&manifest(&first), &pack(&first), &req, op(), FinalStage)
        .unwrap();
    assert_eq!(base.reused_groups(), 0);
    assert_eq!(offer().offered_fragments().len(), 0);
    cache.publish(&base).unwrap();

    let pinned = offer();
    let keys = |offer: &ModuleProductOffer| {
        offer
            .offered_fragments()
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(
        keys(&pinned),
        [stable.key(), left.key(), key(&stable.groups[0])].into()
    );
    let capped = cache.offer(&req, policy, 1).unwrap();
    assert_eq!(capped.offered_fragments().len(), 0);
    assert_eq!(
        capped
            .resolve(&manifest(&first), &pack(&first), &req, op(), FinalStage)
            .unwrap()
            .products(),
        base.products()
    );
    // The first new row validates before the second row's malformed group is read.
    let broken = ManifestRow::new("fixture", "Fixture", &[1], &[vec![0xff]]);
    let refusal = op().parse_module_products(&broken.body, &req).unwrap_err();
    let failed = [&right, &broken];
    assert_eq!(
        pinned
            .resolve(
                &manifest(&failed),
                &packet(
                    "TPFRAGPACK",
                    vec![
                        Value::Bytes(right.interface.clone()),
                        Value::Bytes(vec![0xff])
                    ]
                ),
                &req,
                op(),
                FinalStage
            )
            .err(),
        Some(refusal)
    );
    assert_eq!(keys(&offer()), keys(&pinned));
    let branch = [&right, &stable];
    let current = manifest(&branch);
    let mixed = pinned
        .clone()
        .resolve(&current, &pack(&[&right]), &req, op(), FinalStage)
        .unwrap();
    let expected: Vec<_> = branch
        .iter()
        .flat_map(|row| {
            op().parse_module_products_with_framing(&row.body, &req)
                .unwrap()
        })
        .collect();
    assert_eq!(mixed.products(), expected.as_slice());
    assert_eq!(mixed.reused_groups(), 1);
    assert_eq!(mixed.received_fragments(), 1);
    assert_eq!(
        *mixed.manifest_sha256(),
        <[u8; 32]>::from(Sha256::digest(&current))
    );
    assert_eq!(mixed.expanded_len(), right.body.len() + stable.body.len());
    assert_eq!(keys(&offer()), keys(&pinned));
    cache.publish(&mixed).unwrap();
    assert_eq!(
        keys(&offer()),
        [stable.key(), right.key(), key(&stable.groups[0])].into()
    );

    // The old offer still owns both rows, including the one evicted on publication.
    let previous = [&left, &stable];
    let restored = pinned
        .resolve(&manifest(&previous), &pack(&[]), &req, op(), FinalStage)
        .unwrap();
    assert_eq!(restored.products()[0].framing(), left.body.as_slice());
    assert_eq!(restored.products()[1].framing(), stable.body.as_slice());
    assert_eq!(restored.reused_groups(), 1);
    assert_eq!(restored.received_fragments(), 0);
    assert_eq!(
        keys(&offer()),
        [stable.key(), right.key(), key(&stable.groups[0])].into()
    );
}

#[test]
fn offered_module_bodies_obey_current_operation_work_and_group_policy() {
    let req = requirements();
    let group = testing::projected_group(testing::wire_program(), 7).unwrap();
    let group = tidepool_test_data::prepared_encode::encode_projected_group(&group);
    let group_len = group.len();
    let stable = ManifestRow::new("fixture", "Fixture", &[1], &[group]);
    let current = manifest(&[&stable]);
    let full = pack(&[&stable]);
    let empty = pack(&[]);
    let policy = InventoryDecodeLimits::default();
    let cache = ModuleProductBodyCache::default();
    let cold = ModuleProductOffer::default();
    let cold_op = operation(policy);
    let base = cold
        .resolve(&current, &full, &req, cold_op.clone(), FinalStage)
        .unwrap();
    cache.publish(&base).unwrap();
    let pinned = cache.offer(&req, policy, 2).unwrap();
    let warm_op = operation(policy);
    let reused = pinned
        .resolve(&current, &empty, &req, warm_op.clone(), FinalStage)
        .unwrap();
    assert_eq!(reused.reused_groups(), 1);
    assert!(Arc::ptr_eq(reused.operation(), &warm_op));
    assert_eq!(reused.products(), base.products());
    let (spent, _) = cold_op.work_usage().unwrap();
    assert_eq!(warm_op.work_usage().unwrap(), cold_op.work_usage().unwrap());

    for left in [spent / 4, spent / 2, spent * 3 / 4] {
        let cold_op = operation(policy);
        let warm_op = operation(policy);
        for op in [&cold_op, &warm_op] {
            op.charge(policy.max_work - left).unwrap();
        }
        for (offer, bytes, op) in [(&cold, &full, &cold_op), (&pinned, &empty, &warm_op)] {
            assert!(matches!(
                offer.resolve(&current, bytes, &req, Arc::clone(op), FinalStage),
                Err(ParseError::LimitExceeded("work"))
            ));
        }
        assert_eq!(warm_op.work_usage().unwrap(), cold_op.work_usage().unwrap());
    }

    let continuation = |eligibility, remaining| {
        let op = operation(policy);
        op.charge(policy.max_work - remaining).unwrap();
        let next = pinned
            .resolve(&current, &empty, &req, op.clone(), eligibility)
            .and_then(|ready| ready.products()[0].clone().into_product(&op));
        (next.map(|row| row.module), op.work_usage().unwrap())
    };
    for remaining in spent.saturating_sub(128)..=spent + 128 {
        assert_eq!(
            continuation(FinalStage, remaining),
            continuation(IntermediateStage, remaining),
            "only final stage may supply an offer; continuation budget {remaining}"
        );
    }

    // Continuing on the same receiving operation must remain affordable as
    // its available budget increases, even when a next offer can be retained.
    let mut prior_success = false;
    for remaining in spent.saturating_sub(1)..=spent + 256 {
        let op = operation(policy);
        op.charge(policy.max_work - remaining).unwrap();
        let next = pinned
            .resolve(&current, &empty, &req, op.clone(), FinalStage)
            .and_then(|ready| ready.products()[0].clone().into_product(&op));
        assert!(
            !prior_success || next.is_ok(),
            "mandatory continuation lost at {remaining}"
        );
        prior_success = next.is_ok();
    }
    assert!(prior_success);

    let mut tighter = policy;
    tighter.program.max_bytes = group_len - 1;
    assert!(matches!(
        pinned.resolve(&current, &empty, &req, operation(tighter), FinalStage),
        Err(ParseError::Malformed(_))
    ));
    let changed_policy = cache.offer(&req, tighter, 1).unwrap();
    assert_eq!(changed_policy.offered_fragments().len(), 0);
    assert!(
        matches!(changed_policy.resolve(&current, &full, &req, operation(tighter), FinalStage),
        Err(ParseError::ByteLimit { actual, limit }) if actual == group_len && limit + 1 == actual)
    );

    let mut foreign = req.clone();
    foreign.execution_abi_version += 1;
    assert!(matches!(
        pinned.resolve(&current, &empty, &foreign, operation(policy), FinalStage),
        Err(ParseError::Malformed(_))
    ));
    let changed_abi = cache.offer(&foreign, policy, 1).unwrap();
    assert_eq!(changed_abi.offered_fragments().len(), 0);
    let refusal = operation(policy)
        .parse_module_products(&stable.body, &foreign)
        .unwrap_err();
    assert_eq!(
        changed_abi
            .resolve(&current, &full, &foreign, operation(policy), FinalStage)
            .err(),
        Some(refusal)
    );
}

#[test]
fn partial_pack_still_charges_the_expanded_module_inventory() {
    let req = requirements();
    let cache = ModuleProductBodyCache::default();
    let a = ManifestRow::new("unit", "First", &[1; 1024], &[]);
    let b = ManifestRow::new("unit", "Second", &[2; 1024], &[]);
    let expanded = a.body.len() + b.body.len();
    let policy = limits(expanded - 1, b.body.len().max(a.body.len()));
    let op = || operation(policy);
    let initial = cache
        .offer(&req, policy, 2)
        .unwrap()
        .resolve(&manifest(&[&a]), &pack(&[&a]), &req, op(), FinalStage)
        .unwrap();
    cache.publish(&initial).unwrap();
    let pinned = cache.offer(&req, policy, 2).unwrap();
    assert_eq!(
        pinned.offered_fragments().collect::<Vec<_>>(),
        vec![a.key()]
    );
    let current = manifest(&[&a, &b]);
    let partial = pack(&[&b]);
    assert!(current.len() + partial.len() < policy.max_bytes);
    assert!(
        matches!(pinned.resolve(&current, &partial, &req, op(), FinalStage),
        Err(ParseError::InventoryByteLimit { actual, limit }) if actual == expanded && limit == expanded - 1)
    );
    let after = cache.offer(&req, policy, 2).unwrap();
    assert_eq!(after.offered_fragments().collect::<Vec<_>>(), vec![a.key()]);
    assert_eq!(
        after
            .resolve(&manifest(&[&a]), &pack(&[]), &req, op(), FinalStage)
            .unwrap()
            .products(),
        initial.products()
    );
}

#[test]
fn only_canonical_fragments_resolve_the_requested_descriptors() {
    let req = requirements();
    let policy = InventoryDecodeLimits::default();
    let op = || operation(policy);
    let cold = ModuleProductOffer::default();
    let good = ManifestRow::new("unit", "First", &[0x42], &[]);
    let other = ManifestRow::new("unit", "First", &[0x43], &[]);
    let current = manifest(&[&good]);
    let full = pack(&[&good]);
    let empty = pack(&[]);
    let resolve =
        |manifest: &[u8], pack: &[u8]| cold.resolve(manifest, pack, &req, op(), FinalStage);
    assert!(resolve(&manifest(&[]), &empty)
        .unwrap()
        .products()
        .is_empty());
    let valid = resolve(&current, &full).unwrap();
    assert_eq!(valid.products()[0].framing(), good.body.as_slice());
    assert_eq!(valid.full_pack_len(), full.len());
    let mut widened_pack = full.clone();
    assert_eq!(widened_pack[0], 0x83);
    widened_pack.splice(..1, [0x98, 0x03]);
    assert!(
        matches!(resolve(&current, &widened_pack), Err(ParseError::Malformed(detail)) if detail == "noncanonical module pack framing")
    );
    let refused = |manifest: &[u8], pack: &[u8]| {
        assert!(matches!(
            resolve(manifest, pack),
            Err(ParseError::Malformed(_))
        ));
    };
    let mut trailing = full.clone();
    trailing.push(0);
    assert!(matches!(
        resolve(&current, &trailing),
        Err(ParseError::TrailingBytes)
    ));
    assert!(matches!(
        resolve(&current, &full[..full.len() - 1]),
        Err(ParseError::Truncated)
    ));
    refused(
        &current,
        &packet("TPFRAGPACK", vec![Value::Text("wrong wire type".into())]),
    );
    refused(&current, &empty);
    refused(
        &current,
        &packet("TPFRAGPACK", vec![Value::Bytes(good.interface.clone()); 2]),
    );
    assert_eq!(good.body.len(), other.body.len());
    refused(&current, &pack(&[&other]));

    let second = ManifestRow::new("unit", "Third", &[0x44], &[]);
    let both = manifest(&[&good, &second]);
    assert_eq!(
        resolve(&both, &pack(&[&good, &second]))
            .unwrap()
            .products()
            .len(),
        2
    );
    refused(&both, &pack(&[&second, &good]));

    for (field, value) in [
        (2, "selected".into()), // selected slices cannot be empty
        (2, "other".into()),
        (
            3,
            Value::Array(vec![2.into(), Value::Bytes(good.key().0.to_vec())]),
        ),
        (3, Value::Array(vec![1.into(), Value::Bytes(vec![0; 31])])),
    ] {
        let mut descriptor = good.descriptor_fields();
        descriptor[field] = value;
        refused(&packet("TPFRAGMAN", vec![Value::Array(descriptor)]), &full);
    }
    let mut noncanonical = current.clone();
    noncanonical.splice(..1, [0x98, 3]);
    refused(&noncanonical, &full);
    // One shared interface can be referenced by distinct modules, but each
    // owner must still occur exactly once and the pack cannot repeat a body.
    let sibling = ManifestRow::new("unit", "Sibling", &good.interface, &[]);
    let shared = manifest(&[&good, &sibling]);
    let checked = resolve(&shared, &full).unwrap();
    assert_eq!(checked.products().len(), 2);
    assert_eq!(checked.full_pack_len(), full.len());
    assert_eq!(checked.fragment_count(), 1);
    assert_eq!(checked.expanded_len(), good.body.len() + sibling.body.len());
    let mut conflict = sibling.descriptor_fields();
    conflict[3] = Value::Array(vec![2.into(), Value::Bytes(good.key().0.to_vec())]);
    refused(
        &packet(
            "TPFRAGMAN",
            vec![
                Value::Array(good.descriptor_fields()),
                Value::Array(conflict),
            ],
        ),
        &full,
    );

    let cache = ModuleProductBodyCache::default();
    cache.publish(&valid).unwrap();
    let pinned = cache.offer(&req, policy, 2).unwrap();
    assert!(matches!(
        pinned.resolve(&current, &full, &req, op(), FinalStage),
        Err(ParseError::Malformed(_))
    ));
    assert_eq!(
        pinned
            .resolve(&current, &empty, &req, op(), FinalStage)
            .unwrap()
            .products(),
        valid.products()
    );
    assert!(matches!(
        pinned.resolve(
            &manifest(&[&good, &other]),
            &pack(&[&other]),
            &req,
            op(),
            FinalStage
        ),
        Err(ParseError::DuplicateDefinition(_))
    ));
}

#[test]
fn shared_framing_hashes_and_owned_copies_belong_to_the_exact_row() {
    let req = requirements();
    let record = ManifestRow::new("unit", "Delta", &[12, 14, 19], &[]);
    let limits = InventoryDecodeLimits::default();
    let finite = operation(limits)
        .parse_module_products_with_framing(&record.body, &req)
        .unwrap()
        .pop()
        .unwrap();
    let expected_body = key(&record.body).0;
    let expected_interface = <[u8; 32]>::from(Sha256::digest([12, 14, 19]));
    let checked = ModuleProductOffer::default()
        .resolve(
            &manifest(&[&record]),
            &pack(&[&record]),
            &req,
            operation(limits),
            FinalStage,
        )
        .unwrap();
    let world = &checked.products()[0];
    assert_eq!(checked.received_fragments(), 1);
    assert_eq!(world, &finite);
    for row in [world, &finite] {
        assert_eq!(*row.framing_sha256(), expected_body);
        assert_eq!(*row.interface_sha256(), expected_interface);
    }

    let raw_bytes = world.unit.len() + world.module.len() + world.interface.len();
    let raw_budget = || {
        operation(InventoryDecodeLimits {
            max_work: raw_bytes,
            ..limits
        })
    };
    assert_eq!(
        world.clone().into_product(&raw_budget()).unwrap(),
        *world.product()
    );
    assert!(matches!(
        world.clone().into_parts(&raw_budget()),
        Err(ParseError::LimitExceeded("work"))
    ));

    let empty_budget = operation(InventoryDecodeLimits {
        max_work: 0,
        ..limits
    });
    assert!(matches!(
        world.clone().into_parts(&empty_budget),
        Err(ParseError::LimitExceeded("work"))
    ));
    let (unshared, bytes) = finite.into_parts(&empty_budget).unwrap();
    assert_eq!(unshared, *world.product());
    assert_eq!(bytes, record.body);
    let enough = operation(limits);
    assert_eq!(
        world.clone().into_parts(&enough).unwrap(),
        (unshared, bytes)
    );
    assert!(enough.work_usage().unwrap().0 >= world.framing().len() + 3);
}

#[test]
fn omitted_later_rows_charge_the_receiving_operation_in_manifest_order() {
    let req = requirements();
    let limits = InventoryDecodeLimits::default();
    let first = ManifestRow::new("unit", "First", &[42; 6], &[]);
    let later = ManifestRow::new("unit", "Later", &[43; 16], &[]);
    let cache = ModuleProductBodyCache::default();
    let cold = ModuleProductOffer::default();
    let base = cold
        .resolve(
            &manifest(&[&later]),
            &pack(&[&later]),
            &req,
            operation(limits),
            FinalStage,
        )
        .unwrap();
    cache.publish(&base).unwrap();
    let digest_offer = cache.offer(&req, limits, 2).unwrap();
    let current = manifest(&[&first, &later]);
    let full = pack(&[&first, &later]);
    let partial = pack(&[&first]);
    let complete_op = operation(limits);
    cold.resolve(&current, &full, &req, complete_op.clone(), FinalStage)
        .unwrap();
    let spent = complete_op.work_usage().unwrap().0;
    for remaining in 0..spent {
        let run = |offer: &ModuleProductOffer, pack: &[u8]| {
            let op = operation(limits);
            op.charge(limits.max_work - remaining).unwrap();
            let result = offer
                .resolve(&current, pack, &req, op.clone(), FinalStage)
                .map(|ready| (*ready.manifest_sha256(), ready.products().len()));
            (result, op.work_usage().unwrap())
        };
        assert_eq!(
            run(&digest_offer, &partial),
            run(&cold, &full),
            "remaining {remaining}"
        );
    }
}

#[test]
fn sparse_transfer_obeys_the_full_canonical_pack_byte_ceiling() {
    let req = requirements();
    // The complete pack crosses the CBOR 23/24-element array head boundary.
    let names = [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R",
        "S", "T", "U", "V", "W", "X",
    ];
    let all: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| ManifestRow::new("unit", name, &vec![i as u8; 235 + i], &[]))
        .collect();
    assert_eq!((all[0].body.len(), all[1].body.len()), (255, 256));
    let refs: Vec<_> = all.iter().collect();
    let complete_manifest = manifest(&refs);
    let complete_pack = pack(&refs);
    let full_inventory = complete_manifest.len() + complete_pack.len();
    let partial = pack(&refs[1..]);
    assert!(partial.len() < complete_pack.len());
    for max_bytes in [full_inventory - 1, full_inventory] {
        let policy = limits(max_bytes, 1024);
        let cache = ModuleProductBodyCache::default();
        let cold = ModuleProductOffer::default();
        let seed = cold
            .resolve(
                &manifest(&refs[..1]),
                &pack(&refs[..1]),
                &req,
                operation(policy),
                FinalStage,
            )
            .unwrap();
        cache.publish(&seed).unwrap();
        let pinned = cache.offer(&req, policy, 1).unwrap();
        let resolve = |offer: &ModuleProductOffer, pack: &[u8]| {
            offer
                .resolve(
                    &complete_manifest,
                    pack,
                    &req,
                    operation(policy),
                    FinalStage,
                )
                .map(|result| result.full_pack_len())
        };
        let actual = resolve(&pinned, &partial);
        assert_eq!(actual, resolve(&cold, &complete_pack));
        if max_bytes < full_inventory {
            assert!(
                matches!(actual, Err(ParseError::InventoryByteLimit { actual, limit }) if actual == full_inventory && limit == max_bytes)
            );
        } else {
            assert_eq!(actual.unwrap(), complete_pack.len());
        }
    }
}

#[test]
fn retained_fragments_reconstruct_bounded_singletons_without_reencoding() {
    use tidepool_repr::execution_schema::ModuleProductCoverage::{Complete, Selected};
    let interface = vec![1; 256];
    let groups = vec![vec![2; 23], vec![3; 24], vec![4; 65536]];
    for (coverage, tag) in [(Complete, "TPMOD"), (Selected, "TPSLICE")] {
        let expected = packet(tag, vec![row("u", "M", &interface, &groups)]);
        let op = operation(limits(expected.len(), expected.len()));
        let borrowed = op.framing_groups(&expected).unwrap();
        let mut out = op
            .framing_writer(coverage, "u", "M", &interface, borrowed.len())
            .unwrap();
        for (bytes, group) in borrowed.iter().zip(&groups) {
            assert_eq!(*bytes, group);
            assert!(expected.as_ptr_range().contains(&bytes.as_ptr()));
            out.append(bytes).unwrap();
        }
        assert!(out.append(&[7]).is_err());
        assert_eq!(out.finish().unwrap(), expected);
        assert!(op
            .framing_writer(coverage, "u", "M", &interface, 1)
            .unwrap()
            .finish()
            .is_err());
        let small = operation(limits(expected.len(), expected.len() - 1));
        assert!(matches!(
            small.framing_groups(&expected),
            Err(ParseError::ModuleByteLimit { .. })
        ));
        let mut out = small
            .framing_writer(coverage, "u", "M", &interface, 3)
            .unwrap();
        out.append(&groups[0]).unwrap();
        out.append(&groups[1]).unwrap();
        assert!(matches!(
            out.append(&groups[2]),
            Err(ParseError::ModuleByteLimit { .. })
        ));
        let mut noncanonical = expected.clone();
        noncanonical.splice(0..1, [0x98, 3]);
        let full = operation(InventoryDecodeLimits::default());
        assert!(full.framing_groups(&noncanonical).is_err());
        assert!(full
            .framing_groups(&expected[..expected.len() - 1])
            .is_err());
        assert_eq!(
            full.framing_groups(&[expected.as_slice(), &[0]].concat())
                .unwrap_err(),
            ParseError::TrailingBytes
        );
    }
    let op = operation(InventoryDecodeLimits::default());
    assert!(op
        .framing_writer(Selected, "u", "M", &interface, 0)
        .is_err());
    assert_eq!(
        op.framing_writer(Complete, "u", "M", &interface, 0)
            .unwrap()
            .finish()
            .unwrap(),
        inventory(vec![row("u", "M", &interface, &[])])
    );
}

#[test]
fn selected_groups_move_between_inventories_without_reframing_or_reissuing_coverage() {
    use tidepool_repr::execution_schema::{Group, ModuleProductCoverage};
    let group = |name: &str, ordinal| {
        let mut wire = testing::wire_program();
        let Group::NonRecursive(binding) = &mut wire.bindings[0] else {
            unreachable!()
        };
        binding.identity.occurrence = name.to_owned();
        tidepool_test_data::prepared_encode::encode_projected_group(
            &testing::projected_group(wire, ordinal).unwrap(),
        )
    };
    let a = group("a", 7);
    let b = group("b", 2);
    let selected = |groups: &[Vec<u8>]| {
        let mut result = ManifestRow::new("fixture", "Fixture", &[42], groups);
        result.coverage = "selected";
        result
    };
    let req = requirements();
    let policy = InventoryDecodeLimits::default();
    let cache = ModuleProductBodyCache::default();
    let offer = || cache.offer(&req, policy, 8).unwrap();
    let accept = |row: &ManifestRow, pack: &[u8]| {
        offer()
            .resolve(&manifest(&[row]), pack, &req, operation(policy), FinalStage)
            .unwrap()
    };
    let one = selected(std::slice::from_ref(&a));
    let first = accept(&one, &pack(&[&one]));
    cache.publish(&first).unwrap();
    let pin = offer();
    assert_eq!(pin.offered_fragments().len(), 2);
    let both = selected(&[a.clone(), b.clone()]);
    let extra = packet("TPFRAGPACK", vec![Value::Bytes(b.clone())]);
    let next = accept(&both, &extra);
    assert_eq!(next.received_fragments(), 1);
    assert_eq!(next.reused_groups(), 1);
    assert_eq!(next.full_pack_len(), pack(&[&both]).len());
    let earlier = first.products()[0].group_fragment(0).unwrap();
    let row = &next.products()[0];
    let reused = row.group_fragment(0).unwrap();
    assert!(std::ptr::eq(earlier.1, reused.1));
    assert_eq!(*reused.2, key(&a).0);
    assert_eq!(reused.0.original_ordinal(), 7);
    assert_eq!(row.coverage(), ModuleProductCoverage::Selected);
    assert_eq!(row.group_fragment(1).unwrap().1, b);
    assert_eq!(
        row.framing(),
        packet(
            "TPSLICE",
            vec![self::row("fixture", "Fixture", &[42], &both.groups)]
        )
    );
    cache.publish(&next).unwrap();
    let empty = pack(&[]);
    let complete = ManifestRow::new("fixture", "Fixture", &[42], &[b.clone(), a.clone()]);
    let reordered = accept(&complete, &empty);
    assert_eq!(
        reordered.products()[0].coverage(),
        ModuleProductCoverage::Complete
    );
    assert_eq!(reordered.reused_groups(), 2);
    assert_eq!(reordered.products()[0].framing(), complete.body);
    assert_eq!(
        reordered.products()[0]
            .group_fragment(0)
            .unwrap()
            .0
            .original_ordinal(),
        2
    );
    let miss = |row: &ManifestRow, pack: &[u8]| {
        offer().resolve(&manifest(&[row]), pack, &req, operation(policy), FinalStage)
    };
    let renamed = ManifestRow::new("fixture", "Wrong", &[42], std::slice::from_ref(&a));
    assert!(matches!(
        miss(&renamed, &empty),
        Err(ParseError::InvalidReference(_))
    ));
    let duplicate = selected(&[a.clone(), a.clone()]);
    assert!(matches!(
        miss(&duplicate, &empty),
        Err(ParseError::DuplicateDefinition(_))
    ));
    let conflict = group("a", 3);
    let same_binder = selected(&[a.clone(), conflict.clone()]);
    assert!(matches!(
        miss(
            &same_binder,
            &packet("TPFRAGPACK", vec![Value::Bytes(conflict)])
        ),
        Err(ParseError::InvalidReference(_))
    ));
    let mut wrong_ordinal = one.descriptor_fields();
    wrong_ordinal[4].as_array_mut().unwrap()[0]
        .as_array_mut()
        .unwrap()[0] = 2.into();
    assert!(matches!(
        offer().resolve(
            &packet("TPFRAGMAN", vec![Value::Array(wrong_ordinal)]),
            &empty,
            &req,
            operation(policy),
            FinalStage
        ),
        Err(ParseError::Malformed(_))
    ));
    let narrowed = accept(&selected(std::slice::from_ref(&b)), &empty);
    cache.publish(&narrowed).unwrap();
    assert_eq!(offer().offered_fragments().len(), 2);
    assert!(!offer().offered_fragments().any(|k| k == key(&a)));
    assert!(pin
        .resolve(
            &manifest(&[&one]),
            &empty,
            &req,
            operation(policy),
            FinalStage
        )
        .is_ok());
}

#[test]
fn shared_fragment_bytes_never_supply_implicit_group_authority() {
    let req = requirements();
    let group = testing::projected_group(testing::wire_program(), 7).unwrap();
    let canonical = tidepool_test_data::prepared_encode::encode_projected_group(&group);
    let mut widened = vec![0x98, 19];
    widened.extend_from_slice(&canonical[1..]);
    let policy = InventoryDecodeLimits::default();
    let cache = ModuleProductBodyCache::default();
    let offer = || cache.offer(&req, policy, 8).unwrap();
    // An interface can contain arbitrary bytes. Offering them must not skip
    // the first TPGRP validation, even when a digest and length match.
    for bytes in [&canonical, &vec![0xff]] {
        let as_interface = ManifestRow::new("unit", "Other", bytes, &[]);
        let seed = ModuleProductOffer::default()
            .resolve(
                &manifest(&[&as_interface]),
                &pack(&[&as_interface]),
                &req,
                operation(policy),
                FinalStage,
            )
            .unwrap();
        cache.publish(&seed).unwrap();
        let as_group = ManifestRow::new("fixture", "Fixture", &[1], std::slice::from_ref(bytes));
        let inline = packet("TPFRAGPACK", vec![Value::Bytes(vec![1])]);
        let restored = offer().resolve(
            &manifest(&[&as_group]),
            &inline,
            &req,
            operation(policy),
            FinalStage,
        );
        if bytes == &canonical {
            let product = restored.unwrap();
            assert_eq!(product.reused_groups(), 0);
            cache.publish(&product).unwrap();
            let different =
                ManifestRow::new("fixture", "Fixture", &[1], std::slice::from_ref(&widened));
            let manifest = manifest(&[&different]);
            assert!(offer()
                .resolve(&manifest, &pack(&[]), &req, operation(policy), FinalStage)
                .is_err());
            let fresh = offer()
                .resolve(
                    &manifest,
                    &packet("TPFRAGPACK", vec![Value::Bytes(widened.clone())]),
                    &req,
                    operation(policy),
                    FinalStage,
                )
                .unwrap();
            assert_eq!(fresh.reused_groups(), 0);
            assert_eq!(fresh.products()[0].framing(), different.body);
            assert_eq!(
                *fresh.products()[0].group_fragment(0).unwrap().2,
                key(&widened).0
            );
        } else {
            assert!(restored.is_err());
        }
    }
}

#[test]
fn physical_deduplication_cannot_hide_a_logical_inventory_overrun() {
    let first = ManifestRow::new("unit", "A", &[1; 512], &[]);
    let second = ManifestRow::new("unit", "B", &first.interface, &[]);
    let rows = [&first, &second];
    let body = pack(&rows);
    let manifest = manifest(&rows);
    let expanded = first.body.len() + second.body.len();
    let logical =
        manifest.len() + packet("TPFRAGPACK", vec![Value::Bytes(first.interface.clone()); 2]).len();
    assert!(manifest.len() + body.len() < expanded && expanded < logical);
    let req = requirements();
    let resolve = |limit| {
        ModuleProductOffer::default().resolve(
            &manifest,
            &body,
            &req,
            operation(limits(limit, first.body.len())),
            FinalStage,
        )
    };
    assert!(
        matches!(resolve(expanded-1),Err(ParseError::InventoryByteLimit{actual,..}) if actual==expanded)
    );
    assert!(
        matches!(resolve(logical-1),Err(ParseError::InventoryByteLimit{actual,..}) if actual==logical)
    );
    let result = resolve(logical).unwrap();
    assert_eq!(result.expanded_len(), expanded);
    assert_eq!(result.received_fragments(), 1);
    assert_eq!(result.full_pack_len(), body.len());
}
