//! Same-offer whole-cell compiler authority. Public cell observations never
//! construct either capability; the bound compiler offer validates the receipt.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use ciborium::value::Value;
use sha2::{Digest, Sha256};

use crate::CompileError;

/// Caller-authored, immutable whole-cell recipe. It names the exact source,
/// template and turn-template texts and the injected owners, and carries no
/// admission facts at all. A recipe may be cloned and re-parsed freely; it can
/// never carry, acquire or be relabelled with an admission digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellRecipe {
    cell_source: String,
    template_source: String,
    turn_templates: Vec<(String, String)>,
    injected_modules: Vec<String>,
}

impl CellRecipe {
    /// The authored specification's own constructor. Duplicate injected
    /// owners are refused here, at the owning entry point, rather than at
    /// each manifest consumer.
    pub fn new(
        cell_source: impl Into<String>,
        template_source: impl Into<String>,
        turn_templates: Vec<(String, String)>,
        injected_modules: Vec<String>,
    ) -> Result<Self, CompileError> {
        if injected_modules.iter().collect::<BTreeSet<_>>().len() != injected_modules.len() {
            return Err(failure("duplicate injected module"));
        }
        Ok(Self {
            cell_source: cell_source.into(),
            template_source: template_source.into(),
            turn_templates,
            injected_modules,
        })
    }
    pub fn cell_source(&self) -> &str {
        &self.cell_source
    }
    pub fn template_source(&self) -> &str {
        &self.template_source
    }
    pub fn turn_templates(&self) -> &[(String, String)] {
        &self.turn_templates
    }
    pub fn injected_modules(&self) -> &[String] {
        &self.injected_modules
    }
    /// Actor admission binds the exact source and compiler recipe inputs.
    /// Runtime view/native identities enter the separate admission digest.
    pub fn specification_digest(&self) -> [u8; 32] {
        let value = array([
            text("TidepoolCheckedCellSpecification1"),
            text(&self.cell_source),
            text(&self.template_source),
            Value::Array(
                self.turn_templates
                    .iter()
                    .map(|(kind, source)| array([text(kind), text(source)]))
                    .collect(),
            ),
        ]);
        let mut bytes = Vec::new();
        // Serialization of a closed Value is infallible for a Vec writer.
        ciborium::ser::into_writer(&value, &mut bytes).expect("specification encodes to memory");
        Sha256::digest(bytes).into()
    }
}

/// The one runtime-admission digest the source owner finalized for a cell.
/// The newtype keeps a bare `[u8; 32]` out of the consumer API, refuses the
/// all-zero value so an absent digest cannot stand in for an admission, and is
/// only ever produced once, before the admission is shared. A digest value is
/// still not authority: installing the compiled cell compares it with the
/// runtime admission that issued it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmissionDigest([u8; 32]);

impl AdmissionDigest {
    /// Finalize a runtime admission's digest. The admission owner computes the
    /// digest, calls this once before constructing its admission, and never
    /// re-derives or patches it afterwards.
    pub fn finalize(digest: [u8; 32]) -> Result<Self, CompileError> {
        if digest == [0; 32] {
            return Err(failure("runtime admission digest is absent"));
        }
        Ok(Self(digest))
    }
    pub fn bytes(self) -> [u8; 32] {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExactSignatureName {
    unit: String,
    module: String,
    namespace: String,
    occurrence: String,
}

/// A compiler-issued native IfaceType and its original external Names.
/// `presentation` is human-readable text; compilation consumes the opaque payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExactCheckedSignature {
    key: String,
    presentation: String,
    iface: Arc<[u8]>,
    names: Vec<ExactSignatureName>,
}

/// Independently issued canonical input type and its original owner interfaces.
/// Parser presentation is retained, but never participates in type equality.
#[derive(Clone, Debug)]
pub struct CanonicalInputTypeWitness {
    signature: ExactCheckedSignature,
    structure: Arc<[u8]>,
    interfaces: Vec<(String, String, String)>,
    metadata_digest: [u8; 32],
    original_bytes: Arc<[u8]>,
}

impl PartialEq for CanonicalInputTypeWitness {
    fn eq(&self, other: &Self) -> bool {
        self.structure == other.structure && self.interfaces == other.interfaces
    }
}
impl Eq for CanonicalInputTypeWitness {}

impl CanonicalInputTypeWitness {
    /// Seal of the complete compiler-issued payload, including its native
    /// signature. Semantic equality alone does not authenticate that payload.
    pub fn metadata_digest(&self) -> [u8; 32] {
        self.metadata_digest
    }
    /// Complete original compiler payload, retained independently of semantic equality.
    pub fn original_bytes(&self) -> &[u8] {
        &self.original_bytes
    }
    pub fn commitment(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(b"tidepool-canonical-input-type-1");
        hasher.update((self.structure.len() as u64).to_le_bytes());
        hasher.update(&self.structure);
        for (unit, module, fingerprint) in &self.interfaces {
            for value in [unit, module, fingerprint] {
                hasher.update((value.len() as u64).to_le_bytes());
                hasher.update(value.as_bytes());
            }
        }
        hasher.finalize().into()
    }
    pub fn interface_seals(&self) -> impl Iterator<Item = (&str, &str, &str)> {
        self.interfaces
            .iter()
            .map(|(unit, module, seal)| (unit.as_str(), module.as_str(), seal.as_str()))
    }
    pub fn signature(&self) -> &ExactCheckedSignature {
        &self.signature
    }
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, CompileError> {
        if bytes.len() > 4 * 1024 * 1024 {
            return Err(failure("canonical input witness byte bound"));
        }
        let decoded = decode(bytes)?;
        let mut canonical = Vec::new();
        ciborium::ser::into_writer(&decoded, &mut canonical).expect("witness encodes to memory");
        if canonical != bytes {
            return Err(failure("canonical input witness uses noncanonical CBOR"));
        }
        let fields = row(&decoded, 5)?;
        if string(&fields[0])? != "TPCANONICALINPUTTYPE1" || string(&fields[1])? != "1" {
            return Err(failure("canonical input witness version"));
        }
        let signature = decode_signature(&fields[2])?;
        if signature.key() != "activation-input" {
            return Err(failure("canonical input witness purpose"));
        }
        let Value::Bytes(structure) = &fields[3] else {
            return Err(failure("canonical input witness structure"));
        };
        let decoded_structure = decode(structure)?;
        let mut canonical_structure = Vec::new();
        ciborium::ser::into_writer(&decoded_structure, &mut canonical_structure)
            .expect("input structure encodes to memory");
        if canonical_structure != *structure {
            return Err(failure("canonical input structure uses noncanonical CBOR"));
        }
        let mut names = BTreeSet::new();
        let mut count = 0;
        validate_input_type_shape(&decoded_structure, 0, 0, &mut count, &mut names)?;
        let interfaces = list(&fields[4], 65536)?
            .iter()
            .map(|value| {
                let fields = row(value, 3)?;
                let unit = string(&fields[0])?.to_owned();
                let module = string(&fields[1])?.to_owned();
                let fingerprint = string(&fields[2])?.to_owned();
                if unit.is_empty()
                    || module.is_empty()
                    || fingerprint.len() != 64
                    || !fingerprint
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                {
                    return Err(failure("canonical input witness interface seal"));
                }
                Ok((unit, module, fingerprint))
            })
            .collect::<Result<Vec<_>, CompileError>>()?;
        if interfaces
            .windows(2)
            .any(|pair| (&pair[0].0, &pair[0].1) >= (&pair[1].0, &pair[1].1))
            || interfaces
                .iter()
                .map(|(unit, module, _)| (unit.clone(), module.clone()))
                .collect::<BTreeSet<_>>()
                != names
        {
            return Err(failure("canonical input witness owner coverage"));
        }
        Ok(Self {
            signature,
            structure: structure.clone().into(),
            interfaces,
            metadata_digest: Sha256::digest(bytes).into(),
            original_bytes: bytes.into(),
        })
    }
}

impl<'de> serde::Deserialize<'de> for CanonicalInputTypeWitness {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_bytes(&deserialize_type_evidence_bytes(deserializer)?)
            .map_err(serde::de::Error::custom)
    }
}

fn deserialize_type_evidence_bytes<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<u8>, D::Error> {
    let encoded = <String as serde::Deserialize>::deserialize(deserializer)?;
    if encoded.len() > 8 * 1024 * 1024 || encoded.len() % 2 != 0 {
        return Err(serde::de::Error::custom("native type evidence hex bound"));
    }
    encoded
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let digit = |byte: u8| match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                _ => None,
            };
            digit(pair[0])
                .zip(digit(pair[1]))
                .map(|(high, low)| high * 16 + low)
                .ok_or_else(|| serde::de::Error::custom("native type evidence hex"))
        })
        .collect::<Result<Vec<_>, D::Error>>()
}

fn validate_input_type_shape(
    value: &Value,
    depth: usize,
    binders: usize,
    count: &mut usize,
    owners: &mut BTreeSet<(String, String)>,
) -> Result<(), CompileError> {
    if depth > 128 || *count >= 65536 {
        return Err(failure("canonical input type shape bound"));
    }
    *count += 1;
    let fields = list(value, 65536)?;
    let tag = fields
        .first()
        .ok_or_else(|| failure("canonical input type shape tag"))?;
    let recurse = |value: &Value, count: &mut usize, owners: &mut BTreeSet<(String, String)>| {
        validate_input_type_shape(value, depth + 1, binders, count, owners)
    };
    match string(tag)? {
        "bound" => {
            let fields = row(value, 2)?;
            let Value::Integer(index) = fields[1] else {
                return Err(failure("canonical input bound variable"));
            };
            if usize::try_from(index)
                .ok()
                .is_none_or(|index| index >= binders)
            {
                return Err(failure("canonical input free variable"));
            }
        }
        "con" => {
            let fields = row(value, 3)?;
            let name = row(&fields[1], 4)?;
            if !matches!(string(&name[2])?, "type" | "data") || string(&name[3])?.is_empty() {
                return Err(failure("canonical input type Name"));
            }
            owners.insert((string(&name[0])?.to_owned(), string(&name[1])?.to_owned()));
            for argument in list(&fields[2], 65536)? {
                recurse(argument, count, owners)?;
            }
        }
        "app" => {
            let fields = row(value, 3)?;
            recurse(&fields[1], count, owners)?;
            recurse(&fields[2], count, owners)?;
        }
        "fun" => {
            let fields = row(value, 5)?;
            if !matches!(fields[1], Value::Integer(tag) if u64::try_from(tag).ok().is_some_and(|tag| tag < 4))
            {
                return Err(failure("canonical input function flag"));
            }
            for field in &fields[2..] {
                recurse(field, count, owners)?;
            }
        }
        "forall" => {
            let fields = row(value, 4)?;
            if !matches!(fields[1], Value::Integer(tag) if u64::try_from(tag).ok().is_some_and(|tag| tag < 3))
            {
                return Err(failure("canonical input forall visibility"));
            }
            recurse(&fields[2], count, owners)?;
            validate_input_type_shape(&fields[3], depth + 1, binders + 1, count, owners)?;
        }
        "literal" => {
            let fields = row(value, 3)?;
            let valid = match (string(&fields[1])?, &fields[2]) {
                ("nat", Value::Text(value)) => {
                    !value.is_empty()
                        && value.bytes().all(|byte| byte.is_ascii_digit())
                        && (value == "0" || !value.starts_with('0'))
                }
                ("symbol", Value::Text(_)) => true,
                ("char", Value::Integer(value)) => u32::try_from(*value)
                    .ok()
                    .and_then(char::from_u32)
                    .is_some(),
                _ => false,
            };
            if !valid {
                return Err(failure("canonical input type literal"));
            }
        }
        _ => return Err(failure("canonical input type shape version")),
    }
    Ok(())
}

impl ExactCheckedSignature {
    pub fn key(&self) -> &str {
        &self.key
    }
    pub fn presentation(&self) -> &str {
        &self.presentation
    }
    pub fn names(&self) -> &[ExactSignatureName] {
        &self.names
    }
}

/// Compiler-issued closure/data tier for one original bound binder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorldItemBinderTier {
    ForceData,
    RetainOpaque,
}

/// The host authority attached to an original binder, if any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorldItemHostAuthority {
    JsonValue,
    Text,
}

/// One decoded original binder from a world item's field 10. It retains the
/// compiler-issued name, stable variable id, module, tier and optional type
/// identity; it issues no runtime value or execution permission.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WorldItemBinder {
    name: String,
    varid: u64,
    module: String,
    tier: WorldItemBinderTier,
    type_display: String,
    root_head: Option<Value>,
    host_authority: Option<WorldItemHostAuthority>,
}

impl WorldItemBinder {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
    pub(crate) fn varid(&self) -> u64 {
        self.varid
    }
    pub(crate) fn module(&self) -> &str {
        &self.module
    }
    pub(crate) fn tier(&self) -> WorldItemBinderTier {
        self.tier
    }
    pub(crate) fn type_display(&self) -> &str {
        &self.type_display
    }
    pub(crate) fn root_head(&self) -> Option<&Value> {
        self.root_head.as_ref()
    }
    pub(crate) fn host_authority(&self) -> Option<WorldItemHostAuthority> {
        self.host_authority
    }
}

/// Native result types captured at one original request site. The complete
/// payload belongs to the site's metadata seal; presentation never issues it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestTypeSignatures {
    reply: ExactCheckedSignature,
    progress: Option<ExactCheckedSignature>,
    metadata_digest: [u8; 32],
}

impl RequestTypeSignatures {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &ExactCheckedSignature> {
        std::iter::once(&self.reply).chain(self.progress.iter())
    }
    pub fn reply(&self) -> &ExactCheckedSignature {
        &self.reply
    }
    pub fn progress(&self) -> Option<&ExactCheckedSignature> {
        self.progress.as_ref()
    }
    pub fn metadata_digest(&self) -> [u8; 32] {
        self.metadata_digest
    }
    pub fn authorization_value(&self) -> Value {
        array([
            text("TPREQUESTTYPESIGNATURES1"),
            text("1"),
            encode_signature(&self.reply),
            self.progress.as_ref().map_or(Value::Null, encode_signature),
        ])
    }
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, CompileError> {
        if bytes.len() > 4 * 1024 * 1024 {
            return Err(failure("request type signatures byte bound"));
        }
        let value = decode(bytes)?;
        let fields = row(&value, 4)?;
        if string(&fields[0])? != "TPREQUESTTYPESIGNATURES1" || string(&fields[1])? != "1" {
            return Err(failure("request type signatures version"));
        }
        let reply = decode_signature(&fields[2])?;
        let progress = match &fields[3] {
            Value::Null => None,
            value => Some(decode_signature(value)?),
        };
        if reply.key() != "request-reply"
            || progress
                .as_ref()
                .is_some_and(|signature| signature.key() != "request-progress")
        {
            return Err(failure("request type signatures purpose"));
        }
        Ok(Self {
            reply,
            progress,
            metadata_digest: Sha256::digest(bytes).into(),
        })
    }
}

impl<'de> serde::Deserialize<'de> for RequestTypeSignatures {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_bytes(&deserialize_type_evidence_bytes(deserializer)?)
            .map_err(serde::de::Error::custom)
    }
}

impl ExactSignatureName {
    pub fn unit(&self) -> &str {
        &self.unit
    }
    pub fn module(&self) -> &str {
        &self.module
    }
    pub fn namespace(&self) -> &str {
        &self.namespace
    }
    pub fn occurrence(&self) -> &str {
        &self.occurrence
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckedItemKind {
    Declaration,
    Bind,
    Expression,
}

/// Required completion of a compiler-issued item. The author's syntax alone
/// cannot distinguish a pure observation from an action whose result is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckedItemRequirement {
    Declaration,
    PureDiscard,
    Executable,
}

#[derive(Clone, Debug)]
pub(crate) struct CheckedItem {
    kind: CheckedItemKind,
    source: String,
    binders: Vec<String>,
    expression: Option<(CheckedExpressionLift, Value)>,
    signatures: Vec<ExactCheckedSignature>,
}

pub struct ExactCheckedCell {
    world: Arc<crate::compiler_world::CheckedWorldCellProgram>,
    producer: [u8; 32],
    declaration_context: Arc<crate::declaration_context::ExactDeclarationContext>,
    receipt_digest: [u8; 32],
    checked_source: Arc<str>,
    observations: Arc<[u8]>,
    planned_declarations: BTreeMap<usize, PlannedCheckedDeclaration>,
    typed_segments: Vec<CheckedTypedSegmentPlan>,
    value_inputs: Arc<CheckedValueInputs>,
    stage_native_products: Vec<crate::declaration_context::WorldStageNativeProducts>,
}

impl std::fmt::Debug for ExactCheckedCell {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExactCheckedCell")
            .field("world_certificate", self.world.certificate_sha256())
            .field("producer", &self.producer)
            .field("declaration_context", &self.declaration_context)
            .field("receipt_digest", &self.receipt_digest)
            .field("checked_source", &self.checked_source)
            .field("observations", &self.observations)
            .field("planned_declarations", &self.planned_declarations)
            .field("typed_segments", &self.typed_segments)
            .field("value_inputs", &self.value_inputs)
            .finish()
    }
}

/// Compiler-issued normalization of one ordered inference segment. This
/// observation cannot reserve identities or construct a checked capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedTypedSegmentPlan {
    digest: String,
    root: String,
    items: Vec<CheckedTypedSegmentItem>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedTypedSegmentItem {
    ordinal: usize,
    entry: String,
    placement: CheckedPlannedCellSlot,
    body: CheckedTypedSegmentBody,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckedTypedSegmentBody {
    Action {
        step: String,
        probe: String,
        marker: String,
        captures: Vec<String>,
    },
    Let {
        marker: String,
        captures: Vec<String>,
    },
    Observation {
        probe: String,
    },
}

impl CheckedTypedSegmentPlan {
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn root(&self) -> &str {
        &self.root
    }
    pub fn items(&self) -> &[CheckedTypedSegmentItem] {
        &self.items
    }
}

impl CheckedTypedSegmentItem {
    pub fn ordinal(&self) -> usize {
        self.ordinal
    }
    pub fn entry(&self) -> &str {
        &self.entry
    }
    pub fn generation(&self) -> Option<u64> {
        self.placement.generation()
    }
    pub fn placement(&self) -> &CheckedPlannedCellSlot {
        &self.placement
    }
    pub fn value_generation(&self) -> Result<u64, CompileError> {
        self.placement.value_generation()
    }
    pub fn body(&self) -> &CheckedTypedSegmentBody {
        &self.body
    }
}

impl CheckedTypedSegmentBody {
    /// Ordered capture names the compiler issued for this typed item. A world
    /// item's original binders and checked signatures must follow this order.
    pub(crate) fn captures(&self) -> Vec<&str> {
        match self {
            Self::Action { captures, .. } | Self::Let { captures, .. } => {
                captures.iter().map(String::as_str).collect()
            }
            Self::Observation { .. } => Vec::new(),
        }
    }
}

/// Read-only original identities from a final ordered compiler receipt.
/// Constructing this projection cannot issue an ordered checked capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckedPlannedCellSlot {
    Prologue { declaration: u64 },
    Declaration { declaration: u64 },
    Bind { value: u64 },
    Expression,
}

impl CheckedPlannedCellSlot {
    pub fn generation(&self) -> Option<u64> {
        match self {
            Self::Prologue { declaration } | Self::Declaration { declaration } => {
                Some(*declaration)
            }
            Self::Bind { value } => Some(*value),
            Self::Expression => None,
        }
    }
    pub fn value_generation(&self) -> Result<u64, CompileError> {
        match self {
            Self::Bind { value } => Ok(*value),
            _ => Err(failure("item has no reserved value generation")),
        }
    }
}

pub(crate) fn decode_world_typed_segment_plans(
    value: &Value,
    reservation: &crate::cell_plan::CompilerWorldCellReservation,
) -> Result<Vec<CheckedTypedSegmentPlan>, CompileError> {
    decode_typed_segment_plan_facts(
        value,
        reservation.plan().items(),
        &reservation.slots().collect::<Vec<_>>(),
        *reservation.admission_digest(),
    )
}

fn decode_typed_segment_plan_facts(
    value: &Value,
    parsed_items: &[crate::cell_plan::ParsedCellPlanItem],
    slots: &[CheckedPlannedCellSlot],
    reservation_digest: [u8; 32],
) -> Result<Vec<CheckedTypedSegmentPlan>, CompileError> {
    use crate::cell_plan::ParsedCellPlanKind as Kind;
    let expected = parsed_items
        .iter()
        .filter(|item| matches!(item.kind(), Kind::Bind | Kind::Expression))
        .map(|item| item.index())
        .collect::<Vec<_>>();
    let mut consumed = Vec::new();
    let mut plans = Vec::new();
    for value in list(value, 10000)? {
        let fields = row(value, 4)?;
        let digest = string(&fields[0])?;
        let reservation = string(&fields[1])?;
        let root = string(&fields[2])?;
        if reservation != hex(&reservation_digest) || root.is_empty() || root.len() > 65536 {
            return Err(failure("typed segment root or reservation differs"));
        }
        let mut hash = Sha256::new();
        let mut frame = |value: &str| {
            hash.update(value.len().to_string().as_bytes());
            hash.update(b":");
            hash.update(value.as_bytes());
        };
        frame("tidepool-typed-segment-plan-v2");
        frame(reservation);
        frame(root);
        let mut reserved = BTreeSet::from([root.to_owned()]);
        let mut generations = BTreeSet::new();
        let mut items = Vec::new();
        for value in list(&fields[3], 10000)? {
            let item = row(value, 8)?;
            let integer = |value: &Value| match value {
                Value::Integer(value) => u64::try_from(*value).map_err(failure),
                _ => Err(failure("typed segment item number is not integer")),
            };
            let ordinal = usize::try_from(integer(&item[0])?).map_err(failure)?;
            let entry = string(&item[1])?;
            let generation = match &item[2] {
                Value::Null => None,
                value => Some(integer(value)?),
            };
            let kind = string(&item[3])?;
            let step = string(&item[4])?;
            let probe = string(&item[5])?;
            let marker = string(&item[6])?;
            let captures = list(&item[7], 65536)?
                .iter()
                .map(|value| string(value).map(str::to_owned))
                .collect::<Result<Vec<_>, _>>()?;
            let parsed = parsed_items
                .get(ordinal)
                .ok_or_else(|| failure("typed segment item is outside parser plan"))?;
            if consumed.len() >= expected.len()
                || expected[consumed.len()] != ordinal
                || generation
                    .is_some_and(|generation| generation == 0 || !generations.insert(generation))
                || entry.is_empty()
                || entry.len() > 65536
                || !reserved.insert(entry.to_owned())
                || captures
                    .iter()
                    .any(|name| name.is_empty() || name.len() > 65536)
                || captures.iter().collect::<BTreeSet<_>>().len() != captures.len()
                || items
                    .last()
                    .is_some_and(|prior: &CheckedTypedSegmentItem| prior.ordinal + 1 != ordinal)
            {
                return Err(failure("typed segment item order or identities differ"));
            }
            frame(&ordinal.to_string());
            frame(entry);
            frame(
                &generation
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            );
            frame(kind);
            let body = match (kind, parsed.kind(), slots.get(ordinal)) {
                ("action", Kind::Bind, Some(CheckedPlannedCellSlot::Bind { value }))
                    if Some(*value) == generation
                        && captures == parsed.binders()
                        && matches!(
                            parsed.binding_form(),
                            Some(
                                crate::cell_plan::ParsedCellBindingForm::Action
                                    | crate::cell_plan::ParsedCellBindingForm::Recursive
                            )
                        ) =>
                {
                    for name in [step, probe, marker] {
                        if name.is_empty()
                            || name.len() > 65536
                            || !reserved.insert(name.to_owned())
                        {
                            return Err(failure("typed action reserved names differ"));
                        }
                        frame(name);
                    }
                    frame(&captures.len().to_string());
                    for name in &captures {
                        frame(name);
                    }
                    CheckedTypedSegmentBody::Action {
                        step: step.into(),
                        probe: probe.into(),
                        marker: marker.into(),
                        captures,
                    }
                }
                ("let", Kind::Bind, Some(CheckedPlannedCellSlot::Bind { value }))
                    if Some(*value) == generation
                        && step.is_empty()
                        && probe.is_empty()
                        && captures == parsed.binders()
                        && parsed.binding_form()
                            == Some(crate::cell_plan::ParsedCellBindingForm::Let) =>
                {
                    if marker.is_empty()
                        || marker.len() > 65536
                        || !reserved.insert(marker.to_owned())
                    {
                        return Err(failure("typed let reserved marker differs"));
                    }
                    frame(marker);
                    frame(&captures.len().to_string());
                    for name in &captures {
                        frame(name);
                    }
                    CheckedTypedSegmentBody::Let {
                        marker: marker.into(),
                        captures,
                    }
                }
                ("observation", Kind::Expression, Some(CheckedPlannedCellSlot::Expression))
                    if generation.is_none()
                        && marker.is_empty()
                        && step.is_empty()
                        && captures.is_empty() =>
                {
                    if probe.is_empty()
                        || probe.len() > 65536
                        || !reserved.insert(probe.to_owned())
                        || !reserved.insert(format!("{probe}_unit"))
                    {
                        return Err(failure("typed observation reserved names differ"));
                    }
                    frame(probe);
                    CheckedTypedSegmentBody::Observation {
                        probe: probe.into(),
                    }
                }
                _ => {
                    return Err(failure(
                        "typed item capture plan differs from parser or reservation",
                    ))
                }
            };
            consumed.push(ordinal);
            items.push(CheckedTypedSegmentItem {
                ordinal,
                entry: entry.into(),
                placement: slots[ordinal].clone(),
                body,
            });
        }
        drop(frame);
        if items
            .last()
            .is_some_and(|last| expected.get(consumed.len()) == Some(&(last.ordinal + 1)))
        {
            return Err(failure(
                "typed inference segment was split without a declaration boundary",
            ));
        }
        let expected_digest: [u8; 32] = hash.finalize().into();
        if items.is_empty() || digest != hex(&expected_digest) {
            return Err(failure("typed segment normalization digest differs"));
        }
        plans.push(CheckedTypedSegmentPlan {
            digest: digest.into(),
            root: root.into(),
            items,
        });
    }
    if consumed != expected {
        return Err(failure("typed segment inventory omits parser items"));
    }
    Ok(plans)
}

/// Complete immutable output of one admitted compiler transaction. Preparing
/// interfaces never asserts that the corresponding native binding is live.
pub struct CellProgram {
    checked: Arc<ExactCheckedCell>,
    items: Vec<CellProgramItem>,
}

impl std::fmt::Debug for CellProgram {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CellProgram")
            .field("checked", &self.checked)
            .field("items", &self.items)
            .finish()
    }
}

#[derive(Debug)]
pub struct CellProgramItem {
    pub(crate) context: CellProgramItemContext,
    pub(crate) step: CellProgramStep,
}

#[derive(Debug)]
pub enum CellProgramStep {
    Declaration(ExactCheckedItem),
    PureDiscard(ExactCheckedItem),
    Executable(ExecutableCellItem),
}

#[derive(Debug)]
pub(crate) struct CellProgramItemContext {
    pub(crate) context: Arc<crate::declaration_context::ExactDeclarationContext>,
    pub(crate) source_lexical: Vec<crate::declaration_join::ExactLexicalNode>,
}

#[derive(Debug)]
pub struct ExecutableCellItem {
    pub(crate) native: Arc<ExactCompiledItem>,
    pub(crate) turn: Arc<[u8]>,
    pub(crate) products: Arc<crate::artifacts::SealedTurnProducts>,
}

impl CellProgram {
    pub(crate) fn seal(
        checked: Arc<ExactCheckedCell>,
        items: Vec<CellProgramItem>,
    ) -> Result<Arc<Self>, CompileError> {
        if items.len() != checked.item_count() {
            return Err(failure("program length differs from the checked cell"));
        }
        // Typed segments cover only bindings and expressions. Check the
        // runtime step against its proof here so declarations are covered too.
        for (ordinal, issued) in items.iter().enumerate() {
            let item = issued.checked_item();
            if item.index() != ordinal || !Arc::ptr_eq(&item.cell, &checked) {
                return Err(failure("items do not form this checked cell in order"));
            }
            let requirement = match issued.step() {
                CellProgramStep::Declaration(_) => CheckedItemRequirement::Declaration,
                CellProgramStep::PureDiscard(_) => CheckedItemRequirement::PureDiscard,
                CellProgramStep::Executable(_) => CheckedItemRequirement::Executable,
            };
            if requirement != item.requirement() {
                return Err(failure("program step differs from its checked item"));
            }
        }
        let program = Self { checked, items };
        program.validate_typed_entries()?;
        Ok(Arc::new(program))
    }

    pub fn checked_cell(&self) -> &Arc<ExactCheckedCell> {
        &self.checked
    }
    pub fn world_program(&self) -> &Arc<crate::compiler_world::CheckedWorldCellProgram> {
        self.checked.world_program()
    }
    pub fn admission_digest(&self) -> [u8; 32] {
        self.checked.admission_digest()
    }
    pub fn items(&self) -> &[CellProgramItem] {
        &self.items
    }
    pub fn typed_segments(&self) -> &[CheckedTypedSegmentPlan] {
        &self.checked.typed_segments
    }
    /// Validate the issued native entry or checked discard for every normalized
    /// item before the runtime opens an ordered execution prefix.
    fn validate_typed_entries(&self) -> Result<(), CompileError> {
        for plan in self.typed_segments() {
            for planned in plan.items() {
                let issued = self
                    .items
                    .get(planned.ordinal())
                    .ok_or_else(|| failure("normalized item has no checked product"))?;
                let item = issued.checked_item();
                if let crate::compiler_world::WorldItemProofKind::PureDiscard {
                    segment_digest,
                    entry,
                    ..
                } = item.proof_kind()
                {
                    if segment_digest != plan.digest()
                        || entry != planned.entry()
                        || !matches!(planned.body(), CheckedTypedSegmentBody::Observation { .. })
                    {
                        return Err(failure(
                            "pure discard differs from its normalized observation",
                        ));
                    }
                    continue;
                }
                let native = issued
                    .native()
                    .ok_or_else(|| failure("normalized item has no native entry"))?;
                let proof = native.typed_entry();
                if proof.plan_digest() != plan.digest()
                    || proof.origin().occurrence != plan.root()
                    || proof.entry().occurrence != planned.entry()
                    || native.generation() != planned.generation()
                {
                    return Err(failure(
                        "native typed entry differs from the normalized ordered item",
                    ));
                }
            }
        }
        Ok(())
    }
}

impl CellProgramItem {
    /// The admitted continuation after this item, including prior completed
    /// native targets. Its output evidence separately owns this target's context.
    pub(crate) fn compiler_context(
        &self,
    ) -> &Arc<crate::declaration_context::ExactDeclarationContext> {
        &self.context.context
    }
    pub(crate) fn source_lexical(&self) -> &[crate::declaration_join::ExactLexicalNode] {
        &self.context.source_lexical
    }
    pub fn step(&self) -> &CellProgramStep {
        &self.step
    }
    pub fn checked_item(&self) -> &ExactCheckedItem {
        match &self.step {
            CellProgramStep::Declaration(item) | CellProgramStep::PureDiscard(item) => item,
            CellProgramStep::Executable(item) => item.native.item(),
        }
    }
    fn execution(&self) -> Option<&ExecutableCellItem> {
        match &self.step {
            CellProgramStep::Executable(item) => Some(item),
            CellProgramStep::Declaration(_) | CellProgramStep::PureDiscard(_) => None,
        }
    }
    pub fn native(&self) -> Option<&Arc<ExactCompiledItem>> {
        self.execution().map(ExecutableCellItem::native)
    }
    pub fn native_turn_bytes(&self) -> Option<&[u8]> {
        Some(&self.execution()?.turn)
    }
    /// Borrow this item's private stage directly from its checked cell.
    pub fn private_turn_source(&self) -> Option<&str> {
        let item = self.execution()?.native.item();
        let world = &item.cell.world;
        let stage = world.item_proofs().get(item.index)?.stage();
        if !stage.private() {
            return None;
        }
        stage.outputs().checked_source(world.checked_source())
    }
    pub fn native_products(&self) -> Option<&Arc<crate::artifacts::SealedTurnProducts>> {
        self.execution().map(ExecutableCellItem::products)
    }
}

impl ExecutableCellItem {
    pub fn native(&self) -> &Arc<ExactCompiledItem> {
        &self.native
    }
    pub fn products(&self) -> &Arc<crate::artifacts::SealedTurnProducts> {
        &self.products
    }
}

/// Checked baselines borrow the issuing value rows. This directory contains
/// only fresh outputs; membership never establishes input authority.
#[derive(Debug)]
pub(crate) struct CheckedValueInputs {
    directory: Arc<ValueInterfaceDirectory>,
    baseline: Vec<CapturedValueInterface>,
    initial_bytes: u64,
}

/// Same-request type outputs captured from the reserved checked-value owner.
/// These are not submitted inputs and grant no live native values.
#[derive(Clone, Debug)]
pub(crate) struct ProducedValueTypeInterfaces {
    interfaces: Arc<[ProducedValueTypeInterface]>,
    lookup: Arc<ProducedValueTypeLookup>,
    selection: ProducedValueTypeSelection,
}

#[derive(Debug)]
struct ProducedValueTypeLookup {
    artifacts: BTreeMap<crate::artifact_inventory::ArtifactId, usize>,
    generations: BTreeMap<u64, usize>,
}

#[derive(Clone, Debug)]
struct ProducedValueTypeSelection(std::ops::Range<usize>);

impl ProducedValueTypeSelection {
    fn includes(&self, ordinal: usize) -> bool {
        ordinal < self.0.end
    }

    fn requires(&self, ordinal: usize) -> bool {
        self.0.contains(&ordinal)
    }

    fn for_item(&self, ordinal: usize) -> Result<Self, CompileError> {
        if !self.requires(ordinal) {
            return Err(failure(
                "produced type item differs from its reserved segment",
            ));
        }
        Ok(Self(ordinal..ordinal + 1))
    }
}

#[cfg(test)]
mod produced_type_selection_tests {
    use super::ProducedValueTypeSelection;

    #[test]
    fn item_prefix_uses_ordinals_with_sparse_generations_and_empty_slots() {
        for generations in [[901, 40, 900, 3, 1000], [2, 9900, 1, 550, 7]] {
            // Prior binding, declaration barrier, current segment binding,
            // discard binding, observation, binding, and next-segment binding.
            // These are ordinal policy facts, not compiler certificates.
            let slots = [
                Some(generations[0]),
                None,
                Some(generations[1]),
                None,
                Some(generations[2]),
                Some(generations[3]),
                Some(generations[4]),
            ];
            let captured = slots
                .iter()
                .enumerate()
                .filter_map(|(ordinal, generation)| generation.map(|value| (ordinal, value)))
                .collect::<Vec<_>>();
            let segment = ProducedValueTypeSelection(2..6);
            let mut expected = vec![generations[0]];
            for ordinal in 2..6 {
                if let Some(value) = slots[ordinal] {
                    expected.push(value);
                }
                let item = segment.for_item(ordinal).unwrap();
                let visible = captured
                    .iter()
                    .filter(|(index, _)| item.includes(*index))
                    .map(|(_, generation)| *generation)
                    .collect::<Vec<_>>();
                let required = captured
                    .iter()
                    .filter(|(index, _)| item.requires(*index))
                    .map(|(_, generation)| *generation)
                    .collect::<Vec<_>>();
                assert_eq!(visible, expected);
                assert_eq!(required, slots[ordinal].into_iter().collect::<Vec<_>>());
                assert!(
                    item.for_item(ordinal + 1).is_err(),
                    "a selected view cannot widen"
                );
                assert!(
                    item.for_item(ordinal - 1).is_err(),
                    "a selected view cannot change its current output"
                );
            }
            assert!(segment.for_item(1).is_err());
            assert!(segment.for_item(6).is_err());
            let declaration = ProducedValueTypeSelection(2..2);
            assert!(declaration.includes(0));
            assert!(!declaration.includes(2));
            assert!((0..slots.len()).all(|ordinal| !declaration.requires(ordinal)));
            assert!(declaration.for_item(2).is_err());
        }
    }
}

#[derive(Debug)]
struct ProducedValueTypeInterface {
    ordinal: usize,
    interface: Arc<crate::recovery_artifacts::CertifiedValueInterface>,
    input: ValueInterfaceBytes,
    // One produced output may be consumed through Ordinary and Prepared views.
    // Physical promotion belongs to this issuer, independently of either view.
    row: crate::declaration_context::CheckedValueRowIssuer,
}

