//! Generator: the `EffectDecl` builder, emitted into `tidepool-mcp`.
//!
//! Replaces what `effect_decl_projection!` expands today. The VALUE it builds
//! must be identical field for field — the assembled `Tidepool.Effects` source
//! is content-addressed as a compile-cache key, so a changed byte here
//! invalidates every cached compile for every user.

use super::{header, index_body, module_name, rust_string_literal, GeneratedFile};
use crate::schema::Effect;

/// Where this effect's decl module lives, relative to the workspace root.
#[must_use]
pub fn path(e: &Effect) -> String {
    format!("bridge/mcp/src/generated/{}.rs", module_name(e))
}

/// The `mod`-index for the generated decl modules.
#[must_use]
pub fn module_index(effects: &[Effect]) -> GeneratedFile {
    let mut contents = index_body(
        "Generated effect declarations",
        &effects.iter().map(module_name).collect::<Vec<_>>(),
        true,
    );
    let mut imports: std::collections::BTreeSet<_> = effects
        .iter()
        .flat_map(|effect| {
            effect
                .external_types
                .iter()
                .filter_map(|reference| reference.core_import())
        })
        .collect();
    if effects
        .iter()
        .flat_map(|effect| &effect.type_defs)
        .any(|definition| definition.structural_display)
    {
        imports.insert(
            "import Tidepool.Inspection.Display (Display(displayTree), genericDisplayTree)"
                .to_owned(),
        );
    }
    contents.push_str(&format!(
        "\npub(crate) const MODEL_FAMILY_VOCABULARY: &str = {};\n",
        rust_string_literal(&crate::actor_profiles::family_vocabulary())
    ));
    contents.push_str("\npub(crate) const CORE_IMPORTS: &[&str] = &[\n");
    for import in imports {
        contents.push_str(&format!("    {},\n", rust_string_literal(&import)));
    }
    contents.push_str("];\n");
    contents.push_str("\n/// Every schema-owned Haskell effect declaration.\n");
    contents.push_str("pub(crate) fn schema_decls() -> Vec<crate::EffectDecl> {\n");
    contents.push_str("    vec![\n");
    for effect in effects {
        contents.push_str(&format!("        {}(),\n", effect.decl_fn));
    }
    contents.push_str("    ]\n}\n");
    contents.push_str("\n/// Effects with an explicitly curated authored vocabulary.\n");
    let curated: Vec<_> = effects
        .iter()
        .filter(|effect| !matches!(effect.authored_surface, crate::schema::AuthoredSurface::All))
        .map(|effect| rust_string_literal(effect.name))
        .collect();
    contents.push_str("pub(crate) const CURATED_EFFECTS: &[&str] = &[\n");
    for name in curated {
        contents.push_str(&format!("    {name},\n"));
    }
    contents.push_str("];\n");
    contents.push_str("\n/// Hidden names grouped by their owning effect.\n");
    contents.push_str("pub(crate) const AUTHORED_HIDDEN_BY_EFFECT: &[(&str, &[&str])] = &[\n");
    for effect in effects
        .iter()
        .filter(|effect| !matches!(effect.authored_surface, crate::schema::AuthoredSurface::All))
    {
        let mut hidden = Vec::new();
        for type_def in &effect.type_defs {
            if !effect.authored_surface.includes_type_def(type_def.name) {
                hidden.extend(type_def.surface_names());
            }
        }
        for verb in &effect.verbs {
            if !effect.authored_surface.includes_verb(verb.ctor) {
                hidden.push(verb.ctor);
            }
        }
        for helper in &effect.helpers {
            if !effect.authored_surface.includes_helper(helper.name) {
                hidden.push(helper.name);
            }
        }
        let hidden: Vec<_> = hidden.into_iter().map(rust_string_literal).collect();
        let compact_entry = format!(
            "    ({}, &[{}]),\n",
            rust_string_literal(effect.name),
            hidden.join(", ")
        );
        let compact_hidden = format!("&[{}]", hidden.join(", "));
        // rustfmt applies its 60-column call-width heuristic to the tuple
        // expression (the four-column array indent is outside that width).
        // Emit the compact form exactly when rustfmt will preserve it.
        if compact_entry.trim().len() < 64 {
            contents.push_str(&compact_entry);
        } else if compact_hidden.len() < 64 {
            contents.push_str("    (\n");
            contents.push_str(&format!("        {},\n", rust_string_literal(effect.name)));
            contents.push_str(&format!("        &[{}],\n", hidden.join(", ")));
            contents.push_str("    ),\n");
        } else {
            contents.push_str("    (\n");
            contents.push_str(&format!("        {},\n", rust_string_literal(effect.name)));
            contents.push_str("        &[\n");
            for name in hidden {
                contents.push_str(&format!("            {name},\n"));
            }
            contents.push_str("        ],\n");
            contents.push_str("    ),\n");
        }
    }
    contents.push_str("];\n");
    contents.push_str("\n/// Import items that hide complete private data declarations.\n");
    contents.push_str("pub(crate) const AUTHORED_HIDING_IMPORTS: &[&str] = &[\n");
    for effect in effects {
        for type_def in &effect.type_defs {
            if !effect.authored_surface.includes_type_def(type_def.name) {
                contents.push_str(&format!(
                    "    {},\n",
                    rust_string_literal(&format!("{}(..)", type_def.name))
                ));
            }
        }
        for verb in &effect.verbs {
            if !effect.authored_surface.includes_verb(verb.ctor) {
                contents.push_str(&format!("    {},\n", rust_string_literal(verb.ctor)));
            }
        }
        for helper in &effect.helpers {
            if !effect.authored_surface.includes_helper(helper.name) {
                contents.push_str(&format!("    {},\n", rust_string_literal(helper.name)));
            }
        }
    }
    contents.push_str("];\n");
    contents.push_str("\n/// Capability types reimported without constructors into Authored.\n");
    let abstract_types: Vec<_> = effects
        .iter()
        .flat_map(|effect| effect.authored_surface.abstract_types())
        .map(|name| rust_string_literal(name))
        .collect();
    let compact = format!(
        "pub(crate) const AUTHORED_ABSTRACT_TYPES: &[&str] = &[{}];",
        abstract_types.join(", ")
    );
    if compact.len() <= 100 {
        contents.push_str(&compact);
        contents.push('\n');
    } else {
        contents.push_str("pub(crate) const AUTHORED_ABSTRACT_TYPES: &[&str] = &[\n");
        for name in abstract_types {
            contents.push_str(&format!("    {name},\n"));
        }
        contents.push_str("];\n");
    }
    contents.push_str("\npub(crate) fn operation_documentation(\n    type_name: &str,\n) -> Option<Vec<crate::EffectOperationDocumentation>> {\n    Some(match type_name {\n");
    for effect in effects {
        contents.push_str(&format!(
            "        {} => vec![\n",
            rust_string_literal(effect.name)
        ));
        for (verb, signature) in effect.verbs.iter().zip(effect.constructor_signatures()) {
            if effect.authored_surface.includes_verb(verb.ctor) {
                contents.push_str(&format!("            crate::EffectOperationDocumentation {{ name: {}.into(), signature: {}.into(), contract: vec![], source: None, examples: vec![] }},\n", rust_string_literal(verb.ctor), rust_string_literal(&signature)));
            }
        }
        for helper in effect.helpers.iter().filter(|helper| {
            !helper.substrate && effect.authored_surface.includes_helper(helper.name)
        }) {
            contents.push_str(&format!("            crate::EffectOperationDocumentation {{ name: {}.into(), signature: {}.into(), contract: vec![{}], source: None, examples: vec![] }},\n", rust_string_literal(helper.name), rust_string_literal(&helper.signature(effect)), helper.doc.iter().map(|line| format!("{}.into()", rust_string_literal(line))).collect::<Vec<_>>().join(", ")));
        }
        if effect.name == "Commands" {
            for operation in crate::effects::commands::companion_operations() {
                contents.push_str(&format!("            crate::EffectOperationDocumentation {{ name: {}.into(), signature: {}.into(), contract: vec![{}], source: Some({}.into()), examples: vec![{}] }},\n", rust_string_literal(operation.name), rust_string_literal(&operation.signature()), operation.contract.iter().map(|line| format!("{}.into()", rust_string_literal(line))).collect::<Vec<_>>().join(", "), rust_string_literal(operation.source), operation.examples.iter().map(|example| format!("{}.into()", rust_string_literal(example))).collect::<Vec<_>>().join(", ")));
            }
        }
        contents.push_str("        ],\n");
    }
    contents.push_str("        _ => return None,\n    })\n}\n");
    GeneratedFile {
        path: "bridge/mcp/src/generated/mod.rs".to_string(),
        contents,
    }
}

