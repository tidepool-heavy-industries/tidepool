//! Accepted encodings and refusal precedence through the public decoder.
use ciborium::value::Value;
use tidepool_repr::execution_schema::*;

fn encoded(value: &Value) -> Vec<u8> {
    let mut bytes = Vec::new();
    ciborium::ser::into_writer(value, &mut bytes).unwrap();
    bytes
}
fn fixture() -> (Value, PreparedProgram, ProgramRequirements) {
    let wire = testing::wire_program();
    let expected = testing::prepare(wire.clone()).unwrap();
    let e = wire.envelope.clone();
    let requirements = ProgramRequirements {
        schema_version: e.schema_version,
        projection_profile: e.projection_profile,
        toolchain: e.toolchain,
        execution_abi_version: e.execution_abi_version,
        target: e.target,
    };
    let bytes = tidepool_test_data::prepared_encode::encode_wire_program(&wire);
    (
        ciborium::de::from_reader(bytes.as_slice()).unwrap(),
        expected,
        requirements,
    )
}
fn fields(value: &mut Value) -> &mut Vec<Value> {
    let Value::Array(fields) = value else {
        panic!("fixture root")
    };
    fields
}
fn number(value: u64) -> Value {
    Value::Integer(value.into())
}
fn big(tag: u64, bytes: Vec<u8>) -> Value {
    Value::Tag(tag, Box::new(Value::Bytes(bytes)))
}
fn widened(value: &Value, output: &mut Vec<u8>) {
    fn head(major: u8, argument: u64, out: &mut Vec<u8>) {
        out.push((major << 5) | 27);
        out.extend_from_slice(&argument.to_be_bytes());
    }
    match value {
        Value::Integer(value) => {
            let n = i128::from(*value);
            if n >= 0 {
                head(0, n as u64, output);
            } else {
                head(1, (-1 - n) as u64, output);
            }
        }
        Value::Array(values) => {
            head(4, values.len() as u64, output);
            for value in values {
                widened(value, output);
            }
        }
        Value::Text(value) => {
            head(3, value.len() as u64, output);
            output.extend_from_slice(value.as_bytes());
        }
        Value::Bytes(value) => {
            head(2, value.len() as u64, output);
            output.extend_from_slice(value);
        }
        Value::Bool(value) => output.extend_from_slice(&[0xf8, if *value { 21 } else { 20 }]),
        Value::Null => output.extend_from_slice(&[0xf8, 22]),
        other => panic!("unexpected fixture {other:?}"),
    }
}
#[test]
fn nonminimal_definite_widths_preserve_typed_program_semantics() {
    // Independent typed construction, not merely a matching writer round trip.
    let (value, expected, requirements) = fixture();
    let mut bytes = Vec::new();
    widened(&value, &mut bytes);
    assert_eq!(
        parse_program(&bytes, &requirements, DecodeLimits::default()).unwrap(),
        expected
    );
}
#[test]
fn positive_bignum_magnitudes_preserve_accepted_unsigned_values() {
    let (value, expected, requirements) = fixture();
    for magnitude in [vec![], vec![0], vec![0; 16]] {
        let mut variant = value.clone();
        fields(&mut variant)[12] = big(2, magnitude);
        assert_eq!(
            parse_program(&encoded(&variant), &requirements, DecodeLimits::default()).unwrap(),
            expected
        );
    }
    let mut padded = vec![0; 16];
    padded[15] = SCHEMA_VERSION as u8;
    for magnitude in [
        vec![SCHEMA_VERSION as u8],
        vec![0, SCHEMA_VERSION as u8],
        padded,
    ] {
        let mut variant = value.clone();
        fields(&mut variant)[1] = big(2, magnitude);
        assert_eq!(
            parse_program(&encoded(&variant), &requirements, DecodeLimits::default()).unwrap(),
            expected
        );
    }
}
#[test]
fn signed_float_tagged_and_oversized_unsigned_forms_are_refused() {
    let (value, _, requirements) = fixture();
    for replacement in [
        Value::Integer((-1).into()),
        big(3, vec![]),
        big(3, vec![0]),
        Value::Float(0.0),
        Value::Float(-0.0),
        Value::Float(f64::NAN),
        big(2, vec![0; 17]),
        big(2, vec![1, 0, 0, 0, 0, 0, 0, 0, 0]),
        Value::Tag(100, Box::new(number(0))),
        Value::Tag(
            2,
            Box::new(Value::Tag(100, Box::new(Value::Bytes(vec![0])))),
        ),
    ] {
        let mut variant = value.clone();
        fields(&mut variant)[12] = replacement;
        assert!(matches!(
            parse_program(&encoded(&variant), &requirements, DecodeLimits::default()),
            Err(ParseError::Malformed(_))
        ));
    }
    let mut variant = value;
    fields(&mut variant)[12] = big(2, (u64::from(u32::MAX) + 1).to_be_bytes().to_vec());
    assert!(matches!(
        parse_program(&encoded(&variant), &requirements, DecodeLimits::default()),
        Err(ParseError::Malformed(_))
    ));
}
#[test]
fn undefined_and_nonminimal_null_reach_the_same_semantic_refusal() {
    let (mut value, _, requirements) = fixture();
    // An absent constructor is a later semantic failure, not a wire refusal.
    fields(&mut value)[15] = Value::Array(vec![Value::Array(vec![
        number(0),
        Value::Array(vec![
            number(2),
            number(0),
            number(0),
            number(0),
            Value::Null,
        ]),
    ])]);
    let canonical = encoded(&value);
    let expected = parse_program(&canonical, &requirements, DecodeLimits::default());
    assert!(matches!(&expected, Err(ParseError::InvalidReference(_))));
    let positions: Vec<_> = canonical
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == 0xf6)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(positions.len(), 1);
    for spelling in [&[0xf7][..], &[0xf8, 22][..], &[0xf8, 23][..]] {
        let mut variant = canonical.clone();
        variant.splice(positions[0]..=positions[0], spelling.iter().copied());
        assert_eq!(
            parse_program(&variant, &requirements, DecodeLimits::default()),
            expected
        );
    }
}
#[test]
fn structural_preflight_precedes_global_text_and_typed_header_checks() {
    let (_, _, requirements) = fixture();
    let invalid_utf8 = [0x82, 0x00, 0x61, 0xff];
    assert_eq!(
        parse_program(&invalid_utf8, &requirements, DecodeLimits::default()),
        Err(ParseError::Truncated)
    );
    let mut trailing = invalid_utf8.to_vec();
    trailing.push(0);
    assert_eq!(
        parse_program(&trailing, &requirements, DecodeLimits::default()),
        Err(ParseError::TrailingBytes)
    );
    assert_eq!(
        parse_program(
            &[0x83, 0x00, 0x61, 0xff],
            &requirements,
            DecodeLimits::default()
        ),
        Err(ParseError::Truncated)
    );
    assert!(
        matches!(parse_program(&[0x83,0x00,0x61,0xff,0x9f], &requirements, DecodeLimits::default()), Err(ParseError::Malformed(detail)) if detail.contains("indefinite"))
    );
    assert!(
        matches!(parse_program(&[0x82,0x00,0xf0], &requirements, DecodeLimits::default()), Err(ParseError::Malformed(detail)) if detail.contains("simple"))
    );
    assert!(matches!(
        parse_program(
            &invalid_utf8,
            &requirements,
            DecodeLimits {
                max_bytes: 3,
                ..DecodeLimits::default()
            }
        ),
        Err(ParseError::ByteLimit { .. })
    ));
}
#[test]
fn opaque_module_payloads_are_not_cbor_validated_or_canonicalized() {
    let wire = testing::wire_program();
    let e = wire.envelope.clone();
    let requirements = ProgramRequirements {
        schema_version: e.schema_version,
        projection_profile: e.projection_profile,
        toolchain: e.toolchain,
        execution_abi_version: e.execution_abi_version,
        target: e.target,
    };
    let group = testing::projected_group(wire, 7).unwrap();
    let bytes = tidepool_test_data::prepared_encode::encode_projected_group(&group);
    assert_eq!(bytes[0], 0x93);
    let mut opaque = vec![0x98, 19];
    opaque.extend_from_slice(&bytes[1..]);
    let interface = vec![0xff, 0x9f, 0x61, 0xff];
    let row = Value::Array(vec![
        Value::Text("fixture".into()),
        Value::Text("Fixture".into()),
        Value::Bytes(interface.clone()),
        Value::Array(vec![Value::Bytes(opaque.clone())]),
    ]);
    let canonical = encoded(&Value::Array(vec![
        Value::Text("TPMOD".into()),
        number(1),
        Value::Array(vec![row]),
    ]));
    let mut widened = vec![0x98, 3];
    widened.extend_from_slice(&canonical[1..]);
    let products = parse_module_products_with_framing(
        &widened,
        &requirements,
        InventoryDecodeLimits::default(),
    )
    .unwrap();
    assert_eq!(products[0].interface, interface);
    assert_eq!(products.len(), 1);
    assert_eq!(products[0].framing(), canonical);
    let frame: Value = ciborium::de::from_reader(products[0].framing()).unwrap();
    let Value::Array(header) = frame else {
        panic!("header")
    };
    let Value::Array(modules) = &header[2] else {
        panic!("modules")
    };
    let Value::Array(fields) = &modules[0] else {
        panic!("fields")
    };
    assert_eq!(fields[3], Value::Array(vec![Value::Bytes(opaque)]));
}

