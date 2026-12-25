# Finalized modules, HOME fragments and exact scope

One GHC finalization produces a canonical skinny interface and, when captured,
its matching tidy Core. As successive cells need new code, preparation can
deliver different recursive binding groups from that Core. Rust records which
groups each delivery contains and which issued bindings each consumer uses.

| Question | Evidence |
| --- | --- |
| Which module supplies types? | The canonical interface, finalized certificate and exact interface requirements |
| Which code was delivered? | The physical owner, coverage and ordered group bodies |
| What does each global refer to? | Its ordered import in the HOME receipt and the exact bindings in the issuing scope |
| What can this request use? | Its compiler roles, available groups, selected roots and reached dependencies |
| Can the compiler replay source? | A separate execution graph and validation of the requested original's source closure |

## Finalization and capture

The [worker](../bridge/haskell/src/Tidepool/CertifiedProducts.hs) emits
`["TPCERT", version, payload]`. The [Rust reader](../tidepool/toolchain/src/certified_products.rs)
accepts inline versions 13 and 14. World stages also use 16 and 17 with
separately supplied tables. The [compiler work map](compiler-work-map.md)
describes stage manifests, packs and package links. A checked GHC home package
table entry alone cannot issue a finalized module.

The [finalization envelope](../bridge/haskell/src/Tidepool/FinalizedModuleArtifacts.hs)
carries the sorted home units from the compiler environment, finalized modules
and captured value interfaces. The following notation uses `...payload` for
three consecutive fields.

```text
["tidepool-ghc-finalized-module-v2", homeUnits, modules, values]
payload = [relativePath, sha256, byteLength]
module  = [unit, module, sourceSHA, ...interface, ...packages, coreOrNull, requirements]
value   = [unit, module, ...interface, ...packages, requirements]
coreOrNull = payload | null
requirements = [[unit, module, interfaceSHA], ...]
```

Requirements preserve the actual finalized interface usage, including
interface-only home imports. Each names an exact interface seal. Home units
come from GHC, so the spelling of a unit cannot establish home status.
The worker limits interfaces and Core to 32 MiB each and package sidecars to
4 MiB each. The 128 MiB capture budget includes external TYPE interfaces.
The host checks the captured bytes against each descriptor. World stages
select their files from authenticated common outputs.

The [Rust issuer](../tidepool/toolchain/src/certified_products/finalized_module.rs)
pins the configured producer and canonical frontend profile. It encodes one
durable certificate per finalized module.

```text
["TPFINALMODULE", 3, "tidepool-ghc-finalized-module-v1", producerSHA, homeUnits,
 unit, module, sourceSHA, interfaceSHA, packagesSHA, coreSHAOrNull,
 requirements, origin]
origin = ["source-original", imports] | ["native-authored-declaration", generation]
import = [qualifier, module, boot, homeUnitOrNull]
```

The profile and envelope versions describe different contracts. The certificate
SHA binds the captured inputs independently of scratch paths and later native
demand. A fresh native delivery requires matching finalization and captured
Core. A retained-Core delivery uses the admitted certificate and Core. It
cannot issue fresh source evidence. A module without Core cannot supply new
groups through this route.

## HOME receipts and scoped bindings

A physical owner identifies a native product. Its [HOME receipt](../tidepool/toolchain/src/certified_products/fragment_receipt.rs)
separates reusable group evidence from the destinations of its imports.
Each byte string in the outer array encodes a CBOR header or leaf.

```text
["TPHOMEOWNERS", 9, headerBytes, [leafBytes, ...]]
header = [owner, coverage, sourceOwners, packageSeals, executionSourceSHAOrNull,
          requirements, finalizedModuleSHAOrNull, edges]
owner  = [unit, module, version, interfaceSHA, nativeSHA]
leaf   = [ordinal, tpgrpDigestBytes, binders, globalSlots, typedSiteBytesOrNull]
slot   = [symbol, representation, entrySignatureOrNull, requiredEvaluated]
edges  = [[ordinal, [importOwner, ...]], ...]
```

Each leaf binds one original ordinal and the 32-byte SHA-256 of its `TPGRP`
body. The [census reader](../bridge/haskell/src/Tidepool/NativeOriginalCensus.hs)
pairs each leaf with the corresponding edge row and each slot with its import
in order. An import names a versioned Source group, a package interface, a
retained generation or an Original binding. Source owners include both
interface and product seals. Package seals contain unit, module and interface
digest. Admission as a native Original requires the matching finalized
certificate even though standalone encoding permits a null seal.

