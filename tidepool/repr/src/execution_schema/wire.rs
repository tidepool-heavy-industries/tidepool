//! Borrowed CBOR framing for the closed execution formats. No generic value tree
//! is retained: record scratch is fixed, and variable tables are consumed once.
use super::{OperationBudget, ParseError};
use std::ops::Deref;

pub(super) const MAX_CONTAINER_NESTING: usize = 32;
// The largest closed record is TPGRP. Variable tables do not use this scratch.
const RECORD_FIELDS: usize = 19;

#[derive(Clone, Copy, Debug)]
pub(super) struct Item<'a> {
    bytes: &'a [u8],
}

#[derive(Clone, Copy)]
struct Head {
    major: u8,
    additional: u8,
    argument: u64,
    bytes: usize,
}

fn head(bytes: &[u8]) -> Result<Head, ParseError> {
    let initial = *bytes.first().ok_or(ParseError::Truncated)?;
    let additional = initial & 31;
    let (argument, count) = match additional {
        n @ 0..=23 => (u64::from(n), 1),
        24 => (u64::from(*bytes.get(1).ok_or(ParseError::Truncated)?), 2),
        25 => (
            u64::from(u16::from_be_bytes(
                bytes
                    .get(1..3)
                    .ok_or(ParseError::Truncated)?
                    .try_into()
                    .unwrap(),
            )),
            3,
        ),
        26 => (
            u64::from(u32::from_be_bytes(
                bytes
                    .get(1..5)
                    .ok_or(ParseError::Truncated)?
                    .try_into()
                    .unwrap(),
            )),
            5,
        ),
        27 => (
            u64::from_be_bytes(
                bytes
                    .get(1..9)
                    .ok_or(ParseError::Truncated)?
                    .try_into()
                    .unwrap(),
            ),
            9,
        ),
        31 => {
            return Err(ParseError::Malformed(
                "indefinite-length CBOR is not supported".into(),
            ))
        }
        _ => {
            return Err(ParseError::Malformed(
                "reserved CBOR additional information".into(),
            ))
        }
    };
    Ok(Head {
        major: initial >> 5,
        additional,
        argument,
        bytes: count,
    })
}

fn usize_arg(value: u64) -> Result<usize, ParseError> {
    usize::try_from(value).map_err(|_| ParseError::LimitExceeded("work"))
}

/// Structural syntax is checked over the complete outer item before text or
/// typed interpretation, including invalid fields which later go unused.
pub(super) fn scan_item(bytes: &[u8], budget: &mut OperationBudget) -> Result<usize, ParseError> {
    scan_item_for(bytes, budget, false)
}

// Other inventory formats still use Value; their allocation admission shares
// the structural owner while closed execution products reserve typed storage.
pub(super) fn scan_value_item(
    bytes: &[u8],
    budget: &mut OperationBudget,
) -> Result<usize, ParseError> {
    scan_item_for(bytes, budget, true)
}

fn scan_item_for(
    bytes: &[u8],
    budget: &mut OperationBudget,
    value_storage: bool,
) -> Result<usize, ParseError> {
    let mut remaining = [0_u64; MAX_CONTAINER_NESTING];
    remaining[0] = 1;
    let mut depth = 1;
    let mut offset = 0_usize;
    while depth != 0 {
        if remaining[depth - 1] == 0 {
            depth -= 1;
            continue;
        }
        remaining[depth - 1] -= 1;
        budget.charge(1)?;
        let h = head(bytes.get(offset..).ok_or(ParseError::Truncated)?)?;
        offset = offset
            .checked_add(h.bytes)
            .ok_or(ParseError::LimitExceeded("work"))?;
        let children = match h.major {
            0 | 1 | 7 => 0,
            2 | 3 => {
                if value_storage {
                    budget.charge(usize_arg(h.argument)?)?;
                }
                offset = offset
                    .checked_add(usize_arg(h.argument)?)
                    .filter(|end| *end <= bytes.len())
                    .ok_or(ParseError::Truncated)?;
                0
            }
            4 => {
                if value_storage {
                    budget.reserve::<ciborium::value::Value>(usize_arg(h.argument)?)?;
                }
                h.argument
            }
            5 => {
                if value_storage {
                    budget.reserve::<(ciborium::value::Value, ciborium::value::Value)>(
                        usize_arg(h.argument)?,
                    )?;
                }
                h.argument
                    .checked_mul(2)
                    .ok_or(ParseError::LimitExceeded("work"))?
            }
            6 => 1,
            _ => unreachable!(),
        };
        if children != 0 {
            if depth >= MAX_CONTAINER_NESTING {
                return Err(ParseError::Malformed(
                    "flat schema container nesting exceeded".into(),
                ));
            }
            remaining[depth] = children;
            depth += 1;
        }
    }
    Ok(offset)
}

