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
Historical-source repair must qualify before the overlapping runtime migration.

## Diagnostic run contract

Ordinary production launch behavior stays unchanged. The selected diagnostic
profile admits one exact per-run child slice before initial compiler creation:
24 GiB aggregate `MemoryHigh` and `MemoryMax`, zero swap, four CPU equivalents,
and group OOM handling. The owner reads back limits, cgroup identity and process
membership. Host restart is disabled for this profile. A stopped or killed owner
retains its real cleanup uncertainty; absence of a process is not a close receipt.
Reports and journals survive outside the run's resource group. Recovery is an
explicit operation, never an automatic replay of requests or tools.

The 24 GiB ceiling is an operational diagnostic budget, not a supported-program
size limit or a forecast of steady-state memory. Compare measured usage and
retained graph size before proposing a different budget.

## Acceptance and integration

1. Qualify the primitive against an independent flat oracle: empty/singleton,
   diamonds, overlapping leaves, duplicate roots, incremental traversal, fallible
   remap cleanup, selected-owner release and deep stack-safe destruction.
2. Qualify codegen/runtime against independent reachability and flat-custody
   oracles: chains, cycles, disconnected components, literals, existing anchors,
   positive site tokens, explicit Unknown and distinct actual issuers. Exercise
   GC and parcel round trips through production consumers. Stored nodes/edges
   must grow with the input graph rather than expanded transitive membership.
3. Run the historical A/B source counterexample with independent actual issuers.
   Fence A, prove B still admits, then demand an unanchored A helper and require
   refusal before effects, publication or native installation. Preserve cold
   recovery refusal when live authority is unavailable.
4. Validate containment with tiny disposable units: two leaves share the cap,
   failure does not restart the host, and an unrelated sibling survives. Retain
   exact commands, process/cgroup identities, limits, exits and cleanup evidence.
5. Compile joined production and test consumers. Use bounded native batches of
   8, 16, 32 and 64 programs with declared immutable fixtures to compare structural
   growth and measured cost; do not reproduce the uncontrolled 83 GB run.
6. Build one matched production runtime. In a fresh workspace, run the prepared
   request/await history through actual child execution and parent continuation,
   with admitted effects, output and cleanup checked. Then start natural DeepSeek
   exploration under the diagnostic profile. Component passes alone do not
   qualify this final workflow.

Evidence root:
`/srv/swarm/evidence/inanna/persona-blockers-20261031/workflow/exploration-repaired-20261101`.
Keep immutable candidate OIDs, actual artifact identities, executed counts and
terminal receipts with the evidence. Update this plan by removing completed
obligations rather than appending checkpoint narratives.
