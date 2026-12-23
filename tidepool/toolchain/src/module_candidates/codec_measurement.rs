//! Opt-in measurements of current candidate lookup rows and their immutable
//! dependencies. Inputs must come from a production cache of the same version.

use super::*;
use std::time::Instant;

fn buffers(record: &Record) -> serde_json::Value {
    let original = record.verified();
    serde_json::json!({
        "endpoint": {"bytes": record.endpoint.len(), "sha256": sha(&record.endpoint)},
        "products": {"bytes": original.product_bytes().len(), "sha256": sha(original.product_bytes())},
        "interface": {"bytes": original.interface_bytes().len(), "sha256": sha(original.interface_bytes())},
        "package_imports": {"bytes": original.package_imports_bytes().len(), "sha256": sha(original.package_imports_bytes())},
        "certification": {"bytes": original.certification_bytes().len(), "sha256": sha(original.certification_bytes())},
        "module_version_hex": hex(&record.data.original.module_version),
    })
}

#[test]
#[ignore = "requires retained record path and output path"]
fn retained_record_codec_measurement() {
    let path = PathBuf::from(std::env::var_os("TIDEPOOL_CODEC_INPUT").expect("retained input"));
    let output = PathBuf::from(std::env::var_os("TIDEPOOL_CODEC_OUTPUT").expect("output"));
    let record = read_record_path(&path).expect("current bounded record");
    let file = fs::read(&path).unwrap();
    assert_eq!(encode_record_checked(&record).unwrap(), file);
    let header = read_header(&mut fs::File::open(&path).unwrap()).unwrap();
    let identity = buffers(&record);
    let mut rows = Vec::new();
    for round in 0..=10 {
        let started = Instant::now();
        let encoded = shared_evidence::encode_record(&record).unwrap();
        let encode_ns = started.elapsed().as_nanos();
        let decode_started = Instant::now();
        let decoded: RecordData = ciborium::de::from_reader(encoded.as_slice()).unwrap();
        let decode_ns = decode_started.elapsed().as_nanos();
        assert_eq!(RecordHeader::for_record(&decoded.recipe, &encoded), header);
        assert_eq!(decoded.original, record.data.original);
        assert_eq!(decoded.evidence, record.data.evidence);
        rows.push(serde_json::json!({"round":round,"encode_ns":encode_ns,"decode_ns":decode_ns,"payload_bytes":encoded.len()}));
    }
    fs::write(output, serde_json::to_vec_pretty(&serde_json::json!({
        "input":path,"input_sha256":sha(&file),
        "retained_payload_sha256":header.payload_sha256,"retained_payload_bytes":header.payload_len,
        "unit":record.unit,"module":record.module,"original_buffers":identity,
        "record_version":RECORD_VERSION,
        "scope":"Lookup row codec only. Excludes framing and dependency reads.",
        "first_timed_round":0,"warm_timed_rounds":10,"rounds":rows
    })).unwrap()).unwrap();
}

