# Bounded structural buttressing dispatch

P01 and P02 from [Argon's audit](reviews/argon/buttressing-code-smell-audit.md#4-write-disjoint-positional-argument-tuple-indexing-and-parallel-map-hygiene-parcels-argon-ba-p01argon-ba-p04)
are authorized as independent parcels. Each uses an isolated checkout of the
commit containing this contract, with a Sol high implementer. P03 and P04 remain
sequenced behind their prerequisite integration and explicit ownership release.

Dispatch base: `008938207f604a5d8c556643dc738634cc1712e1`.
`buttressing_p01` owns checkout `tidepool-g3-p01-20261027`, branch
`g3/p01-20261027`; `buttressing_p02` owns `tidepool-g3-p02-20261027`, branch
`g3/p02-20261027`. Both are Sol high. Evidence is retained beneath
`/srv/swarm/evidence/inanna/g3-buttressing-20261027/{p01,p02}`.

P01 candidate `cf9ca492aaa9ff9dd83b111d7b6025c6cd17b6fa` passed direct and
independent review and is joined as `80af26089425ba0f7cf342ef189e285e009d966c`.
Five worker controls passed and owning/direct consumer targets compiled. Broader
custody remains distinct; only the selected index/import relation is consolidated.
Exact review and evidence are in `p01/independent-review.md` and `p01/handoff.json`
beneath the evidence root above. Joined runtime verification is being prepared;
worker passes are not relabelled as joined execution. P02 source review and a
separate correction to its pre-existing boxed-error test remain in progress.

P01 owns only `tidepool/toolchain/src/checked_cell.rs`,
`tidepool/toolchain/src/declaration_context/source_admission.rs`, and
`tidepool/toolchain/src/declaration_context.rs`. P02 owns only
`tidepool/runtime/src/session/recovery_store.rs` and
`tidepool/runtime/src/session/prepared/closed.rs`. Escalate necessary edits outside
these paths before making them. Existing fixtures/tests in owned files may change;
new declared build inputs require coordination.

First checkpoint: trace constructors and real consumers, then submit the concrete
replacement records and their invariants before broad migration. In particular,
prove map key-domain relationships rather than assuming lockstep from similar
types. Native slot permits have a different key; acquisition, lease and program
maps may have distinct presence/lifetime rules. Certified group rows may include
custody beyond the selected bindings. Preserve these distinctions explicitly;
do not fill missing evidence with defaults or force global uniqueness.

Preserve ordering, duplicate/conflict refusal, ownership/drop order, error causes,
selection-scoped identity, wire layouts and equality semantics. Parse session
variables once at the actual issuing boundary without moving a failure past a
commitment. Remove obsolete tuples/maps and migrate real consumers; do not retain
parallel compatibility APIs. Omit a redundant field only after proving it unused.

Compile the owning library, its tests and directly affected consumers through
the pinned admitted commands. Execute focused production-boundary controls for
selection, aliasing/reuse, refusal and cleanup as relevant; a mechanical named
field conversion does not require mirror-image tests. Map consolidation needs a
behavioral check of the relation it now enforces. Record exact commands, counts,
artifacts and base/tip, then obtain independent review before integration.

Write-disjoint does not mean target-disjoint. Both lanes can invalidate shared
runtime/compiler inputs. Coordinate actual memory/scratch headroom and build
ownership with the phase lane; no ambient compilers, broad cache deletion or
unsupported admission flags. Do not expand into BA03 or the deferred error/lifecycle
parcels. Each handoff answers the four questions in
[the wave dispatch](wave-2-dispatch.md#first-review-boundary).
