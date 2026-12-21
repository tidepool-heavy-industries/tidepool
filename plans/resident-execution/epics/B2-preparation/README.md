# B2 · Prepare only demanded HOME components

Own `FatIface`, `PreparedStg` and component preparation tests under
`bridge/haskell`. Work from finalized originals independently of the B1
scheduler. The integrator owns `GhcPipeline` and wiring into its completion
observer. Coordinate any change to group coordinates with B1 and B3.

## First check

```sh
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native //bridge/haskell:prepared_stg_pipeline_test --pattern '/site private components preserve completed units/ || /projection interning and constructor conflicts/'
```

The HOME fixture now checks A and B separately, both growth orders and
fresh joint preparation. It compares qualified references, shared workers,
site evidence and constructor layouts. Renumbering the later component
after filtering the earlier one must fail the coordinate comparison.

**Open identity decision.** Four selected Core groups produced eleven STG
groups on the pinned compiler. The two growth orders matched fresh joint
component preparation. The eager comparison had six different names,
`privateA`, `privateB` and four `sat` spellings. Component preparation
issued `$tp.package.27.*` and `$tp.package.28.*` for those internal tops.
The fixture now anchors private names by following ordered STG references
and projected slots from public binders. Some arguments disappear from
the projection. Matching only the surviving slots misses those anchors.
Local constructor and type tables also differ in order. Compare the
fixture's carrier bodies under one-to-one mappings, preserving every
ordered edge and external root. Demands in different orders must still
give identical component output. The fixture does not prove this
correspondence for arbitrary programs.

## Make identity independent of demand

1. Finalized and decoded Core now share the original outline and the
   private-reference partition. Three requested roots of the generated
   Effects.Core fixture select three of 10,302 Core groups and agree with
   eager projection for those roots. Repeat with transitive demand and
   real publication roots before drawing conclusions about linked size.
2. Retain complete recovery evidence and validate the declaring context,
   sibling sites, constructor workers and package environment. A checked
   carry can cross requests. A pending task that consumed site evidence
   must complete under the preparer that checked it.
3. Prove the mapping from original Core groups to emitted STG groups.
   `preparedBindingGroups` enumerates the supplied STG list, and lowering may
   create extra tops. Assign stable generated identities within the canonical
   component, checking collisions against the full roster as in
   `issueComponentSpellings`. Never renumber a selected subsequence or
   assume one STG group per Core binding. Escalate unstable identities to
   the schema owner before issuing durable coordinates.
4. Give [B1](../B1-demand/) one lookup from owner and binder to component,
   and one completion yielding prepared groups with stable identities and
   discovered references. Replace unconditional task creation at
   `GhcPipeline.acquireFinalized` and canonical recovery together. Retain
   finalization, exact interface and site checks on hits.

## Exit

Measure outline work, demanded groups, components prepared, groups lowered,
cache hits, allocation and retained memory separately. Growing unrelated
components must add zero preparation tasks for fixed demand. If one private
component contains most of an owner, report its membership and the edges
forcing it before changing the partition. Compare actual Rust evaluation
with the GHC oracle and run the affected fixture corpus before cutover.
