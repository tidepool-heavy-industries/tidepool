//! Per-turn latency attribution: the stage vocabulary, the extract-side timing
//! wire format, and the one emitter every instrumented call site uses.
//!
//! # Why a module and not scattered `debug!`s
//!
//! A turn's wall clock is split across three processes' worth of work (the
//! `tidepool-extract` subprocess, the Rust-side deserialize, the JIT machine),
//! and the bench harness has to reassemble those into one attribution table. A
//! collector can only do that if every stage arrives under the SAME event
//! shape, so stages are emitted through [`record_stage`] rather than by hand.
//!
//! # The event shape
//!
//! One `tracing` DEBUG event per stage, on the retained target
//! `exomonad_harness::timing`,
//! message `"turn stage"`, fields:
//!
//! | field   | type          | meaning                                        |
//! |---------|---------------|------------------------------------------------|
//! | `node`  | `u64`         | the caller's node id the stage ran for (an opaque `u64` here — the concrete `NodeId` newtype, where one exists, is defined by the crate emitting the stage) |
//! | `round` | `u64`         | answerer round index (`u64::MAX` = not a round) |
//! | `stage` | `&str`        | one of the `STAGE_*` constants below            |
//! | `ms`    | `u64`         | wall-clock milliseconds for that stage          |
//! | `bytes` | `u64`         | size of the stage's payload, `0` when n/a       |
//!
//! Stages are FLAT and non-nesting: a collector sums by `stage` and never has
//! to reason about containment. Where a coarse stage contains finer ones, the
//! fine stages are prefixed by WHICH `tidepool-extract` spawn they came from —
//! a harness turn makes exactly ONE spawn: `extract.*` is the inside
//! of that single `--turn` spawn's `extract_spawn`, including its own
//! in-process `classify` substep (`extract.classify`). `classify.*` is a
//! DIFFERENT lane's prefix — the block-classify spawn `tidepool_runtime::
//! session::classify_block` makes on the repl's behalf, not something a
//! harness turn emits at all. Keeping them under distinct prefixes matters
//! beyond bookkeeping: it is the only way to see whether the extract's
//! in-process classify substep is almost entirely GHC-session boot or does
//! real work. `extract.*` never carries a `ghc_session` row post-partition
//! (see [`PHASE_GHC_SESSION`]'s doc) — only `classify.ghc_session` does — but
//! the rule generalizes: a collector must never fold ANY `extract.<phase>`
//! into the like-named `classify.<phase>`, since they are two different
//! subprocess spawns even where a name happens to coincide.
//!
//! # The extract-side wire format
//!
//! `tidepool-extract` is a subprocess, so its internal phases cannot be tracing
//! events. With [`TIMING_ENV`] set to `1` it writes one line per phase to
//! STDERR:
//!
//! ```text
//! tidepool-timing phase=<name> ms=<integer>
//! ```
//!
//! Anything else on stderr is ignored by [`ExtractTiming::parse`]. The lines
//! are DIAGNOSTIC ONLY — stdout (the JSON diagnostics report) and the emitted
//! CBOR are the wire contract and must be byte-identical with and without the
//! env var set. With the var unset the extract emits nothing at all.
//!
//! # Flat phase partition (compile lane)
//!
//! On BOTH extract pipeline variants (`normalVariant` and `sessionVariant`
//! in `bridge/haskell/src/Tidepool/GhcPipeline.hs`, which share the one
//! `runCompile` skeleton that emits these phases),
//! [`PHASE_GHC_SETUP`] (session `DynFlags` setup plus
//! `guessTarget`/`setTargets`/`depanal`) and [`PHASE_GHC_LOAD`] (the `load'`
//! call alone) are two SEPARATE, NON-OVERLAPPING spans — not one nested
//! inside the other. A flat-sum collector adds them for free, and neither
//! row is emitted twice, so there is nothing to avoid double-counting. On the
//! session path, [`PHASE_INJECT`] (PHASE 2's Val-iface splice) is a third
//! flat row alongside them, with no normal-path counterpart. `load'` itself
//! gets NO internal decomposition: it already redoes the SAME
//! parse/typecheck/core2core work the per-module loop below it redoes a
//! second time (see [`PHASE_TYPECHECK`]/[`PHASE_LOWERING`]), so one row around
//! the whole call answers what matters. This is
//! `bridge/haskell/src/Tidepool/Timing.hs`'s flat-phase doc, restated here since the
//! two modules must stay in sync by hand.
//!
//! # Two frontends, one module
//!
//! The runtime and the historical harness frontend used this format; this
//! module owns the shared event shape so callers do not hand-mirror it. The
//! target string remains `exomonad_harness::timing` for collector compatibility
//! regardless of which crate calls [`record_stage`].

use std::time::{Duration, Instant};

#[doc(hidden)]
pub use crate::host_work::{
    has_observer as host_work_is_observed, record_host_work, HostWorkCounter, HostWorkObservation,
    HostWorkSnapshot,
};

/// Sequential diagnostic intervals within one synchronous owning scope.
/// Parent and child sequences are inclusive and must not be summed together.
/// Existing tracing spans retain the output/cell/request correlation.
#[doc(hidden)]
pub struct InvocationTiming {
    current: Option<InvocationInterval>,
    summary: Option<InvocationSummary>,
    observation: Option<std::sync::Arc<HostWorkObservation>>,
    _work_scope: Option<crate::host_work::HostWorkScope>,
    _same_thread: std::marker::PhantomData<std::rc::Rc<()>>,
}

#[derive(Clone, Copy)]
pub(crate) enum InvocationOutcome {
    Complete,
    Error,
    EarlyExit,
    Panic,
}

impl InvocationOutcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Error => "error",
            Self::EarlyExit => "early_exit",
            Self::Panic => "panic",
        }
    }
}

struct InvocationSummary {
    sequence: &'static str,
    wall: Instant,
    monotonic_ns: Option<u64>,
    thread_cpu_ns: Option<u64>,
    phase_count: u64,
    phase_wall_ns: u64,
    phase_thread_cpu_ns: Option<u64>,
}

struct InvocationInterval {
    sequence: &'static str,
    phase: &'static str,
    wall: Instant,
    monotonic_ns: Option<u64>,
    thread_cpu_ns: Option<u64>,
}

impl InvocationTiming {
    pub(crate) fn start(phase: &'static str) -> Self {
        Self::start_scoped("compile.invocation", phase)
    }