pub(super) fn preflight<'a>(
    bytes: &'a [u8],
    max_bytes: usize,
    budget: &mut OperationBudget,
) -> Result<Item<'a>, ParseError> {
    if bytes.len() > max_bytes {
        return Err(ParseError::ByteLimit {
            limit: max_bytes,
            actual: bytes.len(),
        });
    }
    if scan_item(bytes, budget)? != bytes.len() {
        return Err(ParseError::TrailingBytes);
    }
    // Preserve the generic decoder's value-level syntax checks AFTER the entire
    // structural pass. Byte-string contents, including nested group blobs, are opaque.
    let mut offset = 0;
    while offset < bytes.len() {
        let h = head(&bytes[offset..])?;
        offset += h.bytes;
        budget.charge(1)?;
        if h.major == 2 || h.major == 3 {
            let end = offset + usize_arg(h.argument)?;
            if h.major == 3 {
                budget.charge(end - offset)?;
                std::str::from_utf8(&bytes[offset..end]).map_err(|_| ParseError::Truncated)?;
            }
            offset = end;
        } else if h.major == 6 && h.argument == 3 {
            let child = head(&bytes[offset..])?;
            if child.major == 2 && child.argument == 16 && bytes[offset + child.bytes] >= 128 {
                return Err(ParseError::Malformed("integer too large".into()));
            }
        } else if h.major == 7 && h.additional <= 24 && !matches!(h.argument, 20..=23) {
            return Err(ParseError::Malformed("unknown CBOR simple value".into()));
        }
    }
    Ok(Item { bytes })
}

pub(super) struct Record<'a> {
    fields: [Item<'a>; RECORD_FIELDS],
    length: usize,
}
impl<'a> Record<'a> {
    pub(super) fn len(&self) -> usize {
        self.length
    }
    pub(super) fn is_empty(&self) -> bool {
        self.length == 0
    }
    pub(super) fn as_slice(&self) -> &[Item<'a>] {
        self
    }
}
impl<'a> Deref for Record<'a> {
    type Target = [Item<'a>];
    fn deref(&self) -> &Self::Target {
        &self.fields[..self.length.min(RECORD_FIELDS)]
    }
}

/// A closed TPFRAGPACK has one flat array of opaque byte strings. Check only
/// the header up front, then consume each inline body at its manifest position.
pub(super) struct ModulePack<'a> {
    prefix_len: usize,
    input: &'a [u8],
    remaining: usize,
}

impl<'a> ModulePack<'a> {
    pub(super) fn read(
        mut input: &'a [u8],
        budget: &mut OperationBudget,
    ) -> Result<Self, ParseError> {
        let input_len = input.len();
        budget.charge(4)?; // envelope, tag, version, row array
        if take_head(&mut input, 4)? != 3
            || take_payload(&mut input, 3)? != b"TPFRAGPACK"
            || take_head(&mut input, 0)? != 1
        {
            return Err(ParseError::Malformed("unsupported module pack".into()));
        }
        let prefix_len = input_len - input.len();
        let remaining = usize_arg(take_head(&mut input, 4)?)?;
        Ok(Self {
            input,
            remaining,
            prefix_len,
        })
    }

    pub(super) fn len(&self) -> usize {
        self.remaining
    }

    pub(super) fn header_len_for(&self, count: usize) -> usize {
        self.prefix_len + canonical_head_len(count as u64)
    }

    pub(super) fn inline_len(payload: usize) -> Result<usize, ParseError> {
        payload
            .checked_add(canonical_head_len(payload as u64))
            .ok_or(ParseError::LimitExceeded("inventory bytes"))
    }

