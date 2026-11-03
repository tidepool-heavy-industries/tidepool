//! The shared wire grammar for a complete nominal symbol.

use super::{ConstructorIdentity, ParseError, SymbolIdentity, TypeIdentity, TypeVersion};
use ciborium::value::Value;

pub(crate) fn encode(value: &SymbolIdentity) -> Value {
    Value::Array(vec![
        Value::Text(value.unit.clone()),
        Value::Text(value.module.clone()),
        Value::Text(value.namespace.clone()),
        Value::Text(value.occurrence.clone()),
        Value::Array(match &value.record_parent {
            None => vec![Value::Integer(0.into())],
            Some(parent) => vec![Value::Integer(1.into()), Value::Text(parent.clone())],
        }),
    ])
}

/// Closed nominal records are read through one grammar by both the metadata
/// Value consumer and the direct execution-byte reader.
pub(crate) struct NominalFields<V: Copy> {
    values: [Option<V>; 5],
    len: usize,
}
impl<V: Copy> NominalFields<V> {
    pub(crate) fn new(len: usize, fields: impl IntoIterator<Item = V>) -> Self {
        let mut values = [None; 5];
        for (slot, value) in values.iter_mut().zip(fields) {
            *slot = Some(value);
        }
        Self { values, len }
    }
    fn get(&self, index: usize) -> V {
        self.values[index].expect("closed nominal record arity")
    }
}

pub(crate) trait NominalDecoder<V: Copy> {
    fn fields(&mut self, value: V) -> Result<Option<NominalFields<V>>, ParseError>;
    fn text(&mut self, value: V, what: &str) -> Result<String, ParseError>;
    fn unsigned(value: &V) -> Option<u64>;
    fn bytes(value: &V) -> Option<&[u8]>;
}

pub(crate) fn decode_from<V: Copy, D: NominalDecoder<V>>(
    decoder: &mut D,
    value: V,
) -> Result<SymbolIdentity, ParseError> {
    let fields = decoder
        .fields(value)?
        .ok_or_else(|| ParseError::Malformed("symbol must be a five-element array".into()))?;
    if fields.len != 5 {
        return Err(ParseError::Malformed("symbol must have five fields".into()));
    }
    let parent = decoder
        .fields(fields.get(4))?
        .ok_or_else(|| ParseError::Malformed("record parent must be an array".into()))?;
    let tag = parent.values[0]
        .as_ref()
        .and_then(D::unsigned)
        .ok_or_else(|| {
            ParseError::Malformed("record parent tag must be unsigned integer".into())
        })?;
    let record_parent = match (tag, parent.len) {
        (0, 1) => None,
        (1, 2) => Some(decoder.text(parent.get(1), "record parent")?),
        (0 | 1, _) => return Err(ParseError::Malformed("invalid record parent".into())),
        (tag, _) => return Err(ParseError::InvalidTag(tag)),
    };
    Ok(SymbolIdentity {
        unit: decoder.text(fields.get(0), "symbol unit")?,
        module: decoder.text(fields.get(1), "symbol module")?,
        namespace: decoder.text(fields.get(2), "symbol namespace")?,
        occurrence: decoder.text(fields.get(3), "symbol occurrence")?,
        record_parent,
    })
}

