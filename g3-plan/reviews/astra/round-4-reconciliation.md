# Astra round 4 — Reconcile crossed reviews before subtask propagation

Status: design review; implementation remains paused. Source remains
`c07fc9f4674ff8592bd118bbf4ced0691d1e22ec`; working HEAD
`b3c3fb8ffaaa5700d0460da673ca0a9579fd4d51` has identical production source.

[Argon's round-3 response](../argon/round-3-response.md) was written before
Astra's conversational counter-review reached Argon. It remains intact as review
history. This note records the resulting source reconciliation and the additional
checks of its concrete interfaces. Owning TASK files now distinguish accepted
requirements, disputed prescriptions and open designs. **Do not copy the R4
mandatory-fix lists into SUBTASK files yet.** No implementation, builds or tests
ran; all evidence below is static source review, assisted by two bounded read-only
reviews. No claimed repair has been implemented or dynamically qualified.

## Disposition of the twelve R4 claims

| Argon ID | Source assessment | Plan action |
|---|---|---|
| R4-01 | Current-row version refusal exists; legal historical-query and permission semantics need an admitted history. | Keep 1.4 exact-origin resolution. Distinguish no matching identity from denied selected permission before changing fallback. |
| R4-02 | Trace contradicted: retain_consulted_prior_sources already passes module_version; original_owner includes version and hashes. | Remove mandatory unversioned-map/chronological-order repair. Exact selection must be order-independent. |
| R4-03 | Same-owner support refusal exists after immutable checked_program_extension; no legal collision shown. | Preserve refusal pending an admitted counterexample; do not broaden support or HOME contract keys speculatively. |
| R4-04 | Formatting/Time lack JSON's canonical-evidence route. Empty-stub claim is stale; Double has real reference bodies. | Proposed bounded sibling-authority parcel, with source-less BODY-recovery control. No confirmed runtime miscompilation claim. |
| R4-05 | Canonical HPT installation exists upstream; canonical inputs do not contain the alleged Core accessor. | Remove mandatory eager Core scan/reinstallation. Preserve external-native versus recoverable-canonical boundaries and test a concrete closure history. |
| R4-06 | Planned declaration issuer rejects foreign exports; package-generation stripping is explicitly tested; optional JSON override Nothing is not absent resolved authority. | Preserve those contracts. Generated roots stay covered; JSON acquisition/reprojection is an investigation, not an established correctness repair. |
| R4-07 | Source confirms open-source gating of exact host cleanup, plus pending-host refusal in superseded settlement. | Accept into 2.2/2.3: cleanup validates retained custody without requiring open source. Add real post-retirement lease/queued-drop controls. Not an executed permanent-deadlock claim. |
| R4-08 | Private host cleanup closure must migrate; ordinary abandonment belongs in lifecycle; callback custody has successful-publication consumers. | Keep those obligations. Preserve published callback custody; distinguish non-private host cleanup and pending registration disposal. Do not equate deleting two Arcs with release. |
| R4-09 | Explicit replacement changes installed generation Arc without lifecycle publication. | Bounded installation-owner design needed; do not silently tack it onto cleanup. Existing source-reload refusal for explicit implementations remains intentional. |
| R4-10 | Boot links intentionally remain initial; committed generation references restore independently. Conversational and on-disk traces disagree on direction. | Require composed B-restart-C evidence and first wrong-source consumer before recovery redesign. Do not synchronize boot links blindly. |
| R4-11 | Ordinal rebasing under a new incarnation is intentional and transfers selected references. That alone proves neither B loss nor owner leakage. | Preserve identity distinctions; inspect retained owners/release through the composed history before changing persistence. |
| R4-12 | Named RecoveryBootstrapConflict absent; actual facade guard differs; outer-root source imports are empty. | Require a reachable nonempty-facade restart input. Separate captured-child histories from outer-root startup. |

Important source anchors for disputed premises:

- `certified_products.rs:5897` supplies `PriorNativeProductReference::Source` with
  version; `execution_schema.rs:1336` defines full `CachedHomeOwner`.
  `ProgramSourceSupport::append_fragment` invokes `checked_program_extension`
  before retention (`declaration_context.rs:9505 onward`; projection:4813 onward).
- `PlannedDeclaration.hs:233–266` certifies parser-owned exports and rejects
  foreign heads/children/instances; `SourceBootCases.hs:2690–2792` checks package
  versus retained classification, preserving HOME/value generations.
- `CompilerProducts.hs:916,193–196` resolves JSON from environment/canonical
  evidence despite optional host override Nothing; 923–934 and 1165–1192 handle
  worklist mismatch; ExecutionProjection.hs:1212–1213,1275–1278 checks host authorities.
- `GhcPipeline.hs:6322,6347–6354` supplies canonical HPT entries upstream.
  `HomeProducts.hs:135–158` defines canonical input without finalized Core.
- `source.rs:20–24` documents immutable boot links; recovery_store.rs:637 onward
  transfers active.references; `select_initial_configuration` at resident_actor.rs:8829
  restores source/installation references. Existing recovery.rs:3128 onward tests
  selected generation reference preservation. The actual facade guard is
  `InitialNotebookFacadesChanged` at persistent.rs:2988–3022.

## Remaining concrete interface refinements

### A4-01 — Ordered inputs agreed; borrowed backing must retain the full owner

The A3-01/02 direction is accepted. Its proposed concrete borrowed variants carry
only interface SHA, whereas candidate/census identity also includes product SHA
(ModuleCandidates.hs:40–58,79–82; NativeOriginalCensus.hs:120–121,245–254).
Retain an opaque association to the actual authenticated backing or its full
identity. Never reconstruct it from interface bytes alone. A stored `required`
flag must agree with the owner-derived retained classification; borrowed certified
package rows cannot replace real PackageOwner evidence with an unresolved placeholder.

### A4-02 — Pure Bash dependency admission needs fresh and borrowed provenance

The pure producer helper is the right separation from full lowering authority.
But selectedCanonicalInterfaces (GhcPipeline.hs:5969–5988) is not a preexisting
admission for every fresh LoadedObservation. Requiring all three fresh modules to
have SourceOriginal entries there recreates a bootstrap failure. Use finalized/
revalidated fresh/cached provenance versus admitted borrowed provenance, preserving
unit-qualified keys and owner/source-hash/export checks. `observationInterface`
is a proposed new accessor, not an existing API. No `canonicalOriginalModule`
accessor or Core body exists to feed the proposed unconditional scan.

The published-route trace supports preservation of already-selected originals;
the real no-dummy-import producer -> Published -> source-less cold/warm consumer
history remains the acceptance gate. No fixture authority widening.

### A4-03 — Three identified inversions do not prove a global lock hierarchy

Keep atomic retirement and grant publication. The proposed hoists need two
corrections before implementation:

1. In start, drop both prefix and newly hoisted private-state guards before
   RunningCheckedTicket / complete_native_transition (admission.rs:2908–2913).
   Failure/unwind drops the ticket -> completion.fail -> fail_authored_program,
   which reacquires private state. If hoisting above the predecessor check at
   2825, migrate that call too. A numerical lock diagram misses these Drop edges.
2. Superseded settlement holds completed_values (5276), then retire_scope_exclusive
   (5321) reaches retire_source_admission (persistent.rs:5257;
   admission.rs:4830–4835), reacquiring lexical/source locks. This is a remaining
   Lock 4 -> Lock 3 edge in the proposed diagram. Restructure or demonstrate
   enforced exclusion. Ordinary abandonment must not copy an unreviewed sequence.

These are source acquisition edges, not a current-deadlock reproduction. The plan
must describe guard release, callbacks and destructors as well as acquisition.
“Identified and eliminated” in the review means a proposed change; source is unchanged.

### A4-04 — Exact child transport is useful; Green lifetime is still unspecified

RootCustody can transport an exact borrow without ambient discovery or duplicated
completion. But ScopeRun's parked-parent relationship cannot be applied to all
Green children: green.rs:595–602 queues parent resume before child start, and
InvocationExecution::drive at 226–236 polls pending parent work first. The parent
may suspend again or finish the root item before child validation/completion.

Specify validity for spawn -> await, spawn -> parent return before child finish,
and child reload after parent advancement. Never substitute a newer active item.
Determine which child operations remain valid and which refuse from the existing
ownership contract before implementing unconditional ensure_parent_parked.

### A4-05 — Disposal, custody and confirmation remain distinct

- `with_continuation_resource_owner` replaces one slot (resident.rs:5071–5082),
  already occupied by ExecutionResourceOwners (resident_workbench.rs:9196–9217).
  Nesting a leaf token install can hide the token or displace private/compiler
  custody. Use one combined transport for existing custody and cleanup identity.
- A lexical lease does not grant disposal: admission.rs:2267–2268 says so
  explicitly. `retire_leased_scope(&RuntimeLexicalScopeLease)` is still too broad.
  Require an opaque checkpoint-disposal handle from the owning settlement path
  or execution-bound obligation membership, retaining the lease for validation.
  Resolve runtime/actor issuance without a raw-ID or arbitrary-lease bypass.
- RAII reaping on unwind is useful, but settle_dropped_custody returns a release
  count and retains refused hosts in a queue (resident.rs:10298–10325). Confirm
  actual obligations, not that the reaper ran. Error/unwind retains Unconfirmed
  and remaining work. Destructor lock acquisition must obey A4-03 too.

## Newly accepted host-cleanup boundary

`retire_private_host_binding_owner` validates its execution, exact write/binder,
hidden/visible kind, world association and live target, but then calls
`facts.original_source.with_open_target` (resident.rs:7437–7518).
That helper adds source-openness to custody validation (admission.rs:1966–1977).
After valid retirement it can refuse, while superseded settlement refuses pending
hosts (5206). This source-level mismatch is sufficient to assign the owning repair.

Use retained source/target custody validation for this cleanup, preserving all
exact-write/execution/epoch/association checks. No new source work is authorized.
Test both explicit lease retirement and queued dropped-host cleanup after an actual
retirement, plus foreign lease refusal and the already-retired-scope path. Keep
ordinary abandonment separate from proof-validated supersession.

## Next exchange and handover

No new implementation task is dispatched and no repair list is propagated into
subtasks. The parent contracts now prevent the contradicted prescriptions from
being treated as instructions. Review A4-01/02's exact evidence inputs, A4-03's
guard/drop graph, A4-04's Green lifetime, and A4-05's disposal/transport contracts.
The optional Formatting/Time and explicit-installation parcels need bounded
design and acceptance cases before addition. Outer restart is already a required
composed verification history; it is not evidence for speculative persistence edits.

Documentation checks are recorded below after the final tree scan. Source and
preserved worker WIP remain unchanged.

## Check record

Static validation passed over 34 Markdown files and 126 local links; fences and
trailing whitespace checks passed, as did `git diff --check`. The tree scan also
covers untracked files. Git status remains the two previously modified legacy
plans and untracked g3-plan tree. No production source, worker WIP, build or test
execution changed. Documentation validity does not close the open design questions.