    /// The caller debits one logical visit per manifest position, including
    /// offered rows, before deciding which positions consume inline bytes.
    pub(super) fn take_inline(&mut self) -> Result<&'a [u8], ParseError> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| ParseError::Malformed("missing module pack body".into()))?;
        take_payload(&mut self.input, 2)
    }

    pub(super) fn finish(self) -> Result<(), ParseError> {
        if self.remaining != 0 {
            return Err(ParseError::Malformed(
                "unexpected module pack bodies".into(),
            ));
        }
        if !self.input.is_empty() {
            return Err(ParseError::TrailingBytes);
        }
        Ok(())
    }
}

fn canonical_head_len(argument: u64) -> usize {
    match argument {
        0..=23 => 1,
        24..=0xff => 2,
        0x100..=0xffff => 3,
        0x10000..=0xffff_ffff => 5,
        _ => 9,
    }
}

pub(super) fn take_head(input: &mut &[u8], major: u8) -> Result<u64, ParseError> {
    let h = head(input)?;
    if h.bytes != canonical_head_len(h.argument) {
        return Err(ParseError::Malformed(
            "noncanonical module pack framing".into(),
        ));
    }
    if h.major != major {
        return Err(ParseError::Malformed("invalid module pack field".into()));
    }
    *input = &input[h.bytes..];
    Ok(h.argument)
}

pub(super) fn take_payload<'a>(input: &mut &'a [u8], major: u8) -> Result<&'a [u8], ParseError> {
    let len = usize_arg(take_head(input, major)?)?;
    let (payload, remaining) = input.split_at_checked(len).ok_or(ParseError::Truncated)?;
    *input = remaining;
    Ok(payload)
}

pub(super) struct Array<'a> {
    bytes: &'a [u8],
    remaining: usize,
}
impl<'a> Array<'a> {
    pub(super) fn len(&self) -> usize {
        self.remaining
    }
    pub(super) fn next(
        &mut self,
        budget: &mut OperationBudget,
    ) -> Result<Option<Item<'a>>, ParseError> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let end = scan_item(self.bytes, budget)?;
        let item = Item {
            bytes: &self.bytes[..end],
        };
        self.bytes = &self.bytes[end..];
        self.remaining -= 1;
        Ok(Some(item))
    }
}

impl<'a> Item<'a> {
    pub(super) fn array(&self) -> Option<Array<'a>> {
        let h = head(self.bytes).ok()?;
        (h.major == 4).then(|| Array {
            bytes: &self.bytes[h.bytes..],
            remaining: h.argument as usize,
        })
    }
    pub(super) fn record(
        &self,
        budget: &mut OperationBudget,
    ) -> Result<Option<Record<'a>>, ParseError> {
        let Some(mut array) = self.array() else {
            return Ok(None);
        };
        let length = array.len();
        let mut fields = [Item { bytes: &[] }; RECORD_FIELDS];
        // Oversized records retain their actual arity. Only the prefix needed
        // to distinguish an unknown tag from a known tag's bad arity is read.
        for field in fields.iter_mut().take(length) {
            *field = array.next(budget)?.expect("array length was checked");
        }
        Ok(Some(Record { fields, length }))
    }
    pub(super) fn bytes(&self) -> Option<&'a [u8]> {
        let h = head(self.bytes).ok()?;
        (h.major == 2).then(|| &self.bytes[h.bytes..])
    }
    pub(super) fn text(&self) -> Option<&'a str> {
        let h = head(self.bytes).ok()?;
        if h.major != 3 {
            return None;
        }
        std::str::from_utf8(&self.bytes[h.bytes..]).ok()
    }
    pub(super) fn unsigned(&self) -> Option<u64> {
        let h = head(self.bytes).ok()?;
        if h.major == 0 {
            return Some(h.argument);
        }
        // ciborium normalizes immediate small positive bignums to Integer.
        // Wider magnitudes and intervening tags remain tagged values.
        if h.major != 6 || h.argument != 2 {
            return None;
        }
        let value = Item {
            bytes: &self.bytes[h.bytes..],
        };
        let bytes = value.bytes()?;
        if bytes.len() > 16 {
            return None;
        }
        let mut padded = [0_u8; 16];
        padded[16 - bytes.len()..].copy_from_slice(bytes);
        u64::try_from(u128::from_be_bytes(padded)).ok()
    }
    pub(super) fn boolean(&self) -> Option<bool> {
        let h = head(self.bytes).ok()?;
        if h.major != 7 || h.additional > 24 {
            return None;
        }
        match h.argument {
            20 => Some(false),
            21 => Some(true),
            _ => None,
        }
    }
    pub(super) fn is_null(&self) -> bool {
        head(self.bytes)
            .is_ok_and(|h| h.major == 7 && h.additional <= 24 && matches!(h.argument, 22 | 23))
    }
}