The [retained delivery version](../tidepool/toolchain/src/certified_products/retained_core.rs)
is SHA-256 of the ASCII string `Tidepool retained HOME delivery v2`, a zero
byte, the 32-byte canonical certificate digest and the 32-byte normalized
singleton product digest, in order. Within a stage, unversioned Source slots
refer to current deliveries. Rust resolves these against the issued products,
including cycles. Borrowed Source groups retain their version. Equal physical
owners can have different import histories.

The [inventory](../tidepool/toolchain/src/artifact_inventory.rs) assigns
distinct artifact IDs to the canonical interface and the native Original.
The Original's `ArtifactId` commits to the HOME receipt. An `ArtifactBinding`
pairs an artifact ID with its issuing `ArtifactSelectionId`. A
`NativeGroupBinding` pairs the group's issuer with its original ordinal.
The group can point to a carrier from an inherited scope. Follow its recorded
edge to find that carrier. Looking up a module name, physical owner or even the
artifact alone loses this distinction. Native nodes depend on the canonical interface.
Selecting an interface alone grants no executable groups.

A recipient can already have a compatible interface under a different
selection. The [TYPE import](../tidepool/toolchain/src/artifact_inventory/scope_proof.rs)
keeps the complete interface requirements, including cycles, and projects
them onto the recipient's compatible bindings. `ScopeProofV3` distinguishes
that projection from the original issuance even if every row coincides.
The sender's captured values, native imports and lexical choices keep their
original bindings. A TYPE import cannot supply a missing native grant.

## Exact compiler scope

The [host](../tidepool/toolchain/src/declaration_context.rs) projects a
request from issued bindings. The [worker](../bridge/haskell/src/Tidepool/ExactScope.hs)
requires the following shape. The scope version is text.

```text
["TPEXACTSCOPE", "19", semanticSHA, producerSHA, interfaces, lexical, nativeRows,
 executionParcelOrNull, purposeOrNull, published, acquisition, resolutions, history]
interface = [unit, module, path, interfaceSHA, requirementKeys, packagesPath, packagesSHA, role]
native    = [unit, module, version, interfaceSHA, nativeSHA, nativePath, selectedOrdinals,
             [censusPath, censusSHA], availability, classification, originalArtifactId]
historyRow = [unit, module, version, interfaceSHA, nativeSHA,
              [censusPath, censusSHA], ordinals, originalArtifactId]
resolution = [sourceUnit, sourceModule, sourceVersion, sourceOrdinal, globalIndex,
              targetUnit, targetModule, interfaceBinding, originalBinding, binder,
              targetVersion, targetOrdinal, sourceArtifactId]
binding = [artifactId, selectionId]
```

Each direct owner has one interface and at most one native row. The interface
role is `["value"]`, `["join"]`, or a five-field row containing `"module"` or
`"native-declaration"`, certificate path and digest, and Core path and digest.
Both Core fields are present or both null. The lexical graph controls visible
imports separately. Only `compiler-original` rows enter source recipes.
`private-native` rows supply physical inputs. Published selections bind each
public root to its original input, revision and selected dependency closure.
Ordinary imports require current source. The `reload-inspection1` purpose also
revalidates published roots. Request types use the `request-types2` wrapper
with an explicit helper recipe.

Three different decisions govern each group.

* **Coverage** records physical delivery. `complete` covers the original
  roster. `selected` contains a nonempty subset and stays selected even if
  other deliveries supply every remaining group.
* **Availability** is `["full-carrier"]` for a qualified complete carrier or
  `["issued-groups", ordinals]` for the exact grant. A withheld physical
  group cannot be prepared again to bypass that grant.
* **Selection** names the available groups demanded by this request. A
  pinned binding fixes which issuer would answer a demand. The manifest
  lists its ordinal only when that exact binding is active. Either grant
  permits an empty selection.

For compilation, inspection and activation preview, the host issues one
`NativeLaunch`. It pairs the input rows and advertised Originals with a
`NativeCensus` that follows their issued imports to historical groups.
The wire writer, Source lookup and HOME checks use those same choices.
The host builds `ActiveNativeGroups` once from the issuing view. It uses
that index for materialization and certification, then passes the certified
bindings to the writer.

A group can be directly visible and also reached under another binding.
One wire annotation covers the reached occurrences with the same ordered
physical slots. Only the direct grant can supply a new target. Other
bindings retained in the inventory stay out of the request.

A finite launch fixes the available groups even when the set is empty.
Matching receipts for an ordinary output must agree on their source
claims. Source admission checks the supplied rows before narrowing
the retained implementations to source imports. Only a checked World
continuation can extend the same program's input prefix. Later stages
can use new inputs while earlier selections keep their issued bindings.

