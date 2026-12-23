//! Frontend-neutral mechanics for a resident Haskell workbench.
//!
//! This module owns the pieces every resident frontend needs before it can
//! apply its own policy: compiler-prepared cell requests, operator command tokenization,
//! and prefix-preserving ordered execution. It deliberately does not know
//! about MCP response shapes, actor conversations, effect settlement, or
//! presentation.

use std::future::Future;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::turn::CellSourceSpan;
use super::{
    assemble_bind_module, assemble_opaque_expression_module, insert_preamble_imports,
    ExpressionLift, TemplateSelector, TurnTemplate, DECL_TEMPLATE_SOURCE,
};

/// Normalize the one extra JSON-string layer some MCP clients apply to a
/// structured tool argument. Plain strings remain strings unless they parse
/// as a complete JSON object, array, or quoted JSON string. Numeric and
/// boolean-looking strings remain text.
#[must_use]
pub fn normalize_workbench_input(value: &serde_json::Value) -> serde_json::Value {
    let serde_json::Value::String(encoded) = value else {
        return value.clone();
    };
    match serde_json::from_str::<serde_json::Value>(encoded) {
        Ok(
            decoded @ (serde_json::Value::Object(_)
            | serde_json::Value::Array(_)
            | serde_json::Value::String(_)),
        ) => decoded,
        _ => value.clone(),
    }
}

pub fn escape_workbench_haskell_string(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\n' => output.push_str("\\n"),
            '\t' => output.push_str("\\t"),
            '\r' => output.push_str("\\r"),
            character if character.is_control() => {
                output.push_str(&format!("\\x{:x}\\&", character as u32));
            }
            character => output.push(character),
        }
    }
    output
}

/// Opaque, stable identity of one authenticated hosted workbench call.
///
/// The transport hashes structured execution coordinates into this value; no
/// behavior parses the rendered digest back into authority or control flow.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct WorkbenchExecutionId(String);

impl WorkbenchExecutionId {
    #[must_use]
    pub fn from_digest(digest: [u8; 16]) -> Self {
        Self(format!("exec-{}", hex_bytes(&digest)))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for WorkbenchExecutionId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut rendered = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        rendered.push(HEX[usize::from(byte >> 4)] as char);
        rendered.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    rendered
}

/// Stable coordinate of one effect boundary within a hosted input unit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchOperationId {
    pub execution: WorkbenchExecutionId,
    pub input_unit_index: usize,
    pub effect_ordinal: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchOperationDisposition {
    /// The owner reserved state whose publication is coupled to the input
    /// unit's commit boundary (currently an applicative unfold frontier).
    Prepared,
    /// The invocation read a snapshot without publishing a mutation.
    Read,
    /// The invocation staged a mutation for its enclosing Store transaction.
    /// Cell return, failure, and cancellation never promote this receipt.
    Staged,
    Committed,
    Rejected,
    /// The effect owner failed after dispatch without proving whether its
    /// mutation crossed the commit point. Retrying the enclosing hosted call
    /// returns this receipt rather than guessing and running the unit again.
    Unknown,
}

/// Which layer produced an item's failure, kept as data instead of leaving a
/// reader to infer it from `output`'s prose.
///
/// `Compile` is a GHC cell/declaration rejection before the program runs.
/// `Effect` covers an effect that itself failed, or a unit that ended before
/// every effect it started crossed its commit point (an incomplete fork-group
/// admission, a handler failure).
/// `Install` means this prepared program was rejected while being parsed,
/// linked, natively compiled, admitted, or installed, before that program
/// ran. Earlier input units may already have committed effects; their
/// receipts remain authoritative.
/// `Observation` is narrower and more reassuring than either: every effect
/// this unit ran already committed, and only materializing the result
/// afterward failed — a bound name, if any, is sound and the failure is
/// about display, not about what happened.
///
/// `None` on the receipt (not a variant here) covers an ordinary
/// program-language fault that never reached either boundary (a pattern
/// match failure, a case trap), and any failure this classification does
/// not yet cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchFailureLayer {
    Compile,
    Effect,
    Install,
    Observation,
}

/// Actor-issued display identity and currently available expansion keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchDisplayPage {
    pub identity: (i64, i64, i64),
    pub text: String,
    pub expansions: Vec<(i64, String)>,
    /// A legacy custom renderer omitted detail that cannot be expanded.
    #[serde(default)]
    pub unavailable: bool,
}

/// A reference to the one durable actor-output row committed by the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActorOutputReference {
    pub run: String,
    pub sequence: i64,
}

/// A published page always refers to the same durable row as actor history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchDisplayOutput {
    #[serde(flatten)]
    pub page: WorkbenchDisplayPage,
    pub output: ActorOutputReference,
}

impl std::ops::Deref for WorkbenchDisplayOutput {
    type Target = WorkbenchDisplayPage;

    fn deref(&self) -> &Self::Target {
        &self.page
    }
}

/// The exact issued page, including retries whose Store outcome is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchDisplayPublicationIdentity {
    pub display: (i64, i64, i64),
    pub page_ordinal: u64,
}

/// Publication state at the operation's terminal snapshot. A later Store
/// reconciliation updates retained publication state and history, never this
/// already-delivered execution receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WorkbenchDisplayPublication {
    Pending {
        publication: WorkbenchDisplayPublicationIdentity,
    },
    Unconfirmed {
        publication: WorkbenchDisplayPublicationIdentity,
        detail: String,
    },
    Published {
        publication: WorkbenchDisplayPublicationIdentity,
        output: ActorOutputReference,
    },
    Refused {
        publication: WorkbenchDisplayPublicationIdentity,
        detail: String,
    },
}