// Canonical outer framing uses the existing serializer, streamed from borrowed
// fields. This also counts malformed non-byte group items before their typed
// refusal, preserving module-size precedence without an allocated Value tree.
use serde::ser::{Error as _, SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use std::cell::RefCell;

struct FramingBudget<'a> {
    operation: &'a mut OperationBudget,
    failure: Option<ParseError>,
}
struct CanonicalItem<'item, 'state, 'budget> {
    item: Item<'item>,
    state: &'state RefCell<FramingBudget<'budget>>,
}
impl<'item, 'state, 'budget> CanonicalItem<'item, 'state, 'budget> {
    fn child(&self, item: Item<'item>) -> Self {
        Self {
            item,
            state: self.state,
        }
    }
    fn next<E: serde::ser::Error>(
        &self,
        array: &mut Array<'item>,
    ) -> Result<Option<Item<'item>>, E> {
        let mut state = self.state.borrow_mut();
        match array.next(state.operation) {
            Ok(item) => Ok(item),
            Err(error) => {
                state.failure = Some(error);
                Err(E::custom("module framing read refused"))
            }
        }
    }
}
impl Serialize for CanonicalItem<'_, '_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let h = head(self.item.bytes).map_err(S::Error::custom)?;
        match h.major {
            0 => serializer.serialize_u64(h.argument),
            1 => serializer.serialize_i128(-1 - i128::from(h.argument)),
            2 => serializer.serialize_bytes(&self.item.bytes[h.bytes..]),
            3 => serializer.serialize_str(self.item.text().expect("preflight checked UTF-8")),
            4 => {
                let mut array = self.item.array().expect("array header");
                let mut seq = serializer.serialize_seq(Some(array.len()))?;
                while let Some(item) = self.next(&mut array)? {
                    seq.serialize_element(&self.child(item))?;
                }
                seq.end()
            }
            5 => {
                let length = usize_arg(h.argument).map_err(S::Error::custom)?;
                let mut array = Array {
                    bytes: &self.item.bytes[h.bytes..],
                    remaining: length
                        .checked_mul(2)
                        .ok_or_else(|| S::Error::custom("map length overflow"))?,
                };
                let mut map = serializer.serialize_map(Some(length))?;
                while let Some(key) = self.next(&mut array)? {
                    let value = self.next(&mut array)?.expect("preflight checked map pairs");
                    map.serialize_entry(&self.child(key), &self.child(value))?;
                }
                map.end()
            }
            6 => {
                let child = Item {
                    bytes: &self.item.bytes[h.bytes..],
                };
                if child.bytes().is_some_and(|bytes| bytes.len() <= 16) {
                    match h.argument {
                        2 => {
                            let number: u128 = ciborium::de::from_reader(self.item.bytes)
                                .map_err(S::Error::custom)?;
                            return serializer.serialize_u128(number);
                        }
                        3 => {
                            let number: i128 = ciborium::de::from_reader(self.item.bytes)
                                .map_err(S::Error::custom)?;
                            return serializer.serialize_i128(number);
                        }
                        _ => {}
                    }
                }
                ciborium::tag::Captured(Some(h.argument), self.child(child)).serialize(serializer)
            }
            7 if h.additional <= 24 => match h.argument {
                20 => serializer.serialize_bool(false),
                21 => serializer.serialize_bool(true),
                22 | 23 => serializer.serialize_unit(),
                _ => Err(S::Error::custom("preflight rejected unknown simple value")),
            },
            7 => {
                let number: f64 =
                    ciborium::de::from_reader(self.item.bytes).map_err(S::Error::custom)?;
                serializer.serialize_f64(number)
            }
            _ => unreachable!(),
        }
    }
}