struct ValueDecoder<F>(F);
impl<'v, F: FnMut(&Value, &str) -> Result<String, ParseError>> NominalDecoder<&'v Value>
    for ValueDecoder<F>
{
    fn fields(&mut self, value: &'v Value) -> Result<Option<NominalFields<&'v Value>>, ParseError> {
        Ok(value
            .as_array()
            .map(|values| NominalFields::new(values.len(), values.iter())))
    }
    fn text(&mut self, value: &'v Value, what: &str) -> Result<String, ParseError> {
        (self.0)(value, what)
    }
    fn unsigned(value: &&'v Value) -> Option<u64> {
        value.as_integer().and_then(|n| u64::try_from(n).ok())
    }
    fn bytes<'a>(value: &'a &'v Value) -> Option<&'a [u8]> {
        value.as_bytes().map(Vec::as_slice)
    }
}

/// The caller accounts for decoded text in its owning operation budget.
pub(crate) fn decode(
    value: &Value,
    text: impl FnMut(&Value, &str) -> Result<String, ParseError>,
) -> Result<SymbolIdentity, ParseError> {
    decode_from(&mut ValueDecoder(text), value)
}

pub(crate) fn encode_type(value: &TypeIdentity) -> Value {
    Value::Array(vec![
        encode(&value.symbol),
        match &value.version {
            TypeVersion::WiredIn => Value::Array(vec![Value::Integer(0.into())]),
            TypeVersion::GhcAbi(bytes) => {
                Value::Array(vec![Value::Integer(1.into()), Value::Bytes(bytes.to_vec())])
            }
        },
    ])
}

pub(crate) fn encode_constructor(value: &ConstructorIdentity) -> Value {
    Value::Array(vec![encode(&value.symbol), encode_type(&value.family)])
}

pub(crate) fn decode_type_from<V: Copy, D: NominalDecoder<V>>(
    decoder: &mut D,
    value: V,
) -> Result<TypeIdentity, ParseError> {
    let fields = decoder
        .fields(value)?
        .ok_or_else(|| ParseError::Malformed("type identity must be an array".into()))?;
    if fields.len != 2 {
        return Err(ParseError::Malformed(
            "type identity must have symbol and version".into(),
        ));
    }
    let version = decoder.fields(fields.get(1))?.ok_or_else(|| {
        ParseError::Malformed("type identity must have symbol and version".into())
    })?;
    let version =
        match (
            version.values[0].as_ref().and_then(D::unsigned),
            version.len,
        ) {
            (Some(0), 1) => TypeVersion::WiredIn,
            (Some(1), 2) => {
                let value = version.get(1);
                let bytes = D::bytes(&value)
                    .ok_or_else(|| ParseError::Malformed("invalid type version".into()))?;
                TypeVersion::GhcAbi(bytes.try_into().map_err(|_| {
                    ParseError::Malformed("GHC ABI must be exactly 16 bytes".into())
                })?)
            }
            _ => return Err(ParseError::Malformed("invalid type version".into())),
        };
    Ok(TypeIdentity {
        symbol: decode_from(decoder, fields.get(0))?,
        version,
    })
}
pub(crate) fn decode_constructor_from<V: Copy, D: NominalDecoder<V>>(
    decoder: &mut D,
    value: V,
) -> Result<ConstructorIdentity, ParseError> {
    let fields = decoder
        .fields(value)?
        .ok_or_else(|| ParseError::Malformed("constructor identity must be an array".into()))?;
    if fields.len != 2 {
        return Err(ParseError::Malformed(
            "constructor identity must have symbol and family".into(),
        ));
    }
    Ok(ConstructorIdentity {
        symbol: decode_from(decoder, fields.get(0))?,
        family: decode_type_from(decoder, fields.get(1))?,
    })
}
pub(crate) fn decode_type(
    value: &Value,
    text: impl FnMut(&Value, &str) -> Result<String, ParseError>,
) -> Result<TypeIdentity, ParseError> {
    decode_type_from(&mut ValueDecoder(text), value)
}
pub(crate) fn decode_constructor(
    value: &Value,
    text: impl FnMut(&Value, &str) -> Result<String, ParseError>,
) -> Result<ConstructorIdentity, ParseError> {
    decode_constructor_from(&mut ValueDecoder(text), value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn sample(version: TypeVersion) -> ConstructorIdentity {
        let symbol = |namespace: &str, occurrence: &str| SymbolIdentity {
            unit: "u".into(),
            module: "M".into(),
            namespace: namespace.into(),
            occurrence: occurrence.into(),
            record_parent: None,
        };
        ConstructorIdentity {
            symbol: symbol("constructor", "C"),
            family: TypeIdentity {
                symbol: symbol("type", "T"),
                version,
            },
        }
    }
    fn text(value: &Value, _: &str) -> Result<String, ParseError> {
        match value {
            Value::Text(value) => Ok(value.clone()),
            _ => Err(ParseError::Malformed("expected text".into())),
        }
    }

    #[test]
    fn canonical_constructor_bytes_match_haskell_control() {
        // Independently authored CBOR control also asserted by the Haskell encoder test.
        let mut expected = b"\x82\x85\x61u\x61M\x6bconstructor\x61C\x81\x00\x82\x85\x61u\x61M\x64type\x61T\x81\x00\x82\x01\x50".to_vec();
        expected.extend(0_u8..16);
        let identity = sample(TypeVersion::GhcAbi(std::array::from_fn(|i| i as u8)));
        assert_eq!(
            super::super::canonical_constructor_identity_bytes(&identity),
            expected
        );
        let value: Value = ciborium::de::from_reader(expected.as_slice()).unwrap();
        assert_eq!(decode_constructor(&value, text).unwrap(), identity);
    }

    #[test]
    fn type_versions_refuse_missing_unknown_and_malformed_evidence() {
        let good = encode_type(&sample(TypeVersion::WiredIn).family);
        let Value::Array(fields) = good else {
            unreachable!()
        };
        let symbol = fields[0].clone();
        let bad_versions = [
            Value::Null,
            Value::Array(vec![]),
            Value::Array(vec![Value::Integer(2.into())]),
            Value::Array(vec![Value::Integer(0.into()), Value::Null]),
            Value::Array(vec![Value::Integer(1.into())]),
            Value::Array(vec![Value::Integer(1.into()), Value::Bytes(vec![0; 15])]),
            Value::Array(vec![Value::Integer(1.into()), Value::Bytes(vec![0; 17])]),
            Value::Array(vec![
                Value::Integer(1.into()),
                Value::Text("00000000000000000000000000000000".into()),
            ]),
            Value::Array(vec![
                Value::Integer(1.into()),
                Value::Bytes(vec![0; 16]),
                Value::Null,
            ]),
        ];
        assert!(decode_type(&Value::Array(vec![symbol.clone()]), text).is_err());
        for version in bad_versions {
            assert!(decode_type(&Value::Array(vec![symbol.clone(), version]), text).is_err());
        }
        assert!(decode_type(
            &Value::Array(vec![symbol.clone(), fields[1].clone(), Value::Null]),
            text
        )
        .is_err());
        let constructor = sample(TypeVersion::WiredIn);
        assert_eq!(
            decode_constructor(&encode_constructor(&constructor), text).unwrap(),
            constructor
        );
        let mut fields = match encode_constructor(&constructor) {
            Value::Array(fields) => fields,
            _ => unreachable!(),
        };
        fields.push(Value::Null);
        assert!(decode_constructor(&Value::Array(fields), text).is_err());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        #[test]
        fn complete_identity_round_trips_and_family_revisions_distinguish(
            abi in any::<[u8; 16]>(), occurrence in "[A-Za-z][A-Za-z0-9]{0,20}",
            parent in proptest::option::of("[A-Za-z]{1,20}"),
        ) {
            let mut first = sample(TypeVersion::GhcAbi(abi));
            first.symbol.occurrence = occurrence;
            first.symbol.record_parent = parent;
            let value = encode_constructor(&first);
            prop_assert_eq!(decode_constructor(&value, text).unwrap(), first.clone());
            let mut next = first.clone();
            let TypeVersion::GhcAbi(bytes) = &mut next.family.version else { unreachable!() };
            bytes[15] ^= 1;
            prop_assert_eq!(&first.symbol, &next.symbol);
            prop_assert_ne!(&first, &next);
            prop_assert_ne!(super::super::canonical_constructor_identity_bytes(&first), super::super::canonical_constructor_identity_bytes(&next));
        }
    }
}