    #[doc(hidden)]
    pub fn start_scoped(sequence: &'static str, phase: &'static str) -> Self {
        let current = (tracing::enabled!(target: "exomonad_harness::timing", tracing::Level::DEBUG)
            || crate::host_work::has_observer())
        .then(|| InvocationInterval::start(sequence, phase));
        let summary = current.as_ref().map(|interval| InvocationSummary {
            sequence,
            wall: interval.wall,
            monotonic_ns: interval.monotonic_ns,
            thread_cpu_ns: interval.thread_cpu_ns,
            phase_count: 0,
            phase_wall_ns: 0,
            phase_thread_cpu_ns: Some(0),
        });
        Self {
            current,
            summary,
            observation: None,
            _work_scope: None,
            _same_thread: std::marker::PhantomData,
        }
    }

    /// Default coarse synchronous scope. Its counters and nested phase totals
    /// are inclusive; nested sequences must never be added to their parent.
    pub fn start_summary(sequence: &'static str, phase: &'static str) -> Self {
        if !tracing::enabled!(target: "exomonad_harness::timing", tracing::Level::INFO) {
            return Self::start_scoped(sequence, phase);
        }
        let observation = HostWorkObservation::new();
        let scope = observation.enter();
        let mut timing = Self::start_scoped(sequence, phase);
        timing.observation = Some(observation);
        timing._work_scope = Some(scope);
        timing
    }

    /// Opt-in diagnostic aggregation at an existing synchronous runtime boundary.
    /// An enclosing observation already owns aggregation; do not duplicate it.
    pub fn start_diagnostic_summary(sequence: &'static str, phase: &'static str) -> Self {
        if crate::host_work::has_observer() {
            Self::start_scoped(sequence, phase)
        } else if tracing::enabled!(target: "exomonad_harness::timing", tracing::Level::DEBUG) {
            Self::start_summary(sequence, phase)
        } else {
            Self {
                current: None,
                summary: None,
                observation: None,
                _work_scope: None,
                _same_thread: std::marker::PhantomData,
            }
        }
    }

    pub fn advance(&mut self, phase: &'static str) {
        self.transition(phase, InvocationOutcome::Complete);
    }

    pub(crate) fn retry(&mut self, phase: &'static str) {
        self.transition(phase, InvocationOutcome::Error);
    }

    fn transition(&mut self, phase: &'static str, outcome: InvocationOutcome) {
        if let Some(interval) = self.current.take() {
            let sequence = interval.sequence;
            self.record(interval.emit(outcome));
            self.current = Some(InvocationInterval::start(sequence, phase));
        }
    }

    fn record(&mut self, (wall_ns, thread_cpu_ns): (u64, Option<u64>)) {
        if let Some(summary) = &mut self.summary {
            summary.phase_count += 1;
            summary.phase_wall_ns = summary.phase_wall_ns.saturating_add(wall_ns);
            summary.phase_thread_cpu_ns = summary
                .phase_thread_cpu_ns
                .zip(thread_cpu_ns)
                .and_then(|(sum, value)| sum.checked_add(value));
        }
    }

    fn close(&mut self, outcome: InvocationOutcome) {
        if let Some(interval) = self.current.take() {
            self.record(interval.emit(outcome));
        }
        if let Some(summary) = self.summary.take() {
            let end_ns = observed_clock_ns(libc::CLOCK_MONOTONIC);
            let wall_ns = summary
                .monotonic_ns
                .zip(end_ns)
                .and_then(|(start, end)| end.checked_sub(start))
                .unwrap_or_else(|| summary.wall.elapsed().as_nanos() as u64);
            let thread_cpu_ns = summary
                .thread_cpu_ns
                .zip(observed_clock_ns(libc::CLOCK_THREAD_CPUTIME_ID))
                .and_then(|(start, end)| end.checked_sub(start));
            if let Some(observation) = &self.observation {
                let (phases_json, work_json) = observation.summary_json();
                tracing::info!(target: "exomonad_harness::timing",
                    timing_kind = "invocation_summary", schema = 2_u64,
                    sequence = summary.sequence, outcome = outcome.as_str(),
                    clock_domain = "CLOCK_MONOTONIC", inclusive = true,
                    coverage = "sequential_phase_intervals", aggregate_coverage = "inclusive_nested_intervals",
                    start_ns = summary.monotonic_ns, end_ns, wall_ns,
                    phase_count = summary.phase_count, phase_wall_ns = summary.phase_wall_ns,
                    unaccounted_wall_ns = wall_ns.checked_sub(summary.phase_wall_ns),
                    cpu_scope = "current_thread", thread_cpu_ns,
                    phase_thread_cpu_ns = summary.phase_thread_cpu_ns,
                    unaccounted_thread_cpu_ns = thread_cpu_ns.zip(summary.phase_thread_cpu_ns)
                        .and_then(|(total, phases)| total.checked_sub(phases)),
                    phases_json, work_json, "cell timing summary");
            }
            tracing::debug!(target: "exomonad_harness::timing",
                schema = 1, sequence = summary.sequence, outcome = outcome.as_str(),
                clock_domain = "CLOCK_MONOTONIC", inclusive = true,
                coverage = "sequential_phase_intervals",
                start_ns = summary.monotonic_ns, end_ns, wall_ns,
                phase_count = summary.phase_count,
                phase_wall_ns = summary.phase_wall_ns,
                unaccounted_wall_ns = wall_ns.checked_sub(summary.phase_wall_ns),
                cpu_scope = "current_thread", thread_cpu_ns,
                phase_thread_cpu_ns = summary.phase_thread_cpu_ns,
                unaccounted_thread_cpu_ns = thread_cpu_ns.zip(summary.phase_thread_cpu_ns)
                    .and_then(|(total, phases)| total.checked_sub(phases)),
                "compile phase sequence");
        }
    }

    pub fn finish(mut self, success: bool) {
        self.close(if success {
            InvocationOutcome::Complete
        } else {
            InvocationOutcome::Error
        });
    }
}

impl Drop for InvocationTiming {
    fn drop(&mut self) {
        self.close(if std::thread::panicking() {
            InvocationOutcome::Panic
        } else {
            InvocationOutcome::EarlyExit
        });
    }
}

impl InvocationInterval {
    fn start(sequence: &'static str, phase: &'static str) -> Self {
        Self {
            sequence,
            phase,
            wall: Instant::now(),
            monotonic_ns: observed_clock_ns(libc::CLOCK_MONOTONIC),
            thread_cpu_ns: observed_clock_ns(libc::CLOCK_THREAD_CPUTIME_ID),
        }
    }