struct CountingWriter<'state, 'budget> {
    bytes: usize,
    limit: usize,
    state: &'state RefCell<FramingBudget<'budget>>,
}
impl std::io::Write for CountingWriter<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(bytes.len())
            .ok_or_else(|| std::io::Error::other("module byte count overflow"))?;
        if self.bytes > self.limit {
            return Err(std::io::Error::other("module byte limit"));
        }
        let mut state = self.state.borrow_mut();
        if let Err(error) = state.operation.charge(bytes.len()) {
            state.failure = Some(error);
            return Err(std::io::Error::other("counting work limit"));
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn normalized_module_size(
    coverage: super::ModuleProductCoverage,
    row: Item<'_>,
    limit: usize,
    budget: &mut OperationBudget,
) -> Result<usize, ParseError> {
    let state = RefCell::new(FramingBudget {
        operation: budget,
        failure: None,
    });
    let mut writer = CountingWriter {
        bytes: 0,
        limit,
        state: &state,
    };
    let item = CanonicalItem {
        item: row,
        state: &state,
    };
    if ciborium::ser::into_writer(
        &(coverage.tag(), super::MODULE_PRODUCTS_VERSION, [item]),
        &mut writer,
    )
    .is_err()
    {
        return Err(state
            .borrow_mut()
            .failure
            .take()
            .unwrap_or(ParseError::ModuleByteLimit {
                limit,
                actual: writer.bytes,
            }));
    }
    Ok(writer.bytes)
}

pub(super) fn normalized_module_bytes(
    coverage: super::ModuleProductCoverage,
    row: Item<'_>,
    size: usize,
    budget: &mut OperationBudget,
) -> Result<Vec<u8>, ParseError> {
    budget.charge(size)?;
    let mut bytes = Vec::with_capacity(size);
    let state = RefCell::new(FramingBudget {
        operation: budget,
        failure: None,
    });
    let item = CanonicalItem {
        item: row,
        state: &state,
    };
    if let Err(error) = ciborium::ser::into_writer(
        &(coverage.tag(), super::MODULE_PRODUCTS_VERSION, [item]),
        &mut bytes,
    ) {
        return Err(state
            .borrow_mut()
            .failure
            .take()
            .unwrap_or_else(|| ParseError::Malformed(format!("module product framing: {error}"))));
    }
    Ok(bytes)
}

use super::{InventoryDecodeLimits, InventoryOperation, ModuleProductCoverage};
use ciborium_ll::{Encoder, Header};

fn frame_error() -> ParseError {
    ParseError::Malformed("invalid singleton module framing".into())
}

fn check_frame_size(actual: usize, limits: InventoryDecodeLimits) -> Result<(), ParseError> {
    if actual > limits.max_module_bytes {
        return Err(ParseError::ModuleByteLimit {
            limit: limits.max_module_bytes,
            actual,
        });
    }
    if actual > limits.max_bytes {
        return Err(ParseError::InventoryByteLimit {
            limit: limits.max_bytes,
            actual,
        });
    }
    Ok(())
}

pub(super) fn check_header(
    coverage: ModuleProductCoverage,
    unit: &str,
    module: &str,
    interface_size: usize,
    count: usize,
    limits: InventoryDecodeLimits,
) -> Result<(), ParseError> {
    if unit.is_empty()
        || module.is_empty()
        || unit.len() > limits.program.max_string_bytes
        || module.len() > limits.program.max_string_bytes
        || interface_size == 0
        || (count == 0 && coverage == ModuleProductCoverage::Selected)
    {
        return Err(frame_error());
    }
    Ok(())
}

pub(super) fn frame_header_len(
    coverage: ModuleProductCoverage,
    unit: &str,
    module: &str,
    interface_size: usize,
    count: usize,
) -> Result<usize, ParseError> {
    // Array(3), tag, version, Array(1), Array(4), unit, module, interface, Array(count).
    let fixed =
        3 + canonical_head_len(super::MODULE_PRODUCTS_VERSION) + canonical_head_len(count as u64);
    [
        coverage.tag().len(),
        unit.len(),
        module.len(),
        interface_size,
    ]
    .into_iter()
    .try_fold(fixed, |len, n| {
        len.checked_add(ModulePack::inline_len(n)?)
            .ok_or(ParseError::LimitExceeded("module bytes"))
    })
}

pub(super) fn write_frame_header(
    bytes: &mut impl std::io::Write,
    coverage: ModuleProductCoverage,
    unit: &str,
    module: &str,
    interface: &[u8],
    count: usize,
) {
    let mut out = Encoder::from(bytes);
    out.push(Header::Array(Some(3))).unwrap();
    out.text(coverage.tag(), None).unwrap();
    out.push(Header::Positive(super::MODULE_PRODUCTS_VERSION))
        .unwrap();
    out.push(Header::Array(Some(1))).unwrap();
    out.push(Header::Array(Some(4))).unwrap();
    out.text(unit, None).unwrap();
    out.text(module, None).unwrap();
    out.bytes(interface, None).unwrap();
    out.push(Header::Array(Some(count))).unwrap();
}

pub(super) fn write_frame_group(bytes: &mut impl std::io::Write, group: &[u8]) {
    Encoder::from(bytes).bytes(group, None).unwrap();
}

/// Streaming reconstruction of a singleton from separately retained fragments.
/// This only frames bytes. The caller must verify their identities against the
/// issuing certificate before using the result.
pub struct ModuleFramingWriter<'a> {
    operation: &'a InventoryOperation,
    bytes: Vec<u8>,
    remaining: usize,
}