/// One effect boundary observed while evaluating an input unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchOperationReceipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<WorkbenchDisplayOutput>,
    /// Every submitted display retains its page identity even if cancellation
    /// freezes this receipt before publication completes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_publication: Option<WorkbenchDisplayPublication>,
    pub id: WorkbenchOperationId,
    /// Open effect rows make the operation vocabulary extensible. This name
    /// is diagnostic metadata only and never drives behavior.
    pub effect: String,
    pub disposition: WorkbenchOperationDisposition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchTerminalTransfer {
    CommandBackgrounded,
    ReplyAccepted,
    CancellationAcknowledged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchItemStatus {
    Committed,
    /// Execution ended before returning; recovery bindings may still be installed.
    Stopped,
    Diagnostic,
    Rejected,
    NotRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchCellItemKind {
    Declaration,
    Statement,
    Expression,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchCellSourceItem {
    pub ordinal: usize,
    pub kind: WorkbenchCellItemKind,
    pub span: CellSourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum WorkbenchPresentationOutcome {
    Published,
    Failed { detail: String },
    Interrupted,
}

/// Derived presentation retained beside the canonical tool result. Frontends
/// consume this metadata only when projecting an already committed receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkbenchAfterTool {
    pub ordinal: u64,
    pub revision: String,
    pub provenance: String,
    pub annotation: WorkbenchAfterToolAnnotation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum WorkbenchAfterToolAnnotation {
    Annotated {
        text: String,
    },
    Pruned {
        text: String,
        handle: String,
    },
    Abstained {
        reason: String,
    },
    Failed {
        reason: String,
    },
    /// Runtime admission ended before the authored hook began.
    Skipped {
        reason: WorkbenchAfterToolSkipReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchAfterToolSkipReason {
    GenerationSuperseded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchItemReceipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_tool: Option<WorkbenchAfterTool>,
    /// Presentation cannot change the handler's retained semantic settlement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<WorkbenchPresentationOutcome>,
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<WorkbenchCellItemKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<CellSourceSpan>,
    /// Original cell items represented by this execution step. Declaration
    /// groups retain one entry per authored declaration.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_items: Vec<WorkbenchCellSourceItem>,
    pub status: WorkbenchItemStatus,
    pub output: String,
    /// Structured semantic value returned by an installed tool. Notebook and
    /// system workbench items have no semantic tool value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    /// The compiler diagnostics behind this unit's `output` and `warnings`,
    /// kept as data: severity, the coordinate the rendered header shows, and
    /// the message body. Populated on the compile-rejection paths (cell check
    /// and declaration validation), and on committed declarations with GHC
    /// warnings. Empty when no GHC diagnostics accompanied the unit.
    ///
    /// This never replaces `output`, and reading `output` is unaffected by
    /// its presence. It exists so a reader that needs the span, the severity,
    /// or the message on its own does not have to recover them by parsing
    /// text the compiler already handed over structured.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<crate::diag::StructuredDiagnostic>,
    /// Which layer produced this item's failure, when `status` reports one
    /// (`Rejected`, or `Stopped`/`Diagnostic` for a mid-run fault). `None`
    /// for a committed/not-run item, and for a failure this classification
    /// does not cover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_layer: Option<WorkbenchFailureLayer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// Names installed into this unit's execution scope. For privately
    /// executed cells this does not establish public visibility; publication
    /// reports the whole-cell outcome.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub installed_bindings: Vec<String>,
    /// Effect boundaries completed before this unit returned or failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<WorkbenchOperationReceipt>,
    /// Accepted terminal transfer, when this unit intentionally cannot return
    /// a Haskell value to its caller.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_transfer: Option<WorkbenchTerminalTransfer>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchRunStatus {
    Backgrounded,
    Committed,
    Rejected,
    Replied,
    RequestCancelled,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchResponse {
    pub status: WorkbenchRunStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub items: Vec<WorkbenchItemReceipt>,
    pub next_index: usize,
    pub total: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<WorkbenchPublicationOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum WorkbenchPublicationOutcome {
    NotPublished { reason: WorkbenchNotPublishedReason },
    Published { bindings: Vec<String> },
    Rejected { detail: String },
    RecoveryRequired { detail: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbenchNotPublishedReason {
    Failed,
    Rejected,
    Cancelled,
    GenerationReset,
}

impl WorkbenchPublicationOutcome {
    #[must_use]
    pub fn public_bindings(&self) -> &[String] {
        match self {
            Self::Published { bindings } => bindings,
            Self::NotPublished { .. } | Self::Rejected { .. } | Self::RecoveryRequired { .. } => {
                &[]
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkbenchFailurePoint {
    InputUnit { index: usize },
    Publication { completed_input_units: usize },
    Finalization { completed_input_units: usize },
}

impl WorkbenchFailurePoint {
    #[must_use]
    pub const fn next_index(self) -> usize {
        match self {
            Self::InputUnit { index } => index,
            Self::Publication {
                completed_input_units,
            }
            | Self::Finalization {
                completed_input_units,
            } => completed_input_units,
        }
    }
}

/// One term-level name visible in a persistent Haskell workbench.
///
/// Declaration-backed values have no stored type display and carry the exact
/// GHC expression to inspect. Materialized values already retain their
/// compiler-produced type. Neither case requires forcing the live value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkbenchBinding {
    pub name: String,
    pub type_display: Option<String>,
    pub kind: WorkbenchBindingKind,
    type_query: Option<String>,
    /// The session generation (`DeclLog` turn, or the `Val` module's own
    /// generation) whose commit currently defines this name — the same
    /// identity `current_declarations_in`/`current_binding_in` already
    /// track for latest-wins shadowing. `None` only if the caller built this
    /// value without going through [`Self::declaration`]/[`Self::materialized`]
    /// plus [`Self::with_generation`].
    defining_generation: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkbenchBindingKind {
    Declaration,
    MaterializedValue,
}

impl WorkbenchBindingKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Declaration => "declaration",
            Self::MaterializedValue => "live value",
        }
    }
}

impl WorkbenchBinding {
    /// Public so a downstream crate's status-rendering tests (there is no
    /// invariant here to protect: this is a plain data constructor) can
    /// build a value without a live session.
    #[must_use]
    pub fn declaration(name: String, type_query: String) -> Self {
        Self {
            name,
            type_display: None,
            kind: WorkbenchBindingKind::Declaration,
            type_query: Some(type_query),
            defining_generation: None,
        }
    }

    /// A declaration whose type was observed in this exact inspection view.
    #[must_use]
    pub fn typed_declaration(name: String, type_display: String) -> Self {
        Self {
            name,
            type_display: Some(type_display),
            kind: WorkbenchBindingKind::Declaration,
            type_query: None,
            defining_generation: None,
        }
    }

    /// Public for the same reason as [`Self::declaration`].
    #[must_use]
    pub fn materialized(name: String, type_display: Option<String>) -> Self {
        Self {
            name,
            type_display,
            kind: WorkbenchBindingKind::MaterializedValue,
            type_query: None,
            defining_generation: None,
        }
    }

    /// Attach the generation whose commit currently defines this binding.
    #[must_use]
    pub fn with_generation(mut self, generation: Option<u64>) -> Self {
        self.defining_generation = generation;
        self
    }

    #[must_use]
    pub fn type_query(&self) -> Option<&str> {
        self.type_query.as_deref()
    }

    /// The defining session generation, when known. This is the "cell
    /// execution" identity a what-is-live status view renders beside a
    /// binding: the same latest-wins turn `current_declarations_in`/
    /// `current_binding_in` already resolve, not a newly tracked id.
    #[must_use]
    pub fn defining_generation(&self) -> Option<u64> {
        self.defining_generation
    }
}

/// One tokenized `:command`. Frontends interpret the name and arguments they
/// own; tokenization itself has one implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaCommandLine {
    pub name: String,
    pub arguments: String,
}

/// The discovery commands shared by every persistent Haskell workbench.
///
/// Frontends may add operational commands of their own, but these names and
/// argument contracts are part of the GHCi-shaped language rather than an MCP
/// or actor adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkbenchDiscovery {
    Type(String),
    Info(String),
    ShowImports,
    Browse {
        module: Option<String>,
        expanded: bool,
    },
    Bindings,
    Recovery,
    Doc(String),
}

impl MetaCommandLine {
    /// Parse a command with an optional leading colon.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        let command = trimmed.strip_prefix(':').unwrap_or(trimmed);
        if command.is_empty() || command.starts_with([' ', '\t']) || command.contains(['\r', '\n'])
        {
            return Err("invalid workbench command: expected one command line".into());
        }
        let boundary = command.find([' ', '\t']).unwrap_or(command.len());
        Ok(Self {
            name: command[..boundary].to_owned(),
            arguments: command[boundary..].trim().to_owned(),
        })
    }

    /// Interpret this line when it names the common discovery subset.
    pub fn discovery(&self) -> Result<Option<WorkbenchDiscovery>, String> {
        let required = |command: &str| {
            if self.arguments.is_empty() {
                Err(format!(":{command} requires an argument"))
            } else {
                Ok(self.arguments.clone())
            }
        };
        match self.name.as_str() {
            "t" | "type" => required("type").map(WorkbenchDiscovery::Type).map(Some),
            "i" | "info" => required("info").map(WorkbenchDiscovery::Info).map(Some),
            "show" => match self.arguments.as_str() {
                "imports" => Ok(Some(WorkbenchDiscovery::ShowImports)),
                "" => Err(":show requires an argument (supported: :show imports)".into()),
                unsupported => Err(format!(
                    ":show does not support `{unsupported}` (supported: :show imports)"
                )),
            },
            "browse" | "browse!" => {
                let expanded = self.name == "browse!";
                let module = (!self.arguments.is_empty()).then(|| self.arguments.clone());
                if module
                    .as_deref()
                    .is_some_and(|module| module.starts_with('*'))
                {
                    Err(
                        ":browse *Module is unavailable because actor policy modules are compiled"
                            .into(),
                    )
                } else if module
                    .as_deref()
                    .is_some_and(|module| module.split_whitespace().count() != 1)
                {
                    Err(":browse accepts at most one module name".into())
                } else {
                    Ok(Some(WorkbenchDiscovery::Browse { module, expanded }))
                }
            }
            "bindings" | "b" => {
                if self.arguments.is_empty() {
                    Ok(Some(WorkbenchDiscovery::Bindings))
                } else {
                    Err(":bindings does not accept arguments".into())
                }
            }
            "recovery" => {
                if self.arguments.is_empty() {
                    Ok(Some(WorkbenchDiscovery::Recovery))
                } else {
                    Err(":recovery does not accept arguments".into())
                }
            }
            "doc" => required("doc").map(WorkbenchDiscovery::Doc).map(Some),
            _ => Ok(None),
        }
    }

    /// Whether failure of this command is itself only an observation.
    ///
    /// A misspelled name or unsupported argument must not prevent later
    /// independent inspection from running. Commands outside this closed set
    /// may acquire mutation semantics in a frontend and therefore retain the
    /// ordinary reject-and-stop boundary.
    #[must_use]
    pub fn is_observational(&self) -> bool {
        matches!(
            self.name.as_str(),
            "status"
                | "status!"
                | "lineage"
                | "trace"
                | "t"
                | "type"
                | "i"
                | "info"
                | "show"
                | "browse"
                | "browse!"
                | "bindings"
                | "b"
                | "recovery"
                | "doc"
        )
    }
}

/// The policy-free lexical shape of one workbench item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkbenchItem {
    /// A declaration form whose leading keyword makes it unambiguous.
    Declaration(String),
    /// Haskell requiring GHC classification as a declaration, bind, or
    /// expression.
    Haskell(String),
    /// A tokenized meta-command interpreted by the consuming frontend.
    Command(MetaCommandLine),
}

/// Perform only the lexical classification that is stable across resident
/// frontends. GHC remains authoritative for ambiguous Haskell.
pub fn classify_workbench_item(source: &str) -> Result<WorkbenchItem, String> {
    let source = source.trim();
    if source.is_empty() {
        return Ok(WorkbenchItem::Declaration(String::new()));
    }
    if source.starts_with(':') {
        return MetaCommandLine::parse(source).map(WorkbenchItem::Command);
    }

    const DECLARATION_PREFIXES: &[&str] = &[
        "data ",
        "newtype ",
        "type ",
        "class ",
        "instance ",
        "infixl ",
        "infixr ",
        "infix ",
        "foreign ",
        "import ",
        "default ",
        "{-# ",
    ];
    if DECLARATION_PREFIXES
        .iter()
        .any(|prefix| source.starts_with(prefix))
    {
        Ok(WorkbenchItem::Declaration(source.to_string()))
    } else {
        Ok(WorkbenchItem::Haskell(source.to_string()))
    }
}

/// Build the canonical templates for a resident actor workbench. GHC selects
/// declaration, bind, or expression. Pure and effectful expressions run once
/// without requiring a rendering instance. Authored display effects own output;
/// frontends should not grow another source assembly path.
#[must_use]
pub fn resident_workbench_templates(
    preamble: &str,
    effect_stack: &str,
    imports: &str,
) -> Vec<TurnTemplate> {
    let preamble = insert_preamble_imports(preamble, imports);
    vec![
        TurnTemplate {
            kind: TemplateSelector::Decl,
            source: DECL_TEMPLATE_SOURCE.to_string(),
        },
        TurnTemplate {
            kind: TemplateSelector::Bind,
            source: assemble_bind_module(
                &preamble,
                "",
                "__result",
                effect_stack,
                "{{TURN_STMT}}",
                "({{BINDERS}})",
            ),
        },
        TurnTemplate {
            kind: TemplateSelector::BindDiscard,
            source: assemble_bind_module(
                &preamble,
                "",
                "__result",
                effect_stack,
                "{{TURN_STMT}}",
                "()",
            ),
        },
        TurnTemplate {
            kind: TemplateSelector::Expr,
            source: assemble_opaque_expression_module(
                &preamble,
                "__result",
                effect_stack,
                "{{TURN}}",
                ExpressionLift::Effectful,
            ),
        },
        TurnTemplate {
            kind: TemplateSelector::Expr,
            source: assemble_opaque_expression_module(
                &preamble,
                "__result",
                effect_stack,
                "{{TURN}}",
                ExpressionLift::Pure,
            ),
        },
    ]
}

/// Supply the installed imports and session dialect. The World compiler owns
/// the fixed-row root and chooses its checker after parsing the actual items.
#[must_use]
pub fn resident_world_cell_environment(preamble: &str, imports: &str) -> String {
    cell_check_header(&insert_preamble_imports(preamble, imports))
}

fn cell_check_header(preamble: &str) -> String {
    insert_preamble_imports(preamble, "{{CELL_IMPORTS}}")
        .replace("import {{CELL_IMPORTS}}", "{{CELL_IMPORTS}}")
        .replacen(
            "\nmodule ",
            "\n{-# LANGUAGE NamedDefaults #-}\n{{CELL_PRAGMAS}}\nmodule ",
            1,
        )
}

/// Runtime-authored module template for GHC's whole-cell preflight. The
/// compiler worker only fills the declaration/body placeholders after its own
/// lexer and parser classify the submitted source.
///
/// `__tidepoolInEffectRow` is the same no-op-at-runtime pin used by the
/// per-unit expression templates ([`assemble_expression_module`] and
/// friends, in `super::turn`) — same name, same
/// `Eff effect_stack value -> Eff effect_stack value` type in every module
/// that might see it. `TidepoolCellExpression`'s two instance heads cannot
/// themselves prefer the effectful reading of an ambiguous final expression
/// (GHC always resolves the overlap toward the unconditionally-matching bare
/// `value` head once forced to choose — the opposite of what a cell whose
/// final unit is `pure <expr>` wants). The named `Applicative` and `Monad`
/// defaults below settle that ambiguity to the exact workbench effect row in
/// the same whole-cell check.
#[must_use]
pub fn resident_cell_check_template(preamble: &str, effect_stack: &str, imports: &str) -> String {
    let preamble = insert_preamble_imports(
        &insert_preamble_imports(preamble, imports),
        "qualified GHC.TypeError as TidepoolWorkbenchTypeError",
    );
    let preamble =
        insert_preamble_imports(&preamble, "qualified Prelude as TidepoolWorkbenchPrelude");
    let preamble = insert_preamble_imports(
        &preamble,
        "qualified Data.Type.Equality as TidepoolWorkbenchEquality",
    );
    let preamble = cell_check_header(&preamble);
    let pin = super::turn::effect_row_pin(effect_stack);
    format!(
        "{preamble}\n{pin}\
         default Applicative (Eff {effect_stack})\n\
         default Monad (Eff {effect_stack})\n\
         class TidepoolCellPure value\n\
         instance {{-# OVERLAPPABLE #-}} TidepoolCellPure value\n\
         instance {{-# OVERLAPPING #-}} TidepoolWorkbenchTypeError.Unsatisfiable \
           ('TidepoolWorkbenchTypeError.Text \"native IO actions cannot run in notebook cells; use display value for output or an available Tidepool effect\") \
           => TidepoolCellPure (TidepoolWorkbenchPrelude.IO value)\n\
         instance {{-# OVERLAPPING #-}} TidepoolWorkbenchTypeError.Unsatisfiable \
           ('TidepoolWorkbenchTypeError.Text \"an Eff action must use the current workbench effect row\") \
           => TidepoolCellPure (Eff effects value)\n\
         class TidepoolCellExpression value where {{ \
           __tidepoolCellExpression :: value -> Eff {effect_stack} () }}\n\
         instance {{-# OVERLAPPING #-}} (effects TidepoolWorkbenchEquality.~ {effect_stack}) => TidepoolCellExpression (Eff effects value) where {{ \
           __tidepoolCellExpression action = action TidepoolWorkbenchPrelude.>> TidepoolWorkbenchPrelude.pure () }}\n\
         instance {{-# OVERLAPPABLE #-}} TidepoolCellPure value => TidepoolCellExpression value where {{ \
           __tidepoolCellExpression _ = TidepoolWorkbenchPrelude.pure () }}\n\
         {{{{CELL_DECLS}}}}\n\
         __tidepool_cell_check :: Eff {effect_stack} ()\n\
         __tidepool_cell_check = do {{\n\
         {{{{CELL_BODY}}}}\n\
         ; pure () }}\n"
    )
}

/// Suspension-safe cursor over one ordered unit of work.
///
/// A consumer commits only the current item. Leaving it uncommitted is the
/// stop/park operation, so the successful prefix and never-run suffix cannot
/// drift apart while the cursor is stored and later resumed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkSequence<Item, Committed> {
    items: Vec<Item>,
    committed: Vec<Committed>,
}

impl<Item, Committed> WorkSequence<Item, Committed> {
    #[must_use]
    pub fn new(items: Vec<Item>) -> Self {
        let capacity = items.len();
        Self {
            items,
            committed: Vec::with_capacity(capacity),
        }
    }

    #[must_use]
    pub fn position(&self) -> usize {
        self.committed.len()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    #[must_use]
    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.position())
    }

    #[must_use]
    pub fn item(&self, index: usize) -> Option<&Item> {
        self.items.get(index)
    }

    #[must_use]
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    #[must_use]
    pub fn committed(&self) -> &[Committed] {
        &self.committed
    }

    pub fn committed_mut(&mut self) -> &mut [Committed] {
        &mut self.committed
    }

    /// Commit the current item and advance. Callers invoke this only after
    /// obtaining [`Self::current`]; the returned zero-based index lets them
    /// attach presentation metadata without maintaining another cursor.
    pub fn commit_next(&mut self, output: Committed) -> usize {
        let index = self.position();
        self.committed.push(output);
        index
    }

    #[must_use]
    pub fn into_committed(self) -> Vec<Committed> {
        self.committed
    }
}

/// One already-parsed runnable block and its position in an assistant
/// response. Frontends supply parsed source; this type begins the execution
/// contract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedBlock {
    pub ordinal: usize,
    pub total: usize,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedBlock<T> {
    pub block: ParsedBlock,
    pub output: T,
}

/// A block either commits and permits the next block to run, or parks/settles
/// the sequence with a caller-defined terminal value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockExecution<Committed, Stopped> {
    Committed(Committed),
    Stopped(Stopped),
}

/// Prefix-preserving result of one assistant response's ordered Haskell
/// sequence. On stop or failure, blocks after `block` were never invoked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockSequenceOutcome<Committed, Stopped, Error> {
    Completed {
        committed: Vec<CommittedBlock<Committed>>,
    },
    Stopped {
        committed: Vec<CommittedBlock<Committed>>,
        block: ParsedBlock,
        outcome: Stopped,
    },
    Failed {
        committed: Vec<CommittedBlock<Committed>>,
        block: ParsedBlock,
        error: Error,
    },
}

/// Execute parsed blocks strictly in source order.
pub async fn run_block_sequence<Committed, Stopped, Error, Run, RunFuture>(
    blocks: Vec<String>,
    mut run: Run,
) -> BlockSequenceOutcome<Committed, Stopped, Error>
where
    Run: FnMut(ParsedBlock) -> RunFuture,
    RunFuture: Future<Output = Result<BlockExecution<Committed, Stopped>, Error>>,
{
    let total = blocks.len();
    let blocks = blocks
        .into_iter()
        .enumerate()
        .map(|(index, source)| ParsedBlock {
            ordinal: index + 1,
            total,
            source,
        })
        .collect();
    let mut sequence = WorkSequence::new(blocks);

    while let Some(block) = sequence.current().cloned() {
        match run(block.clone()).await {
            Ok(BlockExecution::Committed(output)) => {
                sequence.commit_next(CommittedBlock { block, output });
            }
            Ok(BlockExecution::Stopped(outcome)) => {
                return BlockSequenceOutcome::Stopped {
                    committed: sequence.into_committed(),
                    block,
                    outcome,
                };
            }
            Err(error) => {
                return BlockSequenceOutcome::Failed {
                    committed: sequence.into_committed(),
                    block,
                    error,
                };
            }
        }
    }
    BlockSequenceOutcome::Completed {
        committed: sequence.into_committed(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_failure_layer_has_an_additive_wire_tag() {
        assert_eq!(
            serde_json::to_string(&WorkbenchFailureLayer::Install).unwrap(),
            "\"install\""
        );
    }

    #[test]
    fn cell_template_preserves_worker_placeholders() {
        let template = resident_cell_check_template("module CellCheck where\n", "ActorEffects", "");
        assert_eq!(template.matches("{{CELL_DECLS}}").count(), 1);
        assert_eq!(template.matches("{{CELL_BODY}}").count(), 1);
        let environment = resident_world_cell_environment(
            "{-# LANGUAGE DataKinds #-}\nmodule CellCheck where\n",
            "qualified Prelude as P",
        );
        assert_eq!(
            environment,
            "{-# LANGUAGE DataKinds #-}\n{-# LANGUAGE NamedDefaults #-}\n{{CELL_PRAGMAS}}\nmodule CellCheck where\nimport qualified Prelude as P\n{{CELL_IMPORTS}}\n"
        );
    }

    /// The cell's own pragmas are ADDITIVE. `{{CELL_PRAGMAS}}` is filled only
    /// from the submitted cell's header, so the session dialect and the
    /// preamble's `default (...)` declaration are the workbench's, not the
    /// cell's, and both must survive template assembly — otherwise every
    /// checked cell typechecks under weaker defaulting than the turn it is
    /// checking.
    #[test]
    fn the_session_dialect_and_default_declaration_reach_every_checked_cell() {
        let preamble = format!(
            "{}\nmodule Expr where\nimport Tidepool.Prelude\n{}",
            crate::session::EVAL_PRAGMAS,
            crate::session::PREAMBLE_DEFAULT_DECL,
        );
        let template = resident_cell_check_template(&preamble, "ActorEffects", "");

        let pragmas = template
            .find("{{CELL_PRAGMAS}}")
            .expect("the cell's own pragmas have a placeholder");
        let dialect = template
            .find("ExtendedDefaultRules")
            .expect("the session dialect reaches the checked cell");
        let module = template
            .find("\nmodule ")
            .expect("the template keeps a module header");
        assert!(
            dialect < pragmas && pragmas < module,
            "the session LANGUAGE block must precede the cell's own pragmas, and both \
             must precede the module header"
        );
        assert!(
            template.contains("default (Int, Double, Text)"),
            "the preamble's default declaration must survive into the checked cell"
        );
    }

    #[test]
    fn classifies_only_stable_lexical_shapes() {
        assert_eq!(
            classify_workbench_item(" data X = X ").unwrap(),
            WorkbenchItem::Declaration("data X = X".into())
        );
        assert_eq!(
            classify_workbench_item("answer = 42").unwrap(),
            WorkbenchItem::Haskell("answer = 42".into())
        );
        assert_eq!(
            classify_workbench_item(":type answer").unwrap(),
            WorkbenchItem::Command(MetaCommandLine {
                name: "type".into(),
                arguments: "answer".into(),
            })
        );
    }

    #[test]
    fn discovery_commands_have_one_shared_argument_contract() {
        assert_eq!(
            MetaCommandLine::parse(":type startActor")
                .unwrap()
                .discovery()
                .unwrap(),
            Some(WorkbenchDiscovery::Type("startActor".into()))
        );
        assert_eq!(
            MetaCommandLine::parse(":bindings")
                .unwrap()
                .discovery()
                .unwrap(),
            Some(WorkbenchDiscovery::Bindings)
        );
        assert_eq!(
            MetaCommandLine::parse(":recovery")
                .unwrap()
                .discovery()
                .unwrap(),
            Some(WorkbenchDiscovery::Recovery)
        );
        assert_eq!(
            MetaCommandLine::parse(":show imports")
                .unwrap()
                .discovery()
                .unwrap(),
            Some(WorkbenchDiscovery::ShowImports)
        );
        assert_eq!(
            MetaCommandLine::parse(":show modules")
                .unwrap()
                .discovery()
                .unwrap_err(),
            ":show does not support `modules` (supported: :show imports)"
        );
        assert_eq!(
            MetaCommandLine::parse(":show")
                .unwrap()
                .discovery()
                .unwrap_err(),
            ":show requires an argument (supported: :show imports)"
        );
        assert!(MetaCommandLine::parse(":info")
            .unwrap()
            .discovery()
            .is_err());
        assert_eq!(
            MetaCommandLine::parse(":browse! Tidepool.Actors.Exomonad")
                .unwrap()
                .discovery()
                .unwrap(),
            Some(WorkbenchDiscovery::Browse {
                module: Some("Tidepool.Actors.Exomonad".into()),
                expanded: true,
            })
        );
        assert!(MetaCommandLine::parse(":browse *Tidepool.Actors.Exomonad")
            .unwrap()
            .discovery()
            .is_err());
        for command in [
            ":type missing",
            ":info missing",
            ":browse Missing",
            ":bindings",
            ":recovery",
            ":show modules",
            ":status",
            ":doc request",
        ] {
            assert!(
                MetaCommandLine::parse(command).unwrap().is_observational(),
                "{command}"
            );
        }
        assert!(!MetaCommandLine::parse(":set -XGADTs")
            .unwrap()
            .is_observational());
    }

    #[test]
    fn cursor_retains_prefix_without_consuming_parked_item() {
        let mut sequence = WorkSequence::new(vec!["a", "park", "later"]);
        assert_eq!(sequence.current(), Some(&"a"));
        assert_eq!(sequence.commit_next(1), 0);
        assert_eq!(sequence.current(), Some(&"park"));
        assert_eq!(sequence.committed(), &[1]);
        assert_eq!(sequence.items()[sequence.position()..], ["park", "later"]);
    }

    #[test]
    fn input_normalization_is_frontend_neutral() {
        let encoded = serde_json::Value::String("{\"name\":\"exomonad\"}".into());
        let normalized = normalize_workbench_input(&encoded);
        assert_eq!(normalized, serde_json::json!({"name": "exomonad"}));
        assert_eq!(
            normalize_workbench_input(&serde_json::Value::String("42".into())),
            serde_json::Value::String("42".into())
        );
    }

    #[test]
    fn resident_expression_templates_keep_results_opaque_and_display_explicit() {
        use tidepool_testing::eval_harness;

        eval_harness::require_extract();
        let effects = tidepool_testing::effect_surface::TestEffectSurface::minimal(&[
            tidepool_mcp::console_decl(),
        ])
        .unwrap();
        let templates = resident_workbench_templates(
            effects.preamble(),
            effects.row(),
            "qualified Tidepool.Effects.Core as Core",
        );
        let session_root = tempfile::tempdir().unwrap();
        let compile = |source: &str| {
            tidepool_testing::with_settlement(|settlement| {
                super::super::run_turn(
                    super::super::TurnRequest {
                        exact_context: None,
                        session_id: None,
                        turn_text: source,
                        templates: &templates,
                        include: &effects.include_path_refs(),
                        session_root: session_root.path(),
                        inject_modules: &[],
                        gen: 0,
                        verdict: None,
                        retained_imports: &[],
                    },
                    settlement,
                )
            })
        };
        let run = |source: String| {
            let include = effects.include_paths().to_vec();
            eval_harness::with_eval_stack(move || {
                tidepool_testing::with_settlement(|settlement| {
                    crate::compile_and_run(
                        &source,
                        &include
                            .iter()
                            .map(std::path::PathBuf::as_path)
                            .collect::<Vec<_>>(),
                        &mut frunk::hlist![],
                        &(),
                        settlement,
                    )
                })
            })
        };
        for source in ["((+ 1) :: Int -> Int)", "pure (42 :: Int)"] {
            let super::super::TurnResult::Expr { wrapped_source, .. } =
                compile(source).expect("ordinary expression compiles without Show")
            else {
                panic!("ordinary value must remain an expression");
            };
            let result = run(wrapped_source).expect("opaque result executes");
            assert_eq!(result.to_json(), serde_json::json!("<opaque value>"));
        }
        let source = "send (Core.DisplayWith ((0, 0, 0), \"explicit display\", [], False) \
            ((\\_ -> pure ()) :: Int -> Eff '[] ()))";
        let super::super::TurnResult::Expr { wrapped_source, .. } =
            compile(source).expect("explicit display compiles")
        else {
            panic!("explicit display must remain an expression");
        };
        let result = run(wrapped_source);
        assert!(
            matches!(
                result.as_ref().err(),
                Some(crate::RuntimeError::Jit(
                    tidepool_effect::error::EffectError::UnhandledEffect { constructor }
                )) if constructor.rsplit('.').next() == Some("DisplayWith")
            ),
            "explicit display must remain an effect request: {result:?}"
        );
        assert!(
            matches!(
                compile("(42 :: Bool)"),
                Err(super::super::TurnFailure {
                    error: crate::CompileError::Diagnostics(_),
                    ..
                })
            ),
            "invalid types remain refused"
        );
    }

    #[test]
    fn display_publication_receipts_preserve_pending_page_identity() {
        let publication = WorkbenchDisplayPublicationIdentity {
            display: (3, 5, 7),
            page_ordinal: 11,
        };
        let mut receipt = WorkbenchOperationReceipt {
            display: None,
            display_publication: Some(WorkbenchDisplayPublication::Pending { publication }),
            id: WorkbenchOperationId {
                execution: WorkbenchExecutionId::from_digest([3; 16]),
                input_unit_index: 0,
                effect_ordinal: 0,
            },
            effect: "Console.DisplayWith".into(),
            disposition: WorkbenchOperationDisposition::Prepared,
        };
        let pending = serde_json::to_value(&receipt).unwrap();
        assert!(pending.get("display").is_none());
        assert_eq!(pending["displayPublication"]["status"], "pending");
        assert_eq!(
            pending["displayPublication"]["publication"]["display"],
            serde_json::json!([3, 5, 7])
        );
        assert_eq!(
            pending["displayPublication"]["publication"]["pageOrdinal"],
            11
        );

        receipt.display_publication = Some(WorkbenchDisplayPublication::Published {
            publication,
            output: ActorOutputReference {
                run: "run".into(),
                sequence: 17,
            },
        });
        let published = serde_json::to_value(receipt).unwrap();
        assert_eq!(published["displayPublication"]["status"], "published");
        assert_eq!(published["displayPublication"]["output"]["sequence"], 17);
        assert_eq!(pending["displayPublication"]["status"], "pending");
    }

    #[test]
    fn response_statuses_are_closed_schema_backed_values() {
        let execution = WorkbenchExecutionId::from_digest([3; 16]);
        let response = WorkbenchResponse {
            status: WorkbenchRunStatus::Replied,
            summary: None,
            items: vec![WorkbenchItemReceipt {
                after_tool: None,
                presentation: None,
                index: 0,
                kind: None,
                span: None,
                source_items: Vec::new(),
                status: WorkbenchItemStatus::Committed,
                output: "bound `answer`".into(),
                value: None,
                diagnostics: Vec::new(),
                failure_layer: None,
                warnings: Vec::new(),
                installed_bindings: vec!["answer".into()],
                operations: vec![WorkbenchOperationReceipt {
                    display: None,
                    display_publication: None,
                    id: WorkbenchOperationId {
                        execution,
                        input_unit_index: 0,
                        effect_ordinal: 0,
                    },
                    effect: "reply".into(),
                    disposition: WorkbenchOperationDisposition::Committed,
                }],
                terminal_transfer: Some(WorkbenchTerminalTransfer::ReplyAccepted),
            }],
            next_index: 1,
            total: 1,
            publication: None,
        };
        let encoded = serde_json::to_value(response).unwrap();
        assert_eq!(encoded["status"], "replied");
        assert_eq!(encoded["items"][0]["status"], "committed");
        assert_eq!(encoded["items"][0]["installedBindings"][0], "answer");
        assert_eq!(encoded["items"][0]["operations"][0]["effect"], "reply");
        assert_eq!(
            encoded["items"][0]["operations"][0]["disposition"],
            "committed"
        );
        assert_eq!(encoded["items"][0]["terminalTransfer"], "replyAccepted");
        assert_eq!(encoded["nextIndex"], 1);
        // A committed unit has nothing to say structurally, and says nothing:
        // the field is absent rather than an empty array.
        assert!(encoded["items"][0].get("diagnostics").is_none());
    }

    /// The receipt is schema-backed for the model-facing tool description.
    /// The added structured field must appear in that schema, including its
    /// representable-unknown location case — a schema that omitted it would
    /// tell the model the field cannot be there.
    #[test]
    fn receipt_schema_describes_the_structured_diagnostics_field() {
        let schema = serde_json::to_value(schemars::schema_for!(WorkbenchItemReceipt))
            .expect("the receipt schema serializes");
        let text = schema.to_string();
        assert!(text.contains("diagnostics"), "{schema:#}");
        assert!(text.contains("authored"), "{schema:#}");
        assert!(text.contains("unlocated"), "{schema:#}");
        assert!(text.contains("install"), "{schema:#}");
    }

    #[tokio::test]
    async fn stop_preserves_prefix_and_never_runs_suffix() {
        let outcome = run_block_sequence(
            vec!["a".into(), "park".into(), "must-not-run".into()],
            |block| async move {
                if block.source == "park" {
                    Ok::<_, ()>(BlockExecution::Stopped("suspended"))
                } else {
                    Ok(BlockExecution::Committed(block.source.clone()))
                }
            },
        )
        .await;
        assert!(matches!(
            outcome,
            BlockSequenceOutcome::Stopped {
                committed,
                block: ParsedBlock { ordinal: 2, .. },
                outcome: "suspended",
            } if committed.len() == 1
        ));
    }

    #[tokio::test]
    async fn failed_layout_unit_never_invokes_following_reply() {
        let blocks = vec![
            "let findings =\n  [ missing\n  ]".into(),
            "respond findings".into(),
        ];
        let mut invoked = Vec::new();
        let outcome = run_block_sequence(blocks, |block| {
            invoked.push(block.source.clone());
            async move {
                if block.ordinal == 1 {
                    Err("parse failure")
                } else {
                    Ok(BlockExecution::<(), ()>::Committed(()))
                }
            }
        })
        .await;
        assert!(matches!(
            outcome,
            BlockSequenceOutcome::Failed {
                block: ParsedBlock { ordinal: 1, .. },
                error: "parse failure",
                ..
            }
        ));
        assert_eq!(
            invoked,
            ["let findings =\n  [ missing\n  ]"],
            "a failed definition must not execute the later reply"
        );
    }
}