    fn emit(self, outcome: InvocationOutcome) -> (u64, Option<u64>) {
        let end_ns = observed_clock_ns(libc::CLOCK_MONOTONIC);
        let wall_ns = self
            .monotonic_ns
            .zip(end_ns)
            .and_then(|(start, end)| end.checked_sub(start))
            .unwrap_or_else(|| self.wall.elapsed().as_nanos() as u64);
        let thread_cpu_ns = self
            .thread_cpu_ns
            .zip(observed_clock_ns(libc::CLOCK_THREAD_CPUTIME_ID))
            .and_then(|(start, end)| end.checked_sub(start));
        crate::host_work::record_phase(self.sequence, self.phase, outcome, wall_ns, thread_cpu_ns);
        tracing::debug!(target: "exomonad_harness::timing",
            schema = 1, sequence = self.sequence, phase = self.phase, outcome = outcome.as_str(),
            clock_domain = "CLOCK_MONOTONIC", inclusive = true,
            sequential_within_sequence = true,
            sequential_within_invocation = self.sequence == "compile.invocation",
            start_ns = self.monotonic_ns, end_ns,
            wall_ns,
            cpu_scope = "current_thread", thread_cpu_ns,
            "compile invocation phase");
        (wall_ns, thread_cpu_ns)
    }
}

fn observed_clock_ns(clock: libc::clockid_t) -> Option<u64> {
    let mut value = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // The clock writes a timespec only on success; unavailable observations do
    // not become zero-duration evidence or affect compiler admission.
    if unsafe { libc::clock_gettime(clock, value.as_mut_ptr()) } != 0 {
        return None;
    }
    let value = unsafe { value.assume_init() };
    u64::try_from(value.tv_sec)
        .ok()?
        .checked_mul(1_000_000_000)?
        .checked_add(u64::try_from(value.tv_nsec).ok()?)
}

/// Env var that turns on extract-side phase timing (`=1`). Off ⇒ silent.
pub const TIMING_ENV: &str = "TIDEPOOL_TIMING";

/// Line prefix of an extract-side timing line on stderr.
pub const TIMING_PREFIX: &str = "tidepool-timing ";

/// `round` value meaning "this stage is not inside a numbered answerer round".
pub const NO_ROUND: u64 = u64::MAX;

/// `node` value meaning "this stage has no answerer node of its own" (a boot
/// compile, an outer-session compile, a resident-session mirror). `NodeId(0)`
/// is a REAL, LIVE node id (`forcing.rs`'s `next_node_id` starts at 0) — never
/// reuse bare `0` as a stand-in for "no node" or its samples land on that
/// node's numbers.
pub const NO_NODE: u64 = u64::MAX;

// ---------------------------------------------------------------------------
// Stage vocabulary — Rust side
// ---------------------------------------------------------------------------

/// Model inference: the provider call that produces the turn's reply.
pub const STAGE_PROVIDER_CALL: &str = "provider_call";
/// Assembling the templated module source for the block.
pub const STAGE_TEMPLATE: &str = "template";
/// The full compile extract subprocess, spawn to exit (contains `extract.*`).
pub const STAGE_EXTRACT_SPAWN: &str = "extract_spawn";
/// Reading the extract's output files off disk.
pub const STAGE_CBOR_READ: &str = "cbor_read";
/// Decode constructor metadata and the prepared execution program.
pub const STAGE_CBOR_DESERIALIZE: &str = "cbor_deserialize";
/// Parsing the `asks.json` sidecar.
pub const STAGE_ASKS_PARSE: &str = "asks_parse";
/// Cranelift codegen: minting the fragment into the resident machine.
pub const STAGE_JIT_CODEGEN: &str = "jit_codegen";
/// Running the compiled fragment on the machine (to completion or suspension).
pub const STAGE_RUN_EXEC: &str = "run_exec";
/// Installing a prepared STG program into the resident machine.
pub const STAGE_INSTALL_PREPARED: &str = "install_prepared";
/// Reading the `.prepared.cbor` sidecar off disk.
pub const STAGE_PREPARED_READ: &str = "prepared_read";

/// Every Rust-side stage, in pipeline order — the attribution table's row order.
pub const RUST_STAGES: &[&str] = &[
    STAGE_PROVIDER_CALL,
    STAGE_TEMPLATE,
    STAGE_EXTRACT_SPAWN,
    STAGE_CBOR_READ,
    STAGE_CBOR_DESERIALIZE,
    STAGE_ASKS_PARSE,
    STAGE_JIT_CODEGEN,
    STAGE_RUN_EXEC,
    STAGE_INSTALL_PREPARED,
    STAGE_PREPARED_READ,
];

// ---------------------------------------------------------------------------
// Stage vocabulary — extract side (phase names on the stderr lines)
// ---------------------------------------------------------------------------

/// Process start to the point the GHC session is about to be created.
pub const PHASE_STARTUP: &str = "startup";
/// The `--classify` lane's `getSessionDynFlags` (`Binders.hs`
/// `classifyBlock`) — the ONLY thing this phase name denotes. The compile
/// lane's session setup + `depanal` + `load'` is [`PHASE_GHC_SETUP`] +
/// [`PHASE_GHC_LOAD`] instead; a collector must never fold those into this
/// phase even where the coarse figure would equal their sum.
pub const PHASE_GHC_SESSION: &str = "ghc_session";
/// FLAT (compile lane, both paths): session `DynFlags` setup +
/// `guessTarget`/`setTargets` + the `depanal` call alone. Partitions the
/// retired compile-lane `ghc_session` together with [`PHASE_GHC_LOAD`] — see
/// [`PHASE_GHC_SESSION`]'s doc.
pub const PHASE_GHC_SETUP: &str = "ghc_setup";
/// FLAT (compile lane, both paths): GHC's `load' LoadAllTargets` call alone
/// — a full compile of every home module (including `core2core`), separate
/// from the SECOND parse/typecheck/core2core loop that
/// [`PHASE_TYPECHECK`]/[`PHASE_LOWERING`] measure. Gets NO internal
/// decomposition — see the module doc's flat-phase-partition section for why
/// one row around the whole call is what answers C1.
pub const PHASE_GHC_LOAD: &str = "ghc_load";
/// FLAT, SESSION-PATH ONLY (absent on `normalVariant`, which never injects
/// session Vals): `injectSessionScope` splicing the live `Val.G<g>` ifaces
/// into the HPT, emitted from `sessionVariant`'s `cpAfterLoad` hook.
pub const PHASE_INJECT: &str = "inject";
/// The `--turn` mode's in-process classify substep (GHC-sourced verdict,
/// inside the booted session, before any compile work) — absent when a
/// caller supplies `--turn-verdict` and the mode skips its own re-parse.
pub const PHASE_CLASSIFY: &str = "classify";
/// Parse + rename + typecheck of the turn module (and any `--include` modules).
pub const PHASE_TYPECHECK: &str = "typecheck";
/// Desugar to Core + the simplifier passes GHC runs before we read binds.
pub const PHASE_LOWERING: &str = "lowering";
/// `Tidepool.CborEncode`: serializing the tree + metadata.
pub const PHASE_CBOR_ENCODE: &str = "cbor_encode";
/// Writing `<target>.cbor` / `meta.cbor` / `asks.json`.
pub const PHASE_WRITE: &str = "write";
/// Prepared execution: recovering the closure of exact bodies the turn's
/// prepared program reaches (`recoverPreparedClosure`), once per target.
pub const PHASE_PREPARED_RECOVER: &str = "prepared_recover";
/// Prepared execution: selecting the recovered closure's complete reachable
/// binding and identity inventory.
pub const PHASE_PREPARED_PROJECT: &str = "prepared_project";
/// Prepared execution: lowering the selected closure and forcing its wire
/// encoding. This phase owns both because lowering is deliberately lazy.
pub const PHASE_PREPARED_ENCODE: &str = "prepared_encode";
/// Whole-process wall clock as the extract itself measures it.
pub const PHASE_TOTAL: &str = "total";

