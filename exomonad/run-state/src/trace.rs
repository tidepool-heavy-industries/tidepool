//! JSONL event format shared by host tracing and trace readers.

use tracing_subscriber::Layer;

/// Target for the text a cell actually carried. It is written to the run-local
/// JSONL file and to nothing else: the human log and the tmux pane switch it
/// off explicitly, and no request-update payload is ever routed here.
pub const CONTENT_TARGET: &str = "exomonad::content";

/// Directives for the JSON trace. Spans and their fields at `info`, the
/// content target in full. `EXOMONAD_TRACE` replaces the whole set when a run
/// wants more (or less).
fn host_trace_filter() -> tracing_subscriber::EnvFilter {
    let configured = std::env::var("EXOMONAD_TRACE").ok();
    let directives = configured
        .as_deref()
        .filter(|value| !value.is_empty())
        // Cranelift logs the full text of every function it defines at
        // `info`, hundreds of kilobytes each; one cell wrote 390 MB of it.
        .unwrap_or("info,cranelift_jit=warn,cranelift_codegen=warn,exomonad::content=trace");
    tracing_subscriber::EnvFilter::new(directives)
}

pub fn json_layer<S, W>(trace_writer: W) -> impl Layer<S> + Send + Sync
where
    S: tracing::Subscriber + for<'span> tracing_subscriber::registry::LookupSpan<'span> + 'static,
    W: for<'writer> tracing_subscriber::fmt::MakeWriter<'writer> + Send + Sync + 'static,
{
    // Span close carries the duration and every field recorded during the
    // span, which is what makes one cell reconstructable from this file
    // alone.
    tracing_subscriber::fmt::layer()
        .json()
        .with_current_span(true)
        .with_span_list(true)
        .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
        .with_ansi(false)
        .with_writer(trace_writer)
        .with_filter(host_trace_filter())
}
