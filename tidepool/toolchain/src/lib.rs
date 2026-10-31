//! Locate, validate, fingerprint, and cache the Tidepool toolchain (the
//! `tidepool-extract` binary + the Haskell stdlib it pairs with) and its
//! compile outputs.
//!
//! Sits between `tidepool-extract-cmd` (the bound compiler endpoint and
//! invocation boundary this crate executes through) and `tidepool-runtime` (the high-level compile/run
//! API and session substrate, which depends on this crate and re-exports
//! what its own downstream callers still reach through `tidepool_runtime::`
//! paths).

use std::io;
use std::path::PathBuf;

use thiserror::Error;
use tidepool_repr::serial::ReadError;

pub mod activation_preview;
pub mod artifact_inventory;
pub mod artifacts;
pub mod cache;
pub mod cell_plan;
pub mod certified_products;
pub mod checked_cell;
mod compile_input;
pub mod compiler_world;
mod host_work;
pub mod linked_native;
pub use compile_input::CompileInputError;
mod declaration_context;
pub use declaration_context::{
    ExactImportWitnessFailure, ExactImportWitnessRefusal, SourceAdmissionBoundary,
    SourceAdmissionFailure, SourceAdmissionRefusal, SourceLexicalClaim,
};
pub mod declaration_join;
pub mod diag;
pub mod digest;
pub mod exact_context;
mod execution_source;
pub mod failclass;
pub(crate) mod module_candidates;
pub(crate) mod owned_input_arena;
pub mod paths;
pub mod prepared_artifact;
pub mod recovery_artifacts;
pub mod source_bundle;
pub mod timing;
pub mod toolchain;
mod turn_observations;

pub use artifacts::{
    compile_targets, read_yield_sites, CompiledArtifacts, ConstructorIdentityMismatch, NominalHead,
    RequestInputLayout, RequestInputLayoutError, SiteType, TargetArtifact, YieldSite,
    YieldSiteCollision, YieldSites,
};
pub use failclass::{classify_compile, FailureClass, FailureEnvelope, Phase};

/// The transport's result retained alongside an independent semantic refusal.
/// A failed spawn keeps its original private submission/settlement evidence.
#[derive(Debug)]
pub enum NativeDemandExecution {
    Received(tidepool_extract_cmd::ExtractRun),
    Failed(tidepool_extract_cmd::SpawnError),
}

impl From<Result<tidepool_extract_cmd::ExtractRun, tidepool_extract_cmd::SpawnError>>
    for NativeDemandExecution
{
    fn from(
        execution: Result<tidepool_extract_cmd::ExtractRun, tidepool_extract_cmd::SpawnError>,
    ) -> Self {
        match execution {
            Ok(run) => Self::Received(run),
            Err(error) => Self::Failed(error),
        }
    }
}