/// Prefix a forwarded COMPILE-lane phase is emitted under.
pub const EXTRACT_STAGE_PREFIX: &str = "extract.";

/// Prefix a forwarded CLASSIFY-lane phase is emitted under. Distinct from
/// [`EXTRACT_STAGE_PREFIX`] — see the module doc's flat-stages section for why
/// the two lanes must never share a prefix.
pub const CLASSIFY_STAGE_PREFIX: &str = "classify.";

/// The stage name a forwarded COMPILE-lane extract phase is emitted under
/// (`extract.<phase>`) — the inside of `extract_spawn`.
pub fn extract_stage_name(phase: &str) -> String {
    format!("{EXTRACT_STAGE_PREFIX}{phase}")
}

/// The stage name a forwarded CLASSIFY-lane extract phase is emitted under
/// (`classify.<phase>`) — the inside of `tidepool_runtime::session::classify_block`'s
/// batch spawn (not something a harness turn makes; the repl's block runner
/// is this prefix's only caller). Kept under its own prefix so that spawn's
/// internal phases never merge with a `--turn` spawn's `extract.*` phases
/// (which include their OWN in-process `extract.classify` substep) when a
/// collector sums by stage name.
pub fn classify_stage_name(phase: &str) -> String {
    format!("{CLASSIFY_STAGE_PREFIX}{phase}")
}

// ---------------------------------------------------------------------------
// Sentinel rendering — the ONE place [`NO_NODE`]/[`NO_ROUND`] become words
// instead of raw `u64::MAX`, so every emitter through [`record_stage`]
// benefits without patching call sites one by one.
// ---------------------------------------------------------------------------

/// Render a stage's `node` value for display: [`NO_NODE`] as the word
/// `"bootstrap"` (a boot/outer-session compile with no answerer node of its
/// own), else the decimal node id.
pub fn render_node(node: u64) -> String {
    if node == NO_NODE {
        "bootstrap".to_string()
    } else {
        node.to_string()
    }
}

/// Render a stage's `round` value for display: [`NO_ROUND`] as `"-"` (this
/// stage is not inside a numbered answerer round), else the decimal round
/// index.
pub fn render_round(round: u64) -> String {
    if round == NO_ROUND {
        "-".to_string()
    } else {
        round.to_string()
    }
}

// ---------------------------------------------------------------------------
// Emitter
// ---------------------------------------------------------------------------

/// Emit one stage event. `bytes` is the stage's payload size where one is
/// meaningful (source length, CBOR length), `0` otherwise. `node`/`round`
/// render through [`render_node`]/[`render_round`] — [`NO_NODE`]/[`NO_ROUND`]
/// never reach a consumer as a raw `u64::MAX`.
pub fn record_stage(node: u64, round: u64, stage: &str, elapsed: Duration, bytes: u64) {
    record_stage_counts(node, round, stage, elapsed, bytes, None);
}

/// Emit a disjoint product-processing stage with its actual owner count.
pub(crate) fn record_stage_with_owners(
    node: u64,
    round: u64,
    stage: &str,
    elapsed: Duration,
    bytes: u64,
    owners: usize,
) {
    record_stage_counts(node, round, stage, elapsed, bytes, Some(owners));
}

/// Observe the existing admission ledger without creating or resetting budget.
pub(crate) fn record_inventory_work(
    stage: &str,
    output: &std::path::Path,
    operation: &tidepool_repr::execution_schema::InventoryOperation,
) {
    if let Ok((work_spent, work_remaining)) = operation.work_usage() {
        tracing::debug!(
            target: "exomonad_harness::timing",
            stage,
            output = %output.display(),
            work_spent,
            work_remaining,
            "inventory work"
        );
    }
}

fn record_stage_counts(
    node: u64,
    round: u64,
    stage: &str,
    elapsed: Duration,
    bytes: u64,
    owners: Option<usize>,
) {
    let node_label = render_node(node);
    let round_label = render_round(round);
    tracing::debug!(
        target: "exomonad_harness::timing",
        node = node_label.as_str(),
        round = round_label.as_str(),
        stage,
        ms = elapsed.as_millis() as u64,
        bytes,
        owners_known = owners.is_some(),
        owners = owners.unwrap_or_default(),
        "turn stage"
    );
}

/// Emit every phase parsed out of an extract's stderr as an `extract.*` stage.
pub fn record_extract_phases(node: u64, round: u64, timing: &ExtractTiming) {
    for (phase, ms) in &timing.phases {
        record_stage(
            node,
            round,
            &extract_stage_name(phase),
            Duration::from_millis(*ms),
            0,
        );
    }
}

// ---------------------------------------------------------------------------
// Extract-side stderr parsing
// ---------------------------------------------------------------------------

/// Phase timings parsed from a `tidepool-extract` stderr stream. Empty when the
/// extract ran without [`TIMING_ENV`] (or predates the timing lines) — an empty
/// result is NOT an error, it just means no extract-side attribution.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtractTiming {
    /// `(phase, milliseconds)` in the order the extract emitted them.
    pub phases: Vec<(String, u64)>,
}