/// Retained production bytes exercise the same normalized framing used by
/// certification, candidate publication and deployment export.
#[test]
#[ignore = "requires retained Core candidate and output path"]
fn retained_core_publication_framing_identity() {
    let path =
        PathBuf::from(std::env::var_os("TIDEPOOL_PUBLICATION_INPUT").expect("retained Core input"));
    let output =
        PathBuf::from(std::env::var_os("TIDEPOOL_PUBLICATION_OUTPUT").expect("identity output"));
    let record = read_record_path(&path).expect("authenticated bounded current record");
    assert_eq!(record.module, "Tidepool.Effects.Core");
    let requirements = crate::prepared_artifact::production_requirements().unwrap();
    let verified = record.verified();
    let original = tidepool_repr::execution_schema::parse_module_products_with_framing(
        verified.product_bytes(),
        &requirements,
        product_decode_limits(),
    )
    .unwrap();
    assert_eq!(original.len(), 1);
    assert_eq!(original[0].framing(), verified.product_bytes());
    let identity = buffers(&record);
    let mut rows = Vec::new();
    let value: Value = ciborium::de::from_reader(verified.product_bytes()).unwrap();
    let fields = value.as_array().unwrap();
    let core_row = &fields[2].as_array().unwrap()[0];
    let unrelated = Value::Array(vec![
        Value::Text("unrelated".into()),
        Value::Text("Unrelated".into()),
        Value::Bytes(vec![0x43]),
        Value::Array(vec![]),
    ]);
    let mut combined = Vec::new();
    ciborium::ser::into_writer(&("TPMOD", 1u64, [core_row, &unrelated]), &mut combined).unwrap();
    let mut widened = vec![0x98, 3, 0x78, 5];
    widened.extend_from_slice(b"TPMOD");
    widened.extend_from_slice(&[0x18, 1, 0x98, 1, 0x98, 4]);
    assert_eq!(record.unit, "main");
    widened.extend_from_slice(&[0x78, 4]);
    widened.extend_from_slice(b"main");
    for field in &core_row.as_array().unwrap()[1..] {
        ciborium::ser::into_writer(field, &mut widened).unwrap();
    }
    for (case, bytes) in [
        ("original", verified.product_bytes()),
        ("nonminimal_definite_widths", &widened),
        ("unrelated_module", &combined),
    ] {
        let products = tidepool_repr::execution_schema::parse_module_products_with_framing(
            bytes,
            &requirements,
            product_decode_limits(),
        )
        .unwrap();
        assert_eq!(products[0].product(), original[0].product());
        assert_eq!(products[0].framing(), original[0].framing());
        let version = record
            .version(
                verified.interface_bytes(),
                products[0].framing(),
                verified.package_imports_bytes(),
            )
            .unwrap();
        assert_eq!(version.0, record.data.original.module_version);
        rows.push(
            serde_json::json!({"case":case,"aggregate_bytes":bytes.len(),
            "owners":products.len(),"core_singleton_bytes":products[0].framing().len(),
            "core_singleton_sha256":sha(products[0].framing()),"module_version_hex":hex(&version.0)}),
        );
    }
    fs::write(output, serde_json::to_vec_pretty(&serde_json::json!({
        "input":path,"input_sha256":sha(&fs::read(&path).unwrap()),
        "original_buffers":identity,"cases":rows,
        "scope":"Byte identity and original ownership only; no compiler or runtime latency claim"
    })).unwrap()).unwrap();
}

