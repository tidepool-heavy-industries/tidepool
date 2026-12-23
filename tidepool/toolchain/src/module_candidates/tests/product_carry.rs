use super::*;
use crate::module_candidates::product_decode_observer::DecodeCounter;
use tidepool_repr::execution_schema::{testing, Atom, ExprFrame, Group, ScalarLiteral};

#[test]
fn ordinary_selection_decodes_once_and_refuses_corrupt_products() {
    let root = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let record = candidate_fixture(root.path(), "Library");
    let include = record.include.clone();
    let original = record.verified();
    let bytes = original.product_bytes();
    let owner = original.certification().owner().clone();
    let expected = RawModuleProduct {
        unit: "u".into(),
        module: "Library".into(),
        interface: b"u:Library".to_vec(),
        groups: vec![],
    };
    let counter = DecodeCounter::new();
    let selected =
        select_records(b"endpoint", &include, scratch.path(), vec![record.clone()]).unwrap();
    assert_eq!(counter.count(), 1);
    assert_eq!(selected.by_owner.len(), 1);
    let bundle = &selected.by_owner[&("u".into(), "Library".into())];
    assert_eq!(bundle.product.bytes(), bytes);
    assert_eq!(bundle.product.decoded(), &expected);
    assert_eq!(bundle.owner, owner);

    let mut invalid = record;
    invalid.data.original.product_sha256[0] ^= 0xff;
    let omitted = select_records(b"endpoint", &include, scratch.path(), vec![invalid]).unwrap();
    assert_eq!(
        counter.count(),
        1,
        "a corrupt content address must fail before native decoding"
    );
    assert!(omitted.by_owner.is_empty());
}

fn authored_product(
    unit: String,
    module: String,
    interface: Vec<u8>,
    ordinal: u32,
    literal: i64,
    with_group: bool,
) -> RawModuleProduct {
    let groups = if with_group {
        let mut wire = testing::wire_program();
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!("minimal fixture has one nonrecursive binding")
        };
        top.identity.unit = unit.clone();
        top.identity.module = module.clone();
        wire.expressions.nodes[0] = ExprFrame::Return(vec![Atom::Scalar(ScalarLiteral::Int {
            bits: 64,
            bytes: literal.to_be_bytes().to_vec(),
        })]);
        vec![testing::projected_group(wire, ordinal).unwrap()]
    } else {
        vec![]
    };
    RawModuleProduct {
        unit,
        module,
        interface,
        groups,
    }
}

proptest! {
    #![proptest_config(catalog_config())]

    #[test]
    fn generated_candidate_products_preserve_exact_bytes_and_authored_groups(
        unit in "[a-z][a-z0-9]{0,7}",
        module in "[A-Z][A-Za-z0-9]{0,7}",
        interface in prop::collection::vec(any::<u8>(), 1..65),
        ordinal in 0u32..128,
        literal in any::<i64>(),
        with_group in any::<bool>(),
        wide_header in any::<bool>(),
    ) {
        let expected = authored_product(unit, module, interface, ordinal, literal, with_group);
        let mut bytes = tidepool_test_data::prepared_encode::encode_module_products(
            std::slice::from_ref(&expected),
        );
        if wide_header {
            prop_assert_eq!(bytes[0], 0x83);
            bytes.splice(..1, [0x98, 3]);
        }
        let counter = DecodeCounter::new();
        let carrier = CandidateProduct::decode(bytes.clone()).unwrap();
        prop_assert_eq!(counter.count(), 1);
        prop_assert_eq!(carrier.bytes(), bytes.as_slice());
        prop_assert_eq!(carrier.decoded(), &expected);

        let mut trailing = bytes;
        trailing.push(0);
        prop_assert!(CandidateProduct::decode(trailing).is_none());
        prop_assert_eq!(counter.count(), 2);

        let empty = tidepool_test_data::prepared_encode::encode_module_products(&[]);
        prop_assert!(CandidateProduct::decode(empty).is_none());
        prop_assert_eq!(counter.count(), 3);

        let other = authored_product(
            format!("{}-other", expected.unit),
            expected.module.clone(),
            expected.interface.clone(),
            ordinal,
            literal,
            with_group,
        );
        let multiple = tidepool_test_data::prepared_encode::encode_module_products(&[expected, other]);
        prop_assert!(CandidateProduct::decode(multiple).is_none());
        prop_assert_eq!(counter.count(), 4);
    }
}

