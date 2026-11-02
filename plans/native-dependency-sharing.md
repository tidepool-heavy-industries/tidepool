# Shared native dependencies and contained Persona qualification

## Accepted scope

Replace expanded native dependency closures with shared immutable graphs while
preserving existing behavior and exact runtime authority. Then qualify a fresh
production Persona workflow before another natural DeepSeek exploration round.
Exploration ends when the model reports or a real failure/resource boundary
stops it; no arbitrary call quota or replay of interrupted effects.

The implementation base is `d57bf0081bd4b6a5cca09166dea7628d7c189469`.
The interrupted run's runtime was `2399414a70`; it did not contain these fixes.
Its request 27 was admitted before host loss and must not be resubmitted as a
recovery action. The observed 83.27 GB host peak motivates containment; it does
not establish that dependency expansion explains every byte or every delay.

## Ownership and deletion contracts

| Owner | Change | Required boundary |
|---|---|---|
| `tidepool-repr` | Generic immutable `SharedUnion<L>` | Data only; opaque graph nodes, iterative traversal, mapping and final release |
| `tidepool-codegen` | Dependency-first SCC receipt and graph-backed `SiteDependencies` | Delete global fixed-point cloning and expanded causal-member sets; retain exact per-import dependencies |
| `tidepool-runtime` | Graph-backed `NativeSourceCustody` and historical source selection | Preserve actual issuer identity, exact selected custody, and source fences |
| `exomonad-node` / host | Opt-in diagnostic run resource profile | One child slice contains host and compiler before either starts; no automatic overload restart |
| Runtime / actor | Phase and heap observations | Separate current old-space usage from last-collected live bytes; distinguish installation, execution, capture and collection |

The shared graph has no cache, authority issuer, global registry or batch-wide
arena that retains unrelated owners. Union preserves existing roots; a singleton
union reuses its child and repeated identical immediate roots are deduplicated.
One operation-scoped visitor tracks nodes across all discovered GC roots.
Multi-root fallible mapping preserves root order and sharing and releases partial
results on refusal. Deep traversal, remapping and final release must be stack-safe.

The codegen receipt contains dependency-first strongly connected components of
validated nonliteral Source edges. Each component identifies its member programs
and prior dependency components. Runtime folds direct source facts once per
component. Native import slots still carry their target's exact evidence, not a
blanket whole-batch selection. Parcel export/import remaps shared nodes once per
operation and preserves exact program identity, rows and manifests.

Runtime missing keys are neutral; explicit Unknown remains sticky. Equal compiler
facts do not merge distinct physical source issuers. Bulk selection produces a
fresh selected leaf so unrelated owners can be released. Semantic comparison may
materialize each operand once, never traverse the whole graph per selected key.
Joined migration acceptance requires the historical-source repair's strong
regression history as well as the graph-specific controls.

Successive World items carry completed native acquisition custody into later
linking while retaining the stage's frozen TYPE, lexical and source selections.
Exact occurrence and ordered-child checks remain authoritative; equal code alone
cannot equate package acquisitions. Keep the same-stage overlapping HOME/PACKAGE
history, both item orders and later-stage demand in joined qualification.

## Diagnostic run contract

Ordinary production launch behavior stays unchanged. The selected diagnostic
profile admits one exact per-run child slice before initial compiler creation:
24 GiB aggregate `MemoryHigh` and `MemoryMax`, zero swap, and four CPU equivalents.
Both diagnostic units inherit the manager's normal shutdown grace, use
`OOMPolicy=kill`, disable automatic restart, and route failure to one run-owned systemd target that stops the aggregate slice.
Register and verify that target before starting the initial compiler. This is
manager-driven fail-stop after a service failure, not atomic kernel group kill.
The failure target is a stop signal, not an irreversible latch: host launch
depends on the exact once-only compiler scope through `BindsTo` and `After`,
and forward verification checks its active invocation and daemon epoch. A late
host launch after compiler failure must execute no workload. Same-run diagnostic
re-arming after a terminal resource failure remains unsupported.
The installed systemd manager resets direct slice `memory.oom.group` writes when
realizing child services; those writes cannot establish a stable launch contract.
The owner reads back limits, cgroup identity, process membership, and the exact
failure target's loaded path and stop dependency. A stopped or killed owner
retains its real cleanup uncertainty; absence of a process is not a close receipt.
Reports and journals survive outside the run's resource group. Recovery is an
explicit operation, never an automatic replay of requests or tools.

The 24 GiB ceiling is an operational diagnostic budget, not a supported-program
size limit or a forecast of steady-state memory. Compare measured usage and
retained graph size before proposing a different budget.

## Remaining acceptance and integration

Resolve the boundaries exposed by the joined request/await control before another
exploration run:

- Historical typed observers must carry their defining compiler's complete site
  metadata. A selected executable site alone is insufficient: the actual parked
  `result_type_witness` consumer must authenticate a previously published helper
  as well as a direct call. Preserve the original canonical type and interface
  evidence through publication and recovery; do not manufacture it from rendered
  names or authorize all available sites. Include progress and activation input
  consumers in the bounded transport audit.

For historical sites, put sealed per-group companions in the existing compiler
module receipt and durable home certificate, then retain them with
`OriginalNativeWitness` and select through `SelectedNativeSites`. Reuse the
existing asks codec and original canonical signature bytes. Keep executable
TPMOD/TPGRP bytes unchanged. New-format records must distinguish missing metadata
from an authenticated empty census. Legacy no-site Originals may remain valid
after checking their native census; legacy siteful records must not gain
fabricated witnesses. Preserve their existing refusal unless a separate migration
explicitly requires recompilation.
Fresh native receipt rows require the complete companion census, including an
authenticated empty census. Cached legacy absence must match the exact retained
Original certificate; it cannot erase an existing companion. A merge involving
unavailable metadata must retain any known metadata for conflict checks, so a
later incompatible contribution refuses independently of merge order. Authenticate
companions at every group issuer, including pending inherited groups and unused
supplied groups.

Result/progress observers need exact type evidence; activation rendering also
needs its actual compiler output's instance and negative-evidence context.
A composed output participating in a site must retain its own authentication;
a genuinely absent site is neutral. Incomplete participation remains incomplete
through later joins while preserving known contexts for conflict validation.
The actual parked-site consumer refuses incomplete evidence before capture.
Existing imported-site controls deliberately retain distinct execution contexts
for two compiled outputs containing the same stable helper site. Do not infer a
single definition-time display owner from the helper's name or native identity.
A newly compiled output authenticates selected historical HOME metadata against
its exact type interfaces and uses its own execution evidence. Already retained
value provenance keeps its original execution owner. Independently, historical
runtime source custody keeps its actual defining source and epoch. Verify these
routes against later instance changes, exact source fencing and ambiguous-context
refusal. No declaration-time execution snapshot or second metadata registry is
needed.

Resolve the retained-display HOME membership boundary before release. The exact
preview request carries a private native Original chosen by the request's
`AdvertisedNativeOriginals`, independently of compiler namespace roles.
Authenticate conditional HOME membership through that exact advertised artifact
and the existing recorded group choice; retain its issued binding and ordered
package-slot checks. Broad native custody cannot substitute for the advertised
choice. Keep ingress ordering: unused annotations must authenticate even without
executable demand. Later target applicability still compares the exact selected
physical group, allowing lawful target-specific historical alternatives. Preserve
compiler-role precedence, version and ordinal checks, ambiguity refusal, and
failure atomicity. No new wire format or parallel selection owner is needed.

The preview's remaining executable-root gate is separate from conditional HOME
validation. Interface-only/private Full availability intentionally lacks an
independent root choice. Preserve the generic `verified_root_choice` refusal.
At preview output admission, authenticate the actual preview completion before
native target selection and carry exact external Source direct-use choices from
the original display owner and the same request/operation. Reuse the existing
native-demand owner for group certification, but retain direct roots separately
from its transitive closure. Merely promoting compiler roles or carrying demanded
source support does not issue those choices. Restrict this handoff to the original
display graph and canonical/native acquisitions; current output retains its own
issuer. Qualify with the real retained-prefix preview and generic private-Full
root-refusal controls before rebuilding Persona.

Finish the historical helper controls through actual declaration publication:
each monomorphic or effect-polymorphic declaration needs its own checked-item
completion. Repair the available-versus-selected test premise using real retained
custody rather than demanding unrelated groups in a target's executable selection.
Keep the original failures separate from the repaired fixture evidence.
Read cached immutable provenance through the existing `TurnCode.provenance`
owner; do not re-admit completed checked items to observe metadata. Alias-scope
negative controls need fresh, unconsumed checked authority before their one
successful run. The distinct-original-context fixture must establish both shared
TYPE acquisition and the actual runtime source custody through production
issuance before testing rendering ambiguity; compiler publication alone cannot
transfer historical source custody. Its earlier independent-compilation setup
remains unqualified, and speculative publication-based setup changes are withdrawn
pending this fixture design.

Build one matched production runtime after these repairs. In a fresh workspace,
run the prepared request/await history through actual child execution and parent
continuation, with admitted effects, output and cleanup checked. Then start
natural DeepSeek exploration under the diagnostic profile. Component passes alone
do not qualify this final workflow. Record native phase timings and process/cgroup
peaks; linear graph storage does not by itself establish live speedup or explain
the previous 83 GB peak.

Evidence root:
`/srv/swarm/evidence/inanna/persona-blockers-20261031/workflow/exploration-repaired-20261101`.
Keep immutable candidate OIDs, actual artifact identities, executed counts and
terminal receipts with the evidence. Update this plan by removing completed
obligations rather than appending checkpoint narratives.