impl ProducedValueTypeInterfaces {
    fn from_outputs(
        interfaces: Vec<ProducedValueTypeInterface>,
        segment: std::ops::Range<usize>,
    ) -> Result<Self, CompileError> {
        let mut lookup = ProducedValueTypeLookup {
            artifacts: BTreeMap::new(),
            generations: BTreeMap::new(),
        };
        for (index, output) in interfaces.iter().enumerate() {
            if output.ordinal >= segment.end
                || (index > 0 && interfaces[index - 1].ordinal >= output.ordinal)
                || output.input.owner.kind != tidepool_repr::SessionModuleKind::Val
                || lookup
                    .artifacts
                    .insert(output.interface.artifact_id(), index)
                    .is_some()
                || lookup
                    .generations
                    .insert(output.input.owner.gen.0, index)
                    .is_some()
            {
                return Err(failure(
                    "produced type inventory repeats or reorders an output",
                ));
            }
        }
        Ok(Self {
            interfaces: interfaces.into(),
            lookup: Arc::new(lookup),
            selection: ProducedValueTypeSelection(segment),
        })
    }

    /// Keep complete physical output custody private while selecting only the
    /// current segment's mandatory outputs and preceding type evidence.
    pub(crate) fn for_segment(
        &self,
        segment: std::ops::Range<usize>,
    ) -> Result<Self, CompileError> {
        if segment.start < self.selection.0.start
            || segment.end > self.selection.0.end
            || segment.start > segment.end
        {
            return Err(failure(
                "produced type segment widens physical output selection",
            ));
        }
        Ok(Self {
            interfaces: self.interfaces.clone(),
            lookup: self.lookup.clone(),
            selection: ProducedValueTypeSelection(segment),
        })
    }

    fn output(
        &self,
        owner: tidepool_repr::SessionModule,
    ) -> Result<&ProducedValueTypeInterface, CompileError> {
        self.lookup
            .generations
            .get(&owner.gen.0)
            .map(|index| &self.interfaces[*index])
            .filter(|output| self.selection.requires(output.ordinal) && output.input.owner == owner)
            .ok_or_else(|| failure("current item lacks its captured value interface"))
    }

    pub(crate) fn current_interface(
        &self,
        generation: u64,
    ) -> Result<&Arc<crate::recovery_artifacts::CertifiedValueInterface>, CompileError> {
        Ok(&self
            .output(tidepool_repr::SessionModule::val(
                tidepool_repr::Generation(generation),
            ))?
            .interface)
    }

    pub(crate) fn owns_artifact(&self, artifact: crate::artifact_inventory::ArtifactId) -> bool {
        self.lookup.artifacts.contains_key(&artifact)
    }

    pub(crate) fn selects_artifact(&self, artifact: crate::artifact_inventory::ArtifactId) -> bool {
        self.lookup
            .artifacts
            .get(&artifact)
            .is_some_and(|index| self.selection.includes(self.interfaces[*index].ordinal))
    }

    /// Select one actual item from the once-captured segment inventory. Earlier
    /// outputs may supply type dependencies; its own output is mandatory and
    /// later outputs cannot authorize any row in this item's packet.
    pub(crate) fn for_item(&self, ordinal: usize) -> Result<Self, CompileError> {
        Ok(Self {
            interfaces: self.interfaces.clone(),
            lookup: self.lookup.clone(),
            selection: self.selection.for_item(ordinal)?,
        })
    }

    /// A byte-equal recapture is not a view of this physical output owner.
    /// Every view preserves the paired immutable entries and lookup; only its
    /// ordinal selection changes.
    pub(crate) fn is_item_of(&self, segment: &Self) -> bool {
        Arc::ptr_eq(&self.lookup, &segment.lookup)
            && self.selection.0.start.checked_add(1) == Some(self.selection.0.end)
            && segment.selection.requires(self.selection.0.start)
    }

    pub(crate) fn before_segment(&self) -> Self {
        Self {
            interfaces: Arc::clone(&self.interfaces),
            lookup: Arc::clone(&self.lookup),
            selection: ProducedValueTypeSelection(self.selection.0.start..self.selection.0.start),
        }
    }

    pub(crate) fn follows(&self, previous: &Self) -> bool {
        Arc::ptr_eq(&self.lookup, &previous.lookup)
            && self.selection.0.start == previous.selection.0.end
            && self.selection.0.start.checked_add(1) == Some(self.selection.0.end)
    }

    pub(crate) fn matches_artifact(
        &self,
        entry: &crate::artifact_inventory::ArtifactEntry,
    ) -> bool {
        matches!(
            &entry.payload,
            crate::artifact_inventory::ArtifactPayload::Interface(
                _,
                crate::artifact_inventory::JoinedInterfaceRole::ValueInterface
            )
        ) && self.selects_artifact(entry.descriptor.id)
    }

    pub(crate) fn interfaces(
        &self,
    ) -> impl Iterator<Item = &Arc<crate::recovery_artifacts::CertifiedValueInterface>> {
        let end = self
            .interfaces
            .partition_point(|output| self.selection.includes(output.ordinal));
        self.interfaces[..end]
            .iter()
            .map(|output| &output.interface)
    }

    pub(crate) fn required(
        &self,
    ) -> impl Iterator<Item = &Arc<crate::recovery_artifacts::CertifiedValueInterface>> {
        let start = self
            .interfaces
            .partition_point(|output| output.ordinal < self.selection.0.start);
        let end = self
            .interfaces
            .partition_point(|output| self.selection.includes(output.ordinal));
        self.interfaces[start..end]
            .iter()
            .map(|output| &output.interface)
    }
}

/// Work performed by the immutable checked input owner. These observations
/// exclude compiler-side reads and publication copies and grant no authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CheckedInputWork {
    pub initial_files_written: u64,
    pub initial_bytes_written_and_hashed: u64,
}

/// Exact interface bytes are distinct from compiler-certified output authority.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ValueInterfaceBytes {
    owner: tidepool_repr::SessionModule,
    module: String,
    bytes: Arc<[u8]>,
    path: std::path::PathBuf,
    digest: String,
}

#[derive(Debug)]
pub(crate) struct ValueInterfaceDirectory(pub(crate) Arc<tempfile::TempDir>);

impl PartialEq for ValueInterfaceDirectory {
    fn eq(&self, other: &Self) -> bool {
        self.0.path() == other.0.path()
    }
}
impl Eq for ValueInterfaceDirectory {}

#[derive(Clone, Debug)]
enum CapturedValueInterface {
    #[cfg(test)]
    Raw(ValueInterfaceBytes),
    Certified {
        input: ValueInterfaceBytes,
        original: Arc<CheckedValueArtifact>,
    },
}

impl CapturedValueInterface {
    fn input(&self) -> &ValueInterfaceBytes {
        match self {
            #[cfg(test)]
            Self::Raw(input) => input,
            Self::Certified { input, .. } => input,
        }
    }
}

/// An original checked output owns its certification and selected compiler
/// support, including the exact native byte custody needed by later consumers.
/// Its complete immutable TYPE product survives independently of producing staging.
#[derive(Debug)]
pub struct CheckedValueArtifact {
    interface: ValueInterfaceBytes,
    authority: ([u8; 32], [u8; 32]),
    certified_interface: Arc<crate::recovery_artifacts::CertifiedValueInterface>,
    compiler_support: crate::artifact_inventory::CompilerSourceSupport,
    source_lexical: Vec<crate::declaration_join::ExactLexicalNode>,
    template_imports: Option<Arc<crate::declaration_context::TemplateImportEvidence>>,
    row: Arc<crate::declaration_context::CheckedValueTypeProduct>,
    type_interfaces: Arc<crate::declaration_context::SelectedTypeInterfaces>,
    original_interface_prototype: Option<Arc<ExactHostBindingPrototype>>,
}

impl CheckedValueArtifact {
    /// Reuse the same issued checked value, including its actual compiler inputs.
    /// Equal interface bytes from another row never replace this authority.
    pub fn same_issued_value_authority(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self.interface == other.interface
                && Arc::ptr_eq(&self.row, &other.row)
                && self.authority == other.authority
                && self.certified_interface == other.certified_interface
                && self
                    .compiler_support
                    .same_selected_acquisitions(&other.compiler_support)
                && self.source_lexical == other.source_lexical
                && self.template_imports == other.template_imports
                && self.original_interface_prototype == other.original_interface_prototype)
    }
}

/// Type-only issuance purpose. Neither purpose grants runtime value transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingInterfacePurpose {
    HostBuilt,
    OriginalLiveInput,
}

#[derive(Debug)]
enum BindingInterfaceEvidence {
    HostBuilt { original_binder: Value },
    OriginalLiveInput { witness: CanonicalInputTypeWitness },
}

/// Reusable native type authority extracted from one original compiler proof.
/// It retains only the type's original interface closure, never a new binder's
/// runtime admission or an authored execution claim.
#[derive(Debug)]
pub struct ExactHostBindingPrototype {
    signature: ExactCheckedSignature,
    evidence: BindingInterfaceEvidence,
    type_interfaces: Arc<crate::declaration_context::SelectedTypeInterfaces>,
    producer: [u8; 32],
    digest: [u8; 32],
}

impl PartialEq for ExactHostBindingPrototype {
    fn eq(&self, other: &Self) -> bool {
        self.digest == other.digest
    }
}
impl Eq for ExactHostBindingPrototype {}

impl ExactHostBindingPrototype {
    /// The retained native TYPE witness; this read grants no binding or execution.
    pub fn signature(&self) -> &ExactCheckedSignature {
        &self.signature
    }

    pub fn type_interfaces(&self) -> &Arc<crate::declaration_context::SelectedTypeInterfaces> {
        &self.type_interfaces
    }
    pub fn producer(&self) -> [u8; 32] {
        self.producer
    }
    pub fn from_checked(execution: &ExactCompiledItem) -> Result<Arc<Self>, CompileError> {
        let [signature] = execution.item().signatures() else {
            return Err(failure(
                "host prototype requires one original native signature",
            ));
        };
        let [binder] = execution.bound_binders.as_slice() else {
            return Err(failure("host prototype requires one original binder"));
        };
        let fields = row(binder, 7)?;
        let expected_key = typed_capture_signature_key(
            &execution.typed_entry().entry().occurrence,
            string(&fields[0])?,
        );
        if execution.item().kind() != CheckedItemKind::Bind
            || !matches!(string(&fields[6])?, "JsonValue" | "Text")
            || signature.key() != expected_key
        {
            return Err(failure("host prototype lacks original host type authority"));
        }
        let interface = execution
            .value_interface_certificate()
            .ok_or_else(|| failure("host prototype lacks its original value interface"))?;
        let context = Arc::new(
            crate::declaration_context::SelectedTypeInterfaces::from_checked_value_signature(
                &interface, signature,
            )?,
        );
        let producer = context.toolchain_identity_sha256();
        if producer != execution.item.cell.producer {
            return Err(failure(
                "host prototype value interface differs from its checked producer",
            ));
        }
        let mut encoded = Vec::new();
        ciborium::ser::into_writer(&encode_signature(signature), &mut encoded)
            .expect("signature encodes to memory");
        let mut hash = Sha256::new();
        hash.update(b"tidepool-host-binding-prototype-2");
        hash.update(producer);
        hash.update(context.semantic_sha256());
        hash.update(&encoded);
        Ok(Arc::new(Self {
            signature: signature.clone(),
            evidence: BindingInterfaceEvidence::HostBuilt {
                original_binder: binder.clone(),
            },
            type_interfaces: context,
            producer,
            digest: hash.finalize().into(),
        }))
    }

    /// Derive type authority from an authenticated original site context. The
    /// runtime pairs this proof with that site's separately owned live payload.
    pub fn from_original_input(
        witness: CanonicalInputTypeWitness,
        original_interfaces: Arc<crate::declaration_context::SelectedTypeInterfaces>,
    ) -> Result<Arc<Self>, CompileError> {
        let producer = original_interfaces.toolchain_identity_sha256();
        if producer == [0; 32] {
            return Err(failure(
                "original input context lacks its compiler producer",
            ));
        }
        let context = Arc::new(original_interfaces.select(&[&witness], &[])?);
        let mut encoded = Vec::new();
        ciborium::ser::into_writer(&encode_signature(witness.signature()), &mut encoded)
            .expect("signature encodes to memory");
        let mut digest = Sha256::new();
        digest.update(b"tidepool-original-live-input-prototype-2");
        digest.update(producer);
        digest.update(context.semantic_sha256());
        digest.update(witness.metadata_digest());
        digest.update(witness.commitment());
        digest.update(&encoded);
        Ok(Arc::new(Self {
            signature: witness.signature().clone(),
            evidence: BindingInterfaceEvidence::OriginalLiveInput { witness },
            type_interfaces: context,
            producer,
            digest: digest.finalize().into(),
        }))
    }

    pub fn purpose(&self) -> BindingInterfacePurpose {
        match self.evidence {
            BindingInterfaceEvidence::HostBuilt { .. } => BindingInterfacePurpose::HostBuilt,
            BindingInterfaceEvidence::OriginalLiveInput { .. } => {
                BindingInterfacePurpose::OriginalLiveInput
            }
        }
    }

    pub fn original_input_type(&self) -> Option<&CanonicalInputTypeWitness> {
        match &self.evidence {
            BindingInterfaceEvidence::OriginalLiveInput { witness } => Some(witness),
            BindingInterfaceEvidence::HostBuilt { .. } => None,
        }
    }

    fn purpose_offer(&self) -> Value {
        match &self.evidence {
            BindingInterfaceEvidence::HostBuilt { .. } => array([text("host-built")]),
            BindingInterfaceEvidence::OriginalLiveInput { witness } => array([
                text("original-live-input"),
                Value::Bytes(witness.original_bytes().to_vec()),
            ]),
        }
    }

    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Select the exact rows needed by this prototype after the issuing
    /// environment has been authenticated against the recipient.
    fn project(
        self: &Arc<Self>,
        context: &crate::declaration_context::ExactDeclarationContext,
    ) -> Result<PreparedHostType, CompileError> {
        let types = match &self.evidence {
            BindingInterfaceEvidence::HostBuilt { .. } => {
                context.select_original_type_interfaces(&[], &[&self.signature])?
            }
            BindingInterfaceEvidence::OriginalLiveInput { witness } => {
                context.select_original_type_interfaces(&[witness], &[])?
            }
        };
        Ok(PreparedHostType {
            prototype: self.clone(),
            types: Arc::new(types),
        })
    }

    /// A direct machine session may have no declarations yet.
    pub fn prepare_in_declarations(
        self: &Arc<Self>,
        base: Option<&crate::declaration_context::ExactDeclarationContext>,
    ) -> Result<PreparedHostType, CompileError> {
        match base {
            None => Ok(PreparedHostType {
                prototype: self.clone(),
                types: self.type_interfaces.clone(),
            }),
            Some(base) => {
                let context = base.clone().extend_type_interfaces(&self.type_interfaces)?;
                self.project(&context)
            }
        }
    }
}

/// One receiving World and the precise constructor prototypes prepared
/// together against it. Authority equality cannot add a later prototype.
pub struct PreparedHostTypes {
    world: Arc<crate::compiler_world::CompilerWorld>,
    prepared: Vec<PreparedHostType>,
}

impl PreparedHostTypes {
    pub fn world(&self) -> &Arc<crate::compiler_world::CompilerWorld> {
        &self.world
    }

    pub fn get(&self, prototype: &Arc<ExactHostBindingPrototype>) -> Option<&PreparedHostType> {
        self.prepared
            .iter()
            .find(|prepared| Arc::ptr_eq(&prepared.prototype, prototype))
    }
}

impl crate::compiler_world::CompilerWorld {
    pub fn prepare_host_types(
        self: &Arc<Self>,
        prototypes: &[Arc<ExactHostBindingPrototype>],
    ) -> Result<PreparedHostTypes, CompileError> {
        let world = self.with_imported_type_interfaces(
            prototypes
                .iter()
                .map(|prototype| prototype.type_interfaces()),
        )?;
        let prepared = prototypes
            .iter()
            .map(|prototype| prototype.project(world.host_binding_context()))
            .collect::<Result<_, _>>()?;
        Ok(PreparedHostTypes { world, prepared })
    }

    pub fn prepare_activation_type(
        &self,
        prototype: &Arc<ExactHostBindingPrototype>,
    ) -> Result<PreparedHostType, CompileError> {
        // A scaffold imports all observed inputs as one group. Reuse its
        // closed primary only for the prototype it actually admitted.
        if self
            .observed_input_prototype()
            .is_some_and(|observed| Arc::ptr_eq(observed, prototype))
        {
            return prototype.project(self.host_binding_context());
        }
        prototype.prepare_in_declarations(Some(self.host_binding_context()))
    }
}

/// A fresh binding has the sender's checked type and the receiver's exact
/// dependencies. The sender retains the original value and display evidence.
#[derive(Clone, Debug)]
pub struct PreparedHostType {
    prototype: Arc<ExactHostBindingPrototype>,
    types: Arc<crate::declaration_context::SelectedTypeInterfaces>,
}

impl PreparedHostType {
    pub fn interface_request(
        self,
        admission: [u8; 32],
        generation: tidepool_repr::Generation,
        binding: String,
    ) -> Result<Arc<HostBindingInterfaceRequest>, CompileError> {
        if admission == [0; 32] || generation.0 == 0 || binding.is_empty() {
            return Err(failure("invalid host interface reservation"));
        }
        Ok(Arc::new(HostBindingInterfaceRequest {
            prepared: self,
            admission,
            generation,
            binding,
        }))
    }
}

/// One reservation's compiler input. Only this request's own response can
/// settle it, even if another request produces identical bytes.
#[derive(Debug)]
pub struct HostBindingInterfaceRequest {
    prepared: PreparedHostType,
    admission: [u8; 32],
    generation: tidepool_repr::Generation,
    binding: String,
}

impl HostBindingInterfaceRequest {
    pub fn binding(&self) -> &str {
        &self.binding
    }

    pub fn generation(&self) -> tidepool_repr::Generation {
        self.generation
    }

    pub(crate) fn prepare_interface_offer(
        self: &Arc<Self>,
        producer: &[u8],
    ) -> Result<HostBindingInterfaceOffer, CompileError> {
        if crate::artifact_inventory::CanonicalProducerIdentity::from_producer_bytes(producer)
            .sha256()
            != self.prepared.prototype.producer
        {
            return Err(failure(
                "host interface offer differs from its original producer",
            ));
        }
        let directory = Arc::new(ValueInterfaceDirectory(Arc::new(
            tempfile::Builder::new()
                .prefix("tidepool-host-interface-")
                .tempdir()?,
        )));
        let mut input_resources = tidepool_extract_cmd::CompilerInputResources::default();
        input_resources.add_directory(Arc::clone(&directory.0));
        let compilation = self
            .prepared
            .types
            .prepare_compilation(&directory.0.path().join("inputs"), producer)?
            .materialize(&mut input_resources)?;
        let value = array([
            text("TPHOSTBINDINGINTERFACE"),
            text("2"),
            text(hex(&self.prepared.prototype.producer)),
            text(hex(&self.admission)),
            Value::Integer(self.generation.0.into()),
            text(&self.binding),
            encode_signature(&self.prepared.prototype.signature),
            text(compilation.manifest.to_string_lossy()),
            text(directory.0.path().to_string_lossy()),
            self.prepared.prototype.purpose_offer(),
        ]);
        let mut encoded = Vec::new();
        ciborium::ser::into_writer(&value, &mut encoded).expect("host offer encodes to memory");
        if encoded.len() > 4 << 20 {
            return Err(failure("host interface offer exceeds byte bound"));
        }
        Ok(HostBindingInterfaceOffer {
            request: self.clone(),
            directory,
            compilation,
            input_resources,
            encoded,
        })
    }
}

pub(crate) struct HostBindingInterfaceOffer {
    request: Arc<HostBindingInterfaceRequest>,
    pub(crate) directory: Arc<ValueInterfaceDirectory>,
    pub(crate) compilation: crate::declaration_context::ExactCompilationRequest,
    pub(crate) input_resources: tidepool_extract_cmd::CompilerInputResources,
    pub(crate) encoded: Vec<u8>,
}

/// One compiler-issued fresh interface. This certifies host binding identity,
/// not execution of an authored Haskell cell or its placeholder.
#[derive(Debug)]
pub struct ExactHostBindingInterface {
    request: Arc<HostBindingInterfaceRequest>,
    binder: Value,
    interface: Arc<CheckedValueArtifact>,
    // GHC independently recaptures the witness. Its native signature is not
    // a canonical fingerprint, so preserve the receipt for the mount check.
    issued_input_type: Option<CanonicalInputTypeWitness>,
}

impl ExactHostBindingInterface {
    pub fn issued_for(&self, request: &Arc<HostBindingInterfaceRequest>) -> bool {
        Arc::ptr_eq(&self.request, request)
    }
    pub fn purpose(&self) -> BindingInterfacePurpose {
        self.prototype().purpose()
    }
    pub fn original_input_type(&self) -> Option<&CanonicalInputTypeWitness> {
        self.issued_input_type.as_ref()
    }
    pub fn prototype(&self) -> &Arc<ExactHostBindingPrototype> {
        &self.request.prepared.prototype
    }
    pub fn admission_digest(&self) -> [u8; 32] {
        self.request.admission
    }
    pub fn generation(&self) -> u64 {
        self.request.generation.0
    }
    pub fn binder(&self) -> &Value {
        &self.binder
    }
    pub fn value_interface_certificate(&self) -> Arc<CheckedValueArtifact> {
        self.interface.clone()
    }
}

impl HostBindingInterfaceOffer {
    pub(crate) fn seal(
        self,
        receipt: &[u8],
    ) -> Result<Arc<ExactHostBindingInterface>, CompileError> {
        self.compilation.validate_artifacts()?;
        let request = self.request;
        let prototype = &request.prepared.prototype;
        if receipt.len() > 4 << 20 {
            return Err(failure("binding interface receipt exceeds byte bound"));
        }
        let decoded = decode(receipt)?;
        let mut canonical = Vec::new();
        ciborium::ser::into_writer(&decoded, &mut canonical).expect("receipt encodes to memory");
        if canonical != receipt {
            return Err(failure("binding interface receipt uses noncanonical CBOR"));
        }
        let fields = row(&decoded, 12)?;
        let mut signature = Vec::new();
        ciborium::ser::into_writer(&encode_signature(&prototype.signature), &mut signature)
            .expect("signature encodes to memory");
        if string(&fields[0])? != "TPHOSTBINDINGINTERFACERECEIPT"
            || string(&fields[1])? != "2"
            || string(&fields[2])? != hash(&self.encoded)
            || string(&fields[3])? != hex(&prototype.producer)
            || string(&fields[4])? != hex(&request.admission)
            || fields[5] != Value::Integer(request.generation.0.into())
            || string(&fields[8])? != hash(&signature)
        {
            return Err(failure(
                "host interface receipt differs from its exact offer",
            ));
        }
        let binder = row(&fields[6], 7)?;
        let owner = tidepool_repr::SessionModule::val(request.generation);
        if string(&binder[0])? != request.binding || string(&binder[2])? != owner.module_name() {
            return Err(failure("binding interface has another reserved binder"));
        }
        let issued_input_type = match &prototype.evidence {
            BindingInterfaceEvidence::HostBuilt { original_binder } => {
                let original = row(original_binder, 7)?;
                if fields[11] != array([text("host-built")])
                    || [3, 5, 6]
                        .into_iter()
                        .any(|index| binder[index] != original[index])
                {
                    return Err(failure(
                        "host interface has another purpose or original nominal type",
                    ));
                }
                None
            }
            BindingInterfaceEvidence::OriginalLiveInput { witness } => {
                let purpose = row(&fields[11], 2)?;
                let Value::Bytes(bytes) = &purpose[1] else {
                    return Err(failure(
                        "original input receipt lacks its canonical witness",
                    ));
                };
                let issued = CanonicalInputTypeWitness::from_bytes(bytes)?;
                if string(&purpose[0])? != "original-live-input"
                    || &issued != witness
                    || issued.signature.names() != witness.signature.names()
                    || !matches!(string(&binder[3])?, "ForceData" | "RetainOpaque")
                    || binder[6] != Value::Null
                {
                    return Err(failure(
                        "original input receipt differs in type, purpose or host authority",
                    ));
                }
                Some(issued)
            }
        };
        let path = self.directory.0.path().join(owner.relative_hi_path());
        let output = CapturedValueInterfaceOutput::capture(&path)?;
        let bytes: Arc<[u8]> = output.interface.clone().into();
        let digest = hash(&bytes);
        let certificate = output.certify(
            prototype.producer,
            owner,
            Some([
                string(&fields[7])?,
                string(&fields[9])?,
                string(&fields[10])?,
            ]),
        )?;
        let context = request
            .prepared
            .types
            .with_host_value_interfaces(std::slice::from_ref(&certificate))?;
        let (row, type_interfaces) =
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Fresh(&certificate),
            )?;
        let compiler_support = context
            .compiler_source_support()
            .select_value_interface(&certificate)?;
        let path = row.checked_value_interface().path.clone();
        let interface = Arc::new(CheckedValueArtifact {
            interface: ValueInterfaceBytes {
                owner,
                module: owner.module_name(),
                digest,
                bytes,
                path,
            },
            authority: (prototype.producer, Sha256::digest(receipt).into()),
            certified_interface: certificate.clone(),
            type_interfaces,
            compiler_support,
            source_lexical: Vec::new(),
            template_imports: None,
            row,
            original_interface_prototype: Some(prototype.clone()),
        });
        Ok(Arc::new(ExactHostBindingInterface {
            request,
            binder: fields[6].clone(),
            interface,
            issued_input_type,
        }))
    }
}

/// The exact checked interface bytes named by one compiler authorization.
/// This permits their imports without making other hydrated owners lexical.
#[derive(Clone, Default)]
pub(crate) struct CheckedValueImportAuthority {
    values: Arc<BTreeMap<String, CapturedValueInterface>>,
}

impl CheckedValueImportAuthority {
    /// Borrow only the exact rows actually selected by this preparation. The
    /// checked program owner has already correlated each input reference with
    /// its current occurrence, runtime identity and original issuing row, and
    /// a raw preparation completion cannot reach this constructor.
    pub(crate) fn from_world_stage(
        program: &crate::compiler_world::CheckedWorldCellProgram,
        stage: &Arc<crate::compiler_world::CheckedWorldCellStage>,
    ) -> Result<Self, CompileError> {
        if !program
            .stages()
            .get(stage.index())
            .is_some_and(|issued| Arc::ptr_eq(issued, stage))
        {
            return Err(failure(
                "world value imports belong to another prepared stage",
            ));
        }
        let operation = program.validation().inventory.as_ref();
        let producer = program.reservation().plan().producer_sha256();
        let mut values = BTreeMap::<String, CapturedValueInterface>::new();
        // Compiler TYPE selection and native runtime demand are independent.
        // These exact rows were authenticated against the immutable World,
        // operand, or prior-stage producer by preparation admission.
        for original in stage.compiler_rows() {
            crate::host_work::checkpoint()?;
            operation
                .charge(1)
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            if &original.authority.0 != producer {
                return Err(failure("world value import has another compiler producer"));
            }
            if let Some(CapturedValueInterface::Certified {
                original: previous, ..
            }) = values.get(&original.interface.module)
            {
                if !previous.same_world_type_row(original) {
                    return Err(failure("world value import has competing issuing rows"));
                }
                continue;
            }
            operation
                .reserve::<(String, CapturedValueInterface, [usize; 8])>(1)
                .and_then(|()| {
                    operation.charge(
                        original
                            .interface
                            .module
                            .len()
                            .saturating_mul(2)
                            .saturating_add(original.interface.path.as_os_str().len())
                            .saturating_add(original.interface.digest.len()),
                    )
                })
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            values.insert(
                original.interface.module.clone(),
                CapturedValueInterface::Certified {
                    input: original.interface.clone(),
                    original: Arc::clone(original),
                },
            );
        }
        Ok(Self {
            values: Arc::new(values),
        })
    }

    fn capture(values: impl Iterator<Item = CapturedValueInterface>) -> Self {
        Self {
            values: Arc::new(
                values
                    .map(|value| (value.input().module.clone(), value))
                    .collect(),
            ),
        }
    }

    pub(crate) fn owners(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values.keys().map(|module| ("main", module.as_str()))
    }

    pub(crate) fn value_owners(
        &self,
    ) -> impl ExactSizeIterator<Item = tidepool_repr::SessionModule> + '_ {
        self.values.values().map(|value| value.input().owner)
    }

    /// Borrow the selected values' exact thin TYPE rows and their dependencies.
    /// Their historical source and native support stays with the checked value.
    pub(crate) fn selected_type_interfaces(
        &self,
        operation: &tidepool_repr::execution_schema::InventoryOperation,
    ) -> Result<Vec<Arc<crate::declaration_context::SelectedTypeInterfaces>>, CompileError> {
        operation
            .reserve::<Arc<crate::declaration_context::SelectedTypeInterfaces>>(self.values.len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        let mut contexts = Vec::with_capacity(self.values.len());
        for value in self.values.values() {
            crate::host_work::checkpoint()?;
            operation
                .charge(1)
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            let original = match value {
                CapturedValueInterface::Certified { original, .. } => original,
                #[cfg(test)]
                CapturedValueInterface::Raw(_) => {
                    return Err(failure("World TYPE inputs require an issued checked value"));
                }
            };
            contexts.push(
                crate::declaration_context::SelectedTypeInterfaces::from_checked_value(original),
            );
        }
        Ok(contexts)
    }

    pub(crate) fn matches_interface(
        &self,
        interface: &crate::recovery_artifacts::CertifiedJoinedInterface,
    ) -> bool {
        interface.unit() == "main"
            && self
                .values
                .get(interface.module())
                .is_some_and(|value| match value {
                    CapturedValueInterface::Certified { original, .. } => {
                        original.certified_interface.interface() == interface
                    }
                    #[cfg(test)]
                    CapturedValueInterface::Raw(input) => {
                        interface.interface_bytes() == input.bytes.as_ref()
                            && hash(interface.interface_bytes()) == input.digest
                    }
                })
    }

    pub(crate) fn validate(&self) -> Result<(), CompileError> {
        for value in self.values.values() {
            match value {
                // The selected request borrows the already authenticated row,
                // including its immutable transport and actual descriptor lease.
                CapturedValueInterface::Certified { .. } => {}
                #[cfg(test)]
                CapturedValueInterface::Raw(input) => {
                    let observed = read(&input.path, 32 * 1024 * 1024)?;
                    if hash(&observed) != input.digest
                        || observed.as_slice() != input.bytes.as_ref()
                    {
                        return Err(failure("checked value import interface changed"));
                    }
                }
            }
        }
        Ok(())
    }
}

impl CheckedValueInputs {
    pub(crate) fn capture_world_produced_types(
        program: &crate::compiler_world::CheckedWorldCellProgram,
        validation: &mut crate::recovery_artifacts::PackageInterfaceValidation,
    ) -> Result<ProducedValueTypeInterfaces, CompileError> {
        let mut interfaces = Vec::new();
        for item in program.items() {
            if item.binders().is_empty() {
                continue;
            }
            let ordinal = item.ordinal();
            let owner = tidepool_repr::SessionModule::val(tidepool_repr::Generation(
                item.generation()
                    .ok_or_else(|| failure("value interface has no generation"))?,
            ));
            let relative = std::path::PathBuf::from(format!("item-{ordinal}/value.hi"));
            let captured = CapturedValueInterfaceOutput {
                interface: world_output_bytes(program, &relative)?.to_vec(),
                packages: world_output_bytes(program, &relative.with_extension("hi.packages"))?
                    .to_vec(),
                requirements: world_output_bytes(
                    program,
                    &relative.with_extension("hi.requirements"),
                )?
                .to_vec(),
            };
            validation
                .inventory
                .reserve::<ProducedValueTypeInterface>(1)
                .and_then(|()| {
                    validation.inventory.charge(
                        captured.interface.len()
                            + captured.packages.len()
                            + captured.requirements.len(),
                    )
                })
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
            let interface = captured.certify(*program.producer_sha256(), owner, None)?;
            let bytes = interface.interface_bytes_owned();
            interfaces.push(ProducedValueTypeInterface {
                ordinal,
                row: crate::declaration_context::CheckedValueRowIssuer::new(interface.clone()),
                input: ValueInterfaceBytes {
                    owner,
                    module: owner.module_name(),
                    digest: hash(&bytes),
                    bytes,
                    path: program.directory().path().join(relative),
                },
                interface,
            });
        }
        ProducedValueTypeInterfaces::from_outputs(interfaces, 0..program.items().len())
    }

    pub(crate) fn capture_checked(
        values: Vec<(tidepool_repr::SessionModule, Arc<[u8]>)>,
        retained: &[Arc<CheckedValueArtifact>],
    ) -> Result<Arc<Self>, CompileError> {
        let mut originals = BTreeMap::new();
        for artifact in retained {
            if originals
                .insert(artifact.owner().module_name(), artifact.clone())
                .is_some()
            {
                return Err(failure("duplicate retained value certificate"));
            }
        }
        let directory = Arc::new(ValueInterfaceDirectory(
            tempfile::Builder::new()
                .prefix("tidepool-checked-values-")
                .tempdir()?
                .into(),
        ));
        let mut baseline = Vec::with_capacity(values.len());
        let initial_bytes = 0;
        let mut unshared_comparison_bytes = 0u64;
        for (owner, bytes) in values {
            let original = originals
                .remove(&owner.module_name())
                .ok_or_else(|| failure("checked input lacks its original value certificate"))?;
            if !Arc::ptr_eq(&bytes, original.bytes_owned()) {
                unshared_comparison_bytes += bytes.len() as u64;
                if bytes.as_ref() != original.bytes_owned().as_ref() {
                    return Err(failure(
                        "retained value certificate differs from selected interface bytes",
                    ));
                }
            }
            let input = original.interface.clone();
            baseline.push(CapturedValueInterface::Certified { input, original });
        }
        if !originals.is_empty() {
            return Err(failure(
                "retained value certificates exceed selected input inventory",
            ));
        }
        tracing::debug!(target: "tidepool_toolchain::artifacts", phase = "checked_baseline_capture",
            selected_references = baseline.len(), unshared_comparison_bytes, baseline_files_written = 0,
            baseline_bytes_written = 0, baseline_reauthentication_bytes = 0,
            "borrowed exact checked-value row owners");
        Ok(Arc::new(Self {
            directory,
            baseline,
            initial_bytes,
        }))
    }

    #[cfg(test)]
    pub(crate) fn capture_raw(
        values: Vec<(tidepool_repr::SessionModule, Arc<[u8]>)>,
    ) -> Result<Arc<Self>, CompileError> {
        let directory = Arc::new(ValueInterfaceDirectory(
            tempfile::Builder::new()
                .prefix("tidepool-checked-values-")
                .tempdir()?
                .into(),
        ));
        let mut baseline = Vec::with_capacity(values.len());
        let mut initial_bytes = 0;
        for (owner, bytes) in values {
            let input = Self::write_input(&directory, owner, bytes)?;
            initial_bytes += input.bytes.len() as u64;
            baseline.push(CapturedValueInterface::Raw(input));
        }
        Ok(Arc::new(Self {
            directory,
            baseline,
            initial_bytes,
        }))
    }

    #[cfg(test)]
    fn write_input(
        directory: &ValueInterfaceDirectory,
        owner: tidepool_repr::SessionModule,
        bytes: Arc<[u8]>,
    ) -> Result<ValueInterfaceBytes, CompileError> {
        let path = directory.0.path().join(owner.relative_hi_path());
        std::fs::create_dir_all(path.parent().expect("generated interface parent"))?;
        std::fs::write(&path, &bytes)?;
        Ok(ValueInterfaceBytes {
            owner,
            module: owner.module_name(),
            digest: hash(&bytes),
            bytes,
            path,
        })
    }

    pub(crate) fn certified_artifacts(&self) -> Vec<Arc<CheckedValueArtifact>> {
        self.baseline
            .iter()
            .filter_map(|value| match value {
                CapturedValueInterface::Certified { original, .. } => Some(original.clone()),
                #[cfg(test)]
                CapturedValueInterface::Raw(_) => None,
            })
            .collect()
    }