The last field of a resolution identifies the importing artifact. The
target artifact is in `originalBinding`. The worker matches every available
Original slot against its own receipt and checks the destination artifact,
group and binder. Historical rows carry precisely the additional groups
reachable through dependencies of available groups. A historical carrier
can share a name with a current module without becoming a direct import.

For example, in the [three-delivery World history](../tidepool/toolchain/src/artifacts/world_value_selection_tests.rs),
`Module.unusedNumber` belongs to the direct partial Original. Later stages
obtain `plainNumber` and `textNumber` privately from the same Core. Each new
delivery is nonempty and disjoint from the existing physical groups. A later
use of `plainNumber` keeps its first binding. Linking that group into a target
does not advertise it to the next compiler request. Only the issuing source
projections supply the supplemental offers. Recovery preserves this distinction.

## Source replay, candidates and recovery

The [worker recipe](../bridge/haskell/src/Tidepool/ExecutionSource.hs) is
`ordinary`, `exact-available` with the SHA of `execution-source.cbor`,
`exact-unavailable` with a reason, or `world-unavailable` with the World
base, domain and reason. An available graph uses the following format.

```text
["TPEXECUTIONSOURCE", 2, "tidepool-ghc-pipeline-v1", producerSHA, semanticSHAOrNull,
 includeRoots, generatedSourceText, dependencyEvidence, owners, exactImports, packages]
owner = [unit, module, version, interfaceSHA, nativeSHA, fresh, originalGraphSHAOrNull]
package = [unit, module, selectedPath, interfaceSHA]
```

The graph retains generated text. Its single `@generated-source` observation
binds the UTF-8 digest and omits the temporary filename. Authored inputs keep
their actual selected paths and digests. Evidence includes ordered resolution
candidates, module imports and product readiness. A fresh owner has no prior
graph. A retained dependency needs its own original graph for replay.

[Replay eligibility](../tidepool/toolchain/src/execution_source.rs) is per
root. The root must be fresh and ready with an absolute recorded source path.
A reachable session module, boot import or missing original prevents replay.
The compiler checks the demanded source and package closure again. A native
or interface grant alone cannot establish current source.

[Candidate manifests](../bridge/haskell/src/Tidepool/ModuleCandidates.hs)
use `TPMCAN` version `"12"` with eight fields and seventeen-field rows.
A native candidate requires a complete product, canonical module evidence
including Core, and its authenticated census. The [candidate owner](../tidepool/toolchain/src/module_candidates.rs)
rechecks canonical, source and execution dependencies against the same
surviving candidates and exact inputs until no more candidates drop out.
Candidate and exact-scope execution parcels pair graph descriptors with
references to the original and its graph digest.

Acquisition uses `["fresh-files"]` or `["continue-originals", arenas, images]`.
Continuation transports authenticated bytes through sealed arena ranges.
The receiving scope still checks provenance, bounds and its own allowance.
Process file descriptors never enter durable storage.

The [recovery owner](../tidepool/toolchain/src/recovery_artifacts.rs)
stores the header (`.tphead`) by digest. Each artifact root has one
[`artifacts/home-fragments-v1.sqlite`](../tidepool/toolchain/src/recovery_artifacts/fragments.rs)
containing immutable bodies and witnesses keyed by kind and digest.
The manifest records coverage and ordered body
and witness digests, the canonical module reference, and product and receipt
seals. Cold admission reconstructs and verifies the product and receipt,
then restores the [exact context](../tidepool/toolchain/src/exact_context.rs)
from its recorded bindings and grants.

Durable publication verifies and commits the batch before returning the
manifest, including when every row already exists. The run can publish its
domain snapshot only after these bytes are durable. An interrupted operation
may leave unreferenced rows, which grant no authority. Each later acquisition
authenticates only its selected rows. Damage to a database itself can affect
all selections in that root.

Domain snapshot 4 replaces the separate fragment files used by version 3.
Reopen older runs with their matched runtime. New compiler caches use
`module-candidates-v14` and `artifacts/candidate-fragments-v1.sqlite`.
Cache publication skips syncing. Neither reader falls back to the other's
store, even if both use the same root and fragment digests.

Deploy the [request writer](../tidepool/extract-cmd/src/request.rs),
compiler and host together at `TPREQ036`. Exact context encoding is 12 and
the durable candidate record version is 12. Regenerate incompatible artifacts,
fixtures and manifests through their issuing producers. Changing an outer
version cannot supply missing fragment evidence or scoped bindings.