#[test]
fn native_census_transport_preserves_issued_bytes_after_scratch_removal() {
    use std::os::unix::fs::FileExt;
    for transport in [
        CandidateInputTransport::DurableFiles,
        CandidateInputTransport::OwnedArena,
    ] {
        let root = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let record = candidate_fixture(root.path(), "Library");
        let original = record.verified();
        let expected = original.certification_bytes();
        let expected_sha: [u8; 32] = Sha256::digest(&expected).into();
        let include = record.include.clone();
        let selected = select_records_inner_with_transport(
            b"endpoint",
            &include,
            scratch.path(),
            vec![record],
            None,
            transport,
        )
        .unwrap();
        let mut resources = tidepool_extract_cmd::CompilerInputResources::default();
        let manifest_path = selected
            .materialize(&mut resources)
            .expect("candidate transport")
            .expect("fixture within manifest bound");
        let manifest: Value =
            ciborium::de::from_reader(fs::read(&manifest_path).unwrap().as_slice()).unwrap();
        let fields = manifest.as_array().unwrap();
        assert_eq!(fields[1].as_text(), Some("12"));
        let row = fields[4].as_array().unwrap()[0].as_array().unwrap();
        let census = row[16].as_array().unwrap();
        assert_eq!(census[0].as_text(), Some("native-census"));
        assert_eq!(census[2].as_text(), Some(sha(&expected).as_str()));
        let path = PathBuf::from(census[1].as_text().unwrap());
        let product = PathBuf::from(row[13].as_text().unwrap());
        let acquisition = fields[7].as_array().unwrap();
        let captured = if acquisition[0].as_text() == Some("fresh-files") {
            assert_eq!(fs::read(&path).unwrap(), expected);
            assert_eq!(fs::read(&product).unwrap(), original.product_bytes());
            let mut builder =
                crate::owned_input_arena::OwnedInputArenaBuilder::new(32 << 20).unwrap();
            let pending = builder.append(&fs::read(&path).unwrap()).unwrap();
            let captured = builder.finish().unwrap().issue_slice(pending).unwrap();
            (
                captured.compiler_file_lease(),
                captured.offset(),
                captured.len(),
                None,
            )
        } else {
            assert_eq!(acquisition[0].as_text(), Some("continue-originals"));
            for alias in [&path, &product] {
                assert_eq!(
                    fs::metadata(alias).unwrap_err().kind(),
                    std::io::ErrorKind::NotFound
                );
            }
            let images = acquisition[2].as_array().unwrap();
            let parts = images[0].as_array().unwrap()[4].as_array().unwrap();
            let part = parts
                .iter()
                .map(|part| part.as_array().unwrap())
                .find(|part| part[0].as_text() == Some("census"))
                .unwrap();
            assert_eq!(part[1], census[1]);
            assert_eq!(part[2], census[2]);
            let location = part[5].as_array().unwrap();
            let arena_index: usize = location[0].as_integer().unwrap().try_into().unwrap();
            let offset: u64 = location[1].as_integer().unwrap().try_into().unwrap();
            let length: u64 = part[3].as_integer().unwrap().try_into().unwrap();
            assert_eq!(length, expected.len() as u64);
            assert_eq!(part[2].as_text(), Some(sha(&expected).as_str()));
            let endpoint = acquisition[1].as_array().unwrap()[arena_index]
                .as_array()
                .unwrap()[0]
                .as_text()
                .unwrap();
            assert!(resources.file_count() > 0);
            (
                Arc::new(fs::File::open(endpoint).unwrap()),
                offset,
                length,
                Some(PathBuf::from(endpoint)),
            )
        };
        fs::remove_dir_all(scratch.path()).unwrap();
        assert!(!path.exists());
        let (file, offset, length, request_endpoint) = captured;
        drop(resources);
        // Diagnostic runs may retain manifest files; the transport descriptor
        // must close independently of those files and the selected inventory.
        if let Some(endpoint) = request_endpoint {
            assert_eq!(
                fs::metadata(endpoint).unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
        }
        let mut actual = vec![0; length as usize];
        file.read_exact_at(&mut actual, offset).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(<[u8; 32]>::from(Sha256::digest(&actual)), expected_sha);
        assert_eq!(
            selected.by_owner[&("u".into(), "Library".into())]
                .product
                .census_bytes()
                .as_ref(),
            expected
        );
    }
}
