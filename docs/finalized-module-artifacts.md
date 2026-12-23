# Canonical finalized module artifact contract

One GHC finalization owns the canonical skinny interface and its matching tidy
Core. Preparation derives native products from that result. Checked-only HPT
interfaces are provisional and cannot issue this certificate.

## Worker receipt

`TPCERT9` is exactly nine CBOR fields:

```
["TPCERT", 9, nativeModules, targets, packages, globalDictionary, envelope, sourceRecipe, ownerCoordinates]
envelope = ["tidepool-ghc-finalized-module-v1", homeUnits, finalizedModules]
```

Each global dictionary row carries one exact symbol, representation, optional
entry signature, evaluated requirement and a closed owner reference. Source
owners use `["source", coordinateIndex, ordinal]`; package owners use
`["package", coordinateIndex]`;
retained values use `["retained", generation]` regardless of their defining module. The owner's binder is the
same exact symbol already carried by the global. Source coordinates are
`["source", unit, module, optionalVersion]`; package coordinates are
`["package", unit, module, interfaceSHA]`. Source coordinates remain independent
of the symbol's defining module. Wrong coordinate kinds, invalid indices,
duplicate rows and unreferenced rows are refused. The wire remains bounded to
4 MiB, the reconstructed unique full global dictionary to 4 MiB and expanded
group/target witnesses to 16 MiB and 65,536 references. Earlier receipt versions
are refused; durable home-owner and prepared artifact formats do not change.

`sourceRecipe` is the closed ordinary/exact-unavailable/exact-available result
documented in `bridge/haskell/CLAUDE.md`. Exact available receipts bind the
fixed owning-output `execution-source.cbor`; source-import package evidence is
separate from the native-global `packages` field.

`homeUnits` is the complete sorted unique GHC home-unit inventory from the
finalizing compiler environment. Rust never infers home status from `main` or
another unit spelling. Native owners and every home requirement must belong to
this inventory; package witnesses must belong outside it.

Each finalized module row has exactly eleven fields, sorted by `(unit,module)`:

```
[unit, module, sourceSHA,
 interfaceRelativePath, interfaceSHA, interfaceBytes,
 packagesRelativePath, packagesSHA, packagesBytes,
 coreDescriptor, interfaceRequirements]
coreDescriptor = null | [relativePath, SHA, bytes]
interfaceRequirements = [[requiredUnit, requiredModule, interfaceSHA], ...]
```

Requirements come from the actual finalized `ModIface.mi_usages`, including
interface-only home imports. They are sorted unique exact seals; source SHA or
ABI equality cannot replace them. Source SHA comes from consumed source evidence
for the same exact owner. Fresh native receipt owners must match their finalized
row and have captured Core. A `retained-core` native row instead requires an
admitted exact canonical original with its original certificate and captured
Core; it cannot issue a current source row or source execution recipe. `null` expressly has no source-free recovery input;
later native demand refuses instead of compiling from source.

The SHA-256 of the canonical finalized certificate identifies the original
across native demands. A native delivery can carry a different set of groups
from that same original. Each newly delivered group keeps a local coordinate
in the worker receipt until Rust admits the actual delivery. Borrowed groups
retain their issued physical version, interface seal and native seal.

Rust computes a retained delivery's physical version as SHA-256 over the ASCII
domain `Tidepool retained HOME delivery v2`, a zero byte, the 32-byte canonical
certificate SHA and the 32-byte singleton native product SHA, in that order.
The selection graph owns the resolved dependencies, including cycles. Equal
physical versions can therefore occur with different dependencies. Reusing an
existing issuance requires matching all group bodies, ordered import owners,
typed sites and package witnesses against the current observations. Retained
outputs cannot acquire a source execution recipe through that reuse.

Paths name distinct captured files beneath the worker output directory. No
absolute, parent, current-directory, symlink or aliased payload path is admitted.
Digest and declared length are checked on captured bytes. The compiler retains
up to 32 MiB per interface or Core body and 4 MiB per package sidecar. Each
capture charges original payloads, value payloads and externally selected TYPE
interfaces against one 128 MiB retention budget. Only originals and captured
value descriptors appear in the envelope. The producer reports the payload
kind, observed bytes and limit on refusal. The receipt decoder separately
bounds packet bytes and decoding work, validates every home owner and dependency,
and enforces bounds on materialized artifacts. A durable canonical certificate
has its own 4 MiB metadata limit.