    fn work(&self) -> CheckedInputWork {
        CheckedInputWork {
            initial_files_written: self
                .baseline
                .iter()
                .filter(|value| match value {
                    #[cfg(test)]
                    CapturedValueInterface::Raw(_) => true,
                    CapturedValueInterface::Certified { .. } => false,
                })
                .count() as u64,
            initial_bytes_written_and_hashed: self.initial_bytes,
        }
    }

    pub(crate) fn root(&self) -> &Path {
        self.directory.0.path()
    }

    pub(crate) fn baseline_authorization(&self) -> Value {
        Value::Array(
            self.baseline
                .iter()
                .map(|artifact| artifact.input().authorization())
                .collect(),
        )
    }

    pub(crate) fn import_authority(&self) -> CheckedValueImportAuthority {
        CheckedValueImportAuthority::capture(self.baseline.iter().cloned())
    }

    pub(crate) fn retain_diagnostics(&self, destination: &Path) -> std::io::Result<()> {
        let inputs = self
            .baseline
            .iter()
            .map(|artifact| (artifact.input().module.as_str(), artifact))
            .collect::<BTreeMap<_, _>>();
        let destination = destination.join("checked-value-inputs");
        std::fs::create_dir(&destination)?;
        let mut captured = Vec::with_capacity(inputs.len());
        for value in inputs.into_values() {
            let artifact = value.input();
            let (selected_transport, alias) = match value {
                CapturedValueInterface::Certified { original, .. } => {
                    let transport = original.row.checked_value_transport();
                    let descriptor = serde_json::json!({
                        "storage": "immutable-payload", "length": transport.len(),
                        "sha256_bytes": transport.sha256(),
                    });
                    (
                        Some(descriptor),
                        original
                            .row
                            .checked_value_path_is_alias()
                            .then_some(transport),
                    )
                }
                #[cfg(test)]
                CapturedValueInterface::Raw(_) => (None, None),
            };
            let relative = artifact.owner.relative_hi_path();
            let expected = destination.join("expected").join(&relative);
            std::fs::create_dir_all(expected.parent().expect("generated interface parent"))?;
            std::fs::write(expected, &artifact.bytes)?;
            // An owned alias need not have a file. Preserve evidence of any
            // unexpected file, dangling link, or inaccessible storage.
            let (observed_source, observation) = match alias {
                Some(transport) if matches!(std::fs::symlink_metadata(&artifact.path), Err(error) if error.kind() == std::io::ErrorKind::NotFound) => {
                    (
                        "immutable-payload",
                        Ok(std::borrow::Cow::Borrowed(transport.bytes())),
                    )
                }
                _ => (
                    "alias_file",
                    read(&artifact.path, 32 * 1024 * 1024).map(std::borrow::Cow::Owned),
                ),
            };
            let (observed_digest, observation_error) = match observation {
                Ok(bytes) => {
                    let observed = destination.join("observed").join(&relative);
                    std::fs::create_dir_all(
                        observed.parent().expect("generated interface parent"),
                    )?;
                    std::fs::write(observed, &bytes)?;
                    (Some(hash(&bytes)), None)
                }
                Err(error) => (None, Some(error.to_string())),
            };
            captured.push(serde_json::json!({
                "module": artifact.module,
                "original_path": artifact.path,
                "relative_path": relative,
                "expected_sha256": artifact.digest,
                "selected_transport": selected_transport,
                "observed_source": observed_source,
                "observed_sha256": observed_digest,
                "observation_error": observation_error,
            }));
        }
        std::fs::write(
            destination.join("inputs.json"),
            serde_json::to_vec(&captured).map_err(std::io::Error::other)?,
        )
    }

    #[tracing::instrument(
        target = "exomonad_harness::timing",
        name = "products.value_capture",
        level = "debug",
        skip_all,
        fields(inclusive = true, generation = generation)
    )]
    fn capture_output(
        &self,
        generation: u64,
        cell: &ExactCheckedCell,
        context: &Arc<crate::declaration_context::ExactDeclarationContext>,
        original_execution: &Arc<crate::declaration_context::OriginalExecutionEvidence>,
        support: &crate::declaration_context::PreparedValueSourceSupport,
        template_roots: &crate::declaration_context::WorldTemplateRoots,
        produced: &ProducedValueTypeInterfaces,
        capture: &mut crate::declaration_context::CheckedValueCapture,
    ) -> Result<Arc<CheckedValueArtifact>, CompileError> {
        crate::host_work::record_host_work(crate::host_work::HostWorkCounter::ValueCapture, 1);
        let template_imports = crate::declaration_context::CapturedTemplateImports::capture(
            original_execution,
            template_roots,
        )?;
        let mut timing = crate::timing::InvocationTiming::start_scoped(
            "products.value_capture",
            "resolve_interface",
        );
        let owner = tidepool_repr::SessionModule::val(tidepool_repr::Generation(generation));
        let output = produced.output(owner)?;
        if output.interface.interface().toolchain_identity_sha256() != cell.producer {
            return Err(failure("captured output has another producer"));
        }
        let input = output.input.clone();
        let certificate = output.interface.clone();
        timing.advance("capture_context");
        if !Arc::ptr_eq(context, support.context()) {
            return Err(failure("prepared value support has another completed cell"));
        }
        // Promote into the completed issuer before its existing physical
        // projection chooses the value's independently retained support.
        let (row, type_interfaces) =
            crate::declaration_context::RetainedArtifactMaterialization::capture_value_in_program(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&output.row),
                capture,
            )?;
        timing.advance("retain_output_surface");
        let crate::declaration_context::RetainedValueSourceSurface {
            compiler_support: retained_support,
            lexical: source_lexical,
            template_imports,
        } = support.retain_output(&certificate, template_imports)?;
        let compiler_support = retained_support;
        timing.advance("assemble_value_artifact");
        let mut input = input;
        input.path = row.checked_value_interface().path.clone();
        let artifact = Arc::new(CheckedValueArtifact {
            interface: input,
            authority: (cell.producer, cell.receipt_digest),
            certified_interface: certificate.clone(),
            type_interfaces,
            compiler_support,
            source_lexical,
            template_imports,
            row,
            original_interface_prototype: None,
        });
        timing.finish(true);
        Ok(artifact)
    }
}

impl CheckedValueArtifact {
    pub(crate) fn type_product(&self) -> &Arc<crate::declaration_context::CheckedValueTypeProduct> {
        &self.row
    }
    pub(crate) fn type_interfaces(
        &self,
    ) -> &Arc<crate::declaration_context::SelectedTypeInterfaces> {
        &self.type_interfaces
    }

    pub(crate) fn world_issuer(&self) -> ([u8; 32], [u8; 32]) {
        self.authority
    }

    /// Type transport can share aliases only when their issuing row is the
    /// same immutable owner. Equal payloads or receipts alone do not prove that.
    pub(crate) fn same_world_type_row(&self, other: &Self) -> bool {
        self.row.same_issued_product(&other.row)
            && self.authority == other.authority
            && self.certified_interface.artifact_id() == other.certified_interface.artifact_id()
    }

    pub(crate) fn compiler_source_support(
        &self,
    ) -> &crate::artifact_inventory::CompilerSourceSupport {
        &self.compiler_support
    }
    pub(crate) fn compiler_input_projection(
        &self,
    ) -> &crate::artifact_inventory::CompilerInputProjection {
        &self.compiler_support.projection()
    }
    pub fn owner(&self) -> tidepool_repr::SessionModule {
        self.interface.owner
    }
    pub fn bytes_owned(&self) -> &Arc<[u8]> {
        &self.interface.bytes
    }
    pub fn certified_interface(&self) -> &Arc<crate::recovery_artifacts::CertifiedValueInterface> {
        &self.certified_interface
    }
    #[cfg(test)]
    pub(crate) fn compiler_artifact_view(&self) -> &crate::artifact_inventory::ArtifactView {
        &self.compiler_support.artifacts()
    }
    pub(crate) fn source_lexical(&self) -> &[crate::declaration_join::ExactLexicalNode] {
        &self.source_lexical
    }
    pub(crate) fn template_imports(
        &self,
    ) -> Option<&Arc<crate::declaration_context::TemplateImportEvidence>> {
        self.template_imports.as_ref()
    }
}

impl ValueInterfaceBytes {
    fn authorization(&self) -> Value {
        array([
            text("main"),
            text(&self.module),
            text(self.path.to_string_lossy()),
            text(&self.digest),
        ])
    }
}

pub(crate) fn certify_value_interface(
    producer: [u8; 32],
    owner: tidepool_repr::SessionModule,
    path: &Path,
    bytes: &[u8],
) -> Result<Arc<crate::recovery_artifacts::CertifiedValueInterface>, CompileError> {
    CapturedValueInterfaceOutput::with_interface(path, bytes.to_vec())?
        .certify(producer, owner, None)
}

/// Capture the complete compiler output before interpreting or sealing any
/// member. Certification consumes these exact owned bytes and never rereads
/// the output paths after checking their receipt seals.
pub(crate) fn world_output_bytes<'a>(
    program: &'a crate::compiler_world::CheckedWorldCellProgram,
    relative: &Path,
) -> Result<&'a Arc<[u8]>, CompileError> {
    Ok(world_output_file(program, relative)?.bytes())
}

pub(crate) fn world_output_file<'a>(
    program: &'a crate::compiler_world::CheckedWorldCellProgram,
    relative: &Path,
) -> Result<&'a crate::compiler_world::WorldOutputFile, CompileError> {
    program.captured_files().get(relative).ok_or_else(|| {
        failure(format!(
            "checked World output is missing {}",
            relative.display()
        ))
    })
}

struct CapturedValueInterfaceOutput {
    interface: Vec<u8>,
    packages: Vec<u8>,
    requirements: Vec<u8>,
}

impl CapturedValueInterfaceOutput {
    fn capture(path: &Path) -> Result<Self, CompileError> {
        Self::with_interface(path, read(path, 32 << 20)?)
    }

    fn with_interface(path: &Path, interface: Vec<u8>) -> Result<Self, CompileError> {
        Ok(Self {
            interface,
            packages: read(path.with_extension("hi.packages"), 4 << 20)?,
            requirements: read(path.with_extension("hi.requirements"), 4 << 20)?,
        })
    }

    fn certify(
        self,
        producer: [u8; 32],
        owner: tidepool_repr::SessionModule,
        receipt_seals: Option<[&str; 3]>,
    ) -> Result<Arc<crate::recovery_artifacts::CertifiedValueInterface>, CompileError> {
        if receipt_seals.is_some_and(|expected| {
            expected
                .into_iter()
                .zip([
                    hash(&self.interface),
                    hash(&self.packages),
                    hash(&self.requirements),
                ])
                .any(|(expected, actual)| expected != actual)
        }) {
            return Err(failure("host interface output differs from receipt"));
        }
        let requirements = decode(&self.requirements)?;
        let requirements = list(&requirements, 16384)?
            .iter()
            .map(|value| {
                let fields = row(value, 2)?;
                Ok(crate::declaration_join::ExactModuleIdentity {
                    unit: string(&fields[0])?.to_owned(),
                    module: string(&fields[1])?.to_owned(),
                })
            })
            .collect::<Result<Vec<_>, CompileError>>()?;
        Ok(Arc::new(
            crate::recovery_artifacts::CertifiedValueInterface::from_checked_compilation(
                producer,
                crate::declaration_join::ExactModuleIdentity {
                    unit: "main".into(),
                    module: owner.module_name(),
                },
                self.interface,
                self.packages,
                requirements,
            )
            .map_err(failure)?,
        ))
    }
}

#[derive(Debug)]
pub(crate) struct PlannedCheckedDeclaration {
    pub(crate) source: String,
    pub(crate) certificate: Arc<crate::declaration_join::CertifiedAuthoredDeclaration>,
    pub(crate) receipt_digest: [u8; 32],
    // Complete same-offer compiler inputs belong to this checked receipt;
    // the public authored certificate retains only publication roles.
    pub(crate) compiler_input: crate::declaration_context::OriginalCompilerInputs,
}

impl ExactCheckedCell {
    pub(crate) fn world_program(&self) -> &Arc<crate::compiler_world::CheckedWorldCellProgram> {
        &self.world
    }
    fn checked_item_observation(&self, index: usize) -> Option<&CheckedItem> {
        self.world
            .item(index)
            .map(|item| item.checked_item_observation())
    }
    fn checked_items(&self) -> impl Iterator<Item = &CheckedItem> {
        self.world
            .items()
            .iter()
            .map(|item| item.checked_item_observation())
    }
    pub fn item_count(&self) -> usize {
        self.world.items().len()
    }
    pub fn admission_digest(&self) -> [u8; 32] {
        *self.world.reservation().admission_digest()
    }
    pub fn checked_source(&self) -> &str {
        &self.checked_source
    }
    pub fn observations(&self) -> &[u8] {
        &self.observations
    }
    pub fn item(self: &Arc<Self>, index: usize) -> Result<ExactCheckedItem, CompileError> {
        self.checked_item_observation(index)
            .ok_or_else(|| failure("item index is outside the checked cell"))?;
        Ok(ExactCheckedItem {
            cell: self.clone(),
            index,
        })
    }
}

#[derive(Clone, Debug)]
pub struct ExactCheckedItem {
    cell: Arc<ExactCheckedCell>,
    index: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CheckedExpressionLift {
    Pure,
    Effectful,
}

/// Compiler proofs for an ordered prefix. Runtime completion retains this
/// value only after the corresponding native installation and execution.
#[derive(Clone, Debug)]
pub struct ExactCompiledPrefix {
    cell: Arc<ExactCheckedCell>,
    completed: CheckedPrefixSequence<CompletedCheckedItem>,
}

/// Immutable ordered proof links. Appending shares the historical leaves and
/// copies only a logarithmic branch path; snapshots never clone the full prefix.
#[derive(Clone, Debug)]
struct CheckedPrefixSequence<T> {
    root: Option<Arc<CheckedPrefixNode<T>>>,
}

#[derive(Debug)]
struct CheckedPrefixNode<T> {
    length: usize,
    contents: CheckedPrefixContents<T>,
}

#[derive(Debug)]
enum CheckedPrefixContents<T> {
    Leaf(T),
    Branch(Arc<CheckedPrefixNode<T>>, Arc<CheckedPrefixNode<T>>),
}

impl<T> CheckedPrefixSequence<T> {
    fn new() -> Self {
        Self { root: None }
    }
    fn len(&self) -> usize {
        self.root.as_ref().map_or(0, |root| root.length)
    }
    fn push(&mut self, value: T) {
        fn branch<T>(
            left: Arc<CheckedPrefixNode<T>>,
            right: Arc<CheckedPrefixNode<T>>,
        ) -> Arc<CheckedPrefixNode<T>> {
            Arc::new(CheckedPrefixNode {
                length: left.length + right.length,
                contents: CheckedPrefixContents::Branch(left, right),
            })
        }
        fn append<T>(
            node: Arc<CheckedPrefixNode<T>>,
            leaf: Arc<CheckedPrefixNode<T>>,
        ) -> Arc<CheckedPrefixNode<T>> {
            if node.length.is_power_of_two() {
                branch(node, leaf)
            } else {
                let CheckedPrefixContents::Branch(left, right) = &node.contents else {
                    unreachable!("non-power-of-two prefix is a branch")
                };
                branch(left.clone(), append(right.clone(), leaf))
            }
        }
        let leaf = Arc::new(CheckedPrefixNode {
            length: 1,
            contents: CheckedPrefixContents::Leaf(value),
        });
        self.root = Some(
            self.root
                .take()
                .map_or_else(|| leaf.clone(), |root| append(root, leaf.clone())),
        );
    }
    fn get(&self, mut index: usize) -> Option<&T> {
        let mut node = self.root.as_deref()?;
        if index >= node.length {
            return None;
        }
        loop {
            match &node.contents {
                CheckedPrefixContents::Leaf(value) => return Some(value),
                CheckedPrefixContents::Branch(left, right) => {
                    if index < left.length {
                        node = left;
                    } else {
                        index -= left.length;
                        node = right;
                    }
                }
            }
        }
    }
    fn iter(&self) -> CheckedPrefixIter<'_, T> {
        CheckedPrefixIter {
            pending: self.root.as_deref().into_iter().collect(),
        }
    }
}

struct CheckedPrefixIter<'a, T> {
    pending: Vec<&'a CheckedPrefixNode<T>>,
}
impl<'a, T> Iterator for CheckedPrefixIter<'a, T> {
    type Item = &'a T;
    fn next(&mut self) -> Option<Self::Item> {
        while let Some(node) = self.pending.pop() {
            match &node.contents {
                CheckedPrefixContents::Leaf(value) => return Some(value),
                CheckedPrefixContents::Branch(left, right) => {
                    self.pending.push(right);
                    self.pending.push(left);
                }
            }
        }
        None
    }
}
impl<'a, T> IntoIterator for &'a CheckedPrefixSequence<T> {
    type Item = &'a T;
    type IntoIter = CheckedPrefixIter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[derive(Clone, Debug)]
enum CompletedCheckedItem {
    PureDiscard,
    Native(Arc<ExactCompiledItem>),
    Declaration(ExactCheckedItem),
}
impl CompletedCheckedItem {
    fn native(&self) -> Option<&Arc<ExactCompiledItem>> {
        match self {
            Self::Native(item) => Some(item),
            Self::Declaration(_) | Self::PureDiscard => None,
        }
    }
}

#[derive(Clone, Debug)]
struct SettledNativeBinding {
    binder: String,
    symbol: tidepool_repr::execution_schema::SymbolIdentity,
    generation: u64,
    session_var: tidepool_repr::SessionVarId,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct CheckedSettledValues {
    rows: Vec<CheckedSettledValue>,
}

#[derive(Clone, Debug)]
struct CheckedSettledValue {
    binding: SettledNativeBinding,
    producer: ExactCheckedItem,
    checked_row: Arc<CheckedValueArtifact>,
}

/// Compiler-selected input to an exact native item. Stage inputs and values
/// from earlier items within that stage have different issuing owners.
/// Neither case establishes runtime completion or a live lexical lease.
pub enum CellStageRetainedInput<'a> {
    StageSelected(SelectedStageRuntimeInput<'a>),
    EarlierItem(EarlierItemRuntimeInput<'a>),
}

/// An explicit incoming selection coupled to its actual checked value row.
/// A prior-stage input borrows the row from its same-cell sealed producer.
pub struct SelectedStageRuntimeInput<'a> {
    selected: &'a crate::compiler_world::WorldCellInput,
    checked_row: &'a Arc<CheckedValueArtifact>,
}

impl SelectedStageRuntimeInput<'_> {
    pub fn origin(&self) -> crate::compiler_world::WorldCellInputOrigin {
        self.selected.origin()
    }
    pub fn session_var(&self) -> tidepool_repr::SessionVarId {
        self.selected.session_var()
    }
    pub fn defining_scope(&self) -> u64 {
        self.selected.defining_scope()
    }
    pub fn checked_row(&self) -> &Arc<CheckedValueArtifact> {
        self.checked_row
    }
}

/// An exact binder and checked row from a preceding item in the receiving stage.
/// Only the receiving compiled item can select this evidence for its own demand.
pub struct EarlierItemRuntimeInput<'a> {
    selected: &'a CheckedSettledValue,
}

impl EarlierItemRuntimeInput<'_> {
    pub fn producer(&self) -> &ExactCheckedItem {
        &self.selected.producer
    }
    pub fn identity(&self) -> &tidepool_repr::execution_schema::SymbolIdentity {
        &self.selected.binding.symbol
    }
    pub fn generation(&self) -> u64 {
        self.selected.binding.generation
    }
    pub fn session_var(&self) -> tidepool_repr::SessionVarId {
        self.selected.binding.session_var
    }
    pub fn defining_scope(&self) -> u64 {
        self.selected
            .producer
            .cell
            .world
            .reservation()
            .defining_scope()
    }
    pub fn checked_row(&self) -> &Arc<CheckedValueArtifact> {
        &self.selected.checked_row
    }
}

impl CheckedSettledValues {
    fn validate_required<'a, 'required>(
        &self,
        required: impl IntoIterator<Item = &'required tidepool_repr::execution_schema::SymbolIdentity>,
        actual: impl IntoIterator<
            Item = (
                &'a str,
                &'a tidepool_repr::execution_schema::SymbolIdentity,
                u64,
                u64,
            ),
        >,
    ) -> Result<(), CompileError> {
        let actual = actual.into_iter().collect::<Vec<_>>();
        for required in required {
            let Some(binding) = self
                .rows
                .iter()
                .map(|selected| &selected.binding)
                .find(|binding| &binding.symbol == required)
            else {
                continue;
            };
            if !actual.iter().any(
                |(actual_name, actual_identity, actual_generation, actual_id)| {
                    *actual_name == binding.binder
                        && *actual_identity == &binding.symbol
                        && *actual_generation == binding.generation
                        && *actual_id == binding.session_var.raw()
                },
            ) {
                return Err(failure(
                    "prepared import lacks its exact completed native binding",
                ));
            }
        }
        Ok(())
    }
}

/// A checked recipe and its exact prepared target, issued together by the
/// product-sealing entry point. Compiling alone makes no execution claim.
#[derive(Debug)]
pub struct ExactCompiledItem {
    original_execution: Arc<crate::declaration_context::OriginalExecutionEvidence>,
    item: ExactCheckedItem,
    target: Arc<tidepool_repr::execution_schema::PreparedProgram>,
    table: tidepool_repr::DataConTable,
    warnings: tidepool_repr::serial::MetaWarnings,
    yield_sites_digest: [u8; 32],
    value_interface: Option<Arc<CheckedValueArtifact>>,
    placement: CheckedPlannedCellSlot,
    bound_binders: Vec<Value>,
    admission: [u8; 32],
    settled_values: CheckedSettledValues,
    typed_entry: SealedTypedEntry,
    source_originals: Vec<Arc<crate::artifacts::PublishedSourceOriginalSelection>>,
}

#[derive(Debug)]
struct SealedTypedEntry {
    entry: CheckedTypedEntry,
    native_sites: SelectedNativeSites,
    native_requirements: crate::artifact_inventory::NativeRequirements,
}

/// Sites from the checked target's exact original native dependency closure.
/// Construction stays with the original-group issuer; composition cannot add
/// observations or promote unselected available native groups.
#[derive(Clone, Debug, Default)]
pub struct SelectedNativeSites {
    sites: BTreeMap<u64, IssuedNativeSite>,
}

#[derive(Clone)]
enum IssuedSiteMetadata {
    Unavailable,
    Complete(Arc<crate::YieldSite>),
    Incomplete(Arc<crate::YieldSite>),
}

impl std::fmt::Debug for IssuedSiteMetadata {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable => f.write_str("Unavailable"),
            Self::Complete(site) => f.debug_tuple("Complete").field(&site.site).finish(),
            Self::Incomplete(site) => f.debug_tuple("Incomplete").field(&site.site).finish(),
        }
    }
}

impl IssuedSiteMetadata {
    fn known(&self) -> Option<&Arc<crate::YieldSite>> {
        match self {
            Self::Unavailable => None,
            Self::Complete(site) | Self::Incomplete(site) => Some(site),
        }
    }
    fn complete(&self) -> bool {
        matches!(self, Self::Complete(_))
    }
    // Callers validate known metadata agreement before this infallible join.
    fn merge(&mut self, other: &Self) {
        let complete = self.complete() && other.complete();
        let known = self.known().or_else(|| other.known()).cloned();
        *self = match (complete, known) {
            (true, Some(site)) => Self::Complete(site),
            (false, Some(site)) => Self::Incomplete(site),
            (_, None) => Self::Unavailable,
        };
    }
}

#[derive(Clone, Debug)]
struct IssuedNativeSite {
    metadata: IssuedSiteMetadata,
    row: tidepool_repr::execution_schema::SiteRow,
    types: Arc<tidepool_repr::type_graph::TypeGraph>,
}

impl IssuedNativeSite {
    fn same_selected_acquisitions(&self, other: &Self) -> bool {
        self.row == other.row
            && Arc::ptr_eq(&self.types, &other.types)
            && self.metadata.complete() == other.metadata.complete()
            && match (self.metadata.known(), other.metadata.known()) {
                (Some(left), Some(right)) => left.same_metadata(right),
                (None, None) => true,
                _ => false,
            }
    }
}