/// Errors that can occur during Haskell compilation via `tidepool-extract`.
/// The one error type both compile front doors ([`crate::compile_targets`]
/// and `tidepool_runtime::compile_haskell`) produce — re-exported at
/// `tidepool_runtime::CompileError` so every existing match site there
/// (session turn decoding, decl validation, `failclass::classify_compile`)
/// keeps compiling unchanged.
#[derive(Error, Debug)]
pub enum CompileError {
    #[error(transparent)]
    SessionValueSelection(#[from] crate::artifacts::SessionValueSelectionError),
    /// I/O error during file operations or process execution.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    /// Transport failure with the endpoint's original submission classification.
    #[error("compiler endpoint: {0}")]
    CompilerEndpoint(#[source] tidepool_extract_cmd::SpawnError),
    /// A semantic refusal and the later transport outcome are independent facts.
    #[error("native input resolution refused: {refusal}")]
    NativeDemandRefused {
        #[source]
        refusal: Box<CompileError>,
        execution: NativeDemandExecution,
    },
    /// An abnormal close preserves its action and retirement evidence.
    /// Unconfirmed input use retains descriptors; neither abnormal outcome permits replay.
    #[error("compiler transaction close is unconfirmed")]
    CompilerCloseUnconfirmed(
        Box<
            tidepool_extract_cmd::CompilerTransactionOutcome<
                Result<tidepool_extract_cmd::ExtractRun, tidepool_extract_cmd::SpawnError>,
            >,
        >,
    ),
    /// The action remains abnormal even though its exact request resources retired.
    #[error("compiler action retired without successful completion")]
    CompilerActionRetired(
        Box<
            tidepool_extract_cmd::CompilerTransactionOutcome<
                Result<tidepool_extract_cmd::ExtractRun, tidepool_extract_cmd::SpawnError>,
            >,
        >,
    ),
    /// Completed preparation cannot publish after abnormal compiler retirement.
    #[error("compiler preparation retired without a successful compiler action")]
    CompilerPreparationRetired(Box<tidepool_extract_cmd::CompilerTransactionCloseEvidence>),
    /// A prepared runtime product cannot borrow another transaction's closure.
    #[error(transparent)]
    CompilerPublication(#[from] tidepool_extract_cmd::CompilerTransactionPublicationError),
    /// Completed host preparation is unusable without a clean compiler END.
    /// An uncertain close also retains the exact input directories.
    #[error("completed compiler preparation close is unconfirmed")]
    CompilerPreparationCloseUnconfirmed(
        Box<tidepool_extract_cmd::CompilerTransactionCloseEvidence>,
    ),
    /// This original preparation was reserved before compiler execution. Its
    /// retained output must never be mistaken for permission to execute again.
    #[error("entry preparation {} is unfinished; retain its original output and select a fresh preparation identity to compile again", path.display())]
    EntryPreparationUnfinished { path: PathBuf },
    /// No source was submitted, but removing its reservation did not complete
    /// durably. A fresh reservation must first confirm the parent directory.
    #[error("entry reservation {} release is unconfirmed: {source}", path.display())]
    EntryReservationReleaseUnconfirmed {
        path: PathBuf,
        #[source]
        source: tidepool_atomic_write::WriteError,
    },
    /// Complete retained output became visible; source must not be re-executed
    /// to retry its parent-directory durability confirmation.
    #[error("entry {} is visible but durability is unconfirmed: {source}", path.display())]
    EntryPublicationUnconfirmed {
        path: PathBuf,
        #[source]
        source: tidepool_atomic_write::WriteError,
    },
    /// The extractor's typed output or an internal compile request violated
    /// its expected shape. Real GHC source rejections use `Diagnostics`; this
    /// variant therefore denotes an extractor/runtime contract mismatch.
    #[error("extractor contract failure: {0}")]
    ExtractFailed(String),
    #[error("compiler world cell preparation refused: {0}")]
    WorldCellPreparationRefused(crate::compiler_world::WorldCellPreparationRefusal),
    #[error("incomplete original compiler execution: {0}")]
    IncompleteOriginalExecution(
        #[source] Box<crate::declaration_context::IncompleteOriginalExecution>,
    ),
    #[error("compiler lexical graph: {0}")]
    LexicalGraph(#[source] Box<crate::exact_context::LexicalGraphError>),
    #[error("extractor contract failure: {0}")]
    ExactImportWitness(#[source] Box<ExactImportWitnessFailure>),
    #[error("extractor contract failure: {0}")]
    SourceAdmission(#[source] Box<SourceAdmissionFailure>),
    /// Retained compiler evidence could not be read or decoded. Keep its
    /// resource and filesystem causes distinct from a compiler contract skew.
    #[error("compiler evidence rejected: {0}")]
    CompilerEvidence(#[source] Box<crate::certified_products::CertificationError>),
    #[error("artifact inventory: {0}")]
    ArtifactInventory(#[from] crate::artifact_inventory::ArtifactInventoryError),
    #[error("compiler input proof: {0}")]
    CompileInput(#[from] CompileInputError),
    /// Compiler request inputs were refused before GHC source checking.
    #[error("compiler input rejected ({} diagnostic(s))", .0.len())]
    InputRejected(Vec<crate::diag::ExtractDiag>),
    /// The extractor ran, exited non-zero, and its stdout parsed as a valid
    /// diagnostics report — this is a real GHC compile failure with real spans.
    #[error("Haskell compilation failed ({} diagnostic(s))", .0.len())]
    Diagnostics(Vec<crate::diag::ExtractDiag>),
    /// The accepted compiler-worker request failed outside GHC's
    /// `SourceError` path (for example an I/O failure, missing external tool,
    /// or internal exception). This is infrastructure, never authored code.
    #[error("compiler worker failed ({} diagnostic(s))", .0.len())]
    WorkerFailure(Vec<crate::diag::ExtractDiag>),
    /// The extractor's stdout did not parse as the diagnostics report (a
    /// stale binary predating the contract, or a genuine wire mismatch) — an
    /// infra/toolchain problem, not the user's Haskell.
    #[error("malformed extract diagnostics: {0}")]
    MalformedDiagnostics(String),
    /// Failed to deserialize the CBOR output from `tidepool-extract`.
    #[error("CBOR deserialization error: {0}")]
    ReadError(#[from] ReadError),
    /// Prepared execution bytes violated the exact schema/profile/target contract.
    #[error("prepared execution artifact rejected: {0}")]
    Prepared(#[from] tidepool_repr::execution_schema::ParseError),
    /// A required output file (.cbor or meta.cbor) was not produced by the extractor.
    #[error("Missing output file from extractor: {}", .0.display())]
    MissingOutput(PathBuf),
    /// The `asks.json` sidecar was present but did not parse.
    #[error("failed to parse asks.json: {0}")]
    Asks(String),
    /// The target binding has IO type, which is not supported.
    #[error("IO type detected in result binding. IO operations (unsafePerformIO, etc.) are not supported in the Tidepool sandbox.")]
    IOTypeDetected,
    /// Complete output metadata lacks a declared constructor or disagrees with
    /// its compiler-issued nominal identity, tag or field count.
    #[error("constructor identity mismatch: {0}")]
    ConstructorIdentity(#[from] artifacts::ConstructorIdentityMismatch),
}

impl CompileError {
    /// Project a locally owned invocation only after inspecting its independent
    /// close. A joined outer scope keeps settlement with that outer owner.
    pub fn compiler_invocation_result(
        outcome: tidepool_extract_cmd::CompilerTransactionOutcome<
            Result<tidepool_extract_cmd::ExtractRun, tidepool_extract_cmd::SpawnError>,
        >,
    ) -> Result<tidepool_extract_cmd::ExtractRun, Self> {
        match &outcome.close {
            tidepool_extract_cmd::CompilerTransactionClose::Clean
            | tidepool_extract_cmd::CompilerTransactionClose::NotStarted => {}
            tidepool_extract_cmd::CompilerTransactionClose::Unconfirmed(_) => {
                return Err(Self::CompilerCloseUnconfirmed(Box::new(outcome)));
            }
            tidepool_extract_cmd::CompilerTransactionClose::Retired(_) => {
                return Err(Self::CompilerActionRetired(Box::new(outcome)));
            }
        }
        outcome.action.map_err(Self::CompilerEndpoint)
    }
}

/// Extract module name from Haskell source (e.g. "module Expr where" -> "Expr").
pub fn extract_module_name(source: &str) -> Option<String> {
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("module ") {
            // "module Foo.Bar where" or "module Foo (" → take until whitespace/paren
            let name: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '.' || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

/// Pure worker inspection wire values and decoding; no runtime authority.
pub use tidepool_extract_report::inspection;

impl From<owned_input_arena::ArenaError> for CompileError {
    fn from(error: owned_input_arena::ArenaError) -> Self {
        match error {
            owned_input_arena::ArenaError::Io(error)
            | owned_input_arena::ArenaError::EndpointUnavailable(error) => Self::Io(error),
            error @ (owned_input_arena::ArenaError::UnsupportedPlatform
            | owned_input_arena::ArenaError::InvalidLimit
            | owned_input_arena::ArenaError::EmptyPart
            | owned_input_arena::ArenaError::RangeOverflow
            | owned_input_arena::ArenaError::RangeOutsideArena
            | owned_input_arena::ArenaError::WrongGeneration
            | owned_input_arena::ArenaError::ExtentChanged
            | owned_input_arena::ArenaError::IncompleteWrite) => {
                Self::ExtractFailed(format!("immutable compiler inputs: {error}"))
            }
        }
    }
}

impl From<inspection::InspectionDecodeError> for CompileError {
    fn from(error: inspection::InspectionDecodeError) -> Self {
        Self::ExtractFailed(error.to_string())
    }
}
