# Resident execution

A warm notebook turn should pay for changed source and the code it uses.
Keep GHC responsible for language semantics, typed source and lowering.
Keep values, closures, native execution, effects and publication in Rust.
Optimize elapsed time through the next model request, then contention across
actors. GHCi provides a language and latency reference.

[The current measurements](frontier.md) cover support selection after an
import prologue, source discovery, recovery on a sibling worker, retained
memory and delivery to the next model request.

[Reuse across stages and workers](reuse.md) compares the preceding hosted
builds for warm displays, long histories, worker changes and eight actors.
It also measures what stays live when the compiler drops selected caches.

[Where a warm display allocates 1.35 GB](allocation.md) breaks down the
compiler cost by phase and separates diagnostic overhead from ordinary work.

[Selected support and GC measurements](selection.md) compare 50 identical
display inputs and trace a one-second pause through the resident GHC heap.

[Follow a cell through the compiler, runtime and next request](usage.md).
The measurements cover private integers, staged declarations and effects,
50 warm displays, the history matrix and eight concurrent actors. They
include the worker placement split and commands for repeating the runs.

**Start with [the executable comparison](evidence.md).** It measures which
bodies could be avoided. It gives no permission to omit a body. The compiler
must also establish future publication and recovery obligations.

| Epic | Independently reviewable deliverable | Join |
| --- | --- | --- |
| [B1](epics/B1-demand/) | Root and edge discovery checked against emitted programs | B2 |
| [B2](epics/B2-preparation/) | Demand-independent identities and selective preparation | B1, B3 |
| [B3](epics/B3-fragments/) | Exact fragment and selection issuance, including cold append | C1 |
| [C1](epics/C1-admission/) | Authenticate a fragment once and bind each new use | B3, C2 |
| [C2](epics/C2-compiler-world/) | Incremental successor, invalidation and recovery | C1, C3 |
| [C3](epics/C3-runtime/) | Install only acquired code and preserve effect order | V |
| [V](epics/V-verification/) | Independent recomputation, refusal histories and delivered-turn costs | Every join |

Commands assume warm production outputs in an admitted checkout. Check
[build admission](../../docs/swarm-builds.md) and size storage for the
actual checkout before a cold build.

Use the [contracts](contracts.md) to exchange results, the
[execution waves](execution-waves.md) to divide edits and the
[decision record](decisions.md) to resolve scope. The existing
[demand-driven design](../demand-driven-native-products.md) describes the
whole-product assumptions these changes must retire together.

## Why these seams

For a single executable stage the [World worklist](../../bridge/haskell/src/Tidepool/CompilerProducts.hs)
follows lowered globals from all item roots and certifies only the reached
groups of fresh or canonical support. The [wire contract](../../docs/compiler-work-map.md)
preserves that coverage through transfer and recovery.
[HOME preparation](epics/B2-preparation/) follows this demand into the
original Core graph. A checked import or pragma prologue can precede the
executable. Authorized activation previews can reuse units of the same
original in either direction. Declarations and multi-stage publication
still require whole products. A process restart rebuilds missing units
from admitted Core.

Selected bytes still contribute to the module seal, so overlapping
selections can have different certificates. B3 and C1 address adding
groups under a stable original without changing earlier references.

The smallest useful deployment is one matched compiler and host passing a
cold declaration, two disjoint first demands, cancellation and recovery.
Keep a working integrated revision at every step. A second production
compiler path would double the invalidation and recovery obligations.
