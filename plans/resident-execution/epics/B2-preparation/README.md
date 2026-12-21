# B2 · Prepare only demanded HOME components

Own `FatIface`, `PreparedStg` and component preparation tests under
`bridge/haskell`. Work from finalized originals independently of the B1
scheduler. The integrator owns `GhcPipeline` and wiring into its completion
observer. Coordinate any change to group coordinates with B1 and B3.

## First check

```sh
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native //bridge/haskell:prepared_stg_pipeline_test --pattern '/site private components preserve completed units/'
```

Extend this history to a HOME original with independent exports A and B, a
private recursive dependency and generated workers. Compare A alone, then B,
the reverse order, and fresh joint preparation. Check identifiers, qualified
edges, constructor layouts and typed sites, including changed site authority.
Mutate the roster by renumbering after filtering and require detection.

## Make identity independent of demand

1. Build an immutable outline from the finalized owner, full interface and
   Core evidence, producer and profile. Record original binding order, binder
   identities and private dependencies before any filtering. Retain complete
   source evidence for later demands, including interface-only owners.
2. Reuse the private-reference component partition behind
   `FatIface.lookupFatIfaceComponents` where it applies. Separate directed
   demand from the larger private component GHC needs for preparation.
   Keep explicit constructor worker coverage and validate declaring context,
   sibling evidence and package environment. A prepared package subset cannot
   establish HOME ownership.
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
