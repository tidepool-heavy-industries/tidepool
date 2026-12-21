# B3 · Certify immutable fragments and extend coverage

Own Haskell issuance in `bridge/haskell/src/Tidepool` under
`CertifiedProducts`, `WorldRowInventory` and the native coverage checks in
`ExactScope`. The group encoder lives in
`bridge/haskell/execution-schema/Tidepool/ExecutionEncode.hs`. Agree on one
wire change with [C1](../C1-admission/) and the integrator. B1 supplies the selected
closure and B2 supplies stable identities. Start with refusal vectors using
current group payloads while those producers develop.

## First check

```sh
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native //bridge/haskell:execution_schema_encode --pattern '/module product encoding/'
swarm-build --disk-growth-gib 3 -- just --set native_profile production test-native //bridge/haskell:source_boot_product_reuse_test --pattern '/Original use certification follows actual witness and local HOME closure/ || /World interface-only canonical body survives source relocation and cold reuse/'
```

Extend the canonical body history to publish A, release the worker, recover from owned
artifacts and first demand B from the same original. Compare the resulting
selection with a fresh joint request. Keep A's earlier certificate readable.
Repeat with equal interfaces and different bodies to catch accidental rebinding.

## Issue three distinct facts

| Fact | Evidence and consumer |
| --- | --- |
| Source | Exact finalized original, interface dependencies, compiler, profile and ordered outline identify what can be prepared later. |
| Fragment | Source and stable group coordinate bind the group payload, ordered witnesses, projection inputs, site, constructor and type evidence. Reuse `TPGRP` where its identity and relocation rules suffice. |
| Selection | A stage certificate binds roots and their exact closure to issued fragments and target-specific package links. An available fragment confers no execution grant. |

1. Agree on encoding, identity, digest coverage and version rejection with
   Rust before changing either issuer. Include empty native coverage, parent
   symbols, repeated occurrences, retained generations and independently
   allocated local table indices in shared vectors.
2. Replace the module-wide barriers in `homeModuleProjectionScope` and
   `basisRecoverableCanonicalSource` with exact group coverage. Coordinate
   with B1 on the shared file. Preserve canonical recovery for missing
   groups. Never split a recursive group or promote partial coverage to full.
3. Keep the logical manifest separate from the pack of missing bytes.
   Retain size checks before digest forcing and validate offered rows
   against their exact owner and digest. Replace whole-product identity
   assumptions together across the module
   manifest, original seals, exact scope, `CachedHomeOwner`,
   `OriginalNativeWitness` and recovery. Share equal fragments under
   verified inputs. Refuse conflicting overlap within one selected version.
   Distinct historical versions may coexist without joining the current
   namespace. Keep source-import proofs separate from executable edges.
4. Publish additions atomically through the existing stage owner. Failed
   admission, cancellation and stale completion leave the old selection
   intact. Reject obsolete wire versions explicitly and regenerate matched
   artifacts through their owning producers.

## Warm cost check

For the same B1 selection, compare the existing
`CompilerProducts.hs` call to `encodeCertifiedOriginalProductsWithPrior`
with certification over the issued closure. Hold projection inputs fixed.
Track `module_products` / `certify`, raw module hits, package work and
certificate size. This interval includes more than HOME validation.
Separate package traversal and stage-wide commitments before attributing
the whole interval to unnecessary groups. Measure even on a pack hit.

## Exit

Cross-check both decoders against independent vectors. Reject swapped
coordinates, corrupt payloads, missing edges, extra selected groups and
changed site authority. Run the staged first-demand histories through Rust
and `just fixtures-check`. Show bytes written, bytes decoded and fragment
work on A then B. Re-issuing A or rescanning every body on append leaves
the performance goal open. Block cutover if any recovery path still treats
a partial manifest as a complete native owner.