For a World cell the host acquires the common outputs once. The stage's
source receipt selects the namespace. Finalization checks each name and seal
against that manifest, checks length and budget, and shares the captured bytes
with the issued interface. A missing member refuses the operation. Subsequent
changes to the scratch directory cannot affect the result. Ordinary compilation
and cold recovery keep their independent bounded file acquisition.

The profile names the matched compiler's canonical frontend rules. The Rust
issuer pins that profile and binds its configured endpoint producer SHA; the
worker cannot choose another producer by writing receipt text. Producer identity
continues to bind the declared compiler/toolchain deployment. Request-dependent
compiler inputs and finalized dependency selections remain evidence, not source
hash equivalence.

## Durable certificate

The Rust issuer encodes one canonical certificate per finalized module:

```
["TPFINALMODULE", 1, profile, producerSHA, homeUnits,
 unit, module, sourceSHA, interfaceSHA, packagesSHA, coreSHAOrNull,
 interfaceRequirements]
```

Scratch paths do not participate in durable identity. Certificate SHA participates
in the canonical interface artifact descriptor. Payload bytes and validated facts
share one privately constructed immutable carrier; cold recovery fully decodes
and validates the same certificate and payloads. Core has separate captured-file
materialization under the existing artifact owner, not inline receipt storage.

## Inventory authority

The canonical interface is the sole exact-owner index target. Native implementation
nodes depend on that interface and on their exact native implementation children.
No interface-to-native edge exists. Adding a native implementation leaves every
previous interface-only root and its authority unchanged. Lexical visibility,
native execution grants and compiler Core-recovery admission remain separate.

## Exact compiler scope

`TPEXACTSCOPE` version 18 has thirteen fields. The seven declaration, interface and native fields are followed by the optional execution descriptor, optional purpose authorization, published source-original selections, input acquisition, authenticated Original-binding resolutions and historical native census rows.

Each historical row is `[unit, module, version, interfaceSHA, nativeSHA, [censusPath, censusSHA], ordinals, originalArtifactId]`. An Original-binding edge must name the artifact ID of its resolved historical carrier. Its authenticated census supplies the exact groups reached through dependencies of selected originals. A historical group can share an owner name with a current canonical interface or another version. It is available only by its versioned dependency key. Direct binder lookup, source imports and candidate selection retain their existing inputs. The acquisition carries the census as a part of the corresponding owner's image. Historical-only owners need no current interface or native product row. Scopes with no historical backing encode an empty final array. The host and worker switch request versions together and regenerate these transient manifests.

Acquisition distinguishes fresh file authentication from continuation of owned original images; each receiving scope retains its own byte allowance, selected logical aliases and issuing provenance. Native rows select exact ordinals from the authenticated `TPHOMEOWNERS6` census rather than repeating binder and global outlines. Their ninth field carries closed availability: `["full-carrier"]` or `["issued-groups", ordinals]`. Selected ordinals must be available. Full availability comes only from an independently qualified complete carrier before custody merging; dependency and partial carriers retain their exact issued groups through continuation. The census owner builds its ordinal index and full original projection once; later checked demand borrows only the retained available groups, separately from executable selection. Rust projects each Original-binding resolution from its issued native group imports, retaining source owner/version/ordinal/global index, target owner, both artifact/selection pairs, binder and target version/ordinal. Haskell requires exact agreement with all available census Original-binding observations and exact target group membership before converting to a Source owner for dependency traversal; missing, extra, duplicate or mismatched rows refuse. The projection remains within the existing bounded scope envelope and does not reissue native authority. Each published row binds an exact public root to its canonical interface, native product, source revision, original input identity and selected closure digest. The host issues these rows from sealed completed output; recovery restores their policy only through the checked durable graph and authenticated immutable inventory. Ordinary imports still demand current source. The typed `reload-inspection1` purpose forces candidate-source validation for the retained original namespace, including published roots, independently of the inspection query. Request authorization retains the strict `request-types2` wrapper and its explicit helper recipe. Each interface row has eight fields: the existing seven plus a typed role: `["value"]`, `["join"]`, or `["module", certificatePath, certificateSHA, corePathOrNull, coreSHAOrNull]` for a canonical module. The role comes from the admitted artifact kind; null and spelling-based classification are rejected. The two Core fields are both null or both present. Core is a compiler input; it carries no lexical selection or executable lease.

