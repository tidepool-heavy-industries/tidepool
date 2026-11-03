# Toolchain and compilation policy

This crate owns toolchain/stdlib discovery, deploy compatibility, shared paths,
compile diagnostics, and the one policy-bearing artifact compile front door.
It sits below `tidepool-runtime` and must not depend on runtime/session errors.

- All compilation policy enters through `artifacts`; do not add an alternate
  frontend or an invocation-output memo alongside the physical compile path.
- Acquire required named outputs from the ordered request through the typed
  physical-output owner. Native products require their paired package sidecar;
  portable output never grants native certificate authority. Keep missing and
  inaccessible members distinct, decoding bounded and cancellation a refusal.
- Compiler evidence owns consumed bytes and import-resolution witnesses.
  Authored dependencies retain path identity; generated source markers exclude
  scratch-directory identity. Native candidates and retained
  entries validate that evidence through their own certified reuse boundaries.
  CPP, TH and other untracked inputs cannot authorize replay without complete
  evidence; completed source observations remain distinct from replay eligibility.
- `CertifiedSourceSelection` owns compiler roles. Full artifact custody and
  `recovery_products` may retain several native versions of one module.
  Recovery acquisition distinguishes their full certified `ArtifactId`s, even
  when `CachedHomeOwner` is equal. Namespace uniqueness belongs to each restored
  context; dependency conflicts belong to the exact consuming closure, not the
  union of historical payloads. Keep duplicate original references and mismatched
  descriptors rejected independently of that policy.
  Authored consumers use the issued `SelectedOriginalClosure`. Validate its
  native dependencies through exact artifact/group edges, including historical
  children, rather than flattening custody into a module map. History tests
  must carry certification through the production consumer that needs selection.
  Recovery tests acquire independently issued contexts together, then restore
  each exact context separately. Include equal cached owners with distinct
  certificates, and a refusal control where one selected consumer requires
  conflicting originals. Isolated graph validation does not exercise acquisition.
  A native group can retain an exact issued carrier without an Original entry
  in the compiler namespace. Test that case alongside explicit namespace choices
  and genuinely competing group carriers. A broader artifact lookup must not
  discard an existing exact selection or silently override an explicit choice.
  Retaining a complete native carrier must preserve its available exact child
  carriers for unselected bodies. Keep that byte custody separate from source
  roots, compiler input roles and executable group demand. Exact custody seeds
  retain artifact or group nodes through snapshots and recovery;
  only issued roots and their closure select executable groups. Later requests can
  select another body without recreating its issuing dependency versions.
  Closed compiler namespace and native issuance obligations are distinct.
  Fresh output validates its own body and dependency obligations; inherited
  selected groups remain with their input issuer. Test native dependency edges
  that overlap an older selection, not only canonical interface requirements.
  Complete authored group custody can issue private native availability only
  through one recorded original carrier paired to the selected canonical binding.
  Artifact-only custody and unions across carriers cannot supply that proof.
  Availability preserves exact dependency graphs without selecting executable
  groups or restoring source, lexical or instance authority.
  An explicit Original excludes other equal-interface bodies as optional
  availability roots, not as exact dependencies of surviving issued bodies.
  Keep required historical edges and validate their namespace conflicts.
  Distinguish consuming an already issued dependency from qualifying new Full
  availability. An interface-only consumer may retain a historical dependency's
  exact closure when canonical bytes agree, without rebinding its edges. Check
  the effective projected role, not just the parent view: an incoming Original
  may not yet appear in the parent's namespace. Explicit Original selection and
  Full qualification retain their stricter binding requirements.
  An opaque native offer owns its group proof separately from its receiving
  artifact view. Carrier-only retention cannot be turned into group ownership
  by copying roots. Availability fixtures consume the existing checked issuer
  with the same projection, view and offer, then carry its normalized result;
  they do not reconstruct or reissue graph permissions.
  Published originals retain their issuer's immutable artifact/group selection
  separately from later executable demand. Reopening and recovery validate that
  proof against exact retained custody; a broader inventory cannot recreate it.
  Equal immutable artifact payload IDs do not imply equal exact dependency
  bindings. Each issued graph binding owns its canonical children and native
  edges; reuse bytes without borrowing another selection's ambient owner map.
  Value-interface extensions carry their issued compiler roles and selected
  native issuer before joining custody. Other captured source offers keep their
  exact graphs as custody rather than competing native roots for equal payloads.
  Retaining original byte custody copies owned binding nodes, not payload roots
  that would require a new namespace choice.
  Native group nodes have their own issuing scope. Their explicit carrier edge
  may target an artifact binding from an earlier selection; never manufacture
  an artifact node from a group's scope. Validate typed artifact/group node
  membership, and follow the recorded carrier edge when selecting group demand.
  Live views traverse only authenticated immutable scope snapshots. Each view
  owns a persistent payload map filtered to its selected and hidden-custody
  closure; proof-only ancestors retain no sibling payloads. The inventory may
  weakly intern equal semantic facts, never acquisition witnesses or payload
  authority. Issued views merge their scope and payload owners directly; raw
  decoded recovery facts still require authentication against certified bytes.
  Recovery records scoped bindings, complete binding digest witnesses, exact
  interface/native edges and executable group demand, and validates them against
  the certified payloads before restoring compiler roles. A completed source-compilation instance
  proof remains transaction-owned rather than reconstructed from durable bytes.
  Restoring or rebinding an exact snapshot authenticates and attaches its recorded
  owners; it does not replay live custody-growth operations. Preserve exact roots,
  custody seeds (including overlap with selected roots), namespace and proof scopes
  through the final consumer. Test repeated restoration and baseline binding with
  actual linked closures, not only isolated map round trips.