impl ExtractTiming {
    /// Scan `stderr` for `tidepool-timing phase=<name> ms=<int>` lines.
    /// Malformed lines are skipped: this is diagnostics, never a failure path.
    pub fn parse(stderr: &str) -> Self {
        let mut phases = Vec::new();
        for line in stderr.lines() {
            let Some(rest) = line.trim().strip_prefix(TIMING_PREFIX) else {
                continue;
            };
            let mut phase = None;
            let mut ms = None;
            for field in rest.split_whitespace() {
                if let Some(v) = field.strip_prefix("phase=") {
                    phase = Some(v.to_string());
                } else if let Some(v) = field.strip_prefix("ms=") {
                    ms = v.parse::<u64>().ok();
                }
            }
            if let (Some(p), Some(m)) = (phase, ms) {
                phases.push((p, m));
            }
        }
        ExtractTiming { phases }
    }

    /// Milliseconds recorded for `phase`, if the extract emitted it.
    pub fn get(&self, phase: &str) -> Option<u64> {
        self.phases
            .iter()
            .find(|(p, _)| p == phase)
            .map(|(_, ms)| *ms)
    }

    pub fn is_empty(&self) -> bool {
        self.phases.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Default-on per-compile summary (compile-attribution lane)
// ---------------------------------------------------------------------------

/// Line prefix of the extract's ALWAYS-ON per-compile summary — unlike every
/// [`ExtractTiming`] phase line (gated on [`TIMING_ENV`]), this one is
/// emitted unconditionally by `Tidepool.Timing.emitCompileSummary`, so a
/// caller sees module count / wall time / top modules in a plain harness log
/// with no env var set. Deliberately a DIFFERENT prefix than
/// [`TIMING_PREFIX`] (`"tidepool-timing "`) — `"tidepool-compile-summary "`
/// does not start with `"tidepool-timing "`, so [`ExtractTiming::parse`]
/// never picks this line up, and this parser never picks up a `phase=` line.
pub const COMPILE_SUMMARY_PREFIX: &str = "tidepool-compile-summary ";

/// One extract invocation's default-on compile summary — module count, whole
/// compile wall time, the deferred typecheck/lowering/interface phase totals (computed
/// regardless of [`TIMING_ENV`] — see `GhcPipeline.hs`'s `tcMsRef`/
/// `loweringMsRef`), and the top-3 modules by wall time. Parsed out of a fresh
/// compile's stderr; absent when compilation threw before its summary line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompileSummary {
    pub modules: u32,
    pub wall_ms: u64,
    pub typecheck_ms: u64,
    pub lowering_ms: u64,
    pub interface_ms: u64,
    /// The deferred frontend/back end counters exclude GHC load captures.
    /// Absent counts in older diagnostics do not establish phase coverage.
    pub typecheck_modules: Option<u32>,
    pub lowering_modules: Option<u32>,
    pub interface_modules: Option<u32>,
    /// `(module, ms)` pairs, up to 3, in descending wall-time order.
    pub top: Vec<(String, u64)>,
    /// Interface-only `(module, ms)` pairs, up to 3, in descending order.
    pub interface_top: Vec<(String, u64)>,
}

impl CompileSummary {
    /// Scan `stderr` for one `tidepool-compile-summary ...` line. `None` when
    /// absent (a compile threw before reaching this line) or malformed
    /// (missing a required field).
    pub fn parse(stderr: &str) -> Option<Self> {
        for line in stderr.lines() {
            let Some(rest) = line.trim().strip_prefix(COMPILE_SUMMARY_PREFIX) else {
                continue;
            };
            let mut modules = None;
            let mut wall_ms = None;
            let mut typecheck_ms = None;
            let mut lowering_ms = None;
            let mut interface_ms = None;
            let mut typecheck_modules = None;
            let mut lowering_modules = None;
            let mut interface_modules = None;
            let mut top = Vec::new();
            let mut interface_top = Vec::new();
            for field in rest.split_whitespace() {
                if let Some(v) = field.strip_prefix("modules=") {
                    modules = v.parse::<u32>().ok();
                } else if let Some(v) = field.strip_prefix("wall_ms=") {
                    wall_ms = v.parse::<u64>().ok();
                } else if let Some(v) = field.strip_prefix("typecheck_ms=") {
                    typecheck_ms = v.parse::<u64>().ok();
                } else if let Some(v) = field.strip_prefix("lowering_ms=") {
                    lowering_ms = v.parse::<u64>().ok();
                } else if let Some(v) = field.strip_prefix("interface_ms=") {
                    interface_ms = v.parse::<u64>().ok();
                } else if let Some(v) = field.strip_prefix("typecheck_modules=") {
                    typecheck_modules = v.parse::<u32>().ok();
                } else if let Some(v) = field.strip_prefix("lowering_modules=") {
                    lowering_modules = v.parse::<u32>().ok();
                } else if let Some(v) = field.strip_prefix("interface_modules=") {
                    interface_modules = v.parse::<u32>().ok();
                } else if let Some(v) = field.strip_prefix("top=") {
                    top = v
                        .split(',')
                        .filter(|s| !s.is_empty())
                        .filter_map(|pair| {
                            let (name, ms) = pair.rsplit_once(':')?;
                            Some((name.to_string(), ms.parse::<u64>().ok()?))
                        })
                        .collect();
                } else if let Some(v) = field.strip_prefix("interface_top=") {
                    interface_top = v
                        .split(',')
                        .filter(|s| !s.is_empty())
                        .filter_map(|pair| {
                            let (name, ms) = pair.rsplit_once(':')?;
                            Some((name.to_string(), ms.parse::<u64>().ok()?))
                        })
                        .collect();
                }
            }
            if let (
                Some(modules),
                Some(wall_ms),
                Some(typecheck_ms),
                Some(lowering_ms),
                Some(interface_ms),
            ) = (modules, wall_ms, typecheck_ms, lowering_ms, interface_ms)
            {
                return Some(CompileSummary {
                    modules,
                    wall_ms,
                    typecheck_ms,
                    lowering_ms,
                    interface_ms,
                    typecheck_modules,
                    lowering_modules,
                    interface_modules,
                    top,
                    interface_top,
                });
            }
        }
        None
    }
}

/// Line prefix of the extract's per-module breakdown line — gated on
/// `TIDEPOOL_TIMING` (`Tidepool.Timing.emitModuleTiming`), so absent from
/// `stderr` unless that env var is set on the extract invocation. Distinct
/// from both [`TIMING_PREFIX`] and [`COMPILE_SUMMARY_PREFIX`].
pub const MODULE_TIMING_PREFIX: &str = "tidepool-timing-module ";

/// Parse every `tidepool-timing-module module=<name> ms=<ms>` line out of
/// `stderr` — the full per-module breakdown backing [`CompileSummary::top`]'s
/// top-3, present only when the extract ran with `TIDEPOOL_TIMING=1`. Empty
/// when absent or malformed; malformed lines are skipped (diagnostics only).
pub fn parse_module_timings(stderr: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    for line in stderr.lines() {
        let Some(rest) = line.trim().strip_prefix(MODULE_TIMING_PREFIX) else {
            continue;
        };
        let mut name = None;
        let mut ms = None;
        for field in rest.split_whitespace() {
            if let Some(v) = field.strip_prefix("module=") {
                name = Some(v.to_string());
            } else if let Some(v) = field.strip_prefix("ms=") {
                ms = v.parse::<u64>().ok();
            }
        }
        if let (Some(name), Some(ms)) = (name, ms) {
            out.push((name, ms));
        }
    }
    out
}

/// Log the full per-module breakdown at DEBUG — unlike [`log_compile_summary`]
/// (always-on, INFO), this requires BOTH the extract having run with
/// `TIDEPOOL_TIMING=1` (or [`parse_module_timings`] returns nothing to log)
/// AND a subscriber filter that includes this target at debug — matching the
/// existing gated-diagnostics discipline (bridge/haskell/CLAUDE.md's Diagnostics
/// table) rather than adding a second always-on line.
pub fn log_module_timings(modules: &[(String, u64)]) {
    for (name, ms) in modules {
        tracing::debug!(
            target: "tidepool_runtime::compile::modules",
            module = name.as_str(),
            ms,
            "compile module timing"
        );
    }
}

/// Keep the worker's bounded interface I/O counters observable for direct
/// submissions as well as daemon requests. Other stderr remains private to
/// the owning diagnostic result; these counters never affect compilation.
pub fn log_interface_counts(stderr: &[u8]) {
    if std::env::var(TIMING_ENV).as_deref() != Ok("1") {
        return;
    }
    for (name, count) in interface_counts(&String::from_utf8_lossy(stderr)) {
        eprintln!("tidepool-count name={name} count={count}");
    }
}

fn interface_counts(stderr: &str) -> impl Iterator<Item = (&str, u64)> {
    stderr.lines().filter_map(|line| {
        let rest = line.strip_prefix("tidepool-count name=")?;
        let (name, count) = rest.split_once(" count=")?;
        if name.len() > 512
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_'))
            || ![
                "exact_iface_read_calls.",
                "exact_iface_read_bytes.",
                "exact_iface_capture_write_bytes.",
                "exact_iface_decode_reads.",
                "session_iface_decode_reads.",
            ]
            .iter()
            .any(|prefix| {
                name.strip_prefix(prefix)
                    .is_some_and(|owner| !owner.is_empty())
            })
        {
            return None;
        }
        Some((name, count.parse().ok()?))
    })
}

/// Log a parsed [`CompileSummary`] at INFO — the one place this crate emits
/// compile attribution without requiring `TIDEPOOL_TIMING` or a `debug`-level
/// subscriber filter. Called once per extract spawn.
pub fn log_compile_summary(summary: &CompileSummary) {
    let top = summary
        .top
        .iter()
        .map(|(name, ms)| format!("{name}:{ms}"))
        .collect::<Vec<_>>()
        .join(",");
    let interface_top = summary
        .interface_top
        .iter()
        .map(|(name, ms)| format!("{name}:{ms}"))
        .collect::<Vec<_>>()
        .join(",");
    tracing::info!(
        target: "tidepool_runtime::compile",
        modules = summary.modules,
        wall_ms = summary.wall_ms,
        partial_typecheck_ms = summary.typecheck_ms,
        partial_lowering_ms = summary.lowering_ms,
        partial_interface_ms = summary.interface_ms,
        typecheck_modules = summary.typecheck_modules,
        lowering_modules = summary.lowering_modules,
        interface_modules = summary.interface_modules,
        whole_phase_totals_available = false,
        phase_coverage = "deferred_modules",
        top = %top,
        interface_top = %interface_top,
        "compile summary"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invocation_intervals_retain_success_refusal_retry_and_unwind() {
        use std::collections::BTreeMap;
        use std::sync::{Arc, Mutex};

        type Rows = Arc<Mutex<Vec<BTreeMap<String, String>>>>;
        struct Capture(Rows, tracing::Level);
        impl tracing::Subscriber for Capture {
            fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
                metadata.level() <= &self.1
            }
            fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }
            fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
            fn enter(&self, _: &tracing::span::Id) {}
            fn exit(&self, _: &tracing::span::Id) {}
            fn event(&self, event: &tracing::Event<'_>) {
                struct Fields(BTreeMap<String, String>);
                impl tracing::field::Visit for Fields {
                    fn record_debug(
                        &mut self,
                        field: &tracing::field::Field,
                        value: &dyn std::fmt::Debug,
                    ) {
                        self.0.insert(field.name().to_owned(), format!("{value:?}"));
                    }
                }
                let mut fields = Fields(BTreeMap::new());
                event.record(&mut fields);
                self.0.lock().unwrap().push(fields.0);
            }
        }

        let rows = Rows::default();
        tracing::subscriber::with_default(
            Capture(Arc::clone(&rows), tracing::Level::DEBUG),
            || {
                let mut success = InvocationTiming::start("prepare");
                success.advance("execute");
                success.finish(true);
                let refused = || -> Result<(), ()> {
                    let _interval = InvocationTiming::start("refusal");
                    Err(())?;
                    Ok(())
                };
                assert!(refused().is_err());
                assert!(std::panic::catch_unwind(|| {
                    let _interval = InvocationTiming::start("unwind");
                    panic!("diagnostic unwind control");
                })
                .is_err());
                let mut retry = InvocationTiming::start("first_attempt");
                retry.retry("second_attempt");
                retry.finish(true);
                let scoped = InvocationTiming::start_scoped("cell_program.admit", "diagnostics");
                scoped.finish(true);
            },
        );
        let rows = rows.lock().unwrap();
        let outcomes: Vec<_> = rows
            .iter()
            .filter(|row| row["message"] == "compile invocation phase")
            .map(|row| (row["phase"].as_str(), row["outcome"].as_str()))
            .collect();
        assert_eq!(
            outcomes,
            [
                ("\"prepare\"", "\"complete\""),
                ("\"execute\"", "\"complete\""),
                ("\"refusal\"", "\"early_exit\""),
                ("\"unwind\"", "\"panic\""),
                ("\"first_attempt\"", "\"error\""),
                ("\"second_attempt\"", "\"complete\""),
                ("\"diagnostics\"", "\"complete\""),
            ]
        );
        for row in rows.iter() {
            assert_eq!(row["inclusive"], "true");
            let start: u64 = row["start_ns"].parse().unwrap();
            let end: u64 = row["end_ns"].parse().unwrap();
            assert_eq!(row["wall_ns"].parse::<u64>().unwrap(), end - start);
            assert_eq!(row["cpu_scope"], "\"current_thread\"");
            if row["message"] == "compile invocation phase" {
                assert_eq!(row["sequential_within_sequence"], "true");
                assert_eq!(
                    row["sequential_within_invocation"],
                    if row["sequence"] == "\"compile.invocation\"" {
                        "true"
                    } else {
                        "false"
                    }
                );
            } else {
                let phases: u64 = row["phase_wall_ns"].parse().unwrap();
                let remainder: u64 = row["unaccounted_wall_ns"].parse().unwrap();
                assert_eq!(phases + remainder, end - start);
            }
        }
        let summaries: Vec<_> = rows
            .iter()
            .filter(|row| row["message"] == "compile phase sequence")
            .map(|row| (row["phase_count"].as_str(), row["outcome"].as_str()))
            .collect();
        assert_eq!(
            summaries,
            [
                ("2", "\"complete\""),
                ("1", "\"early_exit\""),
                ("1", "\"panic\""),
                ("2", "\"complete\""),
                ("1", "\"complete\"")
            ]
        );
        drop(rows);
        let summaries = Rows::default();
        tracing::subscriber::with_default(
            Capture(Arc::clone(&summaries), tracing::Level::INFO),
            || {
                let mut timing = InvocationTiming::start_summary("cell.prepare", "admit");
                for _ in 0..3 {
                    let nested = InvocationTiming::start_scoped("products.item", "decode");
                    record_host_work(HostWorkCounter::PreparedInputByte, 17);
                    nested.finish(true);
                }
                timing.advance("publish");
                timing.finish(true);
                InvocationTiming::start_summary("cell.seal", "refuse").finish(false);
                {
                    let _early = InvocationTiming::start_summary("cell.prepare", "early");
                }
                assert!(std::panic::catch_unwind(|| {
                    let _panic = InvocationTiming::start_summary("cell.seal", "unwind");
                    panic!("summary unwind control");
                })
                .is_err());
                record_host_work(HostWorkCounter::PreparedInputByte, 999);
                InvocationTiming::start_summary("cell.prepare", "fresh").finish(true);
            },
        );
        let summaries = summaries.lock().unwrap();
        assert_eq!(
            summaries.len(),
            5,
            "INFO emits summaries without fine events"
        );
        let outcomes: Vec<_> = summaries
            .iter()
            .map(|row| row["outcome"].as_str())
            .collect();
        assert_eq!(
            outcomes,
            [
                "\"complete\"",
                "\"error\"",
                "\"early_exit\"",
                "\"panic\"",
                "\"complete\""
            ]
        );
        for row in summaries.iter() {
            assert_eq!(row["schema"], "2");
            assert_eq!(row["timing_kind"], "\"invocation_summary\"");
            let total: u64 = row["wall_ns"].parse().unwrap();
            let phases: u64 = row["phase_wall_ns"].parse().unwrap();
            let unaccounted: u64 = row["unaccounted_wall_ns"].parse().unwrap();
            assert_eq!(phases + unaccounted, total);
        }
        let decode_json = |row: &BTreeMap<String, String>, key: &str| -> serde_json::Value {
            serde_json::from_str(&serde_json::from_str::<String>(&row[key]).unwrap()).unwrap()
        };
        let phases = decode_json(&summaries[0], "phases_json");
        let nested = phases
            .as_array()
            .unwrap()
            .iter()
            .find(|phase| phase["sequence"] == "products.item")
            .unwrap();
        assert_eq!(nested["count"], 3);
        assert_eq!(nested["complete"], 3);
        assert_eq!(
            decode_json(&summaries[0], "work_json")["PreparedInputByte"],
            51
        );
        assert_eq!(
            decode_json(&summaries[4], "work_json")["PreparedInputByte"],
            0
        );
        tracing::subscriber::with_default(tracing::subscriber::NoSubscriber::default(), || {
            let disabled = InvocationTiming::start_scoped("disabled", "unobserved");
            assert!(disabled.current.is_none());
            assert!(disabled.summary.is_none());
        });
    }

