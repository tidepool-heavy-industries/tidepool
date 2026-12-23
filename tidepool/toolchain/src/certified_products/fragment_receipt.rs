//! One logical HOME delivery has an edge graph and independent immutable
//! fragments. Storage may share any of their exact bytes. The signed-off
//! canonical owner and scoped edges belong to the enclosing receipt.

use super::*;

const VERSION: u64 = 8;
const TAG: &str = "TPHOMEOWNERS";

pub(crate) struct FragmentReceiptParts {
    pub(crate) header: Vec<u8>,
    pub(crate) groups: Vec<Vec<u8>>,
}

fn limit(operation: &InventoryOperation) -> usize {
    COMPILER_RECEIPT_BYTES_LIMIT.min(operation.limits().max_module_bytes)
}

pub(super) fn check_size(len: usize, operation: &InventoryOperation) -> CertResult<()> {
    let limit = limit(operation);
    if len > limit {
        return Err(CertificationError::SizeLimit {
            format: CertificationFormat::HomeOwners,
            actual: len,
            limit,
        });
    }
    Ok(())
}

fn encode(value: &Value, operation: &InventoryOperation) -> CertResult<Vec<u8>> {
    encode_value_with_operation(
        value,
        CertificationFormat::HomeOwners,
        limit(operation),
        operation,
    )
}

fn take_bytes(value: Value) -> CertResult<Vec<u8>> {
    match value {
        Value::Bytes(bytes) if !bytes.is_empty() => Ok(bytes),
        _ => Err(CertificationError::Receipt(
            "expected nonempty HOME evidence",
        )),
    }
}

/// Structural separation only. The verifier authenticates the restored
/// logical receipt before accepting any of the parts.
pub(crate) fn split_fragment_receipt(
    bytes: &[u8],
    operation: &InventoryOperation,
) -> CertResult<FragmentReceiptParts> {
    check_size(bytes.len(), operation)?;
    let Value::Array(fields) = operation.decode_value(bytes, limit(operation))? else {
        return Err(CertificationError::Receipt("home witness header"));
    };
    if fields.len() < 2 || string(&fields[0])? != TAG {
        return Err(CertificationError::Receipt("home witness header"));
    }
    let found = number(&fields[1])?;
    if found != VERSION {
        return Err(CertificationError::UnsupportedVersion {
            format: CertificationFormat::HomeOwners,
            found,
            expected: VERSION,
        });
    }
    let [_, _, header, Value::Array(fragments)]: [Value; 4] = fields
        .try_into()
        .map_err(|_| CertificationError::Receipt("HOME receipt arity"))?
    else {
        return Err(CertificationError::Receipt("HOME fragment list"));
    };
    operation.reserve::<Vec<u8>>(fragments.len())?;
    Ok(FragmentReceiptParts {
        header: take_bytes(header)?,
        groups: fragments
            .into_iter()
            .map(take_bytes)
            .collect::<CertResult<_>>()?,
    })
}

/// Serialize borrowed frames in exactly the same way for issuance and recovery.
pub(crate) fn join_fragment_receipt(
    header: &[u8],
    groups: &[impl AsRef<[u8]>],
    operation: &InventoryOperation,
) -> CertResult<Vec<u8>> {
    struct WireBytes<'a>(&'a [u8]);
    impl serde::Serialize for WireBytes<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_bytes(self.0)
        }
    }
    operation.reserve::<WireBytes<'_>>(groups.len())?;
    let leaves: Vec<_> = groups
        .iter()
        .map(|group| WireBytes(group.as_ref()))
        .collect();
    encode_value_with_operation(
        &(TAG, VERSION, WireBytes(header), leaves),
        CertificationFormat::HomeOwners,
        limit(operation),
        operation,
    )
}

#[derive(Debug)]
pub(super) struct HomeFragment {
    pub(super) ordinal: u32,
    pub(super) tpgrp: [u8; 32],
    pub(super) binders: Vec<SymbolIdentity>,
    pub(super) globals: Vec<AcceptedGlobal>,
    pub(super) sites: Option<Arc<TypedSiteCompanion>>,
}

impl HomeFragment {
    /// The leaf deliberately omits the receiving graph's edge targets.
    pub(super) fn encode(&self, operation: &InventoryOperation) -> CertResult<Vec<u8>> {
        encode(
            &value_array([
                Value::Integer(self.ordinal.into()),
                Value::Bytes(self.tpgrp.to_vec()),
                value_array(self.binders.iter().map(value_identity)),
                value_array(self.globals.iter().map(|global| {
                    value_array([
                        value_identity(&global.identity),
                        value_rep(&global.rep),
                        value_signature(&global.entry_signature),
                        Value::Bool(global.required_evaluated),
                    ])
                })),
                self.sites
                    .as_ref()
                    .map_or(Value::Null, |sites| Value::Bytes(sites.bytes.to_vec())),
            ]),
            operation,
        )
    }

    pub(super) fn selected_edges(&self) -> Value {
        value_array([
            Value::Integer(self.ordinal.into()),
            value_array(
                self.globals
                    .iter()
                    .map(|global| value_import(&global.owner)),
            ),
        ])
    }

    pub(super) fn decode(
        bytes: &[u8],
        selected: &Value,
        operation: &InventoryOperation,
    ) -> CertResult<Self> {
        let selected = sized(selected, 2)?;
        let parsed = operation.decode_value(bytes, limit(operation))?;
        operation.charge_value_copies(&parsed, 2)?;
        let row = sized(&parsed, 5)?;
        let ordinal = u32::try_from(number(&row[0])?)
            .map_err(|_| CertificationError::Receipt("source group ordinal"))?;
        let tpgrp = bytes32(&row[1])?;
        let slots = array(&row[3])?;
        let edges = array(&selected[1])?;
        if number(&selected[0])? != u64::from(ordinal) || slots.len() != edges.len() {
            return Err(CertificationError::Mismatch("HOME fragment edge alignment"));
        }

        let globals = slots
            .iter()
            .zip(edges)
            .map(|(slot, edge)| {
                let slot = sized(slot, 4)?;
                let identity = identity(&slot[0])?;
                Ok(AcceptedGlobal {
                    owner: owner(edge, &identity)?,
                    identity,
                    rep: rep(&slot[1])?,
                    entry_signature: signature(&slot[2])?,
                    required_evaluated: boolean(&slot[3])?,
                })
            })
            .collect::<CertResult<_>>()?;
        Ok(Self {
            ordinal,
            tpgrp,
            binders: array(&row[2])?
                .iter()
                .map(identity)
                .collect::<CertResult<_>>()?,
            globals,
            sites: match &row[4] {
                Value::Null => None,
                sites => Some(decode_site_companion(sites, operation)?),
            },
        })
    }
}
