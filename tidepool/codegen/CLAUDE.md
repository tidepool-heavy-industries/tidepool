# tidepool-codegen — prepared-STG native execution

This crate validates prepared execution programs, lowers them to Cranelift, and owns the heap, collector integration, continuation ledger, and prepared machine. GHC's internal Core stages are upstream compiler implementation details; this crate has no Tidepool Core IR or Core execution backend.

## Cost diagnostics

Enable `tidepool_codegen::image_install=debug` through the existing tracing
filter for one `native batch closure summary` per successful nonempty batch.
It reports candidate/import counts, nonliteral source edges, closure rounds
(including the final stable pass), sum/max causal membership, and sum/max site
tokens per tracked import slot. Token counts include repeated references;
they are not unique facts or bytes. Timings separate closure propagation and
post-closure installation from total batch time. The remaining time includes
pre-closure validation/preparation and the diagnostic counting traversal.
The batch ends before the runtime's subsequent native source-custody unions;
these are not included in any batch duration. Counting traversals and clocks
are disabled with the event. No source names or payloads are reported.

The `tidepool_codegen::constructor_custody` tracing target retains the complete
request constructor declaration and descriptor address at native installation,
including the machine's existing declaration and the compiled source owner. It
is emitted at `TRACE` and only observes the existing ownership check without
changing descriptor admission.

`TIDEPOOL_CODEGEN_DETAIL=1` adds native category and top-binding-inclusive
defining-module counts, blocks, emitted bytes, and native compilation time to
the `tidepool_codegen::prepared_compile` trace. Category and definition rows
carry distinct `metric_scope` fields and are emitted only for successful
compiles. It also reports dispatcher demands before and after expansion and
actual offers.

`TIDEPOOL_MEMORY_DETAIL=1` reports cumulative lifetime permanent-literal
storage and the physical-storage delta admitted by each installation. It also
reports lifetime static-region lookup calls, probes, hits, and maximum region
count when the collector or observation view drops. These counters measure
work; they do not change membership, ownership, or reclamation.