    #[test]
    fn diagnostic_summary_is_inactive_without_observation_and_reuses_existing_observer() {
        tracing::subscriber::with_default(tracing::subscriber::NoSubscriber::default(), || {
            let disabled =
                InvocationTiming::start_diagnostic_summary("runtime.checkout", "operation");
            assert!(
                disabled.current.is_none(),
                "inactive diagnostics must read no clocks"
            );
            assert!(disabled.summary.is_none());
            assert!(disabled.observation.is_none());
            drop(disabled);
            let observation = HostWorkObservation::new();
            observation.scope(|| {
                let timing =
                    InvocationTiming::start_diagnostic_summary("runtime.checkout", "operation");
                assert!(
                    timing.observation.is_none(),
                    "the enclosing observer owns aggregation"
                );
                record_host_work(HostWorkCounter::SourceDagNode, 7);
                timing.finish(true);
            });
            let (phases, work) = observation.summary_json();
            let phases: serde_json::Value = serde_json::from_str(&phases).unwrap();
            let work: serde_json::Value = serde_json::from_str(&work).unwrap();
            assert_eq!(work["SourceDagNode"], 7);
            assert_eq!(phases.as_array().unwrap().len(), 1);
            assert_eq!(phases[0]["sequence"], "runtime.checkout");
            assert_eq!(phases[0]["count"], 1);
            assert_eq!(phases[0]["complete"], 1);
        });
    }