Owned acquisition is `["continue-originals", arenaDescriptors, images]`; fresh acquisition is `["fresh-files"]`. One sealed Linux memfd owns each acquisition or output generation. The envelope lists each arena once as its absolute `/proc/<owner-pid>/fd/<fd>` endpoint and sealed extent; each image part carries its logical role/path, SHA, positive length, issuing origins and an arena index/offset. Bounded cold reads verify all four kernel seals, extent, range and payload digest on the same opened descriptor. Warm hits reuse captured bytes while validating the receiving range and budget. Image identity excludes paths and transport locations; equal bytes do not merge producer, role, selected owner or source-admission authority. Logical paths and origins remain provenance after capture: mutating or deleting them cannot revoke owned bytes. A replacement worker rehydrates from the retained sealed arena, without reopening old artifact paths. The compiler close scope retains the actual arena files through confirmed close or retained unconfirmed-close evidence. Durable recovery and exported fixtures use fresh authenticated files and never persist process FD endpoints. Current source/import/package selection and fresh output certification retain their existing checks. Earlier scope and candidate versions are refused and must be regenerated together.

`TPHOMEOWNERS5` adds the exact finalized-module certificate SHA as its ninth field. A native original admitted to the inventory must have this binding and the matching validated carrier. Null is permitted only for standalone ownership encoding without canonical module custody; it cannot admit a native original. The issuer chooses the execution digest and module certificate binding before encoding once. Recovery decodes and validates both durable certificates and all selected bytes.

The existing `TPMCAN11` record references the same captured canonical certificate and Core through `RecoveryModuleInterfaceRef`. Publication completes those captured files before exposing the record. Candidate selection validates the configured producer, source digest, exact native owner, canonical certificate and payloads; the candidate retains the resulting immutable typed carrier. There is no alternate cache for type-only modules.

The inventory retains immutable variants by content ID. Each selected sealed closure has one canonical interface ID per exact owner and an exact native child index keyed by unit, module, version, interface SHA and product SHA. Admission and merge validate that selected closure before mutation; unrelated retained views cannot supply dependencies or conflict with its owners. Native children point to the exact canonical interface carried by their product. Interface projections select canonical IDs and cannot reach native children. A later native admission cannot alter an earlier view's outgoing edges or broaden its roots. Multiple native implementations may coexist when their canonical carrier ID agrees. A request that selects a native implementation by owner must resolve that choice uniquely. Historical dependency groups have separate versioned keys.

The worker candidate manifest is strict `TPMCAN12`: eight outer fields (the existing seven plus the input acquisition), with seventeen fields per candidate. Fields 14 and 15 retain the exact canonical requirement keys and `["module", certificatePath, certificateSHA, corePath, coreSHA]`. Field 16 carries `["native-census", path, SHA256]` for the original native ownership certificate, using the existing Census custody role. Native candidates require Core. Selection repeatedly removes candidates whose sealed dependencies are absent or differ from the actual exact-view interfaces and surviving candidates, recording a typed refusal; it never derives interface authority from source imports.

Deployment catalogs use strict schema 4. The source selection binds the original retained snapshot, ordered stable-effect, stdlib, actor and Jev roots, and complete source manifest. Source witnesses are ordered `{path, sha256}` records for `.hs`, `.hs-boot`, `.lhs` and `.lhs-boot` files; both Rust admission and Python qualification compare them with actual original bytes. The unpublished tuple witness format is refused and must be regenerated. Generic source/cache identities remain BLAKE3. Every native module row retains its canonical interface certificate and Core reference through the existing recovery-file owner, alongside its native ownership seal. Export refuses missing canonical custody; cold loading validates both certificates, the exact full native owner, producer/source binding, and payload checksums before offering a candidate. Canonical payloads charge the existing aggregate budget. A complete product container can relocate without changing original source paths or proof bytes. Earlier catalog schemas require regeneration through the deployment producer.