impl IssuedNativeSite {
    fn matches(&self, other: &Self) -> Result<bool, CompileError> {
        if let (Some(left), Some(right)) = (self.metadata.known(), other.metadata.known()) {
            if !left.same_metadata(right) {
                return Ok(false);
            }
        }
        if Arc::ptr_eq(&self.types, &other.types) && self.row == other.row {
            return Ok(true);
        }
        if self.row.origin != other.row.origin
            || self.row.ordinal != other.row.ordinal
            || self.row.delivery != other.row.delivery
            || self.row.inputs.len() != other.row.inputs.len()
        {
            return Ok(false);
        }
        let mut budget = tidepool_repr::type_graph::TypeWorkBudget::new(
            tidepool_repr::type_graph::GraphLimits::default().max_work,
        );
        for (left, right) in std::iter::once((&self.row.wire, &other.row.wire))
            .chain(self.row.inputs.iter().zip(&other.row.inputs))
        {
            if !self
                .types
                .rooted_wire_identity_eq(*left, &other.types, *right, &mut budget)
                .map_err(failure)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl SelectedNativeSites {
    pub fn same_selected_acquisitions(&self, other: &Self) -> bool {
        self.sites.len() == other.sites.len()
            && self.sites.iter().all(|(site, row)| {
                other
                    .sites
                    .get(site)
                    .is_some_and(|held| row.same_selected_acquisitions(held))
            })
    }

    pub(crate) fn insert_issued(
        &mut self,
        row: tidepool_repr::execution_schema::SiteRow,
        types: Arc<tidepool_repr::type_graph::TypeGraph>,
    ) -> Result<(), CompileError> {
        self.insert_issued_with_metadata(row, types, None)
    }

    pub(crate) fn insert_issued_with_metadata(
        &mut self,
        row: tidepool_repr::execution_schema::SiteRow,
        types: Arc<tidepool_repr::type_graph::TypeGraph>,
        metadata: Option<Arc<crate::YieldSite>>,
    ) -> Result<(), CompileError> {
        let incoming = IssuedNativeSite {
            row,
            types,
            metadata: metadata.map_or(
                IssuedSiteMetadata::Unavailable,
                IssuedSiteMetadata::Complete,
            ),
        };
        if let Some(previous) = self.sites.get_mut(&incoming.row.site) {
            if !previous.matches(&incoming)? {
                return Err(failure(format!(
                    "selected native site metadata conflict at {}",
                    incoming.row.site
                )));
            }
            previous.metadata.merge(&incoming.metadata);
        } else {
            self.sites.insert(incoming.row.site, incoming);
        }
        Ok(())
    }

    pub fn observations(&self) -> impl Iterator<Item = &crate::YieldSite> {
        self.sites.values().filter_map(|site| match &site.metadata {
            IssuedSiteMetadata::Complete(metadata) => Some(metadata.as_ref()),
            _ => None,
        })
    }

    /// Retain issued authority atomically when live programs are composed.
    pub fn merge(&mut self, other: &Self) -> Result<(), CompileError> {
        for (id, incoming) in &other.sites {
            if let Some(previous) = self.sites.get(id) {
                if !previous.matches(incoming)? {
                    return Err(failure(format!(
                        "selected native site metadata conflict at {id}"
                    )));
                }
            }
        }
        for (id, incoming) in &other.sites {
            self.sites
                .entry(*id)
                .and_modify(|held| {
                    held.metadata.merge(&incoming.metadata);
                })
                .or_insert_with(|| incoming.clone());
        }
        Ok(())
    }

    pub fn ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.sites.keys().copied()
    }

    pub fn has_completion_site(&self, site: u64) -> bool {
        self.sites
            .get(&site)
            .is_some_and(|issued| issued.row.inputs.is_empty())
    }

    pub fn validate_observations<'a>(
        &self,
        sites: impl IntoIterator<Item = &'a crate::YieldSite>,
    ) -> Result<(), CompileError> {
        for observed in sites {
            if let Some(issued) = self.sites.get(&observed.site) {
                if issued
                    .metadata
                    .known()
                    .is_some_and(|metadata| !metadata.same_metadata(observed))
                {
                    return Err(failure(format!(
                        "selected typed-site metadata differs at {}",
                        observed.site
                    )));
                }
                if issued.row.origin != observed.origin
                    || issued.row.ordinal != observed.ordinal
                    || issued.row.inputs.len() != observed.inputs.len()
                {
                    return Err(failure(format!(
                        "selected native site differs from observation at {}",
                        observed.site
                    )));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CheckedEntryOwner {
    Original(crate::artifact_inventory::NativeGroupKey),
    Private {
        receipt: Arc<crate::compiler_world::PrivateWorldEntry>,
        slots: BTreeMap<u32, crate::artifact_inventory::ArtifactId>,
    },
}

/// One checked plan's entry in its actual prepared target.
#[derive(Clone, Debug)]
pub struct CheckedTypedEntry {
    target: Arc<tidepool_repr::execution_schema::PreparedProgram>,
    plan_digest: String,
    origin: tidepool_repr::execution_schema::SymbolIdentity,
    entry: tidepool_repr::execution_schema::SymbolIdentity,
    owner: CheckedEntryOwner,
}

impl PartialEq for CheckedTypedEntry {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.target, &other.target)
            && self.plan_digest == other.plan_digest
            && self.origin == other.origin
            && self.entry == other.entry
            && self.owner == other.owner
    }
}
impl Eq for CheckedTypedEntry {}

fn typed_entry_failure() -> CompileError {
    CompileError::CompilerEvidence(Box::new(
        crate::certified_products::CertificationError::Mismatch("typed native entry"),
    ))
}
impl CheckedTypedEntry {
    pub(crate) fn issue_world_item(
        program: &crate::compiler_world::CheckedWorldCellProgram,
        ordinal: usize,
        prepared: &crate::prepared_artifact::BoundPackageProgram,
        owner: &crate::declaration_join::ExactModuleIdentity,
        products: &[crate::recovery_artifacts::CertifiedRecoveryProduct],
        produced: &ProducedValueTypeInterfaces,
    ) -> Result<Self, CompileError> {
        use crate::compiler_world::WorldEntryOwner;
        let target = prepared.prepared();
        let item = program.item(ordinal).ok_or_else(typed_entry_failure)?;
        let executable = item.executable().ok_or_else(typed_entry_failure)?;
        let plan = program
            .segments()
            .iter()
            .find(|plan| plan.digest() == executable.segment_digest())
            .ok_or_else(typed_entry_failure)?;
        let planned = plan
            .items()
            .iter()
            .find(|planned| planned.ordinal() == ordinal)
            .ok_or_else(typed_entry_failure)?;
        if planned.generation() != item.generation() || planned.entry() != executable.entry() {
            return Err(typed_entry_failure());
        }
        let origin = tidepool_repr::execution_schema::SymbolIdentity {
            unit: owner.unit.clone(),
            module: owner.module.clone(),
            namespace: "value".into(),
            occurrence: plan.root().to_owned(),
            record_parent: None,
        };
        let entry = executable.symbol().clone();
        let private = match executable.owner() {
            WorldEntryOwner::Original(index) => {
                return Self::from_original_entry(
                    plan.digest().to_owned(),
                    origin,
                    entry,
                    *index,
                    target,
                    owner,
                    products,
                    *program.producer_sha256(),
                )
            }
            WorldEntryOwner::Private(proof) if &proof.target == prepared.sha256() => proof,
            WorldEntryOwner::Private(_) => return Err(typed_entry_failure()),
        };
        Self::check_target(&origin, &entry, owner, target)?;
        if products.iter().any(|product| {
            product.owner().unit == owner.unit && product.owner().module == owner.module
        }) {
            return Err(typed_entry_failure());
        }
        // Every driver-local binding must be executable in the target. A
        // retained slot is sealed to the actual selected row or prior output;
        // generation alone never authorizes an import.
        let inputs = item.selected_runtime_inputs();
        let earlier = produced.for_segment(0..ordinal)?;
        let mut slots = BTreeMap::new();
        for (index, global) in target.globals().iter().enumerate() {
            crate::host_work::checkpoint()?;
            let symbol = &global.identity;
            if symbol.module == owner.module && symbol.unit == owner.unit {
                return Err(typed_entry_failure());
            }
            let Some(generation) = global.required_generation else {
                continue;
            };
            let selected = inputs
                .inputs()
                .iter()
                .find(|input| input.symbol() == symbol && input.generation() == generation);
            let id = if let Some(row) = selected.and_then(|input| input.checked_row()) {
                row.certified_interface().artifact_id()
            } else {
                let output = earlier.output(tidepool_repr::SessionModule::val(
                    tidepool_repr::Generation(generation),
                ))?;
                if (selected.is_none() && output.ordinal < inputs.stage_first_ordinal())
                    || !program.item(output.ordinal).is_some_and(|prior| {
                        prior.binders().iter().any(|binder| {
                            binder.module() == symbol.module
                                && binder.name() == symbol.occurrence
                                && symbol.namespace == "value"
                                && symbol.record_parent.is_none()
                        })
                    })
                {
                    return Err(typed_entry_failure());
                }
                output.interface.artifact_id()
            };
            slots.insert(u32::try_from(index).map_err(|_| typed_entry_failure())?, id);
        }
        Ok(Self {
            target: Arc::clone(target),
            plan_digest: plan.digest().to_owned(),
            origin,
            entry,
            owner: CheckedEntryOwner::Private {
                receipt: Arc::clone(private),
                slots,
            },
        })
    }

    fn check_target(
        origin: &tidepool_repr::execution_schema::SymbolIdentity,
        entry: &tidepool_repr::execution_schema::SymbolIdentity,
        owner: &crate::declaration_join::ExactModuleIdentity,
        target: &tidepool_repr::execution_schema::PreparedProgram,
    ) -> Result<(), CompileError> {
        use tidepool_repr::execution_schema::Group;
        let target_entry = target
            .bindings()
            .iter()
            .flat_map(|group| match group {
                Group::NonRecursive(binding) => std::slice::from_ref(binding),
                Group::Recursive(bindings) => bindings.as_slice(),
            })
            .find(|binding| binding.binding.id == target.entry());
        if origin.unit != owner.unit
            || origin.module != owner.module
            || entry.unit != origin.unit
            || entry.module != origin.module
            || target_entry.is_none_or(|binding| &binding.identity != entry)
        {
            return Err(typed_entry_failure());
        }
        Ok(())
    }

    // Native membership is independent of the physical receipt format. The
    // owning operation must authenticate its plan before reaching this check.
    // A receipt ordinal or SymbolIdentity alone cannot issue a typed entry.
    #[allow(clippy::too_many_arguments)]
    fn from_original_entry(
        plan_digest: String,
        origin: tidepool_repr::execution_schema::SymbolIdentity,
        entry: tidepool_repr::execution_schema::SymbolIdentity,
        original_ordinal: u32,
        target: &Arc<tidepool_repr::execution_schema::PreparedProgram>,
        owner: &crate::declaration_join::ExactModuleIdentity,
        products: &[crate::recovery_artifacts::CertifiedRecoveryProduct],
        producer: [u8; 32],
    ) -> Result<Self, CompileError> {
        Self::check_target(&origin, &entry, owner, target)?;
        let originals = products
            .iter()
            .filter(|product| {
                crate::certified_products::authenticates_original_native_entry(
                    product,
                    original_ordinal,
                    &entry,
                )
            })
            .collect::<Vec<_>>();
        if originals.len() != 1 {
            return Err(typed_entry_failure());
        }
        Ok(Self {
            target: Arc::clone(target),
            plan_digest,
            origin,
            entry,
            owner: CheckedEntryOwner::Original(crate::artifact_inventory::NativeGroupKey {
                original_ordinal,
                artifact: crate::artifact_inventory::ArtifactEntry::original_artifact_id(
                    producer,
                    originals[0],
                ),
            }),
        })
    }

    pub(crate) fn belongs_to_target(
        &self,
        target: &Arc<tidepool_repr::execution_schema::PreparedProgram>,
    ) -> bool {
        Arc::ptr_eq(&self.target, target)
    }

    pub fn plan_digest(&self) -> &str {
        &self.plan_digest
    }
    pub fn origin(&self) -> &tidepool_repr::execution_schema::SymbolIdentity {
        &self.origin
    }
    pub fn entry(&self) -> &tidepool_repr::execution_schema::SymbolIdentity {
        &self.entry
    }
    pub(crate) fn private_receipt(&self) -> Option<&Arc<crate::compiler_world::PrivateWorldEntry>> {
        match &self.owner {
            CheckedEntryOwner::Original(_) => None,
            CheckedEntryOwner::Private { receipt, .. } => Some(receipt),
        }
    }
    pub(crate) fn private_slots(
        &self,
    ) -> Option<&BTreeMap<u32, crate::artifact_inventory::ArtifactId>> {
        match &self.owner {
            CheckedEntryOwner::Original(_) => None,
            CheckedEntryOwner::Private { slots, .. } => Some(slots),
        }
    }
    pub(crate) fn native_group_key(&self) -> Option<crate::artifact_inventory::NativeGroupKey> {
        match self.owner {
            CheckedEntryOwner::Original(key) => Some(key),
            CheckedEntryOwner::Private { .. } => None,
        }
    }
    pub fn native_requirement_root(
        &self,
    ) -> Option<crate::artifact_inventory::NativeRequirementRoot> {
        self.native_group_key().map(
            |key| crate::artifact_inventory::NativeRequirementRoot::Group {
                artifact: key.artifact,
                original_ordinal: key.original_ordinal,
            },
        )
    }
}

impl ExactCompiledItem {
    /// Select a live-value input for this target's exact retained code slot.
    /// Target-issued provenance determines which stage owns the physical code;
    /// the receiving stage independently selects the runtime value.
    pub fn select_cell_stage_retained_input(
        &self,
        witness: crate::linked_native::CellStageSlotWitness<'_>,
    ) -> Result<Option<CellStageRetainedInput<'_>>, CompileError> {
        use crate::compiler_world::WorldCellInputOrigin;
        use crate::linked_native::CellStageSlotOrigin;
        if !self.shares_target(witness.target().prepared()) {
            return Ok(None);
        }
        let receiving_stage = self
            .item
            .cell
            .world
            .stages()
            .iter()
            .position(|stage| stage.ordinals().contains(&self.item.index()))
            .ok_or_else(|| failure("checked item lacks its issuing World stage"))?;
        let owns_group = |stage: &crate::declaration_context::WorldStageNativeProducts| {
            witness
                .home_group()
                .is_some_and(|(binding, group)| stage.owns_group(binding, group))
        };
        let source_matches = match witness.origin() {
            CellStageSlotOrigin::Current if witness.home_group().is_none() => {
                self.typed_entry
                    .entry
                    .private_slots()
                    .and_then(|slots| slots.get(&witness.global_index()))
                    == Some(&witness.binding().artifact)
            }
            CellStageSlotOrigin::Current => self
                .item
                .cell
                .stage_native_products
                .get(receiving_stage)
                .is_some_and(owns_group),
            CellStageSlotOrigin::PriorProgram => self
                .item
                .cell
                .stage_native_products
                .iter()
                .take(receiving_stage)
                .any(owns_group),
        };
        if !source_matches {
            return Ok(None);
        }
        let leaf = witness.leaf();
        if !self
            .typed_entry
            .native_requirements
            .bindings
            .iter()
            .any(|required| {
                &required.identity == leaf.identity()
                    && required.generation == leaf.generation()
                    && leaf.type_artifact() == Some(&required.artifact_id.0)
            })
        {
            return Ok(None);
        }
        let inputs = self.item.world_selected_runtime_inputs();
        if let Some(selected) = inputs.inputs().iter().find(|selected| {
            selected.symbol() == leaf.identity() && selected.generation() == leaf.generation()
        }) {
            let checked_row = match selected.origin() {
                WorldCellInputOrigin::BaseWorld | WorldCellInputOrigin::CellOperand => {
                    selected.checked_row()
                }
                WorldCellInputOrigin::PriorStage { producer, consumer } => self
                    .settled_values
                    .rows
                    .iter()
                    .find(|row| {
                        row.producer.same_cell(&self.item)
                            && row.producer.index() == producer
                            && producer < consumer
                            && consumer <= inputs.stage_first_ordinal()
                            && row.producer.index() < self.item.index()
                            && &row.binding.symbol == selected.symbol()
                            && row.binding.generation == selected.generation()
                            && row.binding.session_var == selected.session_var()
                            && row
                                .checked_row
                                .certified_interface()
                                .interface()
                                .descriptor(
                                    crate::artifact_inventory::JoinedInterfaceRole::ValueInterface,
                                )
                                .interface_sha256
                                .as_slice()
                                == selected.seal()
                            && row.producer.cell.world.reservation().defining_scope()
                                == selected.defining_scope()
                    })
                    .map(|row| &row.checked_row),
            };
            let Some(checked_row) = checked_row else {
                return Ok(None);
            };
            if leaf.type_artifact() != Some(&checked_row.certified_interface().artifact_id().0) {
                return Ok(None);
            }
            return Ok(Some(CellStageRetainedInput::StageSelected(
                SelectedStageRuntimeInput {
                    selected,
                    checked_row,
                },
            )));
        }
        if witness.origin() != CellStageSlotOrigin::Current {
            return Ok(None);
        }
        let selected = self.settled_values.rows.iter().find(|selected| {
            &selected.binding.symbol == leaf.identity()
                && selected.binding.generation == leaf.generation()
                && leaf.type_artifact()
                    == Some(&selected.checked_row.certified_interface().artifact_id().0)
                && selected.producer.same_cell(&self.item)
                && selected.producer.index() < self.item.index()
                && selected
                    .producer
                    .world_selected_runtime_inputs()
                    .stage_first_ordinal()
                    == inputs.stage_first_ordinal()
        });
        Ok(selected.map(|selected| {
            CellStageRetainedInput::EarlierItem(EarlierItemRuntimeInput { selected })
        }))
    }

    pub fn table(&self) -> &tidepool_repr::DataConTable {
        &self.table
    }
    pub fn warnings(&self) -> &tidepool_repr::serial::MetaWarnings {
        &self.warnings
    }

    pub fn typed_entry(&self) -> &CheckedTypedEntry {
        &self.typed_entry.entry
    }

    /// Existing publications selected by this target's authenticated lexical
    /// imports or exact native entry, independently of its yield-site count.
    pub fn selected_source_originals(
        &self,
    ) -> &[Arc<crate::artifacts::PublishedSourceOriginalSelection>] {
        &self.source_originals
    }

    /// An explicit selection fixes the source of shared code even if its live
    /// origin is missing. For a dependency alone the output projection can omit
    /// its publisher. Check the exact birth in the cell's input world instead.
    /// This grants no additional lexical imports to the cell.
    pub fn selects_native_publication(
        &self,
        group: &crate::artifacts::PhysicalHistoricalNativeGroup<'_>,
        publication: &crate::artifacts::PublishedSourceOriginalSelection,
    ) -> bool {
        if !std::ptr::eq(self.target.as_ref(), group.target) || !group.supplied_by(publication) {
            return false;
        }
        if self
            .source_originals
            .iter()
            .any(|root| root.same_publication_birth(publication))
        {
            return true;
        }
        publication.retained_by(&self.item.cell.declaration_context)
            && !self
                .source_originals
                .iter()
                .any(|root| group.supplied_by(root))
    }

    /// Exact native-site selection sealed with this typed target. The original
    /// execution inventory may also retain earlier entries' installed groups.
    pub fn selected_native_sites(&self) -> &SelectedNativeSites {
        &self.typed_entry.native_sites
    }

    /// Execution evidence is available only for this exact validated output.
    pub fn original_execution_evidence(
        &self,
        target: &tidepool_repr::execution_schema::PreparedProgram,
        table: &tidepool_repr::DataConTable,
        sites: &[crate::YieldSite],
    ) -> Result<Arc<crate::declaration_context::OriginalExecutionEvidence>, CompileError> {
        self.original_source(target, table, sites)?;
        Ok(Arc::clone(&self.original_execution))
    }

    /// Observe this output's retained facts without instance-completion authority.
    pub fn original_execution_context(
        &self,
        target: &tidepool_repr::execution_schema::PreparedProgram,
        table: &tidepool_repr::DataConTable,
        sites: &[crate::YieldSite],
    ) -> Result<Arc<crate::declaration_context::ExactDeclarationContext>, CompileError> {
        Ok(Arc::clone(
            self.original_execution_evidence(target, table, sites)?
                .context(),
        ))
    }

    /// Validate the complete output before lending its requested type source.
    pub fn original_source<'a>(
        &'a self,
        target: &tidepool_repr::execution_schema::PreparedProgram,
        table: &tidepool_repr::DataConTable,
        sites: &'a [crate::YieldSite],
    ) -> Result<crate::declaration_context::ValidatedOriginalSource<'a>, CompileError> {
        if !self.matches_target(target) {
            return Err(failure(
                "original source belongs to another prepared target",
            ));
        }
        self.validate_table(table)?;
        self.validate_yield_sites(sites)?;
        Ok(
            crate::declaration_context::ValidatedOriginalSource::inputs_from(
                &self.original_execution,
                &self.target,
                sites,
                self.selected_native_sites(),
                self.selected_source_originals(),
            ),
        )
    }
    pub fn validate_yield_sites(&self, sites: &[crate::YieldSite]) -> Result<(), CompileError> {
        if crate::artifacts::yield_sites_metadata_digest(sites)? != self.yield_sites_digest {
            return Err(failure(
                "compiled typed-site metadata was edited before installation",
            ));
        }
        Ok(())
    }
    pub fn target_owned(&self) -> Arc<tidepool_repr::execution_schema::PreparedProgram> {
        self.target.clone()
    }
    pub fn validate_runtime_admission(&self, cell_digest: [u8; 32]) -> Result<(), CompileError> {
        if self.admission != cell_digest {
            return Err(failure(
                "compiled item has another protected runtime admission",
            ));
        }
        Ok(())
    }
    pub fn validate_settled_native_bindings<'a>(
        &self,
        actual: impl IntoIterator<
            Item = (
                &'a str,
                &'a tidepool_repr::execution_schema::SymbolIdentity,
                u64,
                u64,
            ),
        >,
    ) -> Result<(), CompileError> {
        self.settled_values.validate_required(
            self.typed_entry
                .native_requirements
                .bindings
                .iter()
                .map(|requirement| &requirement.identity)
                .chain(self.target.globals().iter().map(|global| &global.identity)),
            actual,
        )
    }
    /// Borrow the exact captured value imports demanded by this
    /// issued native entry. Observing demand does not grant runtime leases.
    pub fn required_native_imports(
        &self,
    ) -> impl Iterator<Item = (&tidepool_repr::execution_schema::SymbolIdentity, u64)> {
        self.typed_entry
            .native_requirements
            .bindings
            .iter()
            .map(|requirement| (&requirement.identity, requirement.generation))
    }
    /// Validate the selected original group against the admitted baseline and
    /// completed native imports. Same-cell field identities are checked
    /// separately by `validate_settled_native_bindings`.
    pub fn validate_required_native_imports<'a>(
        &self,
        actual: impl IntoIterator<Item = (&'a tidepool_repr::execution_schema::SymbolIdentity, u64)>,
    ) -> Result<(), CompileError> {
        let actual = actual.into_iter().collect::<BTreeSet<_>>();
        for (identity, generation) in self.required_native_imports() {
            if !actual.contains(&(identity, generation)) {
                return Err(CompileError::CompilerEvidence(Box::new(
                    crate::certified_products::CertificationError::Mismatch("typed native import"),
                )));
            }
        }
        Ok(())
    }
    pub fn target_definition_identities(
        &self,
    ) -> impl Iterator<Item = &tidepool_repr::execution_schema::SymbolIdentity> {
        target_definition_identities(&self.target)
    }
    pub fn bound_binder_identities(&self) -> impl Iterator<Item = (&str, u64)> {
        bound_binder_identities(&self.bound_binders)
    }
    pub(crate) fn checked_bound_binders(&self) -> impl Iterator<Item = &Value> {
        self.bound_binders.iter()
    }
    /// Only same-check compiled native Value rows may overlay declaration
    /// spellings in their owning private scope. Their declaration context and
    /// qualified original owners remain unchanged.
    pub fn private_value_overlay_binders(&self) -> impl Iterator<Item = &str> {
        self.bound_binders.iter().map(|binder| {
            let fields = row(binder, 7).expect("sealed native binder row");
            string(&fields[0]).expect("sealed native binder name")
        })
    }
    pub fn validate_table(&self, table: &tidepool_repr::DataConTable) -> Result<(), CompileError> {
        if table != &self.table {
            return Err(failure("compiled item constructor metadata was edited"));
        }
        Ok(())
    }
    pub fn shares_target(
        &self,
        target: &Arc<tidepool_repr::execution_schema::PreparedProgram>,
    ) -> bool {
        Arc::ptr_eq(&self.target, target)
    }
    pub fn generation(&self) -> Option<u64> {
        self.placement.generation()
    }
    pub fn placement(&self) -> &CheckedPlannedCellSlot {
        &self.placement
    }
    pub fn value_generation(&self) -> Result<u64, CompileError> {
        self.placement.value_generation()
    }
    pub fn validate_bound_binders(&self, bound: &[Value]) -> Result<(), CompileError> {
        if bound != self.bound_binders {
            return Err(failure(
                "compiled binder metadata was edited before execution",
            ));
        }
        Ok(())
    }
    pub fn item(&self) -> &ExactCheckedItem {
        &self.item
    }
    pub fn matches_target(
        &self,
        target: &tidepool_repr::execution_schema::PreparedProgram,
    ) -> bool {
        std::ptr::eq(self.target.as_ref(), target) || self.target.as_ref() == target
    }
    pub fn value_interface(&self) -> Option<(&str, &[u8])> {
        self.value_interface.as_ref().map(|artifact| {
            (
                artifact.interface.module.as_str(),
                artifact.interface.bytes.as_ref(),
            )
        })
    }
    pub fn value_interface_owned(&self) -> Option<(&str, &Arc<[u8]>)> {
        self.value_interface.as_ref().map(|artifact| {
            (
                artifact.interface.module.as_str(),
                &artifact.interface.bytes,
            )
        })
    }
    pub fn value_interface_certificate(&self) -> Option<Arc<CheckedValueArtifact>> {
        self.value_interface.clone()
    }
}

impl ExactCompiledPrefix {
    /// During same-request sealing, original declaration authority belongs to
    /// its checked item. It cannot authorize later source compilation.
    pub(crate) fn append_program_original(
        &self,
        item: ExactCheckedItem,
    ) -> Result<Self, CompileError> {
        if item.index != self.next_item()
            || !Arc::ptr_eq(&item.cell, &self.cell)
            || item.planned_declaration().is_none()
        {
            return Err(failure(
                "program original is not the next checked declaration",
            ));
        }
        let mut next = self.clone();
        next.completed.push(CompletedCheckedItem::Declaration(item));
        Ok(next)
    }

    /// Pure observations advance the ordered prefix without adding native
    /// custody, value bindings or a declaration publication.
    pub fn append_pure_discard(&self, item: ExactCheckedItem) -> Result<Self, CompileError> {
        if item.index != self.next_item()
            || !Arc::ptr_eq(&item.cell, &self.cell)
            || item.requirement() != CheckedItemRequirement::PureDiscard
        {
            return Err(failure("pure discard is not the next checked observation"));
        }
        let mut next = self.clone();
        next.completed.push(CompletedCheckedItem::PureDiscard);
        Ok(next)
    }
    pub fn completed_declaration(&self, index: usize) -> Option<&ExactCheckedItem> {
        match self.completed.get(index) {
            Some(CompletedCheckedItem::Declaration(item)) => Some(item),
            _ => None,
        }
    }
    pub fn next_item(&self) -> usize {
        self.completed.len()
    }
    pub fn admission_digest(&self) -> [u8; 32] {
        self.cell.admission_digest()
    }
    pub fn append(&self, completed: Arc<ExactCompiledItem>) -> Result<Self, CompileError> {
        if completed.item.index != self.next_item()
            || !Arc::ptr_eq(&completed.item.cell, &self.cell)
        {
            return Err(failure(
                "compiled prefix is not the next item of its same cell",
            ));
        }
        let mut next = self.clone();
        next.completed.push(CompletedCheckedItem::Native(completed));
        Ok(next)
    }
    /// Validate the compiler-issued cumulative interface before advancing the
    /// original native declaration's completed prefix.
    pub fn append_declaration_with_projection(
        &self,
        item: ExactCheckedItem,
        publication: &crate::declaration_join::PublicationComposition,
    ) -> Result<Self, CompileError> {
        let projection = publication.join();
        if item.index != self.next_item() || !Arc::ptr_eq(&item.cell, &self.cell) {
            return Err(failure(
                "declaration is not the next original certified item of this cell",
            ));
        }
        let certificate = item
            .planned_declaration()
            .ok_or_else(|| failure("completed declaration has no original certificate"))?;
        let original = certificate.product();
        if projection.toolchain_identity_sha256() != certificate.toolchain_identity_sha256()
            || projection
                .input()
                .private_tip
                .as_ref()
                .is_none_or(|tip| tip.module != original.owner().module)
            || !projection
                .recovery_products()
                .iter()
                .any(|product| product == original)
        {
            return Err(failure(
                "declaration projection has another original implementation",
            ));
        }
        let initial = &self.cell.declaration_context;
        initial.as_ref().clone().admit_publication(publication)?;
        let mut next = self.clone();
        next.completed.push(CompletedCheckedItem::Declaration(item));
        Ok(next)
    }
    pub(crate) fn prepared_value_selection(&self) -> Result<CheckedSettledValues, CompileError> {
        // Requirements keep every original qualified binder, including names
        // shadowed by a later declaration or Val. Runtime leases retain those
        // owners independently of the authored lexical selection.
        let mut timing = crate::timing::InvocationTiming::start_scoped(
            "products.prepared_value_selection",
            "completed_binders",
        );
        let mut winners = BTreeMap::new();
        for completed in &self.completed {
            crate::host_work::record_host_work(
                crate::host_work::HostWorkCounter::CompletedPrefixVisit,
                1,
            );
            match completed {
                CompletedCheckedItem::Declaration(_) | CompletedCheckedItem::PureDiscard => {}
                CompletedCheckedItem::Native(item) => {
                    for binder in &item.bound_binders {
                        crate::host_work::record_host_work(
                            crate::host_work::HostWorkCounter::CompletedBinderVisit,
                            1,
                        );
                        let fields = row(binder, 7)?;
                        let name = string(&fields[0])?.to_owned();
                        let identity = tidepool_repr::execution_schema::SymbolIdentity {
                            unit: "main".into(),
                            module: string(&fields[2])?.to_owned(),
                            namespace: "value".into(),
                            occurrence: name.clone(),
                            record_parent: None,
                        };
                        let Value::Integer(identifier) = fields[1] else {
                            return Err(failure("binder id is not integer"));
                        };
                        winners.insert(
                            (identity.module.clone(), name.clone()),
                            SettledNativeBinding {
                                binder: name,
                                symbol: identity,
                                generation: item.value_generation()?,
                                session_var: tidepool_repr::SessionVarId::from_extract(
                                    u64::try_from(identifier).map_err(failure)?,
                                ),
                            },
                        );
                    }
                }
            }
        }
        timing.advance("select_settled_values");
        let result = self.select_settled_values(winners.into_values().collect());
        timing.finish(result.is_ok());
        result
    }

    fn select_settled_values(
        &self,
        rows: Vec<SettledNativeBinding>,
    ) -> Result<CheckedSettledValues, CompileError> {
        let mut sealed = BTreeMap::new();
        let native = self
            .completed
            .iter()
            .filter_map(CompletedCheckedItem::native)
            .filter_map(|item| {
                item.value_interface
                    .as_ref()
                    .map(|artifact| (item, artifact, item.bound_binders.as_slice()))
            });
        for (producer, artifact, binders) in native {
            crate::host_work::record_host_work(
                crate::host_work::HostWorkCounter::CompletedPrefixVisit,
                1,
            );
            for binder in binders {
                crate::host_work::record_host_work(
                    crate::host_work::HostWorkCounter::CompletedBinderVisit,
                    1,
                );
                let fields = row(binder, 7)?;
                let name = string(&fields[0])?;
                let id = match &fields[1] {
                    Value::Integer(id) => u64::try_from(*id)
                        .map_err(|_| failure("sealed binder identity is not unsigned"))?,
                    _ => return Err(failure("sealed binder identity is not an integer")),
                };
                if sealed
                    .insert(
                        (artifact.interface.module.as_str(), name),
                        (producer, id, artifact),
                    )
                    .is_some()
                {
                    return Err(failure("duplicate sealed completed native binding"));
                }
            }
        }
        let mut seen = BTreeSet::new();
        let mut selected_rows = Vec::with_capacity(rows.len());
        for binding in rows {
            let SettledNativeBinding {
                binder: name,
                symbol: identity,
                generation,
                session_var,
            } = &binding;
            let id = session_var.raw();
            if identity.unit != "main"
                || identity.namespace != "value"
                || identity.record_parent.is_some()
                || identity.occurrence != *name
                || !seen.insert((identity.clone(), *generation, id))
            {
                return Err(failure(
                    "actual native selection has a duplicate or foreign identity",
                ));
            }
            let (producer, expected_id, checked_row) = sealed
                .get(&(identity.module.as_str(), name.as_str()))
                .ok_or_else(|| failure("actual native selection has no same-cell sealed binder"))?;
            if *generation != producer.value_generation()? || id != *expected_id {
                return Err(failure(
                    "actual native selection differs from its sealed binder",
                ));
            }
            let producer = producer.item.clone();
            let checked_row = Arc::clone(checked_row);
            selected_rows.push(CheckedSettledValue {
                binding,
                producer,
                checked_row,
            });
        }
        Ok(CheckedSettledValues {
            rows: selected_rows,
        })
    }
}

impl PartialEq for ExactCheckedItem {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && Arc::ptr_eq(&self.cell, &other.cell)
    }
}
impl Eq for ExactCheckedItem {}

impl ExactCheckedItem {
    pub fn world_stage_dependencies(&self) -> &Arc<crate::compiler_world::SealedStageDependencies> {
        self.cell
            .world
            .item(self.index)
            .expect("exact checked World item belongs to its program")
            .proof()
            .stage()
            .dependencies()
    }

    pub fn world_selected_runtime_inputs(
        &self,
    ) -> crate::compiler_world::WorldCellRuntimeInputs<'_> {
        self.cell
            .world
            .item(self.index)
            .expect("exact checked World item belongs to its program")
            .selected_runtime_inputs()
    }
    pub fn input_work(&self) -> CheckedInputWork {
        self.cell.value_inputs.work()
    }
    /// Exact row owners retained by this checked compilation's demanded inputs.
    pub fn baseline_checked_value_interfaces(
        &self,
    ) -> impl Iterator<Item = &Arc<CheckedValueArtifact>> {
        self.cell
            .value_inputs
            .baseline
            .iter()
            .filter_map(|value| match value {
                CapturedValueInterface::Certified { original, .. } => Some(original),
                #[cfg(test)]
                CapturedValueInterface::Raw(_) => None,
            })
    }
    pub fn cell_observations(&self) -> &[u8] {
        &self.cell.observations
    }
    pub fn planned_declaration(
        &self,
    ) -> Option<&Arc<crate::declaration_join::CertifiedAuthoredDeclaration>> {
        (self.kind() == CheckedItemKind::Declaration)
            .then_some(self.cell.planned_declarations.get(&self.index))
            .flatten()
            .map(|planned| &planned.certificate)
    }
    pub fn planned_declaration_source(&self) -> Option<&str> {
        (self.kind() == CheckedItemKind::Declaration)
            .then_some(self.cell.planned_declarations.get(&self.index))
            .flatten()
            .map(|planned| planned.source.as_str())
    }
    pub fn index(&self) -> usize {
        self.index
    }
    pub fn admission_digest(&self) -> [u8; 32] {
        self.cell.admission_digest()
    }
    pub fn source(&self) -> &str {
        &self
            .cell
            .checked_item_observation(self.index)
            .expect("exact checked item belongs to its World output")
            .source
    }
    pub fn kind(&self) -> CheckedItemKind {
        self.cell
            .checked_item_observation(self.index)
            .expect("exact checked item belongs to its World output")
            .kind
    }
    pub fn binders(&self) -> &[String] {
        &self
            .cell
            .checked_item_observation(self.index)
            .expect("exact checked item belongs to its World output")
            .binders
    }
    pub fn signatures(&self) -> &[ExactCheckedSignature] {
        &self
            .cell
            .checked_item_observation(self.index)
            .expect("exact checked item belongs to its World output")
            .signatures
    }
    fn proof_kind(&self) -> &crate::compiler_world::WorldItemProofKind {
        self.cell
            .world
            .item(self.index)
            .expect("exact checked item belongs to its World output")
            .kind()
    }
    pub fn requirement(&self) -> CheckedItemRequirement {
        use crate::compiler_world::WorldItemProofKind;
        match self.proof_kind() {
            WorldItemProofKind::Executable(_) => CheckedItemRequirement::Executable,
            WorldItemProofKind::PureDiscard { .. } => CheckedItemRequirement::PureDiscard,
            WorldItemProofKind::Declaration(_) | WorldItemProofKind::Prologue(_) => {
                CheckedItemRequirement::Declaration
            }
        }
    }
    pub fn pure_discard_warnings(&self) -> Option<&[String]> {
        match self.proof_kind() {
            crate::compiler_world::WorldItemProofKind::PureDiscard { warnings, .. } => {
                Some(warnings)
            }
            _ => None,
        }
    }
    pub fn expression_lift(&self) -> Result<Option<CheckedExpressionLift>, CompileError> {
        Ok(self
            .cell
            .checked_item_observation(self.index)
            .expect("exact checked item belongs to its World output")
            .expression
            .as_ref()
            .map(|(lift, _)| *lift))
    }
    pub fn same_cell(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cell, &other.cell)
    }
    pub fn initial_prefix(&self) -> Result<ExactCompiledPrefix, CompileError> {
        if self.index != 0 {
            return Err(failure("a prefix must start at item zero"));
        }
        Ok(ExactCompiledPrefix {
            cell: self.cell.clone(),
            completed: CheckedPrefixSequence::new(),
        })
    }
    /// Compare editable presentation with the admitted source/verdict and the
    /// complete sealed cell inventories. Keys come from the compiler receipt;
    /// planned capture signatures do not imply legacy checking pins.
    pub fn validate_observations(
        &self,
        source: &str,
        kind: CheckedItemKind,
        binders: &[String],
        pins: &[Value],
        expressions: &[Value],
    ) -> Result<(), CompileError> {
        fn matches_inventory(
            observed: &[Value],
            expected: &[&Value],
            width: usize,
        ) -> Result<bool, CompileError> {
            if observed.len() != expected.len() {
                return Ok(false);
            }
            let mut by_key = BTreeMap::new();
            for value in observed {
                let key = string(&row(value, width)?[0])?;
                if by_key.insert(key, value).is_some() {
                    return Ok(false);
                }
            }
            for value in expected {
                let key = string(&row(value, width)?[0])?;
                if by_key.remove(key) != Some(*value) {
                    return Ok(false);
                }
            }
            Ok(by_key.is_empty())
        }
        let expected = &self
            .cell
            .checked_item_observation(self.index)
            .expect("exact checked item belongs to its World output");
        let expected_expressions = self
            .cell
            .checked_items()
            .filter_map(|item| item.expression.as_ref().map(|(_, row)| row))
            .collect::<Vec<_>>();
        if source != expected.source
            || kind != expected.kind
            || binders != expected.binders
            || !pins.is_empty()
            || !matches_inventory(expressions, &expected_expressions, 4)?
        {
            return Err(failure(
                "checked item body, verdict, pins or expression plan was edited",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CheckedItemOffer {
    pub(crate) item: ExactCheckedItem,
    pub(crate) placement: CheckedPlannedCellSlot,
    pub(crate) settled_values: CheckedSettledValues,
}

impl CheckedItemOffer {
    #[tracing::instrument(
        target = "exomonad_harness::timing", name = "products.checked_item.seal",
        level = "debug", skip_all, fields(inclusive = true, has_interface = output.has_interface)
    )]
    pub(crate) fn seal_prepared(
        &self,
        output: PreparedCheckedItemOutput,
        artifact_context: &Arc<crate::declaration_context::ExactDeclarationContext>,
        support: Option<&crate::declaration_context::PreparedValueSourceSupport>,
        produced: &ProducedValueTypeInterfaces,
        capture: &mut crate::declaration_context::CheckedValueCapture,
    ) -> Result<Arc<ExactCompiledItem>, CompileError> {
        let mut timing = crate::timing::InvocationTiming::start_scoped(
            "products.checked_item.seal",
            "validate_offer",
        );
        if !Arc::ptr_eq(&output.item.cell, &self.item.cell)
            || output.item.index != self.item.index
            || output.placement != self.placement
        {
            return Err(failure("prepared item differs from its checked offer"));
        }
        let PreparedCheckedItemOutput {
            original_execution,
            target,
            table,
            warnings,
            bound_binders,
            authenticated_sites,
            typed_entry,
            source_originals,
            template_roots,
            has_interface,
            ..
        } = output;
        timing.advance("capture_value");
        let value_interface = if has_interface {
            Some(self.item.cell.value_inputs.capture_output(
                self.placement.value_generation()?,
                &self.item.cell,
                artifact_context,
                &original_execution,
                support.ok_or_else(|| failure("value output has no source support"))?,
                &template_roots,
                produced,
                capture,
            )?)
        } else {
            None
        };
        timing.advance("assemble_item");
        let item = Arc::new(ExactCompiledItem {
            original_execution,
            item: self.item.clone(),
            target,
            table,
            warnings,
            yield_sites_digest: authenticated_sites,
            value_interface,
            placement: self.placement.clone(),
            bound_binders,
            admission: self.item.admission_digest(),
            settled_values: self.settled_values.clone(),
            typed_entry,
            source_originals,
        });
        timing.finish(true);
        Ok(item)
    }
}

/// Receipt, binder and target observations retained before compiler close.
/// Contextual value/source retention is issued only by the sealing phase.
#[derive(Debug)]
pub(crate) struct PreparedCheckedItemOutput {
    item: ExactCheckedItem,
    placement: CheckedPlannedCellSlot,
    original_execution: Arc<crate::declaration_context::OriginalExecutionEvidence>,
    target: Arc<tidepool_repr::execution_schema::PreparedProgram>,
    table: tidepool_repr::DataConTable,
    warnings: tidepool_repr::serial::MetaWarnings,
    bound_binders: Vec<Value>,
    authenticated_sites: [u8; 32],
    typed_entry: SealedTypedEntry,
    source_originals: Vec<Arc<crate::artifacts::PublishedSourceOriginalSelection>>,
    template_roots: Arc<crate::declaration_context::WorldTemplateRoots>,
    has_interface: bool,
}

impl PreparedCheckedItemOutput {
    pub(crate) fn has_interface(&self) -> bool {
        self.has_interface
    }
    #[allow(clippy::too_many_arguments)]
    #[tracing::instrument(
        target = "exomonad_harness::timing", name = "products.checked_item.capture",
        level = "debug", skip_all,
        fields(inclusive = true, ordinal = item.index)
    )]
    pub(crate) fn capture(
        item: &ExactCheckedItem,
        placement: CheckedPlannedCellSlot,
        output: &crate::artifacts::ProgramNativeOutput,
        program: &crate::compiler_world::CheckedWorldCellProgram,
        template_roots: Arc<crate::declaration_context::WorldTemplateRoots>,
    ) -> Result<Self, CompileError> {
        let mut timing = crate::timing::InvocationTiming::start_scoped(
            "products.checked_item.capture",
            "receipt_read_decode",
        );
        let sealed = output.sealed_products()?;
        let original_execution = Arc::clone(sealed.original_execution()?);
        let program_entry = sealed.typed_entry();
        let target = output.target();
        if !std::ptr::eq(item.cell.world.as_ref(), program) {
            return Err(failure("World item differs from its captured output owner"));
        }
        timing.advance("validate_typed_entry");
        let item_index = item.index;
        let typed_entry = {
            let issued =
                program_entry.ok_or_else(|| failure("typed native entry was not admitted"))?;
            let (plan, item) = item
                .cell
                .typed_segments
                .iter()
                .find_map(|plan| {
                    plan.items
                        .iter()
                        .find(|item| item.ordinal == item_index)
                        .map(|item| (plan, item))
                })
                .ok_or_else(|| failure("native item lacks its normalized typed segment"))?;
            // The entry issuer already authenticated its original owner and
            // native membership. Consume that exact target proof; a complete
            // instance environment is required for display, not item execution.
            if !issued.belongs_to_target(target)
                || issued.plan_digest != plan.digest
                || issued.origin.occurrence != plan.root
                || issued.entry.occurrence != item.entry
            {
                return Err(typed_entry_failure());
            }
            issued.clone()
        };
        timing.advance("turn_read_decode");
        let turn = decode(output.turn_bytes())?;
        let turn = row(&turn, 2)?;
        timing.advance("binder_and_site_observations");
        let expected_binders = item.binders().to_vec();
        let stage = program
            .item_proofs()
            .get(item_index)
            .ok_or_else(typed_entry_failure)?
            .stage();
        let fields = match (string(&turn[0])?, stage.private()) {
            ("PrivateBind", true) => row(&turn[1], 4)?,
            ("Bind", false) => {
                let fields = row(&turn[1], 5)?;
                if Some(string(&fields[4])?)
                    != stage.outputs().checked_source(program.checked_source())
                {
                    return Err(failure("compiled bind has another wrapper"));
                }
                fields
            }
            _ => return Err(failure("compiled turn differs from its stage owner")),
        };
        let (bound_binders, authenticated_sites) = match item.kind() {
            CheckedItemKind::Bind | CheckedItemKind::Expression => {
                if fields[0] != Value::Array(expected_binders.iter().map(text).collect()) {
                    return Err(failure("compiled bind has another authored verdict"));
                }
                let authenticated_sites = crate::artifacts::yield_sites_metadata_digest(
                    &crate::turn_observations::decode_turn_yield_sites(&fields[3])?,
                )?;
                {
                    let expected = program
                        .reservation()
                        .items()
                        .get(item.index)
                        .ok_or_else(|| failure("World turn has no reserved binding identities"))?;
                    let bound = decode_world_item_binders(&fields[2], expected.bindings())?;
                    if bound.as_slice()
                        != program
                            .item(item.index)
                            .ok_or_else(typed_entry_failure)?
                            .binders()
                    {
                        return Err(failure("World turn differs from its original binder proof"));
                    }
                }
                let bound = list(&fields[2], 65536)?.to_vec();
                if bound.len() != expected_binders.len() {
                    return Err(failure("compiled binder inventory differs"));
                }
                for (value, binder) in bound.iter().zip(&expected_binders) {
                    let fields = row(value, 7)?;
                    if string(&fields[0])? != binder
                        || string(&fields[2])?
                            != tidepool_repr::SessionModule::val(tidepool_repr::Generation(
                                placement.value_generation()?,
                            ))
                            .module_name()
                    {
                        return Err(failure(
                            "compiled binding has another reserved native generation",
                        ));
                    }
                }
                (bound, authenticated_sites)
            }
            _ => return Err(failure("compiled turn kind differs from checked item")),
        };
        timing.advance("resolve_target_and_original_custody");
        let resolved = sealed.resolve_native_execution()?;
        let groups = resolved.groups();
        timing.advance("select_source_publications");
        let source_originals = original_execution
            .context()
            .published_source_original_selections_for_target(groups, resolved.imports())?;
        timing.advance("select_native_sites");
        let native_sites = original_execution
            .context()
            .artifact_view()
            .native_sites_for_groups(&groups)?;
        timing.advance("entry_native_requirements");
        let typed_entry = SealedTypedEntry {
            entry: typed_entry,
            native_sites,
            native_requirements: resolved.requirements_for_entry()?,
        };
        timing.advance("decode_metadata");
        let (table, warnings) = output.decode_metadata()?;
        timing.advance("assemble_prepared_item");
        let prepared = Self {
            item: item.clone(),
            placement,
            target: target.clone(),
            table,
            warnings,
            original_execution,
            bound_binders,
            authenticated_sites,
            typed_entry,
            source_originals,
            template_roots,
            has_interface: !expected_binders.is_empty(),
        };
        timing.finish(true);
        Ok(prepared)
    }
}

fn target_definition_identities(
    target: &tidepool_repr::execution_schema::PreparedProgram,
) -> impl Iterator<Item = &tidepool_repr::execution_schema::SymbolIdentity> {
    use tidepool_repr::execution_schema::Group;
    target.bindings().iter().flat_map(|group| {
        let bindings = match group {
            Group::NonRecursive(binding) => std::slice::from_ref(binding),
            Group::Recursive(bindings) => bindings.as_slice(),
        };
        bindings.iter().map(|binding| &binding.identity)
    })
}