    #[test]
    fn interface_counts_retain_only_closed_bounded_counter_lines() {
        let stderr = "private source diagnostic\n\
tidepool-count name=exact_iface_read_calls.Tidepool.Session.Val.G1 count=1\n\
tidepool-count name=exact_iface_read_bytes.Tidepool.Session.Val.G1 count=191\n\
tidepool-count name=unknown.private count=42\n\
tidepool-count name=exact_iface_read_bytes. count=42\n\
tidepool-count name=exact_iface_read_bytes.Owner count=-1\n\
tidepool-count name=exact_iface_read_bytes.Owner count=18446744073709551616\n\
tidepool-count name=exact_iface_read_bytes.Owner count=1 private-source\n";
        assert_eq!(
            interface_counts(stderr).collect::<Vec<_>>(),
            [
                ("exact_iface_read_calls.Tidepool.Session.Val.G1", 1),
                ("exact_iface_read_bytes.Tidepool.Session.Val.G1", 191)
            ]
        );
        assert!(interface_counts(&format!(
            "tidepool-count name=exact_iface_read_bytes.{} count=1",
            "A".repeat(512)
        ))
        .next()
        .is_none());
    }

    #[test]
    fn render_node_renders_no_node_as_bootstrap_not_u64_max() {
        assert_eq!(render_node(NO_NODE), "bootstrap");
        assert_eq!(render_node(NO_NODE), "bootstrap".to_string());
        assert!(!render_node(NO_NODE).contains("18446744073709551615"));
        assert_eq!(render_node(7), "7");
    }