#[test]
fn negative_bignum_i128_overflow_precedes_typed_version_refusal() {
    let (mut value, _, requirements) = fixture();
    fields(&mut value)[1] = number(10);
    assert_eq!(
        parse_program(&encoded(&value), &requirements, DecodeLimits::default()),
        Err(ParseError::UnsupportedVersion(10))
    );
    let mut magnitude = vec![0; 16];
    magnitude[0] = 0x80;
    fields(&mut value)[12] = big(3, magnitude);
    assert!(
        matches!(parse_program(&encoded(&value), &requirements, DecodeLimits::default()), Err(ParseError::Malformed(detail)) if detail.contains("integer too large"))
    );
    // Just below the i128 conversion boundary normalizes to a valid Value;
    // a magnitude longer than16bytes remains tagged without that conversion.
    let mut just_below = vec![0xff; 16];
    just_below[0] = 0x7f;
    for magnitude in [just_below, vec![0; 17]] {
        fields(&mut value)[12] = big(3, magnitude);
        assert_eq!(
            parse_program(&encoded(&value), &requirements, DecodeLimits::default()),
            Err(ParseError::UnsupportedVersion(10))
        );
    }
}

#[test]
fn normalized_module_limit_precedes_nonbyte_group_type_refusal() {
    let (_, _, requirements) = fixture();
    let malformed = [
        Value::Text("x".repeat(2048)),
        Value::Array(vec![number(0); 1024]),
        big(2, vec![0; 2048]),
        Value::Float(0.5),
    ];
    for (case, group) in malformed.into_iter().enumerate() {
        let row = Value::Array(vec![
            Value::Text("fixture".into()),
            Value::Text("Fixture".into()),
            Value::Bytes(vec![0x5a; 1024]),
            Value::Array(vec![group]),
        ]);
        let bytes = encoded(&Value::Array(vec![
            Value::Text("TPMOD".into()),
            number(1),
            Value::Array(vec![row]),
        ]));
        let high = InventoryDecodeLimits {
            max_module_bytes: 1 << 20,
            ..InventoryDecodeLimits::default()
        };
        assert!(
            matches!(parse_module_products_with_framing(&bytes, &requirements, high), Err(ParseError::Malformed(detail)) if detail == "projected group requires bytes")
        );
        let low = InventoryDecodeLimits {
            max_module_bytes: 128,
            ..InventoryDecodeLimits::default()
        };
        let refusal = parse_module_products_with_framing(&bytes, &requirements, low);
        match refusal {
            Err(ParseError::ModuleByteLimit { limit, actual }) => {
                assert_eq!(limit, 128);
                assert_eq!(actual, 1053);
                eprintln!("normalized-module-precedence case={case} limit={limit} actual={actual}");
            }
            other => panic!("module limit must precede group type: {other:?}"),
        }
    }
}