fn bound_binder_identities(bound: &[Value]) -> impl Iterator<Item = (&str, u64)> {
    bound.iter().map(|binder| {
        let fields = row(binder, 7).expect("sealed native binder row");
        (
            string(&fields[0]).expect("sealed native binder name"),
            u64::try_from(fields[1].as_integer().expect("sealed native binder ID"))
                .expect("sealed native binder ID range"),
        )
    })
}

pub(crate) fn read_table(
    root: &Path,
    target: &tidepool_repr::execution_schema::PreparedProgram,
) -> Result<tidepool_repr::DataConTable, CompileError> {
    let (table, _) = tidepool_repr::serial::read_metadata_for_program(
        &read(root.join("meta.cbor"), 32 * 1024 * 1024)?,
        target,
    )?;
    Ok(table)
}

pub(crate) fn encode_signature(signature: &ExactCheckedSignature) -> Value {
    array([
        text("TPCHECKEDSIGNATURE2"),
        text(&signature.key),
        text(&signature.presentation),
        Value::Bytes(signature.iface.to_vec()),
        Value::Array(
            signature
                .names
                .iter()
                .map(|name| {
                    array([
                        text(&name.unit),
                        text(&name.module),
                        text(&name.namespace),
                        text(&name.occurrence),
                    ])
                })
                .collect(),
        ),
    ])
}

pub(crate) fn same_include_paths(
    left: &[std::path::PathBuf],
    right: &[std::path::PathBuf],
) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| left.as_os_str() == right.as_os_str())
}