    #[test]
    fn render_round_renders_no_round_as_a_dash_not_u64_max() {
        assert_eq!(render_round(NO_ROUND), "-");
        assert!(!render_round(NO_ROUND).contains("18446744073709551615"));
        assert_eq!(render_round(3), "3");
    }

    #[test]
    fn parses_timing_lines_and_ignores_noise() {
        let stderr = "\
some ghc warning\n\
tidepool-timing phase=ghc_session ms=1420\n\
tidepool-timing phase=typecheck ms=310\n\
tidepool-timing garbage\n\
tidepool-timing phase=total ms=2100\n";
        let t = ExtractTiming::parse(stderr);
        assert_eq!(t.phases.len(), 3);
        assert_eq!(t.get(PHASE_GHC_SESSION), Some(1420));
        assert_eq!(t.get(PHASE_TYPECHECK), Some(310));
        assert_eq!(t.get(PHASE_TOTAL), Some(2100));
    }

    #[test]
    fn no_timing_lines_parses_empty() {
        assert!(ExtractTiming::parse("plain stderr\n").is_empty());
    }

    #[test]
    fn parses_the_flat_ghc_setup_and_ghc_load_rows() {
        let stderr = "\
tidepool-timing phase=ghc_setup ms=142\n\
tidepool-timing phase=ghc_load ms=4533\n";
        let t = ExtractTiming::parse(stderr);
        assert_eq!(t.phases.len(), 2);
        assert_eq!(t.get(PHASE_GHC_SETUP), Some(142));
        assert_eq!(t.get(PHASE_GHC_LOAD), Some(4533));
        // Post-partition the compile lane never emits PHASE_GHC_SESSION —
        // only the classify lane (Binders.hs classifyBlock) does.
        assert_eq!(t.get(PHASE_GHC_SESSION), None);
    }

    #[test]
    fn extract_stage_names_are_prefixed() {
        assert_eq!(extract_stage_name(PHASE_TYPECHECK), "extract.typecheck");
    }

    #[test]
    fn classify_stage_names_use_a_distinct_prefix() {
        assert_eq!(classify_stage_name(PHASE_TYPECHECK), "classify.typecheck");
        assert_ne!(
            classify_stage_name(PHASE_TYPECHECK),
            extract_stage_name(PHASE_TYPECHECK)
        );
    }

    #[test]
    fn compile_summary_preserves_measured_zero_and_missing_coverage() {
        let legacy = CompileSummary::parse("tidepool-compile-summary modules=1 wall_ms=10 typecheck_ms=0 lowering_ms=0 interface_ms=0 top= interface_top=").unwrap();
        assert_eq!(legacy.typecheck_ms, 0);
        assert_eq!(legacy.typecheck_modules, None);
        let measured = CompileSummary::parse("tidepool-compile-summary modules=1 wall_ms=10 typecheck_ms=0 lowering_ms=0 interface_ms=0 phase_coverage=deferred_modules typecheck_modules=1 lowering_modules=1 interface_modules=1 top= interface_top=").unwrap();
        assert_eq!(measured.typecheck_ms, 0);
        assert_eq!(measured.typecheck_modules, Some(1));
    }

    #[test]
    fn parses_a_compile_summary_line_with_top_modules() {
        let stderr = "\
some ghc warning\n\
tidepool-compile-summary modules=39 wall_ms=361000 typecheck_ms=120000 lowering_ms=200000 interface_ms=41000 top=Harness:90000,Tidepool.Prelude:40000,Tidepool.Agent.Spawn:15000 interface_top=Tidepool.Prelude:30000,Harness:11000\n";
        let s = CompileSummary::parse(stderr).expect("summary line present");
        assert_eq!(s.modules, 39);
        assert_eq!(s.wall_ms, 361000);
        assert_eq!(s.typecheck_ms, 120000);
        assert_eq!(s.lowering_ms, 200000);
        assert_eq!(s.interface_ms, 41000);
        assert_eq!(
            s.top,
            vec![
                ("Harness".to_string(), 90000),
                ("Tidepool.Prelude".to_string(), 40000),
                ("Tidepool.Agent.Spawn".to_string(), 15000),
            ]
        );
        assert_eq!(
            s.interface_top,
            vec![
                ("Tidepool.Prelude".to_string(), 30000),
                ("Harness".to_string(), 11000),
            ]
        );
    }

    #[test]
    fn compile_summary_absent_without_summary_line() {
        assert!(CompileSummary::parse("plain stderr, no summary line\n").is_none());
    }

    #[test]
    fn compile_summary_prefix_never_collides_with_the_phase_wire_grammar() {
        assert!(
            !"tidepool-timing phase=lowering ms=10".starts_with(COMPILE_SUMMARY_PREFIX.trim_end())
        );
        assert!(CompileSummary::parse("tidepool-timing phase=lowering ms=10\n").is_none());
        let phase_only = "tidepool-compile-summary modules=1 wall_ms=1 top=A:1\n";
        // Missing phase totals -> malformed, correctly rejected.
        assert!(CompileSummary::parse(phase_only).is_none());
    }

    #[test]
    fn parses_per_module_timing_lines() {
        let stderr = "\
tidepool-timing-module module=Harness ms=4399\n\
tidepool-timing-module module=Tidepool.Prelude ms=1373\n\
some other noise\n";
        let modules = parse_module_timings(stderr);
        assert_eq!(
            modules,
            vec![
                ("Harness".to_string(), 4399),
                ("Tidepool.Prelude".to_string(), 1373),
            ]
        );
    }

    #[test]
    fn module_timings_absent_when_not_gated_on() {
        assert!(parse_module_timings(
            "tidepool-compile-summary modules=1 wall_ms=1 typecheck_ms=1 lowering_ms=1 interface_ms=0 top=A:1 interface_top=\n"
        )
        .is_empty());
    }
}