/// The old inline proof format is accepted only by this opt-in retained fixture.
#[test]
#[ignore = "requires current producer directory, expected owner count, and report path"]
fn retained_shared_evidence_inventory_measurement() {
    let input = PathBuf::from(
        std::env::var_os("TIDEPOOL_SHARED_EVIDENCE_INPUT").expect("retained producer directory"),
    );
    let expected: usize = std::env::var("TIDEPOOL_SHARED_EVIDENCE_EXPECTED_OWNERS")
        .expect("expected owners")
        .parse()
        .unwrap();
    assert!(expected > 0);
    let report =
        PathBuf::from(std::env::var_os("TIDEPOOL_SHARED_EVIDENCE_REPORT").expect("report output"));
    let mut paths = Vec::new();
    for shard in fs::read_dir(&input).unwrap() {
        let shard = shard.unwrap().path();
        let name = shard.file_name().unwrap().to_string_lossy();
        if shard.is_dir() && name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            for entry in fs::read_dir(shard).unwrap() {
                let path = entry.unwrap().path();
                if path
                    .extension()
                    .is_some_and(|extension| extension == "cbor")
                {
                    paths.push(path);
                }
            }
        }
    }
    paths.sort();
    assert_eq!(paths.len(), expected);
    let requirements = crate::prepared_artifact::production_requirements().unwrap();
    let mut lookup_bytes = 0u64;
    let mut delivery_bytes = 0u64;
    let mut proof_references = 0usize;
    let mut unique_proofs = BTreeMap::new();
    let mut owners = Vec::new();
    let mut groups = Vec::new();
    let mut symbols = BTreeSet::new();
    let mut globals = BTreeSet::new();
    let mut binder_references = 0usize;
    let mut global_references = 0usize;
    let mut referenced_graphs = BTreeMap::new();
    let mut endpoint = None;
    let mut include = None;
    for path in &paths {
        let record = read_record_path(path).unwrap();
        assert_eq!(record_dir(&record.endpoint), input);
        assert_eq!(
            encode_record_checked(&record).unwrap(),
            fs::read(path).unwrap()
        );
        let identity = buffers(&record);
        let (reference, proof) = shared_evidence::encode_evidence(&record.evidence).unwrap();
        assert_eq!(reference, record.data.evidence);
        unique_proofs.insert(sha(&proof), proof.len());
        proof_references += proof.len();
        lookup_bytes += read_header(&mut fs::File::open(path).unwrap())
            .unwrap()
            .payload_len;
        let delivery = &record.data.original;
        delivery_bytes += delivery.product_bytes
            + delivery.certification_bytes
            + delivery.interface().interface_bytes
            + delivery.interface().package_imports_bytes;
        if let Some(graph) = &delivery.execution_source {
            referenced_graphs.insert(graph.sha256, graph.bytes);
        }
        let verified = record.verified();
        assert!(record.evidence.valid(&record.target_source));
        let product =
            CandidateProduct::decode_product(verified.product_bytes(), &requirements).unwrap();
        for group in &product.groups {
            let inventory = group_inventory(group);
            let fields = inventory.as_array().unwrap();
            for binder in fields[1].as_array().unwrap() {
                let mut bytes = Vec::new();
                ciborium::ser::into_writer(binder, &mut bytes).unwrap();
                symbols.insert(bytes);
                binder_references += 1;
            }
            for global in fields[2].as_array().unwrap() {
                let mut bytes = Vec::new();
                ciborium::ser::into_writer(global, &mut bytes).unwrap();
                globals.insert(bytes);
                let mut symbol = Vec::new();
                ciborium::ser::into_writer(&global.as_array().unwrap()[0], &mut symbol).unwrap();
                symbols.insert(symbol);
                global_references += 1;
            }
            groups.push(inventory);
        }
        if let Some(expected) = &endpoint {
            assert_eq!(expected, &record.endpoint);
        } else {
            endpoint = Some(record.endpoint.clone());
        }
        if let Some(expected) = &include {
            assert_eq!(expected, &record.include);
        } else {
            include = Some(record.include.clone());
        }
        owners.push(serde_json::json!({"module":record.module,"identity":identity,"proof_storage_sha256":serde_json::to_value(reference).unwrap()}));
    }
    let endpoint = endpoint.unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let include = include.unwrap();
    let selected =
        ordinary_records(&endpoint, &include, true).expect("production aggregate read fits");
    assert_eq!(selected.len(), expected);
    let mut group_wire = Vec::new();
    ciborium::ser::into_writer(&Value::Array(groups.clone()), &mut group_wire).unwrap();
    let referenced_graph_bytes: u64 = referenced_graphs.values().sum();
    let symbol_indices: BTreeMap<_, _> = symbols
        .iter()
        .enumerate()
        .map(|(index, bytes)| (bytes.clone(), index))
        .collect();
    let global_indices: BTreeMap<_, _> = globals
        .iter()
        .enumerate()
        .map(|(index, bytes)| (bytes.clone(), index))
        .collect();
    let encoded = |value: &Value| {
        let mut bytes = Vec::new();
        ciborium::ser::into_writer(value, &mut bytes).unwrap();
        bytes
    };
    let symbol_table = Value::Array(
        symbols
            .iter()
            .map(|bytes| ciborium::de::from_reader(bytes.as_slice()).unwrap())
            .collect(),
    );
    let global_table = Value::Array(
        globals
            .iter()
            .map(|bytes| {
                let value: Value = ciborium::de::from_reader(bytes.as_slice()).unwrap();
                let mut fields = value.as_array().unwrap().clone();
                fields[0] = Value::Integer((symbol_indices[&encoded(&fields[0])] as u64).into());
                Value::Array(fields)
            })
            .collect(),
    );
    let indexed_groups = Value::Array(
        groups
            .iter()
            .map(|group| {
                let fields = group.as_array().unwrap();
                Value::Array(vec![
                    fields[0].clone(),
                    Value::Array(
                        fields[1]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|binder| {
                                Value::Integer((symbol_indices[&encoded(binder)] as u64).into())
                            })
                            .collect(),
                    ),
                    Value::Array(
                        fields[2]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|global| {
                                Value::Integer((global_indices[&encoded(global)] as u64).into())
                            })
                            .collect(),
                    ),
                ])
            })
            .collect(),
    );
    let indexed_inventory_bytes = encoded(&Value::Array(vec![
        symbol_table,
        global_table,
        indexed_groups,
    ]))
    .len();
    let trace_path = report.with_extension("selection.log");
    let subscriber = RetainedMeasurementSubscriber(trace_path);
    let selection = tracing::subscriber::with_default(subscriber, || {
        select_records_inner(
            &endpoint,
            &include,
            scratch.path(),
            selected,
            Some(&ExactCandidateContext::new(
                BTreeSet::new(),
                BTreeSet::new(),
            )),
        )
    });
    let selection = selection.expect("bounded compact production inventory offer");
    let selection_owners = selection.by_owner.len();
    assert_eq!(
        selection_owners, expected,
        "all original production owners are offered"
    );
    let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
    let manifest_path = selection
        .materialize(&mut resources)
        .expect("candidate transport")
        .expect("fixture within manifest bound");
    let manifest_bytes = fs::read(&manifest_path).unwrap();
    assert!(manifest_bytes.len() <= MANIFEST_LIMIT);
    let manifest: Value = ciborium::de::from_reader(manifest_bytes.as_slice()).unwrap();
    let fields = manifest.as_array().unwrap();
    assert_eq!(fields.len(), 8);
    assert_eq!(fields[1].as_text(), Some("12"));
    let symbol_rows = fields[2].as_array().unwrap().len();
    let global_rows = fields[3].as_array().unwrap().len();
    assert_eq!(symbol_rows, symbols.len());
    assert_eq!(global_rows, globals.len());
    assert_eq!(fields[4].as_array().unwrap().len(), selection_owners);
    let distinct_proof_bytes: usize = unique_proofs.values().sum();
    let charged = lookup_bytes + delivery_bytes + distinct_proof_bytes as u64;
    assert!(charged <= PAYLOAD_LIMIT as u64);
    fs::write(report, serde_json::to_vec_pretty(&serde_json::json!({
        "scope":"Current candidate lookup rows and logical input charges. Excludes compiler execution.",
        "record_version":RECORD_VERSION,"record_count":paths.len(),"payload_bytes":lookup_bytes,"delivery_bytes":delivery_bytes,
        "logical_proof_bytes":proof_references,"unique_proofs":unique_proofs.len(),"unique_proof_bytes":distinct_proof_bytes,
        "charged_payload_bytes":charged,"payload_limit":PAYLOAD_LIMIT,"production_records_recovered":expected,"production_selection_owners":selection_owners,
        "group_rows":groups.len(),"group_inventory_cbor_bytes":group_wire.len(),"unique_symbols":symbols.len(),"unique_full_globals":globals.len(),
        "binder_references":binder_references,"global_references":global_references,"unique_symbol_cbor_bytes":symbols.iter().map(Vec::len).sum::<usize>(),
        "unique_global_cbor_bytes":globals.iter().map(Vec::len).sum::<usize>(),"referenced_graphs":referenced_graphs.len(),"referenced_graph_bytes":referenced_graph_bytes,
        "indexed_inventory_model_bytes":indexed_inventory_bytes,
        "actual_manifest_version":12,"actual_manifest_bytes":manifest_bytes.len(),
        "actual_shared_symbol_rows":symbol_rows,"actual_shared_global_rows":global_rows,
        "manifest_limit":MANIFEST_LIMIT,"owners":owners
    })).unwrap()).unwrap();
}

struct RetainedMeasurementSubscriber(PathBuf);
impl tracing::Subscriber for RetainedMeasurementSubscriber {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Fields(BTreeMap<String, String>);
        impl tracing::field::Visit for Fields {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0.insert(field.name().into(), format!("{value:?}"));
            }
        }
        let mut fields = Fields(BTreeMap::new());
        event.record(&mut fields);
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0)
            .unwrap();
        serde_json::to_writer(&mut file, &fields.0).unwrap();
        use std::io::Write;
        file.write_all(b"\n").unwrap();
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