/// The whole generated decl file for one effect.
#[must_use]
pub fn file(e: &Effect) -> GeneratedFile {
    GeneratedFile {
        path: path(e),
        contents: body(e),
    }
}

fn slice_literal(items: &[String], indent: &str) -> String {
    if items.is_empty() {
        return "&[]".to_string();
    }
    let mut out = String::from("&[\n");
    for i in items {
        out.push_str(indent);
        out.push_str("    ");
        out.push_str(&rust_string_literal(i));
        out.push_str(",\n");
    }
    out.push_str(indent);
    out.push(']');
    out
}

fn body(e: &Effect) -> String {
    let mut out = header("//! ", &format!("`{}` effect declaration", e.name));
    out.push('\n');

    out.push_str(&format!(
        "/// The `{}` effect's static Haskell-side metadata.\n",
        e.name
    ));
    out.push_str("#[must_use]\n");
    out.push_str(&format!("pub fn {}() -> crate::EffectDecl {{\n", e.decl_fn));
    out.push_str("    crate::EffectDecl {\n        model_permission: None,\n");
    out.push_str(&format!(
        "        type_name: {},\n",
        rust_string_literal(e.name)
    ));
    out.push_str(&format!(
        "        description: {},\n",
        rust_string_literal(&e.description_text())
    ));
    match e.prompt_card_text() {
        Some(pc) => out.push_str(&format!(
            "        prompt_card: Some({}),\n",
            rust_string_literal(&pc)
        )),
        None => out.push_str("        prompt_card: None,\n"),
    }
    out.push_str(&format!(
        "        constructors: {},\n",
        slice_literal(&e.constructor_signatures(), "        ")
    ));
    out.push_str(&format!(
        "        type_defs: {},\n",
        slice_literal(&e.type_def_texts(), "        ")
    ));
    let imports: Vec<String> = e.extra_imports.iter().map(|s| (*s).to_string()).collect();
    out.push_str(&format!(
        "        extra_imports: {},\n",
        slice_literal(&imports, "        ")
    ));
    if e.helpers.is_empty() {
        out.push_str("        helpers: &[],\n");
    } else {
        out.push_str("        helpers: &[\n");
        for helper in &e.helpers {
            out.push_str(&format!(
                "            crate::effect_defs::helper_decl!(@ Some({}), {}, {{ raw [{}] }}),\n",
                rust_string_literal(helper.name),
                if helper.substrate {
                    "Substrate"
                } else {
                    "Public"
                },
                rust_string_literal(&helper.render(e)),
            ));
        }
        out.push_str("        ],\n");
    }
    let tps: Vec<String> = e
        .type_params
        .iter()
        .copied()
        .map(crate::schema::TypeParam::render)
        .collect();
    out.push_str(&format!(
        "        type_params: {},\n",
        slice_literal(&tps, "        ")
    ));
    let dra: Vec<String> = e
        .default_row_args
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    out.push_str(&format!(
        "        default_row_args: {},\n",
        slice_literal(&dra, "        ")
    ));
    out.push_str("    }\n");
    out.push_str("}\n");
    out
}