- World stage receipts and certificates carry exact original compiler TYPE
  inputs separately from selected runtime inputs. Lowering may remove runtime
  demand without removing the TYPE selection needed to check the original cell.
  Authenticate both lists against their immutable World, operand or prior-stage
  issuer; only the runtime list grants binding demand and native root custody.
- Compiler Worlds support empty and TYPE-only contexts as well as published
  source and notebook declarations. Import lines carry syntax; published sources
  retain lexical proof through `with_published_source_originals`, while notebook
  facades retain their actual Joined or Recovered owner. Keep these owners when
  composing World inputs instead of reconstructing them from import text.
- Canonical and Original sidecar obligations retain the same immutable selected
  package-interface tokens even when no package code is demanded. Recovery
  requires exact owner/seal references and byte custody, including TYPE-only
  interfaces. Sealed package-selection origins and receiving copy paths are
  separate facts: equal bytes never rebind current compiler or source authority.
- HOME package annotations are conditional contracts, not executable roots.
  Authenticate every supplied row at receipt issuance, including unused rows;
  apply ordered slot obligations only to the exact selected physical group.
  Never require annotation inventory to equal executable demand. Empty contracts
  remain distinct from missing contracts, and neither creates native authority.
  Test malformed unused metadata as well as missing selected-slot coverage;
  an outer byte/hash refusal alone does not exercise semantic authentication.
- Package-code artifacts retain immutable envelopes and their captured defining
  and ordered import interfaces as custody. They grant no compiler role, HOME
  original, source authority or executable readiness. Restore their explicit
  versioned references through the same bounded acquisition and exact graph;
  never turn package interface bodies into canonical compiler entries. Package
  execution bindings carry their ordered exact package imports separately from
  compiler namespace roles. Reuse a held binding directly, or reconcile only
  against explicitly held issued graphs with the same product and exact children;
  matching a module, symbol or interface seal alone cannot choose a binding.
- Pure activation renderers preserve the original instance graph separately from
  native availability. Authored dictionary bodies use retained originals matching
  that capture's canonical interfaces; type custody alone cannot replace native
  bytes, and source-original Core recovery must not replay authored declarations.
  Renderer evidence contains no mounted-value or invocation authority. Fresh
  child interfaces and runtime admissions remain independent of specialization.
  Only the opaque display issuer may exclude value roots outside the original
  instance graph, sealed input closure and retained dependency graph. It retains
  complete canonical, family, orphan and exact native capture evidence. Sharing
  compares those authenticated facts after digest lookup; a nominal type or an
  equal digest cannot establish membership in a display owner.
- Validate compiler completion against the issued request roles, including private
  native availability. Its persistent declaration snapshot retains independent
  lexical and type roles and cannot validate a promoted request artifact closure.
- `tidepool-extract-cmd` stays the small invocation builder. Do not move cache
  or runtime policy into that dependency leaf.
- Native reuse tests cover invalidation, relocation, warnings and refusal as
  well as successful acquisition through the production consumer.
- The resident compiler owns dependency-validated module memoization, including
  immutable support reused across session requests. Runtime module candidates
  and retained entries own certified artifact reuse. Use matched measurements
  as evidence for costs and savings, not projected estimates.
- `build_prepared_fixture` is the build-action mode of that same front door.
  It requires action-owned current-directory scratch and declared source roots,
  uses the configured direct compiler, and has no runtime cache authority.
  Export portable prepared programs and metadata only; source-bound compiler
  certificates never move into fixture resources or get restamped.
- Retained runtime entries own their complete original dependency closure.
  Fresh source compilation and completed-original reopening are distinct
  operations. Reopening authenticates the recorded source snapshot, compiler
  profile and original bytes; missing originals refuse rather than replay source.

- Shared test instrumentation must preserve the full production input domain.
  Observation must also preserve aliasing, unique mutation and release contracts:
  both weak and strong `Arc` references can change whether `Arc::get_mut` succeeds.
  Exercise actual owner construction, mutation/projection and release with the
  observer disabled and enabled; reference counts alone are insufficient.
  An assertion that requires executable availability belongs in a named fixture
  establishing that premise, not every receipt observed under `cfg(test)`.
  Native-demand fixtures use the actual completed target's selected groups;
  a source projection does not issue target demand.
  Capture compiler-generated scaffold dependencies through declared test resources;
  a module-only fixture does not establish a complete authored World environment.
  Use the existing structured logger for diagnostics, with normal filtering;
  assertions enforce coverage independently of whether logging is enabled.