impl ModuleFramingWriter<'_> {
    pub fn append(&mut self, body: &[u8]) -> Result<(), ParseError> {
        if self.remaining == 0 || body.is_empty() {
            return Err(frame_error());
        }
        let len = ModulePack::inline_len(body.len())?;
        check_frame_size(
            self.bytes.len().saturating_add(len),
            self.operation.limits(),
        )?;
        self.operation.charge(len)?;
        write_frame_group(&mut self.bytes, body);
        self.remaining -= 1;
        Ok(())
    }

    pub fn finish(self) -> Result<Vec<u8>, ParseError> {
        if self.remaining != 0 {
            return Err(frame_error());
        }
        Ok(self.bytes)
    }
}

impl InventoryOperation {
    /// Borrow the exact projected-group payloads from already authenticated
    /// singleton bytes. The structural check does not certify their contents.
    pub fn framing_groups<'a>(&self, mut input: &'a [u8]) -> Result<Vec<&'a [u8]>, ParseError> {
        let limits = self.limits();
        check_frame_size(input.len(), limits)?;
        self.with_budget(|budget| {
            budget.charge(10)?;
            if take_head(&mut input, 4)? != 3 {
                return Err(frame_error());
            }
            let coverage = match take_payload(&mut input, 3)? {
                b"TPMOD" => ModuleProductCoverage::Complete,
                b"TPSLICE" => ModuleProductCoverage::Selected,
                _ => return Err(frame_error()),
            };
            if take_head(&mut input, 0)? != super::MODULE_PRODUCTS_VERSION
                || take_head(&mut input, 4)? != 1
                || take_head(&mut input, 4)? != 4
            {
                return Err(frame_error());
            }
            let unit = take_payload(&mut input, 3)?;
            let module = take_payload(&mut input, 3)?;
            budget.charge(unit.len() + module.len())?;
            let interface = take_payload(&mut input, 2)?;
            let count = usize_arg(take_head(&mut input, 4)?)?;
            check_header(
                coverage,
                std::str::from_utf8(unit).map_err(|_| frame_error())?,
                std::str::from_utf8(module).map_err(|_| frame_error())?,
                interface.len(),
                count,
                limits,
            )?;
            if count > input.len() / 2 {
                return Err(ParseError::Truncated);
            }
            budget.reserve::<&[u8]>(count)?;
            let mut groups = Vec::with_capacity(count);
            for _ in 0..count {
                let group = take_payload(&mut input, 2)?;
                if group.is_empty() {
                    return Err(frame_error());
                }
                groups.push(group);
            }
            if !input.is_empty() {
                return Err(ParseError::TrailingBytes);
            }
            Ok(groups)
        })
    }

    /// Reserve and write the canonical header. Each projected group can then
    /// be read, appended and released independently.
    pub fn framing_writer(
        &self,
        coverage: ModuleProductCoverage,
        unit: &str,
        module: &str,
        interface: &[u8],
        group_count: usize,
    ) -> Result<ModuleFramingWriter<'_>, ParseError> {
        let limits = self.limits();
        check_header(coverage, unit, module, interface.len(), group_count, limits)?;
        let len = frame_header_len(coverage, unit, module, interface.len(), group_count)?;
        check_frame_size(len.saturating_add(group_count.saturating_mul(2)), limits)?;
        self.charge(len)?;
        let mut bytes = Vec::with_capacity(len);
        write_frame_header(&mut bytes, coverage, unit, module, interface, group_count);
        debug_assert_eq!(bytes.len(), len);
        Ok(ModuleFramingWriter {
            operation: self,
            bytes,
            remaining: group_count,
        })
    }
}