/// Normalize World cell observations once at the checked-item owner. Checking
/// and program admission share this representation without executable authority.
fn decode_checked_items<'a>(
    output: &[Value],
    typed_segments: impl Clone + Iterator<Item = &'a CheckedTypedSegmentPlan>,
    signatures: impl Clone + Iterator<Item = &'a ExactCheckedSignature>,
) -> Result<Vec<CheckedItem>, CompileError> {
    let mut signature_keys = BTreeSet::new();
    if signatures
        .clone()
        .any(|signature| !signature_keys.insert(&signature.key))
    {
        return Err(typed_metadata_failure());
    }
    let pins = list(&output[1], 65536)?;
    let expressions = list(&output[4], 65536)?;
    if !pins.is_empty() {
        return Err(typed_metadata_failure());
    }
    let items = list(&output[0], 65536)?
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let fields = row(value, 6)?;
            let kind = match string(&fields[1])? {
                "decl" => CheckedItemKind::Declaration,
                "bind" => CheckedItemKind::Bind,
                "expr" => CheckedItemKind::Expression,
                _ => return Err(failure("unknown checked item kind")),
            };
            let verdict = row(&fields[3], 2)?;
            let binders = list(&verdict[0], 65536)?
                .iter()
                .map(|value| string(value).map(str::to_owned))
                .collect::<Result<Vec<_>, _>>()?;
            let typed_item = if kind != CheckedItemKind::Declaration {
                Some(
                    typed_segments
                        .clone()
                        .flat_map(|plan| &plan.items)
                        .find(|item| item.ordinal == index)
                        .ok_or_else(typed_metadata_failure)?,
                )
            } else {
                None
            };
            let expression = if kind == CheckedItemKind::Expression {
                let item = typed_item.ok_or_else(typed_metadata_failure)?;
                let row = unique_key(expressions, &item.entry, 4)
                    .map_err(|_| typed_metadata_failure())?;
                let lift = decode_expression_lift(&row).map_err(|_| typed_metadata_failure())?;
                Some((lift, row))
            } else {
                None
            };
            let keys = match typed_item {
                Some(item) => match &item.body {
                    CheckedTypedSegmentBody::Action { captures, .. }
                    | CheckedTypedSegmentBody::Let { captures, .. } => captures
                        .iter()
                        .map(|capture| typed_capture_signature_key(&item.entry, capture))
                        .collect(),
                    CheckedTypedSegmentBody::Observation { .. } => Vec::new(),
                },
                None => Vec::new(),
            };
            let item_signatures = keys
                .iter()
                .map(|key| {
                    signatures
                        .clone()
                        .find(|signature| &signature.key == key)
                        .cloned()
                        .ok_or_else(typed_metadata_failure)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(CheckedItem {
                kind,
                source: string(&fields[2])?.to_owned(),
                binders,
                expression,
                signatures: item_signatures,
            })
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    let used = items
        .iter()
        .flat_map(|item| &item.signatures)
        .map(|signature| &signature.key)
        .collect::<BTreeSet<_>>();
    if used.len() != signatures.clone().count()
        || expressions.len()
            != items
                .iter()
                .filter(|item| item.expression.is_some())
                .count()
    {
        return Err(typed_metadata_failure());
    }
    Ok(items)
}

impl CheckedItem {
    pub(crate) fn signatures(&self) -> &[ExactCheckedSignature] {
        &self.signatures
    }
}

/// Consume the captured checking source and correlated items from one decoded
/// World observation. Authored item source remains in the separate reservation.
pub(crate) fn admit_world_checked_items(
    observations: &[u8],
    reservation: &crate::cell_plan::CompilerWorldCellReservation,
    segments: &[Arc<CheckedTypedSegmentPlan>],
    proofs: &[Arc<crate::compiler_world::WorldItemProof>],
    operation: &tidepool_repr::execution_schema::InventoryOperation,
) -> Result<(Arc<str>, Vec<CheckedItem>), CompileError> {
    let value = operation
        .decode_value(observations, 32 << 20)
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    let output = cell_observations(&value)?;
    operation
        .charge_value_copies(&value, 1)
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    operation
        .reserve::<CheckedItem>(reservation.slots().len())
        .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
    for proof in proofs {
        operation
            .reserve::<ExactCheckedSignature>(proof.signatures().len())
            .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        for signature in proof.signatures() {
            // Interface payloads are shared Arcs; names and presentation text
            // are the additional owned copies in the normalized item.
            let text_bytes = signature.names.iter().fold(
                signature
                    .key
                    .len()
                    .saturating_add(signature.presentation.len()),
                |bytes, name| {
                    bytes
                        .saturating_add(name.unit.len())
                        .saturating_add(name.module.len())
                        .saturating_add(name.namespace.len())
                        .saturating_add(name.occurrence.len())
                },
            );
            operation
                .reserve::<ExactSignatureName>(signature.names.len())
                .and_then(|()| operation.charge(text_bytes))
                .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
        }
    }
    let signatures = proofs.iter().flat_map(|proof| proof.signatures());
    let items = decode_checked_items(output, segments.iter().map(AsRef::as_ref), signatures)?;
    if items.len() != reservation.plan().items().len() || items.len() != proofs.len() {
        return Err(failure(
            "world observations differ from the reserved item inventory",
        ));
    }
    for ((item, parsed), proof) in items.iter().zip(reservation.plan().items()).zip(proofs) {
        let kind = match parsed.kind() {
            crate::cell_plan::ParsedCellPlanKind::Prologue
            | crate::cell_plan::ParsedCellPlanKind::Declaration => CheckedItemKind::Declaration,
            crate::cell_plan::ParsedCellPlanKind::Bind => CheckedItemKind::Bind,
            crate::cell_plan::ParsedCellPlanKind::Expression => CheckedItemKind::Expression,
        };
        let pure = matches!(item.expression, Some((CheckedExpressionLift::Pure, _)));
        if pure
            != matches!(
                proof.kind(),
                crate::compiler_world::WorldItemProofKind::PureDiscard { .. }
            )
            || item.kind != kind
            || item.source != parsed.source()
            || item.binders != parsed.binders()
            || item.signatures != proof.signatures()
        {
            return Err(failure(
                "world observations differ from their checked item proof",
            ));
        }
    }
    Ok((Arc::from(string(&output[2])?), items))
}

/// Adapt the already checked World items into the common checked-cell owner.
/// The reservation and original captured output remain retained in its World owner.
pub(crate) fn admit_world_cell(
    program: Arc<crate::compiler_world::CheckedWorldCellProgram>,
    stages: Vec<crate::declaration_context::SealedWorldStage>,
) -> Result<
    (
        Arc<ExactCheckedCell>,
        Vec<crate::artifacts::ProgramItemAdmission>,
    ),
    CompileError,
> {
    use crate::declaration_context::SealedWorldStageItems;
    if stages.len() != program.stages().len() {
        return Err(failure("World checked cell lacks its sealed stages"));
    }
    let mut planned_declarations = BTreeMap::new();
    let mut stage_native_products = Vec::with_capacity(stages.len());
    let mut items = Vec::with_capacity(program.items().len());
    for (index, sealed) in stages.into_iter().enumerate() {
        let (native_products, source, stage_items) = sealed.into_parts();
        let stage = native_products.stage();
        if !Arc::ptr_eq(stage, &program.stages()[index])
            || !source
                .source
                .matches_world_stage(&program, index, &source.text)?
        {
            return Err(failure(
                "World checked cell source belongs to another stage",
            ));
        }
        match stage_items {
            SealedWorldStageItems::Original {
                ordinal,
                planned,
                context,
            } => {
                if ordinal != items.len() || stage.ordinals() != [ordinal] {
                    return Err(failure("World original is not the next reserved item"));
                }
                let item = program
                    .item(ordinal)
                    .ok_or_else(|| failure("World original has no reserved item"))?;
                let proof = match item.kind() {
                    crate::compiler_world::WorldItemProofKind::Declaration(proof)
                    | crate::compiler_world::WorldItemProofKind::Prologue(proof) => proof,
                    crate::compiler_world::WorldItemProofKind::Executable(_)
                    | crate::compiler_world::WorldItemProofKind::PureDiscard { .. } => {
                        return Err(failure("World executable has a declaration certificate"))
                    }
                };
                let product = planned.certificate.product();
                if product.owner().unit != proof.owner().unit
                    || product.owner().module != proof.owner().module
                    || product.owner().skinny_iface_sha256 != *proof.iface_sha256()
                    || planned.certificate.toolchain_identity_sha256() != *program.producer_sha256()
                    || planned.receipt_digest != *program.certificate_sha256()
                    || planned.source != source.text
                    || planned.certificate.source_sha256()
                        != *source.source.witness().source_sha256()
                {
                    return Err(failure(
                        "World original certificate belongs to another owner or producer",
                    ));
                }
                planned_declarations.insert(ordinal, planned);
                items.push(crate::artifacts::ProgramItemAdmission {
                    context,
                    output: None,
                });
            }
            SealedWorldStageItems::Executable(executables) => {
                if executables.len() != stage.ordinals().len() {
                    return Err(failure("World executable stage lacks sealed items"));
                }
                let template_roots = source.template_roots();
                for (expected, item) in stage.ordinals().iter().zip(executables) {
                    let (ordinal, output, context) = item.into_parts();
                    if *expected != ordinal || ordinal != items.len() {
                        return Err(failure("World executable is not the next reserved item"));
                    }
                    items.push(crate::artifacts::ProgramItemAdmission {
                        context,
                        output: output.map(|output| (output, Arc::clone(&template_roots))),
                    });
                }
            }
        }
        stage_native_products.push(native_products);
    }
    if items.len() != program.items().len() {
        return Err(failure("World sealed stages do not cover reserved items"));
    }
    let value_inputs = CheckedValueInputs::capture_checked(
        program
            .demanded_rows()
            .iter()
            .map(|row| (row.owner(), row.bytes_owned().clone()))
            .collect(),
        program.demanded_rows(),
    )?;
    Ok((
        Arc::new(ExactCheckedCell {
            producer: *program.producer_sha256(),
            declaration_context: program.primary_context().clone(),
            receipt_digest: *program.certificate_sha256(),
            checked_source: program.checked_source().clone(),
            observations: program.observations().clone(),
            planned_declarations,
            typed_segments: program
                .segments()
                .iter()
                .map(|segment| segment.as_ref().clone())
                .collect(),
            value_inputs,
            stage_native_products,
            world: program,
        }),
        items,
    ))
}

/// Opaque exact key joining a planned entry with its compiler-issued capture.
/// Identity comes from the normalized plan and native proof, never key parsing.
fn typed_capture_signature_key(entry: &str, capture: &str) -> String {
    format!("{entry}:{capture}")
}

fn typed_metadata_failure() -> CompileError {
    CompileError::CompilerEvidence(Box::new(
        crate::certified_products::CertificationError::Mismatch("typed segment metadata"),
    ))
}

fn decode_signature(value: &Value) -> Result<ExactCheckedSignature, CompileError> {
    let fields = row(value, 5)?;
    if string(&fields[0])? != "TPCHECKEDSIGNATURE2" {
        return Err(failure("checked signature version"));
    }
    let key = string(&fields[1])?.to_owned();
    let Value::Bytes(iface) = &fields[3] else {
        return Err(failure("checked signature IfaceType payload"));
    };
    if iface.is_empty() || iface.len() > 4 * 1024 * 1024 {
        return Err(failure("checked signature IfaceType byte bound"));
    }
    let names = list(&fields[4], 65536)?
        .iter()
        .map(|value| {
            let fields = row(value, 4)?;
            let unit = string(&fields[0])?.to_owned();
            let module = string(&fields[1])?.to_owned();
            let namespace = string(&fields[2])?.to_owned();
            let occurrence = string(&fields[3])?.to_owned();
            if unit.is_empty()
                || module.is_empty()
                || occurrence.is_empty()
                || !matches!(namespace.as_str(), "type" | "data" | "var")
            {
                return Err(failure(
                    "invalid signature Name owner, occurrence or namespace",
                ));
            }
            Ok(ExactSignatureName {
                unit,
                module,
                namespace,
                occurrence,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if names.windows(2).any(|pair| {
        (
            &pair[0].unit,
            &pair[0].module,
            &pair[0].namespace,
            &pair[0].occurrence,
        ) >= (
            &pair[1].unit,
            &pair[1].module,
            &pair[1].namespace,
            &pair[1].occurrence,
        )
    }) {
        return Err(failure(
            "checked signature Names are unsorted or duplicated",
        ));
    }
    Ok(ExactCheckedSignature {
        key,
        presentation: string(&fields[2])?.to_owned(),
        iface: iface.clone().into(),
        names,
    })
}

fn world_binder_word(value: &Value, message: &'static str) -> Result<u64, CompileError> {
    match value {
        Value::Integer(value) => u64::try_from(*value).map_err(|_| failure(message)),
        _ => Err(failure(message)),
    }
}

fn validate_world_binder_symbol(value: &Value) -> Result<(), CompileError> {
    let fields = row(value, 5)?;
    if string(&fields[0])?.is_empty()
        || string(&fields[1])?.is_empty()
        || string(&fields[2])?.is_empty()
        || string(&fields[3])?.is_empty()
    {
        return Err(failure(
            "world binder type identity has an empty symbol field",
        ));
    }
    match &fields[4] {
        Value::Array(option) => match option.as_slice() {
            [Value::Integer(tag)] if u64::try_from(*tag).ok() == Some(0) => Ok(()),
            [Value::Integer(tag), Value::Text(parent)]
                if u64::try_from(*tag).ok() == Some(1) && !parent.is_empty() =>
            {
                Ok(())
            }
            _ => Err(failure(
                "world binder type identity has an invalid record parent",
            )),
        },
        _ => Err(failure(
            "world binder type identity has an invalid record parent",
        )),
    }
}

fn validate_world_binder_root_head(value: &Value) -> Result<(), CompileError> {
    let fields = row(value, 2)?;
    validate_world_binder_symbol(&fields[0])?;
    // `encodeTypeIdentity` uses the execution schema's short constructor
    // arrays: `[0]` for a wired-in declaration and `[1, bytes]` for a GHC ABI.
    // These are not CBOR tags.
    let version = match &fields[1] {
        Value::Array(version) => version.as_slice(),
        _ => return Err(failure("world binder type identity has an invalid version")),
    };
    match version {
        [Value::Integer(tag)] if u64::try_from(*tag).ok() == Some(0) => Ok(()),
        [Value::Integer(tag), Value::Bytes(bytes)]
            if u64::try_from(*tag).ok() == Some(1) && bytes.len() == 16 =>
        {
            Ok(())
        }
        _ => Err(failure("world binder type identity has an invalid version")),
    }
}

/// Decode one world item's original binders (field 10) against the exact
/// reserved binder identity for that item. Binder order, names and stable
/// variable ids must all match; nothing here issues a runtime value.
pub(crate) fn decode_world_item_binders(
    value: &Value,
    expected: &[(String, tidepool_repr::SessionVarId)],
) -> Result<Vec<WorldItemBinder>, CompileError> {
    let entries = list(value, 65536)?;
    if entries.len() != expected.len() {
        return Err(failure(
            "world item binder count differs from its exact reservation",
        ));
    }
    let mut decoded = Vec::with_capacity(entries.len());
    let mut seen = BTreeSet::new();
    for (entry, (expected_name, expected_id)) in entries.iter().zip(expected) {
        let fields = row(entry, 7)?;
        let name = string(&fields[0])?.to_owned();
        let varid = world_binder_word(&fields[1], "world binder id is not unsigned")?;
        let module = string(&fields[2])?.to_owned();
        let tier = match string(&fields[3])? {
            "ForceData" => WorldItemBinderTier::ForceData,
            "RetainOpaque" => WorldItemBinderTier::RetainOpaque,
            _ => return Err(failure("world binder has an unknown closure tier")),
        };
        let type_display = string(&fields[4])?.to_owned();
        let root_head = match &fields[5] {
            Value::Null => None,
            value => {
                validate_world_binder_root_head(value)?;
                Some(value.clone())
            }
        };
        let host_authority = match &fields[6] {
            Value::Null => None,
            Value::Text(authority) => Some(match authority.as_str() {
                "JsonValue" => WorldItemHostAuthority::JsonValue,
                "Text" => WorldItemHostAuthority::Text,
                _ => return Err(failure("world binder has an unknown host authority")),
            }),
            _ => return Err(failure("world binder has an invalid host authority")),
        };
        if name.is_empty()
            || module.is_empty()
            || name != *expected_name
            || varid != expected_id.raw()
            || !seen.insert(varid)
        {
            return Err(failure(
                "world binder differs from its exact reserved identity",
            ));
        }
        decoded.push(WorldItemBinder {
            name,
            varid,
            module,
            tier,
            type_display,
            root_head,
            host_authority,
        });
    }
    Ok(decoded)
}

/// Decode one world item's checked signatures (field 11) and require each key
/// to name the typed item's entry and its ordered capture.
pub(crate) fn decode_world_item_signatures(
    value: &Value,
    entry: &str,
    captures: &[&str],
) -> Result<Vec<ExactCheckedSignature>, CompileError> {
    let entries = list(value, 65536)?;
    if entries.len() != captures.len() {
        return Err(failure(
            "world item signature count differs from its typed captures",
        ));
    }
    let mut decoded = Vec::with_capacity(entries.len());
    for (value, capture) in entries.iter().zip(captures) {
        let signature = decode_signature(value)?;
        if signature.key() != format!("{entry}:{capture}") {
            return Err(failure(
                "world item signature differs from its typed entry or capture",
            ));
        }
        decoded.push(signature);
    }
    Ok(decoded)
}
fn unique_key(values: &[Value], key: &str, count: usize) -> Result<Value, CompileError> {
    let matches = values
        .iter()
        .map(|value| Ok((value, string(&row(value, count)?[0])?)))
        .collect::<Result<Vec<_>, CompileError>>()?
        .into_iter()
        .filter(|(_, found)| *found == key)
        .map(|(value, _)| value)
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [value] => Ok((*value).clone()),
        _ => Err(failure("missing or duplicate checked key")),
    }
}
pub(crate) fn read(path: impl AsRef<Path>, limit: u64) -> Result<Vec<u8>, CompileError> {
    crate::host_work::checkpoint()?;
    let path = path.as_ref();
    let oversized = |actual| {
        failure(format!(
            "checked evidence {} has {actual} bytes, exceeding the {limit}-byte bound",
            path.display()
        ))
    };
    let actual = std::fs::metadata(path)
        .map_err(|error| failure(format!("checked evidence {}: {error}", path.display())))?
        .len();
    if actual > limit {
        return Err(oversized(actual));
    }
    let bytes = crate::host_work::read(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::Interrupted {
            return CompileError::Io(error);
        }
        failure(format!("checked evidence {}: {error}", path.display()))
    })?;
    if bytes.len() as u64 > limit {
        return Err(oversized(bytes.len() as u64));
    }
    Ok(bytes)
}
pub(crate) fn decode(bytes: &[u8]) -> Result<Value, CompileError> {
    let mut cursor = std::io::Cursor::new(bytes);
    let value = ciborium::de::from_reader(&mut cursor).map_err(failure)?;
    if cursor.position() != bytes.len() as u64 {
        return Err(failure("checked evidence has trailing bytes"));
    }
    Ok(value)
}
/// Decode the matched observation format; old bare rows cannot satisfy a
/// checked receipt or parser capability under the current compiler protocol.
pub(crate) fn cell_observations(value: &Value) -> Result<&[Value], CompileError> {
    let envelope = row(value, 3)?;
    if string(&envelope[0])? != "TPCELLOBSERVATIONS"
        || envelope[1]
            .as_integer()
            .and_then(|value| u64::try_from(value).ok())
            != Some(3)
    {
        return Err(failure("unsupported cell observations version"));
    }
    let payload = row(&envelope[2], 5)?;
    for pin in list(&payload[1], 65536)? {
        row(pin, 3)?;
    }
    for expression in list(&payload[4], 65536)? {
        row(expression, 4)?;
    }
    Ok(payload)
}

pub(crate) fn row(value: &Value, count: usize) -> Result<&[Value], CompileError> {
    let values = list(value, count)?;
    if values.len() != count {
        return Err(failure("invalid checked evidence row"));
    }
    Ok(values)
}
fn list(value: &Value, limit: usize) -> Result<&[Value], CompileError> {
    match value {
        Value::Array(values) if values.len() <= limit => Ok(values),
        _ => Err(failure("invalid checked evidence array")),
    }
}
pub(crate) fn string(value: &Value) -> Result<&str, CompileError> {
    match value {
        Value::Text(value) => Ok(value),
        _ => Err(failure("invalid checked evidence text")),
    }
}
pub(crate) fn array<const N: usize>(values: [Value; N]) -> Value {
    Value::Array(Vec::from(values))
}
pub(crate) fn text(value: impl AsRef<str>) -> Value {
    Value::Text(value.as_ref().to_owned())
}
pub(crate) fn hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes).into())
}
pub(crate) fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
fn failure(error: impl std::fmt::Display) -> CompileError {
    CompileError::ExtractFailed(format!("checked cell: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_site_composition_preserves_conflicts_through_legacy_participation() {
        use tidepool_repr::execution_schema::{testing, SiteDelivery, SiteRow, TypeNodeId};
        let graph = testing::closed_type_graph(
            testing::identity("Fixture", "Completion"),
            tidepool_repr::type_graph::DeclarationForm::Data,
        );
        let row = SiteRow {
            site: 17,
            origin: "Fixture.helper".into(),
            ordinal: 0,
            delivery: SiteDelivery::HostAnswer,
            wire: TypeNodeId(0),
            inputs: vec![],
        };
        let metadata = |ty: &str| {
            Arc::new(crate::YieldSite {
                site: 17,
                origin: row.origin.clone(),
                ordinal: 0,
                ty: ty.into(),
                modules: vec![],
                heads: vec![],
                inputs: vec![],
                input_type_witnesses: vec![],
                reply_declaration: None,
                request_type_signatures: None,
            })
        };
        let make = |metadata| {
            let mut sites = SelectedNativeSites::default();
            sites
                .insert_issued_with_metadata(row.clone(), graph.clone(), metadata)
                .unwrap();
            sites
        };
        let a = make(Some(metadata("A")));
        let legacy = make(None);
        let b = make(Some(metadata("B")));
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let inputs = [&a, &legacy, &b];
            let mut actual = SelectedNativeSites::default();
            let mut refused = false;
            for index in order {
                let before = actual.clone();
                if actual.merge(inputs[index]).is_err() {
                    assert!(
                        actual.same_selected_acquisitions(&before),
                        "refusal is atomic"
                    );
                    refused = true;
                    break;
                }
            }
            assert!(
                refused,
                "known conflicting metadata cannot disappear through a legacy input"
            );
        }
        for inputs in [[&a, &legacy, &a], [&legacy, &a, &a], [&a, &a, &legacy]] {
            let mut actual = SelectedNativeSites::default();
            for input in inputs {
                actual.merge(input).unwrap();
            }
            assert_eq!(actual.ids().collect::<Vec<_>>(), [17]);
            assert_eq!(
                actual.observations().count(),
                0,
                "legacy participation grants no typed observation"
            );
            let before = actual.clone();
            assert!(actual.merge(&b).is_err());
            assert!(actual.same_selected_acquisitions(&before));
        }
    }

    #[test]
    fn selected_native_sites_compose_semantically_and_refuse_conflicts_atomically() {
        use super::*;
        use proptest::prelude::*;
        use tidepool_repr::execution_schema::{testing, SiteDelivery, SiteRow, TypeNodeId};
        use tidepool_repr::type_graph::DeclarationForm;
        let shape = (
            testing::identity("Fixture", "Completion"),
            DeclarationForm::Data,
        );
        let first_graph = testing::closed_type_roots(&[shape.clone()]);
        let relocated_graph = testing::closed_type_roots(&[
            (testing::identity("Fixture", "Other"), DeclarationForm::Data),
            shape.clone(),
        ]);
        let row = |site, wire| SiteRow {
            site,
            origin: format!("Fixture.completion_{site}"),
            ordinal: 0,
            delivery: SiteDelivery::HostAnswer,
            wire: TypeNodeId(wire),
            inputs: vec![],
        };
        let mut pool = Vec::new();
        for (site, wire, graph) in [
            (7, 0, &first_graph),
            (7, 1, &relocated_graph),
            (9, 0, &first_graph),
        ] {
            let mut issued = SelectedNativeSites::default();
            issued
                .insert_issued(row(site, wire), Arc::clone(graph))
                .unwrap();
            pool.push(issued);
        }
        let mut independently_held = SelectedNativeSites::default();
        independently_held
            .insert_issued(row(7, 0), testing::closed_type_roots(&[shape]))
            .unwrap();
        assert!(!pool[0].same_selected_acquisitions(&independently_held));
        let mut relocated = pool[0].clone();
        relocated
            .merge(&pool[1])
            .expect("graph-local roots do not define site identity");
        let mut config = proptest::test_runner::Config::default();
        if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
            config.failure_persistence = Some(Box::new(
                proptest::test_runner::FileFailurePersistence::Direct(path),
            ));
        }
        let mut config = proptest::test_runner::contextualize_config(config);
        config.source_file = Some(file!());
        config.test_name = Some(concat!(
            module_path!(),
            "::selected_native_sites_compose_semantically_and_refuse_conflicts_atomically"
        ));
        proptest::test_runner::TestRunner::new(config)
            .run(&prop::collection::vec(0_usize..3, 0..48), |history| {
                let mut issued = SelectedNativeSites::default();
                let mut expected = BTreeSet::new();
                for index in &history {
                    issued.merge(&pool[*index]).unwrap();
                    expected.insert(if *index == 2 { 9 } else { 7 });
                    prop_assert_eq!(issued.ids().collect::<BTreeSet<_>>(), expected.clone());
                    prop_assert!(!issued.has_completion_site(11));
                }
                let mut reversed = SelectedNativeSites::default();
                for index in history.iter().rev() {
                    reversed.merge(&pool[*index]).unwrap();
                }
                prop_assert_eq!(
                    issued.ids().collect::<Vec<_>>(),
                    reversed.ids().collect::<Vec<_>>()
                );
                issued
                    .merge(&reversed)
                    .expect("merge order preserves semantic site metadata");
                let before = issued.clone();
                issued.merge(&before).unwrap();
                prop_assert!(issued.same_selected_acquisitions(&before));
                Ok(())
            })
            .unwrap();
        for mutation in 0..5 {
            let mut incoming = row(7, 0);
            match mutation {
                0 => incoming.origin = "another owner".into(),
                1 => incoming.ordinal = 1,
                2 => incoming.delivery = SiteDelivery::LiveReentry,
                3 => incoming.inputs.push(TypeNodeId(0)),
                4 => incoming.wire = TypeNodeId(0),
                _ => unreachable!(),
            }
            let mut other = pool[2].clone();
            other
                .insert_issued(
                    incoming,
                    if mutation == 4 {
                        Arc::clone(&relocated_graph)
                    } else {
                        Arc::clone(&first_graph)
                    },
                )
                .unwrap();
            let mut issued = pool[0].clone();
            let before = issued.clone();
            assert!(issued.merge(&other).is_err());
            assert!(
                issued.same_selected_acquisitions(&before),
                "failed merge must not add the unrelated site either"
            );
        }
        let observed = crate::YieldSite {
            site: 7,
            origin: "Fixture.completion_7".into(),
            ordinal: 0,
            ty: "Int".into(),
            modules: vec![],
            heads: vec![],
            inputs: vec![crate::SiteType {
                ty: "Int".into(),
                modules: vec![],
                heads: vec![],
            }],
            input_type_witnesses: vec![None],
            reply_declaration: None,
            request_type_signatures: None,
        };
        assert!(
            pool[0].validate_observations(&[observed]).is_err(),
            "an observed input cannot reuse an issued completion id"
        );
    }

    #[test]
    fn checked_target_demands_wrapper_dependency_separately_from_authored_entry() {
        use super::*;
        use crate::artifact_inventory::{
            ArtifactEntry, ArtifactInventory, CompilerInputProjection, NativeArtifactDemand,
            NativeGroupKey,
        };
        use crate::certified_products::{
            self, AcceptedGlobal, AuthenticatedTargetImports, CertifiedSourceSelection,
            ReceiptImportOwner,
        };
        use crate::recovery_artifacts::PackageInterfaceValidation;
        use tidepool_repr::execution_schema::{
            testing, GlobalDecl, Group, ModuleVersion, RuntimeRep,
        };
        let products = ["Authored", "Wrapper"]
            .iter()
            .map(|module| {
                let completion = |ordinal: u32| tidepool_repr::execution_schema::SiteRow {
                    site: u64::from(ordinal) * 10 + u64::from(*module == "Wrapper"),
                    origin: format!("{module}.entry_{ordinal}"),
                    ordinal: 0,
                    delivery: tidepool_repr::execution_schema::SiteDelivery::HostAnswer,
                    wire: tidepool_repr::execution_schema::TypeNodeId(0),
                    inputs: vec![],
                };
                let native = certified_products::fixture_finalized_product(
                    certified_products::tests::original_groups_fixture_with_sites(
                        module,
                        vec![(8, vec![]), (12, vec![])],
                        7,
                        &BTreeMap::new(),
                        vec![0x42],
                        &BTreeMap::from([(8, vec![completion(8)]), (12, vec![completion(12)])]),
                    ),
                    [1; 32],
                );
                certified_products::tests::recovered_witness_fixtures(&[native])
                    .remove(0)
                    .product
            })
            .collect::<Vec<_>>();
        let mut wire = testing::wire_program();
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = testing::identity("Authored", "entry_8");
        let authored_target = Arc::new(testing::prepare(wire.clone()).unwrap());
        let mut changed_wire = wire.clone();
        changed_wire.expressions.nodes[0] =
            tidepool_repr::execution_schema::ExprFrame::Return(vec![
                tidepool_repr::execution_schema::Atom::Scalar(
                    tidepool_repr::execution_schema::ScalarLiteral::Int {
                        bits: 64,
                        bytes: 43_i64.to_be_bytes().to_vec(),
                    },
                ),
            ]);
        let changed_target = Arc::new(testing::prepare(changed_wire).unwrap());
        let wrapper_binder = testing::identity("Wrapper", "entry_8");
        wire.globals = vec![GlobalDecl {
            identity: wrapper_binder.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            required_generation: None,
        }];
        let target = Arc::new(testing::prepare(wire).unwrap());
        let plan_digest = hex(&[2; 32]);
        let origin = testing::identity("Authored", "authored_origin");
        let entry_identity = testing::identity("Authored", "entry_8");
        let owner = crate::declaration_join::ExactModuleIdentity {
            unit: "fixture".into(),
            module: "Authored".into(),
        };
        let issue = |target| {
            CheckedTypedEntry::from_original_entry(
                plan_digest.clone(),
                origin.clone(),
                entry_identity.clone(),
                8,
                target,
                &owner,
                &products,
                [1; 32],
            )
            .unwrap()
        };
        let entry = issue(&target);
        let authored_entry = issue(&authored_target);
        let changed_entry = issue(&changed_target);
        for (module, ordinal) in [("WrongOwner", 8), ("Authored", 12), ("Authored", 99)] {
            let wrong_owner = crate::declaration_join::ExactModuleIdentity {
                unit: "fixture".into(),
                module: module.into(),
            };
            assert!(
                CheckedTypedEntry::from_original_entry(
                    plan_digest.clone(),
                    entry.origin.clone(),
                    entry.entry.clone(),
                    ordinal,
                    &target,
                    &wrong_owner,
                    &products,
                    [1; 32],
                )
                .is_err(),
                "native entry owner and exact original ordinal are independently authenticated"
            );
        }
        let accepted = vec![AcceptedGlobal {
            identity: wrapper_binder.clone(),
            rep: RuntimeRep::LiftedRef,
            entry_signature: None,
            required_evaluated: false,
            owner: ReceiptImportOwner::Source {
                unit: "fixture".into(),
                module: "Wrapper".into(),
                module_version: Some(products[1].owner().module_version.clone()),
                original_ordinal: 8,
                binder: wrapper_binder,
            },
        }];
        let mut validation = PackageInterfaceValidation::default();
        let entries = products
            .iter()
            .cloned()
            .map(|product| {
                Arc::new(
                    ArtifactEntry::original_with_validation([1; 32], product, &mut validation)
                        .unwrap(),
                )
            })
            .collect::<Vec<_>>();
        let inventory = ArtifactInventory::default();
        let baseline = inventory
            .admit_shared_with_demand(
                &inventory.empty_view(),
                entries.clone(),
                NativeArtifactDemand::ScopeInterfaces,
            )
            .unwrap();
        let projection = CompilerInputProjection::from_issued_entries(&entries).unwrap();
        let selection = CertifiedSourceSelection::from_compiler_projection(
            &projection,
            &baseline.metadata_snapshot(),
            &validation.inventory,
        )
        .unwrap();
        let fixed = inventory
            .bind_segment(&baseline, entries.clone(), &selection, &mut validation)
            .unwrap();
        let physical = fixed.captured_stage().physical_cohort();
        let observed =
            AuthenticatedTargetImports::issue(&authored_target, &[], &validation.inventory)
                .unwrap();
        let authored_admission = inventory
            .select_native_target(
                physical,
                observed,
                Some(authored_entry.clone()),
                None,
                &[],
                &BTreeMap::new(),
                &mut validation,
            )
            .unwrap();
        let before = inventory.metrics();
        let observed =
            AuthenticatedTargetImports::issue(&authored_target, &[], &validation.inventory)
                .unwrap();
        let wrong_body = inventory
            .select_native_target(
                physical,
                observed,
                Some(changed_entry),
                None,
                &[],
                &BTreeMap::new(),
                &mut validation,
            )
            .map(|_| ());
        assert!(
            matches!(&wrong_body, Err(CompileError::ExtractFailed(detail))
                if detail == "artifact inventory: typed target entry belongs to another prepared target"),
            "same entry symbol cannot borrow a different target body; actual={wrong_body:?}",
        );
        assert_eq!(
            inventory.metrics().issued_scope_nodes,
            before.issued_scope_nodes
        );
        let authored_only = authored_admission.artifacts();
        assert_eq!(
            authored_only.selected_native_groups(),
            BTreeSet::from([entry.native_group_key().unwrap()]),
        );
        assert!(
            AuthenticatedTargetImports::issue(&target, &[], &validation.inventory).is_err(),
            "the wrapper's declared import cannot disappear from its observation"
        );
        let observed =
            AuthenticatedTargetImports::issue(&target, &accepted, &validation.inventory).unwrap();
        let complete_admission = inventory
            .select_native_target(
                physical,
                observed,
                Some(entry.clone()),
                None,
                &[],
                &BTreeMap::new(),
                &mut validation,
            )
            .unwrap();
        let complete = complete_admission.artifacts().clone();
        assert_eq!(
            complete.selected_native_groups(),
            BTreeSet::from([
                entry.native_group_key().unwrap(),
                NativeGroupKey {
                    artifact: entries[1].descriptor.id,
                    original_ordinal: 8
                },
            ])
        );
        assert_eq!(complete.artifact_ids(), baseline.artifact_ids());
        let authored_resolved = authored_admission.resolve().unwrap();
        let complete_resolved = complete_admission.resolve().unwrap();
        let authored_sites = authored_resolved.native_sites().unwrap();
        assert_eq!(authored_sites.ids().collect::<Vec<_>>(), vec![80]);
        let complete_sites = complete_resolved.native_sites().unwrap();
        assert_eq!(
            authored_resolved.requirements_for_entry().unwrap(),
            complete_resolved.requirements_for_entry().unwrap()
        );
        assert_eq!(complete_sites.ids().collect::<Vec<_>>(), vec![80, 81]);
        for unselected in [120, 121] {
            assert!(
                !complete_sites.has_completion_site(unselected),
                "available sibling groups cannot issue completion authority"
            );
        }
        let scopes_before_mutations = inventory.metrics().issued_scope_nodes;
        for mutation in 0..4 {
            let mut invalid = accepted.clone();
            let ReceiptImportOwner::Source {
                module,
                module_version,
                original_ordinal,
                binder,
                ..
            } = &mut invalid[0].owner
            else {
                unreachable!()
            };
            match mutation {
                0 => *module_version = Some(ModuleVersion([9; 32])),
                1 => *module = "WrongOwner".into(),
                2 => *original_ordinal = 99,
                3 => {
                    *original_ordinal = 12;
                    *binder = testing::identity("Wrapper", "entry_12");
                }
                _ => unreachable!(),
            }
            let observed =
                AuthenticatedTargetImports::issue(&target, &invalid, &validation.inventory);
            if mutation == 3 {
                assert!(matches!(
                    observed,
                    Err(certified_products::CertificationError::Mismatch(
                        "global owner"
                    ))
                ));
                continue;
            }
            let denied = inventory
                .select_native_target(
                    physical,
                    observed.unwrap(),
                    Some(entry.clone()),
                    None,
                    &[],
                    &BTreeMap::new(),
                    &mut validation,
                )
                .map(|_| ());
            let refused = match mutation {
                1 => matches!(&denied, Err(CompileError::CompilerEvidence(error))
                    if matches!(error.as_ref(), certified_products::CertificationError::SourceOutsideCompilerSelection {
                        owner, requested_version, original_ordinal: 8,
                    } if owner.unit == "fixture" && owner.module == "WrongOwner"
                        && requested_version == &products[1].owner().module_version)),
                0 => matches!(&denied, Err(CompileError::CompilerEvidence(error))
                    if matches!(error.as_ref(), certified_products::CertificationError::SourceOutsideCompilerSelection {
                        owner, requested_version, original_ordinal: 8,
                    } if owner.unit == "fixture" && owner.module == "Wrapper"
                        && requested_version == &ModuleVersion([9; 32]))),
                2 => matches!(&denied, Err(CompileError::CompilerEvidence(error))
                if matches!(error.as_ref(), certified_products::CertificationError::Mismatch(
                    "target Source exact native membership"
                ))),
                _ => unreachable!(),
            };
            assert!(refused, "mutation={mutation}, actual={denied:?}");
        }
        assert_eq!(
            inventory.metrics().issued_scope_nodes,
            scopes_before_mutations,
        );
        let missing_inventory = ArtifactInventory::default();
        let missing_view = missing_inventory
            .admit_shared_with_demand(
                &missing_inventory.empty_view(),
                vec![entries[0].clone()],
                NativeArtifactDemand::ScopeInterfaces,
            )
            .unwrap();
        let missing_projection =
            CompilerInputProjection::from_issued_entries(&entries[..1]).unwrap();
        let missing_selection = CertifiedSourceSelection::from_compiler_projection(
            &missing_projection,
            &missing_view.metadata_snapshot(),
            &validation.inventory,
        )
        .unwrap();
        let missing_fixed = missing_inventory
            .bind_segment(
                &missing_view,
                vec![entries[0].clone()],
                &missing_selection,
                &mut validation,
            )
            .unwrap();
        let observed =
            AuthenticatedTargetImports::issue(&target, &accepted, &validation.inventory).unwrap();
        let missing_admission = missing_inventory
            .select_native_target(
                missing_fixed.captured_stage().physical_cohort(),
                observed,
                Some(entry),
                None,
                &[],
                &BTreeMap::new(),
                &mut validation,
            )
            .map(|_| ());
        assert!(
            matches!(&missing_admission, Err(CompileError::CompilerEvidence(error))
                if matches!(error.as_ref(), certified_products::CertificationError::SourceOutsideCompilerSelection {
                    owner, requested_version, original_ordinal: 8,
                } if owner.unit == products[1].owner().unit
                    && owner.module == products[1].owner().module
                    && requested_version == &products[1].owner().module_version)),
            "the omitted Wrapper must refuse at source selection: {missing_admission:?}",
        );
    }

    #[test]
    fn observation_migration_refuses_unversioned_and_import_bearing_rows() {
        use super::*;
        let payload = Value::Array(vec![
            Value::Array(vec![]),
            Value::Array(vec![]),
            text(""),
            Value::Array(vec![Value::Array(vec![]), Value::Array(vec![])]),
            Value::Array(vec![]),
        ]);
        let envelope = Value::Array(vec![text("TPCELLOBSERVATIONS"), 3.into(), payload.clone()]);
        assert!(cell_observations(&envelope).is_ok());
        assert!(cell_observations(&payload).is_err());
        let mut old_version = envelope.clone();
        old_version.as_array_mut().unwrap()[1] = 2.into();
        assert!(cell_observations(&old_version).is_err());
        for (section, count) in [(1, 4), (4, 5)] {
            let mut old_row = envelope.clone();
            old_row.as_array_mut().unwrap()[2].as_array_mut().unwrap()[section] =
                Value::Array(vec![Value::Array(vec![Value::Null; count])]);
            assert!(cell_observations(&old_row).is_err());
        }
    }

    use super::{CheckedPrefixSequence, CheckedValueInputs};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    fn prepare_test_value_interface_files(
        generation: u64,
        demands_epoch: bool,
    ) -> (
        Arc<CheckedValueInputs>,
        tidepool_repr::SessionModule,
        std::path::PathBuf,
    ) {
        use super::*;
        let inputs = CheckedValueInputs::capture_raw(vec![]).unwrap();
        let owner = tidepool_repr::SessionModule::val(tidepool_repr::Generation(generation));
        let path = inputs.root().join(owner.relative_hi_path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = b"opaque checked package-only value interface";
        std::fs::write(&path, bytes).unwrap();
        let packages = array([
            text("TPPKGROOTS"),
            text("2"),
            array([text("main"), text(owner.module_name()), text(hash(bytes))]),
            array([]),
            array([]),
        ]);
        let mut encoded = vec![];
        ciborium::ser::into_writer(&packages, &mut encoded).unwrap();
        std::fs::write(path.with_extension("hi.packages"), encoded).unwrap();
        let mut encoded = vec![];
        let requirements = if demands_epoch {
            array([array([text("fixture"), text("Epoch")])])
        } else {
            array([])
        };
        ciborium::ser::into_writer(&requirements, &mut encoded).unwrap();
        std::fs::write(path.with_extension("hi.requirements"), encoded).unwrap();
        (inputs, owner, path)
    }

    fn capture_test_value_row_issuer(
        producer: [u8; 32],
        owner: tidepool_repr::SessionModule,
        path: &std::path::Path,
    ) -> (
        Arc<crate::recovery_artifacts::CertifiedValueInterface>,
        crate::declaration_context::CheckedValueRowIssuer,
    ) {
        let interface = CapturedValueInterfaceOutput::capture(path)
            .unwrap()
            .certify(producer, owner, None)
            .unwrap();
        let row = crate::declaration_context::CheckedValueRowIssuer::new(interface.clone());
        (interface, row)
    }

    fn retain_test_value_surface(
        original: &Arc<crate::declaration_context::ExactDeclarationContext>,
        demands_epoch: bool,
        generation: u64,
    ) -> (
        crate::declaration_context::RetainedValueSourceSurface,
        Arc<crate::declaration_context::CheckedValueTypeProduct>,
        Arc<crate::recovery_artifacts::CertifiedValueInterface>,
    ) {
        let (_inputs, owner, path) = prepare_test_value_interface_files(generation, demands_epoch);
        let produced = capture_test_value_row_issuer([2; 32], owner, &path);
        let context = Arc::new(
            (**original)
                .clone()
                .extend_program_value_interface(produced.0.clone())
                .unwrap(),
        );
        let row =
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .map(|(product, _)| product)
            .unwrap();
        let surface = crate::declaration_context::PreparedValueSourceSupport::new(context, &[])
            .unwrap()
            .retain_output(&produced.0, None)
            .unwrap();
        (surface, row, produced.0.clone())
    }

    #[test]
    fn value_rows_reuse_captured_bytes_after_diagnostic_paths_removed() {
        let (_inputs, owner, path) = prepare_test_value_interface_files(1, false);
        let produced = capture_test_value_row_issuer([2; 32], owner, &path);
        let context = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![])
                .unwrap()
                .extend_program_value_interface(produced.0.clone())
                .unwrap(),
        );
        for path in [
            &path,
            &path.with_extension("hi.packages"),
            &path.with_extension("hi.requirements"),
        ] {
            std::fs::remove_file(path).unwrap();
        }
        let row =
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .map(|(product, _)| product)
            .unwrap();
        let again =
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .map(|(product, _)| product)
            .unwrap();
        assert!(Arc::ptr_eq(&row, &again));
        assert_eq!(produced.1.promotion_count(), 1);
        assert!(row
            .checked_value_transport()
            .bytes()
            .starts_with(&produced.0.interface_bytes_owned()));
    }

    fn check_captured_value_epoch_reattachment(demands_epoch: bool) {
        use super::*;
        let producer = [2; 32];
        let epoch = |version| {
            let product = crate::certified_products::fixture_finalized_product(
                crate::certified_products::tests::original_groups_fixture_with_interface(
                    "Epoch",
                    vec![(7, vec![])],
                    version,
                    &BTreeMap::new(),
                    vec![version; 16],
                ),
                producer,
            );
            let body = product.product_bytes().to_vec();
            let interface = product.interface_bytes().to_vec();
            let authenticated =
                crate::certified_products::tests::recovered_witness_fixtures(&[product])
                    .remove(0)
                    .product;
            assert_eq!(authenticated.product_bytes(), body);
            assert_eq!(authenticated.interface_bytes(), interface);
            assert_eq!(
                crate::certified_products::original_available_groups(&authenticated)
                    .unwrap()
                    .count(),
                1
            );
            authenticated
        };
        let context = |version| {
            use crate::artifact_inventory::{
                ArtifactEntry, ArtifactInventory, CompilerInputProjection, CompilerSourceSupport,
                NativeArtifactDemand,
            };
            let entry = Arc::new(ArtifactEntry::original(producer, epoch(version)).unwrap());
            let inventory = ArtifactInventory::default();
            let artifacts = inventory
                .admit_shared_with_demand(
                    &inventory.empty_view(),
                    vec![entry.clone()],
                    NativeArtifactDemand::ScopeInterfaces,
                )
                .unwrap();
            let projection =
                CompilerInputProjection::from_issued_entries(&[entry.clone()]).unwrap();
            let mut validation = crate::recovery_artifacts::PackageInterfaceValidation::default();
            let selection =
                crate::certified_products::CertifiedSourceSelection::from_compiler_projection(
                    &projection,
                    &artifacts.metadata_snapshot(),
                    &validation.inventory,
                )
                .unwrap();
            let stage = crate::declaration_context::CapturedCompilerStage::issue(
                selection,
                &artifacts,
                vec![entry],
                &mut validation,
            )
            .unwrap();
            let output = stage.compiler_inputs();
            let support = CompilerSourceSupport::close_complete_output(output).unwrap();
            Arc::new(
                crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![])
                    .unwrap()
                    .extend_issued_compiler_support(&support)
                    .unwrap(),
            )
        };
        let original = context(1);
        let child = context(2);
        let captured = retain_test_value_surface(&original, demands_epoch, 1);
        let owner = tidepool_repr::SessionModule::val(tidepool_repr::Generation(1));
        let epoch_ids = original.artifact_view().artifact_ids();
        if !demands_epoch {
            assert!(epoch_ids.iter().all(|id| {
                !captured
                    .0
                    .compiler_support
                    .artifacts()
                    .artifact_ids()
                    .contains(id)
            }));
        }
        drop(original);
        let attached = child
            .as_ref()
            .clone()
            .extend_issued_compiler_support(&captured.0.compiler_support)
            .and_then(|context| context.extend(&[], &[], captured.0.lexical.clone()));
        if demands_epoch {
            assert!(
                matches!(attached, Err(CompileError::ArtifactInventory(error))
                if matches!(error.failure, crate::artifact_inventory::ArtifactInventoryFailure::OwnerConflict { .. }))
            );
        } else {
            let attached = attached.unwrap();
            assert!(attached
                .artifact_view()
                .descriptors()
                .iter()
                .any(|row| row.owner.module == owner.module_name()));
            assert!(captured
                .0
                .compiler_support
                .projection()
                .roles()
                .iter()
                .all(|role| !epoch_ids.contains(&role.interface())));
        }
    }

    #[test]
    fn checked_value_capture_preserves_selected_child_over_relevant_historical_offer() {
        checked_value_custody_histories(|_, _, _| Ok(()));
    }

    #[test]
    #[ignore = "requires the declared rooted compiler service; toolchain_checked_value_authority_tests owns it"]
    fn checked_baseline_borrows_issued_rows_and_releases_actual_backing() {
        let (value, _) = crate::artifacts::test_support::prepare_checked_value_fixture(1);
        let (sibling, _) = crate::artifacts::test_support::prepare_checked_value_fixture(2);
        let sibling_path = sibling.interface.path.clone();
        let path = value.interface.path.clone();

        let row = Arc::downgrade(&value.row);
        assert_eq!(
            value.row.checked_value_transport().len(),
            value.bytes_owned().len() as u64
        );
        let inputs = CheckedValueInputs::capture_checked(
            vec![(value.owner(), value.bytes_owned().clone())],
            &[value.clone()],
        )
        .unwrap();
        assert_eq!(inputs.baseline[0].input().path, path);
        assert!(Arc::ptr_eq(
            &inputs.certified_artifacts()[0].row,
            &value.row
        ));
        assert!(!inputs
            .root()
            .join(value.owner().relative_hi_path())
            .exists());
        assert_eq!(inputs.work().initial_files_written, 0);
        assert_eq!(inputs.work().initial_bytes_written_and_hashed, 0);
        let authority = inputs.import_authority();
        let expected = value.bytes_owned().clone();
        assert!(value.row.checked_value_path_is_alias());
        assert!(!path.try_exists().unwrap());
        let clean = tempfile::tempdir().unwrap();
        inputs.retain_diagnostics(clean.path()).unwrap();
        let manifest: serde_json::Value = serde_json::from_slice(
            &std::fs::read(clean.path().join("checked-value-inputs/inputs.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest[0]["observed_source"], "immutable-payload");
        assert_eq!(
            manifest[0]["observed_sha256"],
            manifest[0]["expected_sha256"]
        );
        assert!(manifest[0]["observation_error"].is_null());
        std::fs::write(&path, b"changed diagnostic alias").unwrap();
        authority.validate().unwrap();
        assert!(value
            .row
            .checked_value_transport()
            .bytes()
            .starts_with(&expected));
        let diagnostics = tempfile::tempdir().unwrap();
        inputs.retain_diagnostics(diagnostics.path()).unwrap();
        let manifest: serde_json::Value = serde_json::from_slice(
            &std::fs::read(diagnostics.path().join("checked-value-inputs/inputs.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest[0]["observed_source"], "alias_file");
        assert!(manifest[0]["selected_transport"].is_object());
        assert_ne!(
            manifest[0]["expected_sha256"],
            manifest[0]["observed_sha256"]
        );
        drop(sibling);
        assert!(
            !sibling_path.parent().unwrap().try_exists().unwrap(),
            "an unrelated value has an independent alias namespace"
        );
        drop(value);
        assert!(row.upgrade().is_some());
        assert!(path.exists());
        assert!(!inputs.certified_artifacts()[0]
            .row
            .checked_value_transport()
            .bytes()
            .is_empty());
        authority.validate().unwrap();
        drop(inputs);
        assert!(path.exists(), "the import borrower retains its exact row");
        drop(authority);
        assert!(row.upgrade().is_none());
        assert!(!path.exists());
    }

    #[test]
    fn original_value_materialization_is_dedicated_and_reused_after_sibling_drop() {
        use super::*;
        let producer_bytes = b"checked value broad sibling";
        let producer = Sha256::digest(producer_bytes).into();
        let original = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![]).unwrap(),
        );
        let (_inputs, owner, path) = prepare_test_value_interface_files(1, false);
        let produced = capture_test_value_row_issuer(producer, owner, &path);
        let (sibling_inputs, sibling_owner, sibling_path) =
            prepare_test_value_interface_files(2, false);
        let sibling_bytes = vec![b'S'; 1024 * 1024];
        std::fs::write(&sibling_path, &sibling_bytes).unwrap();
        let packages = array([
            text("TPPKGROOTS"),
            text("2"),
            array([
                text("main"),
                text(sibling_owner.module_name()),
                text(hash(&sibling_bytes)),
            ]),
            array([]),
            array([]),
        ]);
        let mut encoded = Vec::new();
        ciborium::ser::into_writer(&packages, &mut encoded).unwrap();
        std::fs::write(sibling_path.with_extension("hi.packages"), encoded).unwrap();
        let sibling = capture_test_value_row_issuer(producer, sibling_owner, &sibling_path);
        let context = Arc::new(
            (*original)
                .clone()
                .extend_program_value_interface(produced.0.clone())
                .unwrap()
                .extend_program_value_interface(sibling.0.clone())
                .unwrap(),
        );
        let scratch = tempfile::tempdir().unwrap();
        let broad = context
            .prepare_compilation(&scratch.path().join("broad"), producer_bytes)
            .unwrap();
        let broad_value = broad
            .artifacts
            .iter()
            .find(|row| row.interface.module == owner.module_name())
            .unwrap()
            .interface
            .path
            .clone();
        let broad_sibling = broad
            .artifacts
            .iter()
            .find(|row| row.interface.module == sibling_owner.module_name())
            .unwrap()
            .interface
            .path
            .clone();
        let broad_rows = broad.test_selected_row_owners();
        assert_eq!(
            broad_rows.len(),
            2,
            "two value rows have independent physical issuers"
        );
        let full_context = context;
        let selected = full_context
            .compiler_source_support()
            .select_value_interface(produced.0.as_ref())
            .unwrap();
        let context = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![])
                .unwrap()
                .extend_issued_compiler_support(&selected)
                .unwrap(),
        );
        drop(selected);
        let before = context
            .prepare_compilation(&scratch.path().join("narrow-before"), producer_bytes)
            .unwrap();
        assert_eq!(
            before.test_selected_row_owners().len(),
            1,
            "V-only source owns only its exact row"
        );
        let support =
            crate::declaration_context::PreparedValueSourceSupport::new(context.clone(), &[])
                .unwrap();

        let value =
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .map(|(product, _)| product)
            .unwrap();
        assert_eq!(
            value.checked_value_interface().path,
            broad_value,
            "promotion borrows the original dedicated row"
        );
        assert_eq!(produced.1.promotion_count(), 0);
        let leaf_path = value.checked_value_interface().path.clone();
        let overlaid = context
            .prepare_compilation(&scratch.path().join("same-view"), producer_bytes)
            .unwrap();
        assert_eq!(
            overlaid
                .artifacts
                .iter()
                .find(|row| row.interface.module == owner.module_name())
                .unwrap()
                .interface
                .path,
            leaf_path,
            "existing complete cache must overlay its own new leaf"
        );
        assert_eq!(
            broad
                .artifacts
                .iter()
                .find(|row| row.interface.module == owner.module_name())
                .unwrap()
                .interface
                .path,
            broad_value,
            "already issued requests keep their original complete owner"
        );
        let retained = support.retain_output(&produced.0, None).unwrap();
        drop(broad);
        drop(full_context);
        drop(support);
        drop(produced);
        drop(sibling);
        drop(sibling_inputs);
        drop(_inputs);
        drop(original);
        assert!(leaf_path.exists());
        assert!(broad_value.exists());
        assert!(!broad_sibling.exists());
        let survivor_row = value.test_leaf_row_owner();
        assert!(
            broad_rows
                .iter()
                .all(|row| row.upgrade().is_none() || std::sync::Weak::ptr_eq(row, &survivor_row)),
            "only the original dedicated V issuer survives sibling drop"
        );
        let next = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![])
                .unwrap()
                .extend_issued_compiler_support(&retained.compiler_support)
                .unwrap(),
        );
        let request = next
            .prepare_compilation(&scratch.path().join("next"), producer_bytes)
            .unwrap();
        assert_eq!(
            request
                .artifacts
                .iter()
                .find(|row| row.interface.module == owner.module_name())
                .unwrap()
                .interface
                .path,
            leaf_path
        );
        drop(request);
        drop(next);
        drop(before);
        drop(overlaid);
        drop(context);
        drop(value);
        drop(retained);
        assert!(!leaf_path.exists());
    }

    #[test]
    fn direct_complete_promotion_reuses_owner_without_fact_detach() {
        use super::*;
        use crate::declaration_context::RetainedArtifactMaterialization;
        let producer_bytes = b"direct generic value row";
        let producer = Sha256::digest(producer_bytes).into();
        let original = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![]).unwrap(),
        );
        let (_inputs, owner, path) = prepare_test_value_interface_files(1, false);
        let produced = capture_test_value_row_issuer(producer, owner, &path);
        let context = Arc::new(
            (*original)
                .clone()
                .extend_program_value_interface(produced.0.clone())
                .unwrap(),
        );
        let scratch = tempfile::tempdir().unwrap();
        let before_request = context
            .prepare_compilation(&scratch.path().join("before"), producer_bytes)
            .unwrap();
        let metadata = context.compiler_metadata_snapshot().unwrap();
        let before = context
            .artifact_view()
            .retained_materialization(&metadata)
            .unwrap()
            .unwrap();
        let detaches = RetainedArtifactMaterialization::test_fact_detach_count();
        let value =
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .map(|(product, _)| product)
            .unwrap();
        assert_eq!(
            value.checked_value_interface().path,
            before_request.artifacts[0].interface.path
        );
        assert_eq!(produced.1.promotion_count(), 0);
        for index in 0..4 {
            let retained = context
                .artifact_view()
                .retained_materialization(&metadata)
                .unwrap()
                .unwrap();
            assert!(Arc::ptr_eq(&before, &retained));
            let request = context
                .prepare_compilation(
                    &scratch.path().join(format!("after-{index}")),
                    producer_bytes,
                )
                .unwrap();
            assert_eq!(
                request.artifacts[0].interface.path,
                value.checked_value_interface().path
            );
            let after = context
                .artifact_view()
                .retained_materialization(&metadata)
                .unwrap()
                .unwrap();
            assert!(Arc::ptr_eq(&before, &after));
            assert_eq!(
                RetainedArtifactMaterialization::test_fact_detach_count(),
                detaches
            );
        }
    }

    #[test]
    fn same_view_cold_materialization_borrows_its_own_produced_leaf() {
        use super::*;
        let producer_bytes = b"same view cold value";
        let producer = Sha256::digest(producer_bytes).into();
        let original = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![]).unwrap(),
        );
        let (_inputs, owner, path) = prepare_test_value_interface_files(1, false);
        let produced = capture_test_value_row_issuer(producer, owner, &path);
        let context = Arc::new(
            (*original)
                .clone()
                .extend_program_value_interface(produced.0.clone())
                .unwrap(),
        );
        let value =
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .map(|(product, _)| product)
            .unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let first = context
            .prepare_compilation(&scratch.path().join("first"), producer_bytes)
            .unwrap();
        let second = context
            .prepare_compilation(&scratch.path().join("second"), producer_bytes)
            .unwrap();
        for request in [&first, &second] {
            assert_eq!(
                request
                    .artifacts
                    .iter()
                    .find(|row| row.interface.module == owner.module_name())
                    .unwrap()
                    .interface
                    .path,
                value.checked_value_interface().path
            );
        }
        assert_eq!(produced.1.promotion_count(), 1);
    }

    #[test]
    fn same_view_many_promotions_keep_one_current_physical_frontier() {
        use super::*;
        let producer_bytes = b"many same-view promoted values";
        let producer = Sha256::digest(producer_bytes).into();
        let original = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![]).unwrap(),
        );
        let mut staged = Vec::new();
        let mut selected = (*original).clone();
        for generation in 1..=16 {
            let (_inputs, owner, path) = prepare_test_value_interface_files(generation, false);
            let produced = capture_test_value_row_issuer(producer, owner, &path);
            selected = selected
                .extend_program_value_interface(produced.0.clone())
                .unwrap();
            staged.push((_inputs, owner, produced));
        }
        let context = Arc::new(selected);
        let scratch = tempfile::tempdir().unwrap();
        let escaped = staged
            .iter()
            .map(|(_inputs, _owner, produced)| {
                let context = Arc::new(
                    (*original)
                        .clone()
                        .extend_program_value_interface(produced.0.clone())
                        .unwrap(),
                );
                crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                    context.compiler_source_support(),
                    crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
                )
                .map(|(product, _)| product)
                .unwrap()
            })
            .collect::<Vec<_>>();
        let base = context
            .prepare_compilation(&scratch.path().join("base"), producer_bytes)
            .unwrap();
        let old_path = base.artifacts[0].interface.path.clone();
        let old_rows = base.test_selected_row_owners();
        let mut current = None;
        let mut values = Vec::new();
        for (index, (_inputs, owner, produced)) in staged.iter().enumerate() {
            let value =
                crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                    context.compiler_source_support(),
                    crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
                )
                .map(|(product, _)| product)
                .unwrap();
            let request = context
                .prepare_compilation(
                    &scratch.path().join(format!("step-{index}")),
                    producer_bytes,
                )
                .unwrap();
            let physical = context
                .artifact_view()
                .retained_materialization(&context.compiler_metadata_snapshot().unwrap())
                .unwrap()
                .unwrap();
            assert_eq!(
                physical.test_ownership_shape(),
                (1, 16),
                "current overlay owns linear facts with no predecessor graph"
            );
            assert_eq!(
                request
                    .artifacts
                    .iter()
                    .find(|row| row.interface.module == owner.module_name())
                    .unwrap()
                    .interface
                    .path,
                value.checked_value_interface().path
            );
            assert_eq!(base.artifacts[0].interface.path, old_path);
            assert!(
                old_path.exists(),
                "original in-flight request retains its original bytes"
            );
            current = Some(request);
            values.push(value);
        }
        drop(base);
        assert!(!old_path.exists());
        assert!(old_rows.iter().all(|row| row.upgrade().is_none()));
        assert!(current.as_ref().unwrap().artifacts.iter().all(|row| !row
            .interface
            .path
            .try_exists()
            .unwrap()
            && row.interface.path.parent().unwrap().is_dir()));
        assert_eq!(values.len(), 16);
        assert_eq!(escaped.len(), 16);
    }

    #[test]
    fn concurrent_produced_value_capture_shares_one_promoted_row() {
        use super::*;
        let original = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![]).unwrap(),
        );
        let (_inputs, owner, path) = prepare_test_value_interface_files(1, false);
        let produced = capture_test_value_row_issuer([2; 32], owner, &path);
        let context = Arc::new(
            (*original)
                .clone()
                .extend_program_value_interface(produced.0.clone())
                .unwrap(),
        );
        let barrier = std::sync::Barrier::new(2);
        let capture = || {
            barrier.wait();
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .unwrap()
            .0
        };
        let values = std::thread::scope(|scope| {
            let first = scope.spawn(&capture);
            let second = scope.spawn(&capture);
            [first.join().unwrap(), second.join().unwrap()]
        });
        assert!(Arc::ptr_eq(&values[0], &values[1]));
        assert_eq!(produced.1.promotion_count(), 1);
    }

    #[test]
    fn produced_value_promotion_refuses_a_context_selecting_another_output() {
        use super::*;
        let original = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![]).unwrap(),
        );
        let (_inputs, owner, path) = prepare_test_value_interface_files(1, false);
        let produced = capture_test_value_row_issuer([2; 32], owner, &path);
        let (_other_inputs, other_owner, other_path) = prepare_test_value_interface_files(2, false);
        let other = capture_test_value_row_issuer([2; 32], other_owner, &other_path);
        let context = Arc::new(
            (*original)
                .clone()
                .extend_program_value_interface(other.0.clone())
                .unwrap(),
        );
        assert!(
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .map(|(product, _)| product)
            .is_err()
        );
        assert_eq!(produced.1.promotion_count(), 0);
        let context = Arc::new(
            (*original)
                .clone()
                .extend_program_value_interface(produced.0.clone())
                .unwrap(),
        );
        let value =
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .map(|(product, _)| product)
            .unwrap();
        assert_eq!(value.checked_value_interface().module, owner.module_name());
        assert_eq!(produced.1.promotion_count(), 1);
    }

    #[test]
    fn cancelled_produced_value_capture_leaves_promotion_empty_and_retries() {
        use super::*;
        use tidepool_extract_cmd::{
            with_compiler_transaction_cancellable, CompilerTransactionCancellation,
        };
        let original = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![]).unwrap(),
        );
        let (_inputs, owner, path) = prepare_test_value_interface_files(1, false);
        let produced = capture_test_value_row_issuer([2; 32], owner, &path);
        let context = Arc::new(
            (*original)
                .clone()
                .extend_program_value_interface(produced.0.clone())
                .unwrap(),
        );
        let cancellation = CompilerTransactionCancellation::new();
        cancellation.cancel();
        let refused = with_compiler_transaction_cancellable(
            cancellation,
            |_| {},
            || {
                crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                    context.compiler_source_support(),
                    crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
                )
                .map(|(product, _)| product)
            },
        );
        assert!(refused.action.is_err());
        assert_eq!(produced.1.promotion_count(), 0);
        let context = Arc::new(
            (*original)
                .clone()
                .extend_program_value_interface(produced.0.clone())
                .unwrap(),
        );
        let value =
            crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                context.compiler_source_support(),
                crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
            )
            .map(|(product, _)| product)
            .unwrap();
        assert_eq!(produced.1.promotion_count(), 1);
        assert!(value.checked_value_path_is_alias());
        assert!(!value.checked_value_interface().path.try_exists().unwrap());
        assert!(!value.checked_value_transport().bytes().is_empty());
    }

    #[test]
    #[ignore = "requires the declared rooted compiler service; toolchain_checked_value_authority_tests owns it"]
    fn checked_baseline_keeps_distinct_equal_byte_issuers_and_refuses_mismatch() {
        let (first, _) = crate::artifacts::test_support::prepare_checked_value_fixture(1);
        let (second, _) = crate::artifacts::test_support::prepare_checked_value_fixture(1);
        assert_eq!(first.bytes_owned(), second.bytes_owned());
        assert!(
            !first.same_issued_value_authority(&second),
            "independent physical issuers cannot substitute for a retained value"
        );
        assert!(CheckedValueInputs::capture_checked(
            vec![(first.owner(), first.bytes_owned().clone())],
            &[first.clone(), second]
        )
        .is_err());
        assert!(CheckedValueInputs::capture_checked(
            vec![(first.owner(), Arc::from(&b"wrong"[..]))],
            &[first]
        )
        .is_err());
    }

    #[test]
    fn checked_value_support_materializes_with_one_survivor_after_issuer_drop() {
        let mut histories = capture_value_custody_histories();
        // The final matrix case retains the changed child issuer.
        // Sibling captures must not supply the survivor's physical byte custody.
        let (captured, expected_native, expected_child) = histories.pop().unwrap();
        drop(histories);
        let receiving = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![])
                .unwrap()
                .extend_issued_compiler_support(&captured.0.compiler_support)
                .unwrap()
                .extend(&[], &[], captured.0.lexical.clone())
                .unwrap(),
        );
        assert!(receiving
            .artifact_view()
            .capture_graph_selection()
            .namespace
            .contains(&expected_child));
        let scratch = tempfile::tempdir().unwrap();
        let request = receiving
            .prepare_compilation(&scratch.path().join("next"), VALUE_CUSTODY_PRODUCER)
            .unwrap();
        let epoch = request
            .artifacts
            .iter()
            .find(|artifact| {
                artifact.interface.unit == "fixture" && artifact.interface.module == "Epoch"
            })
            .expect("next compiler request owns its required original");
        let body = epoch
            .product
            .as_ref()
            .expect("required original has native bytes");
        assert_eq!(std::fs::read(&body.path).unwrap(), expected_native);
        let owned_path = body.path.clone();
        drop(request);
        drop(receiving);
        drop(captured);
        assert!(
            !owned_path.try_exists().unwrap(),
            "the last selected value/request owner releases its private materialization"
        );
    }

    #[test]
    fn program_value_admission_preserves_unselected_native_offer_custody() {
        use super::*;
        use crate::artifact_inventory::ArtifactBindingNode;
        use crate::declaration_context::ExactDeclarationContext;
        use crate::declaration_join::ExactModuleIdentity;

        checked_value_custody_histories(|captured, _, _| {
            let certificate = captured.2.clone();
            let value_id = certificate.artifact_id();
            let value_owner = ExactModuleIdentity {
                unit: certificate.interface().unit().into(),
                module: certificate.interface().module().into(),
            };
            let source = &captured.0.compiler_support;
            let issued_offers = source.native_offer_observations().unwrap();
            assert!(!issued_offers.is_empty());
            assert!(source.native_offers().iter().any(|offer| offer.is_full()));
            // Dropping a compiler role preserves historical executable roots.
            // Start with exact type roots so the retained offers are unselected.
            let roots = source
                .projection()
                .roles()
                .into_iter()
                .map(|role| role.interface())
                .filter(|id| *id != value_id)
                .collect();
            let support = source
                .select_support_roots(roots)
                .map_err(|error| format!("interface root premise: {error}"))?
                .for_source_owners(&BTreeSet::new())
                .map_err(|error| format!("type-only source premise: {error}"))?
                .finalize_namespace()
                .map_err(|error| format!("selected type namespace premise: {error}"))?;
            assert_eq!(support.native_offer_observations().unwrap(), issued_offers);
            assert!(support
                .projection()
                .roles()
                .iter()
                .all(|role| role.original().is_none()));
            assert!(!support
                .projection()
                .snapshot_roles()
                .contains_key(&value_owner));
            let context = ExactDeclarationContext::new(&[], &[], vec![])
                .unwrap()
                .extend_issued_compiler_support(&support)
                .map_err(|error| format!("paired receiving context premise: {error}"))?;
            let before = context.artifact_view().capture_graph_selection();
            let before_edges = context.artifact_view().binding_dependencies();
            let before_roles = context.compiler_input_projection().snapshot_roles().clone();
            let before_offers = context
                .compiler_source_support()
                .native_offer_observations()
                .unwrap();
            assert_eq!(before_offers, issued_offers);
            assert!(context.lexical_graph().is_empty());
            assert!(context.artifact_view().selected_native_groups().is_empty());
            assert!(!context.artifact_view().artifact_ids().contains(&value_id));
            for offer in context.compiler_source_support().native_offers() {
                assert!(
                    !context
                        .compiler_input_projection()
                        .roles()
                        .iter()
                        .any(|role| role.original() == Some(offer.original())),
                    "retained offers do not require active original roles"
                );
                assert!(context
                    .artifact_view()
                    .artifact_ids()
                    .contains(&offer.original()));
            }

            let admitted = context
                .clone()
                .extend_program_value_interface(certificate)
                .map_err(|error| format!("actual program value admission: {error}"))?;
            let after = admitted.artifact_view().capture_graph_selection();
            let after_roles = admitted.compiler_input_projection().snapshot_roles();
            for (owner, role) in &before_roles {
                assert_eq!(after_roles.get(owner), Some(role));
            }
            assert_eq!(after_roles.len(), before_roles.len() + 1);
            assert_eq!(after_roles[&value_owner].interface(), value_id);
            assert!(after_roles.values().all(|role| role.original().is_none()));
            for binding in &before.namespace {
                assert!(
                    after.namespace.contains(binding),
                    "selected canonical bindings retain their issuers"
                );
            }
            assert_eq!(after.native_groups, before.native_groups);
            assert!(before
                .bindings
                .iter()
                .all(|binding| after.bindings.contains(binding)));
            assert!(before_edges.iter().all(|edge| admitted
                .artifact_view()
                .binding_dependencies()
                .contains(edge)));
            assert_eq!(
                admitted
                    .compiler_source_support()
                    .native_offer_observations()
                    .unwrap(),
                before_offers
            );
            assert!(admitted.artifact_view().selected_native_groups().is_empty());
            let old_roots = before.roots.iter().copied().collect::<BTreeSet<_>>();
            let new_roots = after.roots.iter().copied().collect::<BTreeSet<_>>();
            assert!(old_roots.is_subset(&new_roots));
            let value_binding = *after
                .namespace
                .iter()
                .find(|binding| binding.artifact == value_id)
                .unwrap();
            assert_eq!(
                new_roots
                    .difference(&old_roots)
                    .copied()
                    .collect::<BTreeSet<_>>(),
                BTreeSet::from([ArtifactBindingNode::Artifact(value_binding)])
            );
            assert_eq!(admitted.lexical_graph(), context.lexical_graph());
            let types = admitted
                .compiler_source_support()
                .selected_interfaces()
                .unwrap();
            let value = types.get(&value_owner).expect("admitted value TYPE row");
            assert_eq!(value.requirements, captured.2.requirements());
            assert_eq!(context.artifact_view().capture_graph_selection(), before);
            assert_eq!(source.native_offer_observations().unwrap(), issued_offers);
            Ok(())
        });
    }

    #[test]
    fn authored_lifetime_query_ignores_unrelated_historical_owner_conflicts() {
        checked_value_custody_histories(|_, context, _| {
            let before = context.artifact_view().capture_graph_selection();
            let roles = context.compiler_input_projection().snapshot_roles();
            let requirements = context
                .authored_native_binding_custody_requirements(&std::collections::BTreeSet::from([
                    crate::declaration_join::ExactModuleIdentity {
                        unit: "fixture".into(),
                        module: "Epoch".into(),
                    },
                ]))
                .map_err(|error| error.to_string())?;
            assert!(
                requirements.is_empty(),
                "source originals issue no authored lifetime edges"
            );
            assert_eq!(context.artifact_view().capture_graph_selection(), before);
            assert_eq!(context.compiler_input_projection().snapshot_roles(), roles);
            Ok(())
        });
    }

    #[test]
    fn authored_lifetime_query_follows_issued_unselected_value_edges() {
        checked_value_custody_histories(|captured, context, _| {
            check_authored_lifetime_graph(captured, context, false)
        });
    }

    #[test]
    fn authored_lifetime_query_traverses_issued_cycles_and_shared_groups() {
        checked_value_custody_histories(|captured, context, _| {
            check_authored_lifetime_graph(captured, context, true)
        });
    }

    fn check_authored_lifetime_graph(
        captured: &(
            crate::declaration_context::RetainedValueSourceSurface,
            Arc<crate::declaration_context::CheckedValueTypeProduct>,
            Arc<crate::recovery_artifacts::CertifiedValueInterface>,
        ),
        context: &crate::declaration_context::ExactDeclarationContext,
        cyclic: bool,
    ) -> Result<(), String> {
        let offer_operation = std::sync::Arc::new(
            tidepool_repr::execution_schema::InventoryOperation::new(Default::default()),
        );
        let mut offer_validation =
            crate::recovery_artifacts::PackageInterfaceValidation::with_inventory(offer_operation);
        use super::*;
        use crate::artifact_inventory::{
            ArtifactBindingNode, ArtifactDependency, ArtifactEntry, ArtifactInventory,
            CompilerInputProjection, NativeBindingRequirement, NativeOriginalRequirement,
        };
        use crate::certified_products::PendingImportOwner;
        use crate::declaration_join::ExactModuleIdentity;

        let producer = captured.2.interface().toolchain_identity_sha256();
        let value_id = captured.2.artifact_id();
        let identity = tidepool_repr::execution_schema::SymbolIdentity {
            unit: "main".into(),
            module: captured.2.interface().module().to_owned(),
            namespace: "value".into(),
            occurrence: "captured".into(),
            record_parent: None,
        };
        let retained = || PendingImportOwner::Retained {
            identity: identity.clone(),
            generation: 1,
        };
        let authored_module =
            tidepool_repr::SessionModule::lib(tidepool_repr::Generation(2)).module_name();
        let raw = |module: &str, groups| {
            crate::certified_products::tests::original_groups_fixture_in_unit_with_sites(
                "main",
                module,
                groups,
                81,
                &BTreeMap::new(),
                format!("{module} interface").into_bytes(),
                &BTreeMap::new(),
                &[],
            )
        };
        let source = |owner: tidepool_repr::execution_schema::CachedHomeOwner, ordinal| {
            PendingImportOwner::Source {
                binder: tidepool_repr::execution_schema::SymbolIdentity {
                    unit: owner.unit.clone(),
                    module: owner.module.clone(),
                    namespace: "value".into(),
                    occurrence: format!("entry_{ordinal}"),
                    record_parent: None,
                },
                owner,
                original_ordinal: ordinal,
            }
        };
        let (product, helper) = if cyclic {
            // The owner's existing cyclic-certification fixture uses this same
            // provisional-owner construction. Final certificates authenticate
            // both complete products together; no inventory edge is fabricated.
            let placeholder = raw("LifetimeHelper", vec![(7, vec![]), (29, vec![])]);
            let authored_groups = |helper: tidepool_repr::execution_schema::CachedHomeOwner| {
                vec![
                    (7, vec![]),
                    (11, vec![source(helper.clone(), 7)]),
                    (13, vec![source(helper, 7)]),
                ]
            };
            let first = raw(
                &authored_module,
                authored_groups(placeholder.owner().clone()),
            );
            let helper = raw(
                "LifetimeHelper",
                vec![
                    (7, vec![source(first.owner().clone(), 11), retained()]),
                    (29, vec![]),
                ],
            );
            let final_authored = raw(&authored_module, authored_groups(helper.owner().clone()));
            assert_eq!(
                first.owner(),
                final_authored.owner(),
                "the final owner records the same immutable authored product"
            );
            (
                final_authored,
                Some(crate::certified_products::fixture_finalized_product(
                    helper, producer,
                )),
            )
        } else {
            (
                raw(
                    &authored_module,
                    vec![(7, vec![]), (11, vec![retained()]), (13, vec![retained()])],
                ),
                None,
            )
        };
        let product =
            crate::certified_products::fixture_native_declaration_product(product, producer, 2);
        let mut products = vec![product];
        products.extend(helper);
        let recovered = crate::certified_products::tests::recovered_witness_fixtures(&products);
        let product = recovered
            .iter()
            .find(|row| row.product.owner().module == authored_module)
            .unwrap()
            .product
            .clone();
        let helper = recovered
            .iter()
            .find(|row| row.product.owner().module == "LifetimeHelper")
            .map(|row| Arc::new(ArtifactEntry::original(producer, row.product.clone()).unwrap()));
        let canonical = ArtifactEntry::canonical(product.module_interface().clone())
            .descriptor
            .id;
        let authored = Arc::new(ArtifactEntry::original(producer, product).unwrap());
        let authored_id = authored.descriptor.id;
        let accepted = BTreeSet::from([ExactModuleIdentity {
            unit: "main".into(),
            module: authored_module,
        }]);
        // A fresh issuance consumes the captured owner's selected interface rows.
        // Historical custody does not choose any of the new issuer's dependencies.
        let metadata = captured.0.compiler_support.artifacts().metadata_snapshot();
        let mut entries = captured
            .0
            .compiler_support
            .projection()
            .roles()
            .iter()
            .map(|role| metadata.artifacts[&role.interface()].clone())
            .collect::<Vec<_>>();
        assert!(entries.iter().any(|entry| entry.descriptor.id == value_id));
        entries.push(authored.clone());
        entries.extend(helper.iter().cloned());
        let inventory = ArtifactInventory::default();
        let full = inventory
            .admit_shared(&inventory.empty_view(), entries.clone())
            .unwrap();
        let proof =
            NativeOriginalRequirement::from_issued_group_custody(authored_id, canonical, &full)
                .unwrap()
                .expect("the owner issued all authored groups");
        let full_issuer = crate::declaration_context::issue_fixture_compiler_support(
            CompilerInputProjection::from_issued_entries(&entries).unwrap(),
            full.clone(),
            &mut offer_validation,
        )
        .unwrap();
        let full_offer = full_issuer
            .issue_native_offer(
                &authored.descriptor.owner,
                Some(proof),
                &mut offer_validation,
            )
            .unwrap();
        assert!(full_offer.is_full());
        let empty_offer = full_issuer
            .issue_native_offer(&authored.descriptor.owner, None, &mut offer_validation)
            .unwrap();
        let authored_role =
            CompilerInputProjection::from_issued_entries(&[authored.clone()]).unwrap();
        let partial_offer = full_offer
            .within_assembly(authored_role.role_view(), context.artifact_view())
            .unwrap()
            .expect("the same original role preserves its issued offer");
        assert!(!partial_offer.is_full());
        assert!(matches!(
            partial_offer.snapshot_facts().body,
            crate::exact_context::NativeOfferSnapshotBody::Partial(_)
        ));

        let sparse = inventory
            .admit_recovery_selection(
                &inventory.empty_view(),
                entries,
                &BTreeSet::from([crate::artifact_inventory::NativeGroupKey {
                    artifact: authored_id,
                    original_ordinal: 7,
                }]),
            )
            .unwrap();
        let sparse_proof = NativeOriginalRequirement::from_selected_view(authored_id, &sparse)
            .unwrap()
            .expect("the owner issued the actual sparse initial group");
        let sparse_issuer = crate::declaration_context::issue_fixture_compiler_support(
            full_issuer.projection().clone(),
            sparse.clone(),
            &mut offer_validation,
        )
        .unwrap();
        let sparse_offer = sparse_issuer
            .issue_native_offer(
                &authored.descriptor.owner,
                Some(sparse_proof),
                &mut offer_validation,
            )
            .unwrap();
        assert!(matches!(
            sparse_offer.snapshot_facts().body,
            crate::exact_context::NativeOfferSnapshotBody::Partial(_)
        ));
        assert!(!sparse_offer.is_full());

        let expected = vec![NativeBindingRequirement {
            artifact_id: value_id,
            identity: identity.clone(),
            generation: 1,
        }];
        let issued_edges = full.binding_dependencies();
        let binding_source = helper
            .as_ref()
            .map_or(authored_id, |entry| entry.descriptor.id);
        let ordinals: &[u32] = if cyclic { &[7] } else { &[11, 13] };
        for &ordinal in ordinals {
            let group = full
                .capture_graph_selection()
                .native_groups
                .into_iter()
                .find(|group| {
                    group.binding.artifact() == binding_source && group.original_ordinal == ordinal
                })
                .unwrap();
            let source = ArtifactBindingNode::Group(group);
            assert!(issued_edges.iter().any(|(from, to, edge)| *from == source
                && matches!(to, ArtifactBindingNode::Artifact(binding)
                        if binding.artifact == binding_source)
                && *edge == ArtifactDependency::Interface));
            assert!(issued_edges.iter().any(|(from, to, edge)| *from == source
                && matches!(to, ArtifactBindingNode::Artifact(binding)
                        if binding.artifact == value_id)
                && matches!(edge, ArtifactDependency::NativeBinding {
                            generation, namespace, occurrence, record_parent, ..
                        } if *generation == 1
                            && namespace == &identity.namespace
                            && occurrence == &identity.occurrence
                            && record_parent == &identity.record_parent)));
        }
        if cyclic {
            let groups = full.capture_graph_selection().native_groups;
            let group = |id, ordinal| {
                *groups
                    .iter()
                    .find(|group| {
                        group.binding.artifact() == id && group.original_ordinal == ordinal
                    })
                    .unwrap()
            };
            for (from, to) in [
                (group(authored_id, 11), group(binding_source, 7)),
                (group(authored_id, 13), group(binding_source, 7)),
                (group(binding_source, 7), group(authored_id, 11)),
            ] {
                assert!(issued_edges.contains(&(
                    ArtifactBindingNode::Group(from),
                    ArtifactBindingNode::Group(to),
                    ArtifactDependency::NativeGroup {
                        dependent_ordinal: from.original_ordinal,
                        required_ordinal: to.original_ordinal,
                    },
                )));
            }
        }
        let expected_groups = [(authored_id, 7), (authored_id, 11), (authored_id, 13)]
            .into_iter()
            .chain(cyclic.then_some((binding_source, 7)))
            .collect::<BTreeSet<_>>();
        for (offer, expected_groups, captures_value) in [
            (empty_offer, BTreeSet::new(), false),
            (sparse_offer, BTreeSet::from([(authored_id, 7)]), false),
            (partial_offer, expected_groups.clone(), true),
            (full_offer, expected_groups, true),
        ] {
            let issuance = offer.snapshot_facts().identity().unwrap();
            let offered_groups = offer
                .issued_group_carriers()
                .unwrap()
                .keys()
                .map(|group| (group.binding.artifact(), group.original_ordinal))
                .collect::<BTreeSet<_>>();
            assert_eq!(offered_groups, expected_groups);
            let offered_edges = offer.custody_snapshot().binding_dependencies().unwrap();
            let support = crate::declaration_context::recover_fixture_compiler_support(
                CompilerInputProjection::default(),
                context.artifact_view().clone(),
                [offer],
                &mut offer_validation,
            )
            .unwrap();
            let retained = context
                .clone()
                .extend_issued_compiler_support(&support)
                .unwrap();
            let before = retained.artifact_view().capture_graph_selection();
            assert_eq!(
                retained.compiler_input_projection(),
                context.compiler_input_projection()
            );
            assert_eq!(
                before.roots,
                context.artifact_view().capture_graph_selection().roots
            );
            assert!(
                retained
                    .compiler_source_support()
                    .native_offers()
                    .iter()
                    .any(|offer| offer.snapshot_facts().identity().unwrap() == issuance),
                "custody composition preserves the exact offered availability mode and proof"
            );
            let retained_offer = retained
                .compiler_source_support()
                .native_offers()
                .iter()
                .find(|offer| offer.snapshot_facts().identity().unwrap() == issuance)
                .unwrap();
            assert_eq!(
                retained_offer
                    .issued_group_carriers()
                    .unwrap()
                    .keys()
                    .filter(|group| group.binding.artifact() == authored_id
                        || group.binding.artifact() == binding_source)
                    .map(|group| (group.binding.artifact(), group.original_ordinal))
                    .collect::<BTreeSet<_>>(),
                expected_groups
            );
            if !expected_groups.is_empty() {
                for edge in offered_edges
                    .iter()
                    .filter(|(from, _, _)| matches!(from, ArtifactBindingNode::Group(_)))
                {
                    assert!(retained_offer
                        .custody_snapshot()
                        .binding_dependencies()
                        .unwrap()
                        .contains(edge));
                }
            } else {
                assert!(retained_offer.issued_group_carriers().unwrap().is_empty());
                assert!(
                    retained
                        .artifact_view()
                        .artifact_ids()
                        .contains(&authored_id),
                    "immutable authored bytes do not imply issued group custody"
                );
            }
            let requirements = retained
                .authored_native_binding_custody_requirements(&accepted)
                .map_err(|error| error.to_string())?;
            assert_eq!(
                requirements,
                if captures_value {
                    expected.clone()
                } else {
                    vec![]
                }
            );
            assert_eq!(retained.artifact_view().capture_graph_selection(), before);
            assert_eq!(
                retained.compiler_input_projection(),
                context.compiler_input_projection()
            );
        }
        Ok(())
    }

    const VALUE_CUSTODY_PRODUCER: &[u8] = b"checked-value custody history";

    fn checked_value_custody_histories(
        observe: impl Fn(
            &(
                crate::declaration_context::RetainedValueSourceSurface,
                Arc<crate::declaration_context::CheckedValueTypeProduct>,
                Arc<crate::recovery_artifacts::CertifiedValueInterface>,
            ),
            &crate::declaration_context::ExactDeclarationContext,
            &[u8],
        ) -> Result<(), String>,
    ) {
        // Histories retain the selected source surface and physical row without
        // issuing checked execution or a checked-value artifact.
        for (captured, expected_native, expected_child) in capture_value_custody_histories() {
            let next = crate::declaration_context::ExactDeclarationContext::new(&[], &[], vec![])
                .unwrap()
                .extend_issued_compiler_support(&captured.0.compiler_support)
                .unwrap()
                .extend(&[], &[], captured.0.lexical.clone())
                .unwrap();
            assert!(
                next.artifact_view()
                    .capture_graph_selection()
                    .namespace
                    .contains(&expected_child),
                "the next consumer preserves its pre-capture selected child issuer"
            );
            observe(&captured, &next, &expected_native).unwrap();
        }
    }

    fn capture_value_custody_histories() -> Vec<(
        (
            crate::declaration_context::RetainedValueSourceSurface,
            Arc<crate::declaration_context::CheckedValueTypeProduct>,
            Arc<crate::recovery_artifacts::CertifiedValueInterface>,
        ),
        Vec<u8>,
        crate::artifact_inventory::ArtifactBinding,
    )> {
        capture_value_custody_histories_with_materialized_source(false)
    }

    #[test]
    fn checked_value_type_product_preserves_preexisting_dependency_rows_through_next_request() {
        assert_eq!(
            capture_value_custody_histories_with_materialized_source(true).len(),
            4
        );
    }

    fn capture_value_custody_histories_with_materialized_source(
        materialize_source: bool,
    ) -> Vec<(
        (
            crate::declaration_context::RetainedValueSourceSurface,
            Arc<crate::declaration_context::CheckedValueTypeProduct>,
            Arc<crate::recovery_artifacts::CertifiedValueInterface>,
        ),
        Vec<u8>,
        crate::artifact_inventory::ArtifactBinding,
    )> {
        let offer_operation = std::sync::Arc::new(
            tidepool_repr::execution_schema::InventoryOperation::new(Default::default()),
        );
        let mut offer_validation =
            crate::recovery_artifacts::PackageInterfaceValidation::with_inventory(offer_operation);
        use super::*;
        use crate::artifact_inventory::{
            ArtifactBindingNode, ArtifactDependency, ArtifactEntry, ArtifactInventory,
            ArtifactInventoryFailure, CompilerInputProjection, NativeOriginalRequirement,
        };
        use crate::declaration_context::{ExactDeclarationContext, PreparedValueSourceSupport};
        use crate::declaration_join::{ExactLexicalNode, ExactModuleIdentity};
        let mut failures = Vec::new();
        let mut histories = Vec::new();
        let producer = Sha256::digest(VALUE_CUSTODY_PRODUCER).into();
        let child_interface = crate::certified_products::fixture_module_interface(
            producer,
            "fixture",
            "Child",
            BTreeMap::new(),
        );
        let native = crate::certified_products::fixture_finalized_product_with_requirements(
            crate::certified_products::tests::original_groups_fixture(
                "Epoch",
                vec![(7, vec![])],
                1,
                &BTreeMap::new(),
            ),
            producer,
            Some(BTreeMap::from([(
                ("fixture".into(), "Child".into()),
                child_interface.interface_sha256(),
            )])),
        );
        let native = crate::certified_products::tests::recovered_witness_fixtures(&[native])
            .remove(0)
            .product;
        let expected_native = native.product_bytes().to_vec();
        let native = Arc::new(ArtifactEntry::original(producer, native).unwrap());
        let epoch = native.descriptor.owner.clone();
        let child_owner = ExactModuleIdentity {
            unit: "fixture".into(),
            module: "Child".into(),
        };
        let lexical = vec![ExactLexicalNode {
            owner: epoch.clone(),
            imports: vec![],
        }];
        let template_only = Arc::new(ArtifactEntry::canonical(
            crate::certified_products::fixture_module_interface(
                producer,
                "fixture",
                "TemplateOnly",
                BTreeMap::new(),
            ),
        ));
        let template_owner = template_only.descriptor.owner.clone();
        let mut original_lexical = lexical.clone();
        original_lexical.push(ExactLexicalNode {
            owner: template_owner.clone(),
            imports: vec![],
        });
        for changed_child in [false, true] {
            let children = [
                Arc::new(ArtifactEntry::canonical(child_interface.clone())),
                Arc::new(ArtifactEntry::canonical(if changed_child {
                    crate::certified_products::fixture_module_core(
                        &child_interface,
                        b"next child Core".to_vec(),
                    )
                } else {
                    child_interface.clone()
                })),
            ];
            assert_eq!(
                children[0].descriptor.interface_sha256,
                children[1].descriptor.interface_sha256
            );
            assert_eq!(
                children[0].descriptor.id != children[1].descriptor.id,
                changed_child
            );
            let views = children
                .iter()
                .enumerate()
                .map(|(index, child)| {
                    let sibling = Arc::new(ArtifactEntry::canonical(
                        crate::certified_products::fixture_module_interface(
                            producer,
                            "fixture",
                            ["Left", "Right"][index],
                            BTreeMap::new(),
                        ),
                    ));
                    let inventory = ArtifactInventory::default();
                    inventory
                        .admit_shared(
                            &inventory.empty_view(),
                            vec![
                                native.clone(),
                                child.clone(),
                                sibling,
                                template_only.clone(),
                            ],
                        )
                        .unwrap()
                })
                .collect::<Vec<_>>();
            let native_binding = |index: usize| {
                views[index]
                    .capture_graph_selection()
                    .namespace
                    .into_iter()
                    .find(|binding| binding.artifact == native.descriptor.id)
                    .unwrap()
            };
            assert_ne!(
                native_binding(0),
                native_binding(1),
                "equal payload is not equal issuer"
            );
            let expected_edges = views
                .iter()
                .flat_map(|view| view.binding_dependencies())
                .filter(|(source, target, _)| {
                    matches!(
                        (source, target),
                        (
                            ArtifactBindingNode::Artifact(_),
                            ArtifactBindingNode::Artifact(_)
                        )
                    )
                })
                .collect::<BTreeSet<_>>();
            let canonical = match &native.payload {
                crate::artifact_inventory::ArtifactPayload::Original(product) => {
                    ArtifactEntry::canonical(product.module_interface().clone())
                        .descriptor
                        .id
                }
                _ => unreachable!(),
            };
            // The fixture plan chooses these two exact child edges before any join.
            for (index, view) in views.iter().enumerate() {
                let graph = view.capture_graph_selection();
                let binding = |id| {
                    graph
                        .namespace
                        .iter()
                        .find(|binding| binding.artifact == id)
                        .copied()
                        .unwrap()
                };
                assert!(view.binding_dependencies().contains(&(
                    ArtifactBindingNode::Artifact(binding(canonical)),
                    ArtifactBindingNode::Artifact(binding(children[index].descriptor.id)),
                    ArtifactDependency::Interface,
                )));
            }
            for selected in 0..2 {
                let projection = CompilerInputProjection::from_issued_entries(&[
                    native.clone(),
                    children[selected].clone(),
                    template_only.clone(),
                ])
                .unwrap();
                let selected_child = views[selected]
                    .capture_graph_selection()
                    .namespace
                    .into_iter()
                    .find(|binding| binding.artifact == children[selected].descriptor.id)
                    .unwrap();
                // Historical byte custody grants no competing Group choice.
                let historical = crate::declaration_context::issue_fixture_compiler_support(
                    CompilerInputProjection::from_issued_entries(&[
                        native.clone(),
                        children[1 - selected].clone(),
                        template_only.clone(),
                    ])
                    .unwrap(),
                    views[1 - selected].clone(),
                    &mut offer_validation,
                )
                .unwrap();
                let old = historical
                    .issue_native_offer(&native.descriptor.owner, None, &mut offer_validation)
                    .unwrap();
                let current_issuer = crate::declaration_context::issue_fixture_compiler_support(
                    projection.clone(),
                    views[selected].clone(),
                    &mut offer_validation,
                )
                .unwrap();
                let [current] = current_issuer.native_offers() else {
                    panic!("one actual selected Original issuer")
                };
                let current = current.clone();
                assert!(!current.same_issuance(&old));
                assert!(
                    old.issued_group_carriers().unwrap().is_empty(),
                    "historical custody has explicitly empty executable availability"
                );
                assert!(
                    !current.issued_group_carriers().unwrap().is_empty(),
                    "materializing the selected Original requires its actual issued native proof"
                );
                let support = current_issuer
                    .retain_offers([current.clone(), old.clone(), old.clone()])
                    .unwrap();
                assert!(
                    support.same_selected_acquisitions(&current_issuer),
                    "historical custody preserves the actual checked compiler input choices"
                );
                assert!(
                    support
                        .native_availability()
                        .same_acquisition(current_issuer.native_availability()),
                    "historical custody preserves the actual normalized permission owner"
                );
                for offer in [&current, &old] {
                    assert!(
                        support
                            .native_offers()
                            .iter()
                            .any(|retained| retained.same_issuance(offer)),
                        "recovery retains each exact current and historical offer owner"
                    );
                }
                let original = ExactDeclarationContext::new(&[], &[], vec![])
                    .unwrap()
                    .extend_issued_compiler_support(&support)
                    .unwrap()
                    .extend(&[], &[], original_lexical.clone())
                    .unwrap();
                let original = Arc::new(original);
                let source_scratch = tempfile::tempdir().unwrap();
                let inherited_path = materialize_source.then(|| {
                    let request = original
                        .prepare_compilation(
                            &source_scratch.path().join("source"),
                            VALUE_CUSTODY_PRODUCER,
                        )
                        .unwrap();
                    request
                        .artifacts
                        .iter()
                        .find(|artifact| artifact.interface.module == "Epoch")
                        .unwrap()
                        .interface
                        .path
                        .clone()
                });
                let narrowed = original
                    .compiler_source_support()
                    .source_support(&BTreeSet::from([epoch.clone()]))
                    .unwrap();
                assert!(children.iter().all(|child| narrowed
                    .artifacts()
                    .artifact_ids()
                    .contains(&child.descriptor.id)));
                assert!(expected_edges
                    .iter()
                    .all(|edge| narrowed.artifacts().binding_dependencies().contains(edge)));
                assert_eq!(
                    narrowed.projection().snapshot_roles()[&child_owner].interface(),
                    children[selected].descriptor.id
                );
                assert_eq!(
                    narrowed
                        .artifacts()
                        .capture_graph_selection()
                        .bindings
                        .iter()
                        .filter(|binding| binding.artifact == native.descriptor.id)
                        .count(),
                    2
                );
                if changed_child {
                    let competing = CompilerInputProjection::from_issued_entries(&[children
                        [1 - selected]
                        .clone()])
                    .unwrap();
                    let competing = crate::declaration_context::recover_fixture_compiler_support(
                        competing,
                        views[1 - selected].clone(),
                        [],
                        &mut offer_validation,
                    )
                    .unwrap();
                    assert!(
                        matches!((*original).clone().extend_issued_compiler_support(&competing), Err(CompileError::ArtifactInventory(error))
                    if matches!(error.failure, ArtifactInventoryFailure::OwnerConflict { .. })),
                        "genuinely differing selected roles must still refuse"
                    );
                }

                let (_inputs, owner, path) = prepare_test_value_interface_files(1, true);
                let produced = capture_test_value_row_issuer(producer, owner, &path);
                let interface = produced.0.clone();
                let prepared_context = Arc::new(
                    (*original)
                        .clone()
                        .extend_program_value_interface(interface.clone())
                        .unwrap(),
                );
                let prepared_support =
                    PreparedValueSourceSupport::new(prepared_context.clone(), &lexical).unwrap();
                let result = crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                    prepared_context.compiler_source_support(),
                    crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
                ).map(|(product, _)| product).and_then(|row| prepared_support.retain_output(&interface, None).map(|surface| (surface, row, interface.clone())));
                let captured = match result {
                    Ok(captured) => captured,
                    Err(error) => {
                        failures.push(format!(
                            "changed_child={changed_child} selected={selected}: {error}"
                        ));
                        continue;
                    }
                };
                assert_eq!(
                    captured.0.compiler_support.projection().snapshot_roles()[&child_owner]
                        .interface(),
                    children[selected].descriptor.id
                );
                assert!(captured
                    .0
                    .compiler_support
                    .projection()
                    .roles()
                    .iter()
                    .any(|role| role.interface() == interface.artifact_id()));
                assert!(
                    !captured
                        .0
                        .compiler_support
                        .projection()
                        .snapshot_roles()
                        .contains_key(&template_owner),
                    "unselected template-only custody cannot supply value compiler roles"
                );
                assert!(
                    captured
                        .0
                        .compiler_support
                        .projection()
                        .snapshot_roles()
                        .keys()
                        .all(|owner| owner == &epoch
                            || owner == &child_owner
                            || owner == &template_owner
                            || owner.module == interface.interface().module()),
                    "unrelated sibling custody cannot issue compiler roles"
                );
                assert_eq!(captured.0.lexical.as_slice(), lexical);
                let graph = captured
                    .0
                    .compiler_support
                    .artifacts()
                    .capture_graph_selection();
                assert!(expected_edges.iter().all(|edge| captured
                    .0
                    .compiler_support
                    .artifacts()
                    .binding_dependencies()
                    .contains(edge)));
                let expected_groups = views[selected]
                    .capture_graph_selection()
                    .roots
                    .into_iter()
                    .filter(|node| matches!(node, ArtifactBindingNode::Group(_)))
                    .collect::<BTreeSet<_>>();
                let actual_groups = graph
                    .roots
                    .into_iter()
                    .filter(|node| matches!(node, ArtifactBindingNode::Group(_)))
                    .collect::<BTreeSet<_>>();
                assert_eq!(
                    actual_groups, expected_groups,
                    "historical custody cannot add executable roots"
                );
                let next = ExactDeclarationContext::new(&[], &[], vec![])
                    .unwrap()
                    .extend_issued_compiler_support(&captured.0.compiler_support)
                    .unwrap()
                    .extend(&[], &[], captured.0.lexical.clone())
                    .unwrap();
                if let Some(inherited_path) = &inherited_path {
                    let scratch = tempfile::tempdir().unwrap();
                    let request = Arc::new(next.clone())
                        .prepare_compilation(
                            &scratch.path().join("descendant"),
                            VALUE_CUSTODY_PRODUCER,
                        )
                        .unwrap();
                    let parent = request
                        .artifacts
                        .iter()
                        .find(|artifact| artifact.interface.module == "Epoch")
                        .unwrap();
                    assert_eq!(
                        &parent.interface.path, inherited_path,
                        "value leaf cannot hide or recopy inherited A"
                    );
                    let value_row = request
                        .artifacts
                        .iter()
                        .find(|artifact| {
                            artifact.interface.module == captured.2.interface().module().to_owned()
                        })
                        .unwrap();
                    assert_eq!(
                        value_row.interface.path,
                        captured.1.checked_value_interface().path,
                        "next request borrows the exact V leaf"
                    );
                }
                assert_eq!(
                    next.compiler_input_projection().snapshot_roles()[&child_owner].interface(),
                    children[selected].descriptor.id
                );
                let requirements = NativeOriginalRequirement::for_projection(
                    next.compiler_input_projection(),
                    next.artifact_view(),
                    &[],
                )
                .unwrap();
                let issued = requirements
                    .iter()
                    .find(|proof| proof.original == native.descriptor.id)
                    .unwrap();
                let observed = issued
                    .selection
                    .graph_selection()
                    .bindings
                    .iter()
                    .filter(|binding| {
                        children
                            .iter()
                            .any(|child| binding.artifact == child.descriptor.id)
                    })
                    .copied()
                    .collect::<Vec<_>>();
                assert_eq!(
                    observed,
                    vec![selected_child],
                    "compiler demand uses its current exact child issuer"
                );
                let metadata = next.artifact_view().metadata_snapshot();
                let mut selected_source =
                    crate::certified_products::CertifiedSourceSelection::from_compiler_projection(
                        next.compiler_input_projection(),
                        &metadata,
                        &crate::recovery_artifacts::PackageInterfaceValidation::default().inventory,
                    )
                    .unwrap();
                selected_source
                    .with_new_product_dependencies(&metadata, &requirements)
                    .unwrap();
                histories.push((captured, expected_native.clone(), selected_child));
            }
        }
        assert!(
            failures.is_empty(),
            "capture histories: {}",
            failures.join("\n")
        );
        assert_eq!(histories.len(), 4);
        histories
    }

    #[test]
    fn independently_captured_values_preserve_one_compiler_native_issuer() {
        let offer_operation = std::sync::Arc::new(
            tidepool_repr::execution_schema::InventoryOperation::new(Default::default()),
        );
        let mut offer_validation =
            crate::recovery_artifacts::PackageInterfaceValidation::with_inventory(offer_operation);
        use super::*;
        use crate::artifact_inventory::{
            ArtifactBindingNode, ArtifactEntry, ArtifactInventory, ArtifactInventoryFailure,
            CompilerInputProjection, NativeOriginalRequirement, NativeRequirementRoot,
        };
        use crate::declaration_context::ExactDeclarationContext;
        use crate::declaration_join::{ExactLexicalNode, ExactModuleIdentity};
        let producer = [2; 32];
        let child_interface = crate::certified_products::fixture_module_interface(
            producer,
            "fixture",
            "Child",
            BTreeMap::new(),
        );
        let child = Arc::new(ArtifactEntry::canonical(child_interface.clone()));
        let product = crate::certified_products::fixture_finalized_product_with_requirements(
            crate::certified_products::tests::original_groups_fixture(
                "Epoch",
                vec![(7, vec![])],
                1,
                &BTreeMap::new(),
            ),
            producer,
            Some(BTreeMap::from([(
                ("fixture".into(), "Child".into()),
                child_interface.interface_sha256(),
            )])),
        );
        let product = crate::certified_products::tests::recovered_witness_fixtures(&[product])
            .remove(0)
            .product;
        let native = Arc::new(ArtifactEntry::original(producer, product).unwrap());
        let native_id = native.descriptor.id;
        let owner = ExactModuleIdentity {
            unit: "fixture".into(),
            module: "Epoch".into(),
        };
        let sources = ["Left", "Right"].map(|module| {
            let sibling = Arc::new(
                ArtifactEntry::original(
                    producer,
                    crate::certified_products::fixture_finalized_product(
                        crate::certified_products::tests::original_groups_fixture(
                            module,
                            vec![(7, vec![])],
                            1,
                            &BTreeMap::new(),
                        ),
                        producer,
                    ),
                )
                .unwrap(),
            );
            let inventory = ArtifactInventory::default();
            let view = inventory
                .admit_shared(
                    &inventory.empty_view(),
                    vec![native.clone(), child.clone(), sibling],
                )
                .unwrap();
            let projection =
                CompilerInputProjection::from_issued_entries(&[native.clone(), child.clone()])
                    .unwrap();
            Arc::new(
                ExactDeclarationContext::new(&[], &[], vec![])
                    .unwrap()
                    .extend_issued_compiler_support(
                        &crate::declaration_context::issue_fixture_compiler_support(
                            projection,
                            view,
                            &mut offer_validation,
                        )
                        .unwrap(),
                    )
                    .unwrap()
                    .extend(
                        &[],
                        &[],
                        vec![ExactLexicalNode {
                            owner: owner.clone(),
                            imports: vec![],
                        }],
                    )
                    .unwrap(),
            )
        });
        let source_roots =
            |graph: &crate::artifact_inventory::ArtifactGraphSelection| {
                graph.roots.iter().filter(|root| matches!(root,
                ArtifactBindingNode::Group(group) if group.binding.artifact() == native_id
            )).copied().collect::<BTreeSet<_>>()
            };
        let captured = std::array::from_fn::<_, 2, _>(|index| {
            let original = &sources[index];
            let (_inputs, value_owner, path) =
                prepare_test_value_interface_files(index as u64 + 1, true);
            let produced = capture_test_value_row_issuer(producer, value_owner, &path);
            let context = Arc::new(
                (**original)
                    .clone()
                    .extend_program_value_interface(produced.0.clone())
                    .unwrap(),
            );
            let row =
                crate::declaration_context::RetainedArtifactMaterialization::capture_checked_value(
                    context.compiler_source_support(),
                    crate::declaration_context::CheckedValueRowSource::Produced(&produced.1),
                )
                .map(|(product, _)| product)
                .unwrap();
            // This capture carries the selected Epoch source recipe, not only
            // the value interface's TYPE dependency on Epoch.
            let surface = crate::declaration_context::PreparedValueSourceSupport::new(
                context,
                original.lexical_graph(),
            )
            .unwrap()
            .retain_output(&produced.0, None)
            .unwrap();
            assert_eq!(
                surface.compiler_support.projection().snapshot_roles()[&owner].original(),
                Some(native_id)
            );
            let expected = source_roots(&original.artifact_view().capture_graph_selection());
            assert_eq!(expected.len(), 1);
            assert_eq!(
                source_roots(
                    &surface
                        .compiler_support
                        .artifacts()
                        .capture_graph_selection()
                ),
                expected
            );
            (surface, row, produced.0.clone())
        });
        for reverse in [false, true] {
            let first = usize::from(reverse);
            let context = ExactDeclarationContext::new(&[], &[], vec![])
                .unwrap()
                .extend_issued_compiler_support(&captured[first].0.compiler_support)
                .unwrap()
                .extend_issued_compiler_support(&captured[1 - first].0.compiler_support)
                .unwrap()
                .extend(
                    &[],
                    &[],
                    captured[first]
                        .0
                        .lexical
                        .iter()
                        .chain(&captured[1 - first].0.lexical)
                        .cloned()
                        .collect(),
                )
                .unwrap();
            let view = context.artifact_view();
            let projection = context.compiler_input_projection();
            let graph = view.capture_graph_selection();
            assert_eq!(
                source_roots(&graph),
                source_roots(&sources[first].artifact_view().capture_graph_selection())
            );
            assert_eq!(
                graph
                    .bindings
                    .iter()
                    .filter(|binding| binding.artifact == native_id)
                    .count(),
                2
            );
            assert_eq!(
                graph
                    .native_groups
                    .iter()
                    .filter(|group| group.binding.artifact() == native_id)
                    .count(),
                2
            );
            let selected_child = sources[first]
                .artifact_view()
                .capture_graph_selection()
                .namespace
                .into_iter()
                .find(|binding| binding.artifact == child.descriptor.id)
                .unwrap();
            let canonical_id = projection
                .roles()
                .iter()
                .find(|role| role.original() == Some(native_id))
                .unwrap()
                .interface();
            let child_edges = view.binding_dependencies().into_iter().filter(|(source, target, _)| {
                matches!((source, target), (ArtifactBindingNode::Artifact(source), ArtifactBindingNode::Artifact(target))
                    if source.artifact == canonical_id && target.artifact == child.descriptor.id)
            }).collect::<BTreeSet<_>>();
            assert_eq!(child_edges.len(), 2);
            assert!(captured.iter().all(|value| value
                .0
                .compiler_support
                .artifacts()
                .binding_dependencies()
                .iter()
                .all(|edge| view.binding_dependencies().contains(edge))));
            let inventory = ArtifactInventory::default();
            let recovered = inventory
                .recover_selection(
                    &inventory.empty_view(),
                    view.entries(),
                    &graph,
                    &view.binding_dependencies(),
                )
                .unwrap();
            assert_eq!(recovered.capture_graph_selection(), graph);
            for available in [view, &recovered] {
                let requirements =
                    NativeOriginalRequirement::for_projection(projection, available, &[]).unwrap();
                let selected = requirements
                    .iter()
                    .find(|requirement| requirement.original == native_id)
                    .unwrap();
                let child_bindings = selected
                    .selection
                    .graph_selection()
                    .bindings
                    .iter()
                    .filter(|binding| binding.artifact == child.descriptor.id)
                    .copied()
                    .collect::<Vec<_>>();
                assert_eq!(child_bindings, vec![selected_child]);
                let issuer = crate::declaration_context::issue_fixture_compiler_support(
                    projection.clone(),
                    available.clone(),
                    &mut offer_validation,
                )
                .unwrap();
                let proof = issuer
                    .issue_native_offer(
                        &native.descriptor.owner,
                        Some(selected.clone()),
                        &mut offer_validation,
                    )
                    .unwrap();
                assert_eq!(requirements.len(), 1);
                assert_eq!(proof.proof(), Some(selected));
                let admitted = issuer.artifacts();
                admitted
                    .native_requirements_from_roots(&[NativeRequirementRoot::Group {
                        artifact: native_id,
                        original_ordinal: 7,
                    }])
                    .unwrap();
                assert_eq!(
                    source_roots(&admitted.capture_graph_selection()),
                    source_roots(&graph)
                );
            }
            let receiving = sources[first].compiler_source_support();
            let incoming = sources[1 - first].compiler_source_support();
            assert_eq!(receiving.projection(), incoming.projection());
            assert_ne!(
                receiving.recorded_input_decisions(),
                incoming.recorded_input_decisions()
            );
            let joined = receiving.merge(incoming).unwrap();
            assert_eq!(joined.recorded_rows(), receiving.recorded_rows());
            assert_eq!(
                source_roots(&joined.artifacts().capture_graph_selection()),
                source_roots(&receiving.artifacts().capture_graph_selection())
            );
            let row = joined.native_availability().issued_row(native_id).unwrap();
            assert_eq!(row.offers().len(), 2);
            for source in [receiving, incoming] {
                let issued = source.native_availability().issued_row(native_id).unwrap();
                assert!(issued
                    .offers()
                    .all(|offer| row.offers().any(|retained| retained.same_issuance(offer))));
            }

            // Role-only demotion keeps both actual group demands while
            // removing the Original receiver that could choose between them.
            let types = [receiving, incoming].map(|source| {
                let types = source.for_source_owners(&BTreeSet::new()).unwrap();
                assert!(types
                    .projection()
                    .roles()
                    .iter()
                    .all(|role| role.original().is_none()));
                assert!(types
                    .recorded_rows()
                    .values()
                    .all(|row| row.native_choices().is_none()));
                assert_eq!(
                    source_roots(&types.artifacts().capture_graph_selection()),
                    source_roots(&source.artifacts().capture_graph_selection())
                );
                types
            });
            let before = types[0].artifacts().capture_graph_selection();
            let nodes = types[0].artifacts().inventory().node_count();
            let error = types[0]
                .merge(&types[1])
                .err()
                .expect("TYPE-only roles cannot choose between independently captured group roots");
            assert!(
                matches!(&error, CompileError::ArtifactInventory(error) if matches!(error.failure,
                ArtifactInventoryFailure::BindingAmbiguity { artifact } if artifact == native_id)),
                "unexpected TYPE-only merge refusal: {error:?}"
            );
            assert_eq!(types[0].artifacts().capture_graph_selection(), before);
            assert_eq!(types[0].artifacts().inventory().node_count(), nodes);
        }
    }

    #[test]
    fn captured_value_reattachment_preserves_custody_without_selecting_unused_epoch() {
        check_captured_value_epoch_reattachment(false);
        check_captured_value_epoch_reattachment(true);
    }

    fn signature_codec_fixture() -> ciborium::Value {
        use super::*;
        // Structural codec fixture only; this payload is never executed by GHC.
        array([
            text("TPCHECKEDSIGNATURE2"),
            text("pin"),
            text("UI presentation"),
            Value::Bytes(vec![1, 2, 3]),
            array([array([
                text("main"),
                text("Owner"),
                text("type"),
                text("Original"),
            ])]),
        ])
    }

    fn request_signature_codec_fixture(progress: bool) -> ciborium::Value {
        use super::*;
        let signature = |key: &str| {
            let mut value = signature_codec_fixture();
            value.as_array_mut().unwrap()[1] = text(key);
            value
        };
        array([
            text("TPREQUESTTYPESIGNATURES1"),
            text("1"),
            signature("request-reply"),
            if progress {
                signature("request-progress")
            } else {
                Value::Null
            },
        ])
    }

    #[test]
    fn request_type_signatures_native_codec_preserves_payload_and_progress() {
        use super::*;
        for progress in [false, true] {
            let wire = request_signature_codec_fixture(progress);
            let mut bytes = Vec::new();
            ciborium::into_writer(&wire, &mut bytes).unwrap();
            let signatures = RequestTypeSignatures::from_bytes(&bytes).unwrap();
            assert_eq!(signatures.reply().key(), "request-reply");
            assert_eq!(
                signatures.progress().map(ExactCheckedSignature::key),
                progress.then_some("request-progress")
            );
            assert_eq!(signatures.authorization_value(), wire);
            assert_eq!(
                signatures.metadata_digest(),
                <[u8; 32]>::from(Sha256::digest(&bytes))
            );
            let hex = bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>();
            assert_eq!(
                serde_json::from_value::<RequestTypeSignatures>(serde_json::Value::String(hex))
                    .unwrap(),
                signatures
            );
            let mut changed = wire;
            changed.as_array_mut().unwrap()[2].as_array_mut().unwrap()[3] =
                Value::Bytes(vec![3, 2, 1]);
            let mut changed_bytes = Vec::new();
            ciborium::into_writer(&changed, &mut changed_bytes).unwrap();
            assert_ne!(
                signatures.metadata_digest(),
                RequestTypeSignatures::from_bytes(&changed_bytes)
                    .unwrap()
                    .metadata_digest()
            );
        }
    }

    #[test]
    fn request_type_signatures_native_codec_refuses_legacy_purpose_and_envelope_substitution() {
        use super::*;
        let valid = request_signature_codec_fixture(true);
        for field in [0, 1] {
            let mut invalid = valid.clone();
            invalid.as_array_mut().unwrap()[field] = text("legacy");
            let mut bytes = Vec::new();
            ciborium::into_writer(&invalid, &mut bytes).unwrap();
            assert!(RequestTypeSignatures::from_bytes(&bytes).is_err());
        }
        for field in [2, 3] {
            let mut invalid = valid.clone();
            invalid.as_array_mut().unwrap()[field]
                .as_array_mut()
                .unwrap()[1] = text("activation-input");
            let mut bytes = Vec::new();
            ciborium::into_writer(&invalid, &mut bytes).unwrap();
            assert!(RequestTypeSignatures::from_bytes(&bytes).is_err());
        }
        let mut bytes = Vec::new();
        ciborium::into_writer(&valid, &mut bytes).unwrap();
        bytes.push(0);
        assert!(RequestTypeSignatures::from_bytes(&bytes).is_err());
        assert!(RequestTypeSignatures::from_bytes(&vec![0; 4 * 1024 * 1024 + 1]).is_err());
        for invalid in ["0", "FF", "gg"] {
            assert!(
                serde_json::from_value::<RequestTypeSignatures>(serde_json::Value::String(
                    invalid.into()
                ))
                .is_err()
            );
        }
    }

    #[test]
    fn checked_signature_native_codec_preserves_opaque_payload_and_original_names() {
        use super::*;
        let mut wire = signature_codec_fixture();
        let Value::Array(fields) = &mut wire else {
            unreachable!()
        };
        fields[4] = Value::Array(
            ["data", "type", "var"]
                .into_iter()
                .map(|namespace| {
                    array([
                        text("main"),
                        text("Owner"),
                        text(namespace),
                        text("Original"),
                    ])
                })
                .collect(),
        );
        let signature = decode_signature(&wire).unwrap();
        assert_eq!(signature.key(), "pin");
        assert_eq!(signature.presentation(), "UI presentation");
        assert_eq!(signature.iface.as_ref(), &[1, 2, 3]);
        assert_eq!(signature.names()[1].unit(), "main");
        assert_eq!(signature.names()[1].module(), "Owner");
        assert_eq!(signature.names()[1].namespace(), "type");
        assert_eq!(signature.names()[1].occurrence(), "Original");
        assert_eq!(encode_signature(&signature), wire);
    }

    #[test]
    fn checked_signature_native_codec_rejects_old_and_malformed_authority() {
        use super::*;
        assert!(decode_signature(&array([text("pin"), text("old"), array([])])).is_err());
        for (index, invalid) in [
            (0, text("TPCHECKEDSIGNATURE1")),
            (1, Value::Integer(1.into())),
            (2, Value::Bytes(vec![1])),
            (3, text("IfaceType")),
            (3, Value::Bytes(Vec::new())),
            (3, Value::Bytes(vec![1; 4 * 1024 * 1024 + 1])),
            (4, Value::Array(vec![array([]); 65537])),
        ] {
            let mut wire = signature_codec_fixture();
            let Value::Array(fields) = &mut wire else {
                unreachable!()
            };
            fields[index] = invalid;
            assert!(decode_signature(&wire).is_err());
        }
        for (index, invalid) in [(0, ""), (1, ""), (2, "field"), (3, "")] {
            let mut wire = signature_codec_fixture();
            let Value::Array(fields) = &mut wire else {
                unreachable!()
            };
            let Value::Array(names) = &mut fields[4] else {
                unreachable!()
            };
            let Value::Array(name) = &mut names[0] else {
                unreachable!()
            };
            name[index] = text(invalid);
            assert!(decode_signature(&wire).is_err());
        }
        for occurrences in [["A", "A"], ["B", "A"]] {
            let mut wire = signature_codec_fixture();
            let Value::Array(fields) = &mut wire else {
                unreachable!()
            };
            fields[4] = Value::Array(
                occurrences
                    .into_iter()
                    .map(|occurrence| {
                        array([text("main"), text("Owner"), text("type"), text(occurrence)])
                    })
                    .collect(),
            );
            assert!(decode_signature(&wire).is_err());
        }
    }

    fn world_binder_fixture(name: &str, varid: u64) -> ciborium::Value {
        use super::*;
        array([
            text(name),
            Value::Integer(varid.into()),
            text("SessionMain"),
            text("ForceData"),
            text("Int"),
            array([
                array([
                    text("main"),
                    text("Owner"),
                    text("data"),
                    text("Original"),
                    array([Value::Integer(0.into())]),
                ]),
                array([Value::Integer(1.into()), Value::Bytes(vec![3; 16])]),
            ]),
            text("Text"),
        ])
    }

    #[test]
    fn world_item_binders_decode_exact_reservation_and_reject_substitution() {
        use super::*;
        let expected = vec![
            ("x".to_owned(), tidepool_repr::SessionVarId::from_extract(7)),
            ("y".to_owned(), tidepool_repr::SessionVarId::from_extract(9)),
        ];
        let wire = array([world_binder_fixture("x", 7), world_binder_fixture("y", 9)]);
        let decoded = decode_world_item_binders(&wire, &expected).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].name(), "x");
        assert_eq!(decoded[0].varid(), 7);
        assert_eq!(decoded[0].module(), "SessionMain");
        assert_eq!(decoded[0].tier(), WorldItemBinderTier::ForceData);
        assert_eq!(decoded[0].type_display(), "Int");
        assert_eq!(
            decoded[0].host_authority(),
            Some(WorldItemHostAuthority::Text)
        );
        assert!(decoded[0].root_head().is_some());
        let Value::Array(mut removed_authority) = world_binder_fixture("x", 7) else {
            unreachable!()
        };
        removed_authority[6] = text("CommandJob");
        assert!(
            decode_world_item_binders(
                &array([
                    Value::Array(removed_authority),
                    world_binder_fixture("y", 9)
                ]),
                &expected
            )
            .is_err(),
            "removed Job HOST authority must refuse"
        );

        for (wire, message) in [
            (
                array([world_binder_fixture("y", 7), world_binder_fixture("y", 9)]),
                "binder order is part of the exact reservation",
            ),
            (
                array([world_binder_fixture("x", 8), world_binder_fixture("y", 9)]),
                "binder id is part of the exact reservation",
            ),
            (
                array([world_binder_fixture("x", 7)]),
                "binder count is part of the exact reservation",
            ),
            (
                array([world_binder_fixture("x", 7), world_binder_fixture("x", 7)]),
                "duplicate stable ids cannot define two binders",
            ),
        ] {
            assert!(
                decode_world_item_binders(&wire, &expected).is_err(),
                "{message}"
            );
        }

        let mut unknown_tier = world_binder_fixture("x", 7);
        unknown_tier.as_array_mut().unwrap()[3] = text("ForceLazy");
        assert!(decode_world_item_binders(
            &array([unknown_tier, world_binder_fixture("y", 9)]),
            &expected
        )
        .is_err());
        let mut unknown_authority = world_binder_fixture("x", 7);
        unknown_authority.as_array_mut().unwrap()[6] = text("Process");
        assert!(decode_world_item_binders(
            &array([unknown_authority, world_binder_fixture("y", 9)]),
            &expected
        )
        .is_err());
    }

    #[test]
    fn world_binder_root_head_uses_short_version_arrays_not_cbor_tags() {
        use super::*;
        let expected = vec![("x".to_owned(), tidepool_repr::SessionVarId::from_extract(7))];
        let mut wired = world_binder_fixture("x", 7);
        {
            let Value::Array(root_head) = &mut wired.as_array_mut().unwrap()[5] else {
                unreachable!()
            };
            root_head[1] = array([Value::Integer(0.into())]);
        }
        let decoded = decode_world_item_binders(&array([wired]), &expected).unwrap();
        assert_eq!(decoded[0].type_display(), "Int");
        for version in [
            array([Value::Integer(2.into())]),
            array([Value::Integer(1.into()), Value::Bytes(vec![3; 8])]),
            array([Value::Integer(1.into())]),
            Value::Integer(1.into()),
        ] {
            let mut invalid = world_binder_fixture("x", 7);
            let Value::Array(root_head) = &mut invalid.as_array_mut().unwrap()[5] else {
                unreachable!()
            };
            root_head[1] = version;
            assert!(decode_world_item_binders(&array([invalid]), &expected).is_err());
        }
    }

    #[test]
    fn ordered_item_observations_require_typed_segment_and_exhaustive_evidence() {
        // Deliberately untrusted decoder input, not a checked/executable owner.
        let mut output = vec![
            array([array([
                Value::Integer(0.into()),
                text("bind"),
                text("pure ()"),
                array([array([]), Value::Null]),
                Value::Null,
                Value::Null,
            ])]),
            array([]),
            text("checked source"),
            Value::Null,
            array([]),
        ];
        let segment = CheckedTypedSegmentPlan {
            digest: "segment".into(),
            root: "root".into(),
            items: vec![CheckedTypedSegmentItem {
                ordinal: 0,
                entry: "entry".into(),
                placement: CheckedPlannedCellSlot::Bind { value: 1 },
                body: CheckedTypedSegmentBody::Action {
                    step: "step".into(),
                    probe: "probe".into(),
                    marker: "marker".into(),
                    captures: vec![],
                },
            }],
        };
        let decode = |output: &[Value], segments: &[CheckedTypedSegmentPlan]| {
            decode_checked_items(output, segments.iter(), std::iter::empty())
        };
        let segments = [segment];
        let items = decode(&output, &segments).unwrap();
        assert_eq!(items[0].kind, CheckedItemKind::Bind);
        assert_eq!(items[0].source, "pure ()");
        assert!(
            decode(&output, &[]).is_err(),
            "missing typed entry must refuse"
        );
        output[1] = array([array([text("foreign"), Value::Null, Value::Null])]);
        assert!(
            decode(&output, &segments).is_err(),
            "ordered pins must refuse"
        );
        output[1] = array([]);
        output[4] = array([array([
            text("foreign"),
            Value::Null,
            Value::Null,
            Value::Null,
        ])]);
        assert!(
            decode(&output, &segments).is_err(),
            "unowned observation must refuse"
        );
    }

    #[test]
    fn world_item_signatures_key_entry_and_capture_order() {
        use super::*;
        let signature = |key: &str| {
            let mut value = signature_codec_fixture();
            value.as_array_mut().unwrap()[1] = text(key);
            value
        };
        let wire = array([signature("Entry:x")]);
        let decoded = decode_world_item_signatures(&wire, "Entry", &["x"]).unwrap();
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].key(), "Entry:x");
        assert!(decode_world_item_signatures(&wire, "Other", &["x"]).is_err());
        assert!(decode_world_item_signatures(&wire, "Entry", &["y"]).is_err());
        assert!(decode_world_item_signatures(&wire, "Entry", &["x", "y"]).is_err());
        assert!(
            decode_world_item_signatures(&array([]), "Entry", &["x"]).is_err(),
            "an item with one capture cannot omit its signature"
        );
    }

    fn witness_bytes(shape: ciborium::Value, seal: &str) -> Vec<u8> {
        use super::*;
        let mut structure = Vec::new();
        ciborium::into_writer(&shape, &mut structure).unwrap();
        let wire = array([
            text("TPCANONICALINPUTTYPE1"),
            text("1"),
            // Structural codec fixture only; these bytes are not a GHC IfaceType.
            array([
                text("TPCHECKEDSIGNATURE2"),
                text("activation-input"),
                text("presentation"),
                Value::Bytes(vec![1]),
                array([]),
            ]),
            Value::Bytes(structure),
            array([array([text("main"), text("Owner"), text(seal)])]),
        ]);
        let mut bytes = Vec::new();
        ciborium::into_writer(&wire, &mut bytes).unwrap();
        bytes
    }

    #[test]
    fn canonical_input_witness_preserves_shape_and_original_interface_seals() {
        use super::*;
        let con = |name: &str| {
            array([
                text("con"),
                array([text("main"), text("Owner"), text("type"), text(name)]),
                array([]),
            ])
        };
        let fun = |argument, result| {
            array([
                text("fun"),
                Value::Integer(0.into()),
                con("Many"),
                argument,
                result,
            ])
        };
        let forward = CanonicalInputTypeWitness::from_bytes(&witness_bytes(
            fun(con("A"), con("B")),
            &"a".repeat(64),
        ))
        .unwrap();
        let same = CanonicalInputTypeWitness::from_bytes(&witness_bytes(
            fun(con("A"), con("B")),
            &"a".repeat(64),
        ))
        .unwrap();
        let swapped = CanonicalInputTypeWitness::from_bytes(&witness_bytes(
            fun(con("B"), con("A")),
            &"a".repeat(64),
        ))
        .unwrap();
        let changed_interface = CanonicalInputTypeWitness::from_bytes(&witness_bytes(
            fun(con("A"), con("B")),
            &"b".repeat(64),
        ))
        .unwrap();
        assert_eq!(forward, same);
        assert_eq!(forward.commitment(), same.commitment());
        assert_ne!(forward, swapped);
        assert_ne!(forward, changed_interface);
        assert_ne!(forward.commitment(), changed_interface.commitment());
        let mut presentation_wire =
            decode(&witness_bytes(fun(con("A"), con("B")), &"a".repeat(64))).unwrap();
        let Value::Array(fields) = &mut presentation_wire else {
            unreachable!()
        };
        let Value::Array(signature) = &mut fields[2] else {
            unreachable!()
        };
        signature[2] = text("different parser presentation");
        signature[3] = Value::Bytes(vec![2]);
        let mut presentation_bytes = Vec::new();
        ciborium::into_writer(&presentation_wire, &mut presentation_bytes).unwrap();
        let presentation = CanonicalInputTypeWitness::from_bytes(&presentation_bytes).unwrap();
        assert_eq!(forward, presentation);
        assert_eq!(forward.commitment(), presentation.commitment());
        assert_ne!(forward.metadata_digest(), presentation.metadata_digest());
        let site = crate::YieldSite {
            site: 1,
            origin: "original".into(),
            ordinal: 0,
            ty: "Int".into(),
            modules: Vec::new(),
            heads: Vec::new(),
            inputs: vec![crate::SiteType {
                ty: "A -> B".into(),
                modules: vec!["Owner".into()],
                heads: Vec::new(),
            }],
            input_type_witnesses: vec![Some(forward.clone())],
            reply_declaration: None,
            request_type_signatures: None,
        };
        let mut edited = site.clone();
        edited.input_type_witnesses[0] = Some(presentation);
        assert_eq!(site, edited);
        assert!(!site.same_metadata(&edited));
        assert!(crate::artifacts::yield_sites_metadata_digest(&[site.clone(), edited]).is_err());
        let original_digest =
            crate::artifacts::yield_sites_metadata_digest(&[site.clone()]).unwrap();
        let mut absent = site.clone();
        absent.input_type_witnesses.clear();
        let mut input_changed = site.clone();
        input_changed.inputs[0].ty = "B -> A".into();
        let mut origin_changed = site.clone();
        origin_changed.origin = "another owner".into();
        for altered in [absent, input_changed, origin_changed] {
            assert_ne!(
                original_digest,
                crate::artifacts::yield_sites_metadata_digest(&[altered]).unwrap()
            );
        }
        for shape in [
            array([text("bound"), Value::Integer(0.into())]),
            array([
                text("forall"),
                Value::Integer(0.into()),
                con("Type"),
                array([text("bound"), Value::Integer(1.into())]),
            ]),
            array([text("unconstructible"), text("function"), text("A -> B")]),
        ] {
            assert!(
                CanonicalInputTypeWitness::from_bytes(&witness_bytes(shape, &"a".repeat(64)))
                    .is_err()
            );
        }
        let mut wire = decode(&witness_bytes(con("A"), &"a".repeat(64))).unwrap();
        let Value::Array(fields) = &mut wire else {
            unreachable!()
        };
        fields[4] = array([]);
        let mut bytes = Vec::new();
        ciborium::into_writer(&wire, &mut bytes).unwrap();
        assert!(CanonicalInputTypeWitness::from_bytes(&bytes).is_err());
    }

    #[test]
    fn original_input_witness_retains_payload_and_refuses_unowned_producer() {
        use super::*;
        // Codec-only bytes cannot mint native authority: the context must first
        // belong to an authenticated original compiler output bundle.
        let bytes = witness_bytes(
            array([text("literal"), text("nat"), text("1")]),
            &"a".repeat(64),
        );
        // The literal has no owner seal; remove the helper's nominal-only seal.
        let mut value = decode(&bytes).unwrap();
        let Value::Array(fields) = &mut value else {
            unreachable!()
        };
        fields[4] = array([]);
        let mut bytes = Vec::new();
        ciborium::into_writer(&value, &mut bytes).unwrap();
        let witness = CanonicalInputTypeWitness::from_bytes(&bytes).unwrap();
        assert_eq!(witness.original_bytes(), bytes);
        assert_eq!(
            witness.metadata_digest(),
            <[u8; 32]>::from(Sha256::digest(&bytes))
        );
        let context = Arc::new(
            crate::declaration_context::ExactDeclarationContext::new(&[], &[], Vec::new()).unwrap(),
        );
        assert!(context
            .select_original_type_interfaces(&[&witness], &[])
            .is_err());
        // Indefinite arrays decode to the same structure but are not the
        // compiler's canonical serialized payload.
        assert_eq!(bytes[0], 0x85);
        let mut noncanonical = bytes.clone();
        noncanonical[0] = 0x9f;
        noncanonical.push(0xff);
        assert!(CanonicalInputTypeWitness::from_bytes(&noncanonical).is_err());
        let mut trailing = bytes;
        trailing.push(0);
        assert!(CanonicalInputTypeWitness::from_bytes(&trailing).is_err());
    }

    #[test]
    fn canonical_input_witness_refuses_noncanonical_embedded_structure() {
        use super::*;
        // Structural codec control only; this fixture grants no native authority.
        let mut wire = decode(&witness_bytes(
            array([text("literal"), text("char"), Value::Integer(0.into())]),
            &"a".repeat(64),
        ))
        .unwrap();
        let Value::Array(fields) = &mut wire else {
            unreachable!()
        };
        fields[4] = array([]);
        let Value::Bytes(canonical) = &fields[3] else {
            unreachable!()
        };
        let canonical = canonical.clone();
        let canonical_value = decode(&canonical).unwrap();
        let encode_witness = |structure: Vec<u8>| {
            let mut wire = wire.clone();
            let Value::Array(fields) = &mut wire else {
                unreachable!()
            };
            fields[3] = Value::Bytes(structure);
            let mut bytes = Vec::new();
            ciborium::into_writer(&wire, &mut bytes).unwrap();
            bytes
        };
        CanonicalInputTypeWitness::from_bytes(&encode_witness(canonical.clone())).unwrap();
        assert_eq!(canonical[0], 0x83);
        assert_eq!(canonical.last(), Some(&0x00));
        let mut indefinite = canonical.clone();
        indefinite[0] = 0x9f;
        indefinite.push(0xff);
        let mut nonminimal = canonical;
        nonminimal.pop();
        nonminimal.extend_from_slice(&[0x18, 0x00]);
        for structure in [indefinite, nonminimal] {
            assert_eq!(decode(&structure).unwrap(), canonical_value);
            let error =
                CanonicalInputTypeWitness::from_bytes(&encode_witness(structure)).unwrap_err();
            assert!(error
                .to_string()
                .contains("canonical input structure uses noncanonical CBOR"));
        }
    }

    mod external_vectors {
        use super::*;

        #[test]
        #[ignore = "requires original Haskell canonical input producer vectors"]
        fn canonical_input_witness_matches_haskell_original_and_preview() {
            let root = std::env::var_os("TIDEPOOL_CANONICAL_INPUT_FIXTURE")
                .expect("exact producer vector directory");
            let root = std::path::Path::new(&root);
            let witness = |name| {
                CanonicalInputTypeWitness::from_bytes(&std::fs::read(root.join(name)).unwrap())
                    .unwrap()
            };
            let original = witness("original-input.cbor");
            let preview = witness("preview-input.cbor");
            assert_eq!(original, preview);
            assert_eq!(original.commitment(), preview.commitment());
            assert_eq!(witness("alpha-first.cbor"), witness("alpha-second.cbor"));
            assert_ne!(
                witness("original-owner.cbor"),
                witness("changed-owner.cbor")
            );
            assert_ne!(
                witness("forward-function.cbor"),
                witness("backward-function.cbor")
            );
        }
    }
    #[test]
    fn host_interface_certification_consumes_only_receipt_sealed_capture() {
        use super::{array, hash, text, CapturedValueInterfaceOutput, Value};
        use crate::certified_products::{
            fixture_module_interface, fixture_source_module_interface,
        };
        use std::collections::BTreeMap;

        let owner = tidepool_repr::SessionModule::val(tidepool_repr::Generation(7));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(owner.relative_hi_path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original =
            fixture_module_interface([1; 32], "main", &owner.module_name(), BTreeMap::new());
        let interface = original.interface_bytes();
        let packages = original.package_imports_bytes();
        let package_path = directory.path().join("package.hi");
        std::fs::write(&package_path, b"replacement package dependency").unwrap();
        let replacement = fixture_source_module_interface(
            [1; 32],
            "main",
            &owner.module_name(),
            [2; 32],
            BTreeMap::new(),
            Some(&package_path),
        );
        let replacement_packages = replacement.package_imports_bytes();
        let encode = |value: Value| {
            let mut bytes = Vec::new();
            ciborium::ser::into_writer(&value, &mut bytes).unwrap();
            bytes
        };
        let requirements = encode(array([array([text("main"), text("OriginalType")])]));
        let replacement_requirements =
            encode(array([array([text("main"), text("ReplacementType")])]));
        let expected = [hash(interface), hash(packages), hash(&requirements)];
        let seals = || expected.each_ref().map(String::as_str);
        let restore = || {
            std::fs::write(&path, interface).unwrap();
            std::fs::write(path.with_extension("hi.packages"), packages).unwrap();
            std::fs::write(path.with_extension("hi.requirements"), &requirements).unwrap();
        };
        restore();
        let captured = CapturedValueInterfaceOutput::capture(&path).unwrap();
        std::fs::write(&path, b"replacement interface").unwrap();
        std::fs::write(path.with_extension("hi.packages"), replacement_packages).unwrap();
        std::fs::write(
            path.with_extension("hi.requirements"),
            &replacement_requirements,
        )
        .unwrap();
        let certified = captured.certify([1; 32], owner, Some(seals())).unwrap();
        assert_eq!(certified.interface().interface_bytes(), interface);
        assert_eq!(certified.interface().package_imports_bytes(), packages);
        assert_eq!(
            certified.requirements(),
            &[crate::declaration_join::ExactModuleIdentity {
                unit: "main".into(),
                module: "OriginalType".into(),
            }]
        );
        assert!(CapturedValueInterfaceOutput::capture(&path)
            .unwrap()
            .certify([1; 32], owner, Some(seals()))
            .is_err());

        // Both typed package fixtures certify the same interface; only the
        // dependency evidence changes. Every component has a receipt seal.
        for changed in 0..3 {
            restore();
            match changed {
                0 => std::fs::write(&path, b"replacement interface").unwrap(),
                1 => std::fs::write(path.with_extension("hi.packages"), replacement_packages)
                    .unwrap(),
                _ => std::fs::write(
                    path.with_extension("hi.requirements"),
                    &replacement_requirements,
                )
                .unwrap(),
            }
            assert!(
                CapturedValueInterfaceOutput::capture(&path)
                    .unwrap()
                    .certify([1; 32], owner, Some(seals()))
                    .is_err(),
                "changed component {changed} must not be certified by the old receipt"
            );
        }
    }

    #[test]
    fn checked_value_capture_refuses_raw_bytes_without_original_certificate() {
        let owner = tidepool_repr::SessionModule::val(tidepool_repr::Generation(3));
        let bytes: Arc<[u8]> = Arc::from(&b"raw interface"[..]);
        let raw = CheckedValueInputs::capture_raw(vec![(owner, bytes.clone())]).unwrap();
        assert!(raw.certified_artifacts().is_empty());
        assert!(matches!(
            raw.baseline[0],
            super::CapturedValueInterface::Raw(_)
        ));
        assert!(CheckedValueInputs::capture_checked(vec![(owner, bytes)], &[]).is_err());
        assert!(CheckedValueInputs::capture_checked(Vec::new(), &[]).is_ok());
    }

    #[test]
    fn failed_checked_inputs_retain_sealed_and_observed_bytes_after_owner_drop() {
        let owner = tidepool_repr::SessionModule::val(tidepool_repr::Generation(3));
        let inputs = CheckedValueInputs::capture_raw(vec![(owner, Arc::from(&b"sealed"[..]))])
            .expect("capture exact input");
        std::fs::write(inputs.root().join(owner.relative_hi_path()), b"edited")
            .expect("alter observed file");
        std::fs::write(inputs.root().join("unselected.hi"), b"unselected")
            .expect("unselected directory member");
        let retained = tempfile::tempdir().expect("retained diagnostic directory");
        inputs
            .retain_diagnostics(retained.path())
            .expect("retain checked inputs");
        drop(inputs);
        let saved = retained.path().join("checked-value-inputs");
        assert_eq!(
            std::fs::read(saved.join("expected").join(owner.relative_hi_path())).unwrap(),
            b"sealed"
        );
        assert_eq!(
            std::fs::read(saved.join("observed").join(owner.relative_hi_path())).unwrap(),
            b"edited"
        );
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(saved.join("inputs.json")).unwrap()).unwrap();
        assert_eq!(manifest.as_array().unwrap().len(), 1);
        assert_ne!(
            manifest[0]["expected_sha256"],
            manifest[0]["observed_sha256"]
        );
        assert!(!saved.join("expected/unselected.hi").exists());
    }

    #[test]
    fn completed_prefix_snapshots_keep_order_without_copying_historical_links() {
        #[derive(Debug)]
        struct Link {
            ordinal: usize,
            copies: Arc<AtomicUsize>,
        }
        impl Clone for Link {
            fn clone(&self) -> Self {
                self.copies.fetch_add(1, Ordering::Relaxed);
                Self {
                    ordinal: self.ordinal,
                    copies: self.copies.clone(),
                }
            }
        }
        let copies = Arc::new(AtomicUsize::new(0));
        let mut prefix = CheckedPrefixSequence::new();
        let mut snapshots = Vec::new();
        for ordinal in 0..100 {
            let mut next = prefix.clone();
            next.push(Link {
                ordinal,
                copies: copies.clone(),
            });
            assert_eq!(prefix.len(), ordinal);
            assert!(prefix.get(ordinal).is_none());
            prefix = next;
            if [1, 10, 100].contains(&prefix.len()) {
                snapshots.push(prefix.clone());
            }
        }
        for snapshot in snapshots {
            assert_eq!(
                snapshot.iter().map(|link| link.ordinal).collect::<Vec<_>>(),
                (0..snapshot.len()).collect::<Vec<_>>()
            );
            for ordinal in 0..snapshot.len() {
                assert_eq!(snapshot.get(ordinal).unwrap().ordinal, ordinal);
                assert!(std::ptr::eq(
                    snapshot.get(ordinal).unwrap(),
                    prefix.get(ordinal).unwrap()
                ));
            }
        }
        assert_eq!(
            copies.load(Ordering::Relaxed),
            0,
            "snapshot append copied historical proof links"
        );
    }
}

#[cfg(test)]
pub(crate) fn fixture_checked_signature(
    bytes: &[u8],
) -> Result<ExactCheckedSignature, CompileError> {
    decode_signature(&decode(bytes)?)
}

fn decode_expression_lift(expression: &Value) -> Result<CheckedExpressionLift, CompileError> {
    Ok(match string(&row(expression, 4)?[1])? {
        "pure" => CheckedExpressionLift::Pure,
        "effectful" => CheckedExpressionLift::Effectful,
        _ => return Err(failure("sealed expression has an unknown lift")),
    })
}
