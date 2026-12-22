# tidepool-codegen — prepared-STG native execution

This crate validates prepared execution programs, lowers them to Cranelift, and owns the heap, collector integration, continuation ledger, and prepared machine. GHC's internal Core stages are upstream compiler implementation details; this crate has no Tidepool Core IR or Core execution backend.

## Cost diagnostics

Enable `tidepool_codegen::image_install=debug` through the existing tracing
filter for one `native batch closure summary` per successful nonempty batch.
It reports candidate/import counts, nonliteral source edges, dependency
components and their direct edges, and the physical shared site graph's nodes,
edges, leaves and leaf token entries. Leaf entries are not globally unique
facts or bytes. `heap_reserve_bytes` measures the contiguous space requested for
the batch's heap tops. `installation_collections` counts nursery collections
during that installation, including collections forced by heap verification
or from-space poisoning. Timings separate component construction and
post-closure installation from total batch time. The remaining time includes
pre-closure validation/preparation and the diagnostic counting traversal.
The batch ends before the runtime's subsequent native source-custody unions;
these are not included in any batch duration. Counting traversals and clocks
are disabled with the event. No source names or payloads are reported.

Native batch receipts carry dependency-first SCCs of the admitted nonliteral
source edges. Do not reconstruct an all-pairs reachability matrix. Each import
slot retains its target component's site evidence, while constructor and export
roots compose their actual inputs. Site evidence is a reachable-only immutable
union graph: GC visits all roots under one operation-scoped visitor, and parcel
transfer remaps shared nodes once across all roots after exact instance and row
validation. Flattening belongs only in bounded independent test oracles.

The `tidepool_codegen::constructor_custody` tracing target retains the complete
request constructor declaration and descriptor address at native installation,
including the machine's existing declaration and the compiled source owner. It
is emitted at `TRACE` and only observes the existing ownership check without
changing descriptor admission.

`TIDEPOOL_CODEGEN_DETAIL=1` adds native category and top-binding-inclusive
defining-module counts, blocks, emitted bytes, and native compilation time to
the `tidepool_codegen::prepared_compile` trace. Category and definition rows
carry distinct `metric_scope` fields and are emitted only for successful
compiles. It also reports emitted dynamic dispatchers, callable offers and
`exact_import_slots`. Each distinct eligible global gets two unmanaged
installation words for its Tail entry and defining environment. A checked
batch source or machine-issued native lease can bind the pair. The managed
closure stays in its traced import slot. Ordinary handles and parcel imports
use the emitted dispatcher. Slot counts measure compiled opportunities.
Measure actual resolver calls separately from generated dispatcher counts.

`TIDEPOOL_MEMORY_DETAIL=1` reports cumulative lifetime permanent-literal
storage and the physical-storage delta admitted by each installation. It also
reports lifetime static-region lookup calls, probes, hits, and maximum region
count when the collector or observation view drops. These counters measure
work; they do not change membership, ownership, or reclamation.
