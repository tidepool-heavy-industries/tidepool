//! Model-free checks of authored Exomonad recipes. Installed only by `exomonad check`.

use crate::hs::HsType;
use crate::schema::{
    Arg, Effect, HandlingClass, JsonInstance, Polymorphism, RustBinding, SumVariant, TypeDef,
    TypeShape, Verb, WireDerive, WireDerives,
};

fn actor() -> HsType {
    HsType::Tuple(vec![HsType::Text, HsType::Int, HsType::Int])
}

fn verb(
    ctor: &'static str,
    method: &'static str,
    args: Vec<(&'static str, HsType)>,
    ret: HsType,
) -> Verb {
    Verb {
        ctor,
        method,
        args: args
            .into_iter()
            .map(|(name, ty)| Arg {
                name,
                ty,
                rust: if name == "actor" {
                    RustBinding::Path("(String, i64, i64)")
                } else {
                    RustBinding::Derived
                },
            })
            .collect(),
        ret,
        errors: None,
        handling: HandlingClass::RecipeCheck,
    }
}

#[must_use]
pub fn recipe_check() -> Effect {
    Effect {
        name: "RecipeCheck",
        authored_surface: crate::schema::AuthoredSurface::OPAQUE,
        handler: "RecipeCheckHandler",
        handler_module: "recipe_check",
        req_enum: "RecipeCheckReq",
        decl_fn: "recipe_check_decl",
        description: &[
            "Isolated, model-free resident recipe checks; unavailable to ordinary actors.",
        ],
        prompt_card: None,
        type_params: &[],
        default_row_args: &[],
        extra_imports: &[],
        type_defs: vec![TypeDef {
            name: "RecipeTurnResult",
            wire_rust: Some("RecipeTurnResult"),
            haskell_module: None,
            structural_display: false,
            shape: TypeShape::Sum {
                variants: vec![
                    SumVariant {
                        ctor: "RecipeCommitted",
                        fields: positional_fields![HsType::Value],
                        doc: &["The notebook action returned normally."],
                    },
                    SumVariant {
                        ctor: "RecipeReplied",
                        fields: positional_fields![HsType::Value],
                        doc: &["A terminal reply ended the action before it returned."],
                    },
                    SumVariant {
                        ctor: "RecipeRejected",
                        fields: positional_fields![HsType::Text],
                        doc: &["The notebook rejected the submitted cell."],
                    },
                    SumVariant {
                        ctor: "RecipeIncomplete",
                        fields: positional_fields![HsType::Text],
                        doc: &["No commitment, reply, or rejection was established."],
                    },
                ],
            },
            json: JsonInstance::None,
            derives: WireDerives(&[WireDerive::ToHaskell, WireDerive::Clone, WireDerive::Debug]),
            domain: None,
            doc: &["The checked actor's outcome, classified before rendering its receipt."],
        }],
        external_types: &[],
        errors: None,
        verbs: vec![
            verb("RecipeRoot", "root", vec![], actor()),
            verb(
                "RecipeTurn",
                "turn",
                vec![("actor", actor()), ("source", HsType::Text)],
                HsType::Named("RecipeTurnResult"),
            ),
            verb(
                "RecipeActivation",
                "activation",
                vec![],
                HsType::Tuple(vec![
                    actor(),
                    HsType::Tuple(vec![
                        HsType::Text,
                        HsType::Text,
                        HsType::maybe(HsType::Text),
                    ]),
                ]),
            ),
            verb(
                "RecipeGit",
                "git",
                vec![
                    ("actor", actor()),
                    ("arguments", HsType::list(HsType::Text)),
                ],
                HsType::Text,
            ),
            verb(
                "RecipeWrite",
                "write",
                vec![
                    ("actor", actor()),
                    ("path", HsType::Text),
                    ("contents", HsType::Text),
                ],
                HsType::Unit,
            ),
            verb(
                "RecipeRead",
                "read",
                vec![("actor", actor()), ("path", HsType::Text)],
                HsType::Text,
            ),
            verb("RecipePresent", "present", vec![], HsType::Text),
            verb(
                "RecipeNotPresented",
                "not_presented",
                vec![("reason", HsType::Text)],
                HsType::Text,
            ),
            verb(
                "RecipeUnconfirmed",
                "unconfirmed",
                vec![("reason", HsType::Text)],
                HsType::Text,
            ),
            verb(
                "RecipeAssert",
                "assert",
                vec![("name", HsType::Text), ("holds", HsType::Bool)],
                HsType::Unit,
            ),
            verb("RecipeRestart", "restart", vec![], HsType::Text),
        ],
        helpers: vec![],
        polymorphism: Polymorphism::None,
        generated_handler: false,
        handler_execution: crate::schema::HandlerExecution::Immediate,
        caller_principal: false,
    }
}
