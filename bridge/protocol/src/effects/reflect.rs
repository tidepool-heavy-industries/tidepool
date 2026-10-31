//! The calling actor's own recent conversation turns.
//!
//! Only the caller's conversation. The verb takes no actor, thread, or path
//! argument, so there is nothing to widen: an actor can read what it said and
//! was told, and cannot reach another actor's history or an arbitrary file.
//!
//! The wire types are generated into `tidepool-bridge-effects`, so the Rust
//! struct the actor kernel fills and the Haskell record an author reads are
//! one declaration.

use crate::hs::HsType;
use crate::schema::{
    Arg, Effect, HandlingClass, Helper, HelperBody, JsonInstance, Polymorphism, RecordField,
    RustBinding, SumVariant, TypeDef, TypeShape, VariantFields, Verb, WireDerive, WireDerives,
};

const WIRE: WireDerives = WireDerives(&[
    WireDerive::ToHaskell,
    WireDerive::Clone,
    WireDerive::Debug,
    WireDerive::PartialEq,
    WireDerive::Eq,
]);

/// The Reflect effect, completely.
#[must_use]
pub fn reflect() -> Effect {
    Effect {
        name: "Reflect",
        authored_surface: crate::schema::AuthoredSurface::All,
        handler: "ReflectDecodeHandler",
        handler_module: "reflect",
        req_enum: "ReflectReq",
        decl_fn: "reflect_decl",
        description: &[
            "Read your own recent conversation as data. `reflect n` returns your latest ",
            "n turns including the active turn, oldest first, each carrying the recorded ",
            "messages, tool calls and tool results that belong to it. `turnState` records ",
            "response progress independently of optional timestamps; pending results ",
            "are never invented. Fewer than n ",
            "turns returns the ones that exist and `n <= 0` returns none. It reads only the caller's own ",
            "conversation — there is no argument naming another actor or a file. ",
            "`Left ReflectUnbound` means this context has no bound conversation to ",
            "read, which an operator proxy and a recreated host both are; the root's ",
            "conversation is never substituted for a caller's. Because it is an ",
            "ordinary effect, an authored function can fetch its own recent context ",
            "once and reuse it across a whole sequence of later calls.",
        ],
        prompt_card: None,
        type_params: &[],
        default_row_args: &[],
        extra_imports: &[],
        type_defs: vec![
            TypeDef {
                structural_display: false,
                name: "ResultReference",
                wire_rust: Some("RfResultReference"),
                haskell_module: None,
                shape: TypeShape::Record {
                    fields: vec![
                        field("resultRun", "run", HsType::Text),
                        field("resultActor", "actor", HsType::Text),
                        field("resultIncarnation", "incarnation", HsType::Text),
                        field("resultRequest", "request", HsType::Text),
                        field("resultCall", "call", HsType::Text),
                    ],
                },
                json: JsonInstance::Generic,
                derives: WireDerives(&[
                    WireDerive::ToHaskell,
                    WireDerive::FromHaskell,
                    WireDerive::Clone,
                    WireDerive::Debug,
                    WireDerive::PartialEq,
                    WireDerive::Eq,
                ]),
                domain: None,
                doc: &[
                    "Exact retained operation identity. Reading still requires the caller's current conversation ownership.",
                ],
            },
            TypeDef {
                structural_display: false,
                name: "ResultInspectionError",
                wire_rust: Some("RfResultError"),
                haskell_module: None,
                shape: TypeShape::Sum {
                    variants: vec![
                        SumVariant {
                            ctor: "ResultUnbound",
                            fields: positional_fields![],
                            doc: &[],
                        },
                        SumVariant {
                            ctor: "ResultMissing",
                            fields: positional_fields![],
                            doc: &[],
                        },
                        SumVariant {
                            ctor: "ResultUnauthorized",
                            fields: positional_fields![],
                            doc: &[],
                        },
                        SumVariant {
                            ctor: "ResultUnreadable",
                            fields: positional_fields![HsType::Text],
                            doc: &[],
                        },
                    ],
                },
                json: JsonInstance::None,
                derives: WIRE,
                domain: None,
                doc: &[
                    "Missing data, inaccessible storage and refused ownership are separate observations.",
                ],
            },
            TypeDef {
                structural_display: false,
                name: "ConversationRole",
                wire_rust: Some("RfRole"),
                haskell_module: None,
                shape: TypeShape::Sum {
                    variants: ["RoleSystem", "RoleDeveloper", "RoleUser", "RoleAssistant"]
                        .into_iter()
                        .map(|ctor| SumVariant {
                            ctor,
                            fields: VariantFields::Positional(Vec::new()),
                            doc: &[],
                        })
                        .collect(),
                },
                json: JsonInstance::None,
                derives: WIRE,
                domain: None,
                doc: &["Who authored a message, as the provider recorded it."],
            },
            TypeDef {
                structural_display: false,
                name: "TurnItem",
                wire_rust: Some("RfTurnItem"),
                haskell_module: None,
                shape: TypeShape::Sum {
                    variants: vec![
                        SumVariant {
                            ctor: "TurnMessage",
                            fields: positional_fields![
                                HsType::Named("ConversationRole"),
                                HsType::Text,
                            ],
                            doc: &["One message and its author."],
                        },
                        SumVariant {
                            ctor: "TurnToolCall",
                            fields: positional_fields![HsType::Text, HsType::Text, HsType::Text],
                            doc: &[
                                "Call identity, tool name, and the arguments as the provider",
                                "recorded them. The arguments are the provider's own JSON text.",
                            ],
                        },
                        SumVariant {
                            ctor: "TurnToolResult",
                            fields: positional_fields![HsType::Text, HsType::Text],
                            doc: &[
                                "The call identity its `TurnToolCall` carries, and the output",
                                "that call produced.",
                            ],
                        },
                    ],
                },
                json: JsonInstance::None,
                derives: WIRE,
                domain: None,
                doc: &[
                    "One item inside a turn. A call and its result are separate items",
                    "sharing one call identity, so a reader can rejoin the pair.",
                ],
            },
            TypeDef {
                structural_display: false,
                name: "ConversationTurnState",
                wire_rust: Some("RfTurnState"),
                haskell_module: None,
                shape: TypeShape::Sum {
                    variants: vec![
                        SumVariant {
                            ctor: "TurnInProgress",
                            fields: VariantFields::Positional(Vec::new()),
                            doc: &[],
                        },
                        SumVariant {
                            ctor: "TurnCompleted",
                            fields: positional_fields![HsType::maybe(HsType::Text)],
                            doc: &["The exact provider response identity, when recorded."],
                        },
                        SumVariant {
                            ctor: "TurnInterrupted",
                            fields: VariantFields::Positional(Vec::new()),
                            doc: &[],
                        },
                        SumVariant {
                            ctor: "TurnUnknown",
                            fields: VariantFields::Positional(Vec::new()),
                            doc: &[],
                        },
                    ],
                },
                json: JsonInstance::None,
                derives: WIRE,
                domain: None,
                doc: &[
                    "Recorded model-response progress, independent of timestamps.",
                    "TurnUnknown means retained history lacks a response observation.",
                    "TurnCompleted describes the response; a tool result may still be pending.",
                ],
            },
            TypeDef {
                structural_display: false,
                name: "TurnObservation",
                wire_rust: Some("RfTurnObservation"),
                haskell_module: None,
                shape: TypeShape::Record {
                    fields: vec![
                        field("observationEventId", "event_id", HsType::Int),
                        field(
                            "observationProvider",
                            "provider",
                            HsType::maybe(HsType::Text),
                        ),
                        field("observationModel", "model", HsType::maybe(HsType::Text)),
                        field(
                            "observationInputTokens",
                            "input_tokens",
                            HsType::maybe(HsType::Int),
                        ),
                        field(
                            "observationCachedTokens",
                            "cached_tokens",
                            HsType::maybe(HsType::Int),
                        ),
                        field(
                            "observationOutputTokens",
                            "output_tokens",
                            HsType::maybe(HsType::Int),
                        ),
                        field(
                            "observationReasoningTokens",
                            "reasoning_tokens",
                            HsType::maybe(HsType::Int),
                        ),
                        field(
                            "observationDurationMs",
                            "duration_ms",
                            HsType::maybe(HsType::Int),
                        ),
                    ],
                },
                json: JsonInstance::None,
                derives: WIRE,
                domain: None,
                doc: &[
                    "Exact retained transport event, addressed by turn identity and event ID. Missing counters remain unknown. Output includes reasoning; do not add them. Duration is monotonic transport elapsed time including queue and authentication.",
                ],
            },
            TypeDef {
                structural_display: false,
                name: "ConversationTurn",
                wire_rust: Some("RfConversationTurn"),
                haskell_module: None,
                shape: TypeShape::Record {
                    fields: vec![
                        field("turnIdentity", "identity", HsType::Text),
                        field("turnState", "state", HsType::Named("ConversationTurnState")),
                        field(
                            "turnObservations",
                            "observations",
                            HsType::list(HsType::Named("TurnObservation")),
                        ),
                        field("turnStartedAt", "started_at", HsType::maybe(HsType::Text)),
                        field(
                            "turnCompletedAt",
                            "completed_at",
                            HsType::maybe(HsType::Text),
                        ),
                        field(
                            "turnItems",
                            "items",
                            HsType::list(HsType::Named("TurnItem")),
                        ),
                    ],
                },
                json: JsonInstance::None,
                derives: WIRE,
                domain: None,
                doc: &[
                    "One runtime request in recorded order, with its exact provider response",
                    "identity when available. Timestamps may be absent in every state;",
                    "only recorded items are returned.",
                ],
            },
            TypeDef {
                structural_display: false,
                name: "ReflectError",
                wire_rust: Some("RfError"),
                haskell_module: None,
                shape: TypeShape::Sum {
                    variants: vec![
                        SumVariant {
                            ctor: "ReflectUnbound",
                            fields: VariantFields::Positional(Vec::new()),
                            doc: &[
                                "This context has no bound conversation to read. Another",
                                "conversation is never read in its place.",
                            ],
                        },
                        SumVariant {
                            ctor: "ReflectUnreadable",
                            fields: positional_fields![HsType::Text],
                            doc: &["The bound conversation exists but could not be read."],
                        },
                    ],
                },
                json: JsonInstance::None,
                derives: WIRE,
                domain: None,
                doc: &["Why a caller's own conversation could not be returned."],
            },
        ],
        external_types: &[],
        errors: None,
        verbs: vec![
            Verb {
                ctor: "ReflectResultWith",
                method: "reflect_result_with",
                args: vec![Arg {
                    name: "reference",
                    ty: HsType::Named("ResultReference"),
                    rust: RustBinding::HaskellValue,
                }],
                ret: HsType::either(HsType::Named("ResultInspectionError"), HsType::Value),
                errors: None,
                handling: HandlingClass::Actor,
            },
            Verb {
                ctor: "ReflectWith",
                method: "reflect_with",
                args: vec![Arg {
                    name: "count",
                    ty: HsType::Int,
                    rust: RustBinding::Path("i64"),
                }],
                ret: HsType::Either(
                    Box::new(HsType::Named("ReflectError")),
                    Box::new(HsType::list(HsType::Named("ConversationTurn"))),
                ),
                errors: None,
                handling: HandlingClass::Actor,
            },
        ],
        helpers: vec![
            Helper {
                name: "inspectResult",
                ctor: Some("ReflectResultWith"),
                substrate: false,
                doc: &[
                    "Read canonical JSON from this exact retained operation without executing its handler again. Bind the result and select or display it.",
                ],
                body: HelperBody::Pointfree,
            },
            Helper {
                name: "reflect",
                ctor: Some("ReflectWith"),
                substrate: false,
                doc: &[
                    "`reflect n` reads your OWN latest n conversation turns including the active",
                    "turn, oldest first, each carrying recorded messages, tool calls and tool",
                    "results. `turnState` distinguishes progress from missing timestamps; pending",
                    "tool results are never invented. Fewer than n turns returns the ones that exist,",
                    "and `n <= 0` returns none.",
                    "Natural spelling: `Right recent <- reflect 5`. `Left ReflectUnbound`",
                    "means this context has no conversation of its own — no other actor's is",
                    "returned in its place. Bind the result once and reuse it across the",
                    "calls that need it rather than reading it again per call.",
                ],
                body: HelperBody::Pointfree,
            },
        ],
        polymorphism: Polymorphism::None,
        generated_handler: false,
        handler_execution: crate::schema::HandlerExecution::Immediate,
        caller_principal: false,
    }
}

fn field(hs_name: &'static str, rust_name: &'static str, ty: HsType) -> RecordField {
    RecordField {
        hs_name,
        rust_name,
        ty,
        doc: &[],
    }
}
