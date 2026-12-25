# bridge/haskell/ — extractor and eval standard library

## Charter

This directory owns the GHC-to-prepared-STG compiler worker and `lib/Tidepool`, the Haskell
library auto-imported by the MCP surfaces. Toolchain discovery and caching live
in `tidepool-toolchain`; CBOR decoding lives in `tidepool-repr`.

`Tidepool.Agent.Contract` owns generic tool specs and imports only the narrow
`Tidepool.Inspection.Display` classes. Standard actor installers belong in
`actors/Tidepool/Actors/Workbench.hs`, which imports `Tidepool.Inspection` to
retain actor response and watch rendering instances.

Compiler templates distinguish the generic preamble import slot from the
protected primitive default recipe. Installer templates may carry only the
import marker. `TurnSource` captures the default recipe from its separate
marker before authored syntax is inserted, then carries that typed fact through
rendering. Do not infer defaulting authority from an import insertion marker or
recapture an already qualified protected recipe.

`GhcPipeline` alone issues completed pipeline results. Their read accessors keep
compiler environments, prepared bodies, dependencies and admitted candidates
paired; consumers cannot construct or update the issued records. Refusal tests
change raw inputs at their admission owner, and projection tests change the
projection inputs without reissuing compiler results.

Captured interfaces retain authenticated byte tokens and their actual NameCache
owner. Completed products also retain the actual successful HMI; decoded TYPE
metadata cannot replace that allocation. Source-less declaration Joins carry
implementation closure in their authenticated descriptors, not ordinary GHC
usage entries. Select that closure before retaining its existing compiler homes;
a retain-only operation must refuse missing installations rather than hydrate
them. `ExactHydration` owns the separate retention and hydration operations,
without Finder paths. `GhcPipeline` alone combines their owner with observed
SOURCE/lexical evidence and the current cycle's physical views. Qualification
must remove its temporary Finder entries before publishing its retained HPT.
HOME body reads consume HPT/captured owners; defining-file reads are explicit
package operations. Retained boot graph nodes describe topology and never enter
a later Make graph as ordinary interface files.

`CompilerRequest` binds normalized worker arguments, admitted exact scope and
one compiler executor before mode dispatch. `CompilerScope` exposes ordinary
operations, never public record-update labels. A `PreparedCompilation` retains
its actual compiler result, selected recovery references and any compilation-local
original worklist. Concrete projection consumes that completion. Whole-product
requests start the worklist during lowering. Terminal executable requests wait
for their actual roots before selecting support. Checked and prepared request
handles retain their issuing request and a distinct identity for each successful
compilation. Public request selections cannot install raw GHC callbacks. Interface
and session-binding operations derive their completion from opaque handles;
publication checks product-context identity and output intent before any write.
Interface readers retain live compiler state and are never immutable observations.
Entry checks use the issuing
thread/phase and executor's existing closed state, including empty projections.
Retained facts may outlive that allowance; they do not authorize later effects.
Package cells keep their existing GHC owner, and changed projection inputs still
use the original worklist's validation and fallback.

Every NativeOriginals output, including finite installers and catalogs, receives
its producer and package-profile provenance from the admitted CompilerScope before
compilation. Its final projection pairs HOME targets with actual immutable package
products and captured interface bytes. Observation-only configuration cannot
supply that provenance; an explicit PortableExecutable remains a separate closed
output intent.

World native preparation uses the same worklist. A stage-input view binds one
guarded CompiledWorldStage and its actual immediate predecessor once. The private
writer certifies products before advancing that stage and seals selective late
canonical recovery additions through the same pending dependency owner. Source
captures retain the original local finalization and canonical proof without
claiming native readiness. Each operation keeps its own source-resolution evidence.
The successful compiled stage also issues its product identity context from the
admitted World, plan, reservation, stage identity and producer. This is identity
DATA, not an ExactScope. Fresh receipt rows retain an absent asserted version;
their physical backing uses the independently derived version before a following
stage can borrow it. Retained Core keeps its separate finite graph identity.

World demand renaming and final checking share declaration-import refinement.
GHC demand-renaming failures retain their structured source diagnostics and
authored spans through worker rendering. Unsupported source policy and missing
input authority keep their separate typed refusal route.
Source qualification still consumes immutable captured imports. The demand view
borrows only refined imports from its matched driver, preserving its captured
source, parsing policy, original declarations and no-execution proof. Completed
value aliases depend on demand; final segment lowering and alias insertion must
not be used to prepare the demand probe. Final import admission retains its own
selected-owner checks after interface restoration.

Held-World literal Bash expressions retain their parsed sites and payloads.
Demand probes rename each original quoter reference in its actual lexical scope;
final lowering repeats that check after completed aliases are installed.
`BashQuote` issues expansion authority only from the shipped source recipe and
its selected hydrated interfaces, then uses their exact command and text Names.
The probe and final frontend never execute the quoter. Other splices and
non-expression quotations remain refused. Cells without quote candidates skip
quotation-specific interface projection.

Selected Original references carry actual compiler Names and their exact selected
interface/original association. Only reached uses enter the active handler's native
demand exchange. A reply associates complete package obligations with each exact
use; stage-wide acquisition must not widen another target's projection. Final
package issuance checks the reply seals against the same captured interface bytes.
Executable demand belongs to the actual target projection. Keep external globals
distinct from emitted HOME definitions; synthesized local terms cannot invoke a
prior Original lookup. Recovery growth replaces the projection, while stable
finalization attaches demand to that same program. Certification compares explicit
Original boundary uses with the final witnesses and independently captured HOME
roots, including zero-package uses. Stage validation retains those target owners
separately from its wire tables; it must not reconstruct validation roots from the
use maps being checked. Rust retains authority over the hidden native closure.

Staged certification retains exact GHC Name-to-symbol associations together with
its native certification context. Same-Name conflicts refuse; native projection
and recovery consume the same map. Do not reconstruct native availability from
HPT contents or occurrence spelling. The NameCache association does not freeze
Id/details knots: GHC still rehydrates affected SOURCE cycles when needed.
Canonical metadata consumers require the opaque captured-metadata value from
the existing input capture owner; descriptor presence does not establish custody
or native body permission.

## Concrete actor specifications

A module that defines a polymorphic spec has not necessarily instantiated its
schema dictionaries. Prepare the concrete value through `prepareAgentSpec`;
`validateAgentSpec` additionally asks the existing host admission owner to check
its metadata without running handlers or slots. Keep the prepared metadata and
dispatcher together; a mutable raw spec must not carry an independently cached
validation result. A validation report records current checks, not future grants
or a source identity reconstructed from a module name.

Retained live installers use unary `Int -> Eff effects ()` entry functions.
Constrain that shape at the capture-facing Haskell constructor and helper, and
test the borrowed entry invocation; metadata inspection alone does not establish
that an installer can execute.

## Build the compiler worker

From the repository root, after materializing and configuring pinned tools:

```bash
just build //bridge/haskell:tidepool_extract_bin
just test-native //bridge/haskell:source_boot_product_reuse_test --list-tests
```

The internal compiler worker accepts the versioned request protocol from
`tidepool-extract-cmd` directly and through the resident daemon’s serial and
concurrent loops. Native Rust/Haskell test targets
carry matched frontend, worker, deployment, GHC and source resources. The
production worker uses its production toolchain; host Tasty compilation uses
`toolchains//:haskell_tests`. The Cabal package owns production components and
27 Tasty suites. The pinned Cabal metadata producer finalizes their source,
package and compiler-option declarations; `scripts/buck2-haskell-components.py`
projects them into the single `components.bzl` native graph. Listing a suite
is discovery, not test execution.

Authored workspace modules come from the recorded `.exomonad/workspace` Gitlink.
`scripts/workspace-git-resource.py` owns their selected paths and original bytes;
the Cabal projection uses that same selection for compilation and runtime inputs.
The retained `exomonad/examples/workspace/.exomonad` tree is not a fallback source.
Keep independent host-test fixtures in their own module namespace and source root.

`tidepool-execution-schema` owns only the pure execution wire types and encoder.
GHC projection, including `ExecutionIR`, stays in `tidepool-extract-internal`.
Pure encoder tests depend on the former; candidate codec tests use the existing
Rust fixture issuer for valid packets and corrupt those packets for refusals.

Supported package observation uses `--capture-supported-package-profile-v2`
and `TPGHC002`. Preserve raw expanded database and unit directory paths: their
source qualifier owns kernel-order alias validation and retention. Canonical
targets alone erase mutable intermediate paths and cannot issue a rooted boot.
The `TPSPF002` wrapper also qualifies installed interfaces by unit, raw import
directory ordinal and relative path. Keep its authenticated route table separate
from the GHC facts identity.

## Toolchain resolution and deployment

`tidepool/toolchain/src/toolchain.rs` owns compiler resolution, deployment
identity and source selection. Native compiler and test actions declare the
frontend, worker, GHC, stdlib sources and generated effects they consume.
Test-only packages stay in the host test toolchain.

For a hosted run, `just --set native_profile production exomonad-build` builds
`//build/package:local_runtime`. Its local record owns the matched host, compiler,
source-backed stdlib, assets and pinned starter resource. `just exomonad-run`
and `just exomonad-init` consume that action through the existing
`build/package/qualification.py` owner; there is no separate freeze or descriptor
step. Run admission retains the selected inputs and issues compiler authority at
their final run-local paths. Restart verifies that retained selection rather than
following newer build products. See [the package guide](../../build/package/README.md)
for the commands, retention contract and live qualification requirements.

Standalone toolchain APIs retain their resolution contract in
`tidepool/toolchain/src/toolchain.rs`; they do not establish hosted-run qualification.

## Exact-scope transport

Worker requests use `TPREQ036`. Field 57 acquires one world without source
request fields; field 58 queries public module metadata through the same
`CompilerRequest` executor admission. Field 64 projects the logical World,
ordered lexical import lines and optional declaration module for syntax planning
under the rooted worker's producer and parser flags. It neither acquires a World
nor authorizes source selection. Field 60 re-parses the recipe against the held
World and checks the plan and reserved slots before preparation. Field 59 is
retired. `TPCELLPLAN10` binds the authored source and the exact tagged environment.
The resident variant carries its header and one effect row. Custom environments
carry a complete checking template. The receipt also binds an operand semantic identity
(exposure and full selected reference including its row-fact CID), independent
of request-local descriptor paths. Preparation verifies the descriptor SHA256
and recomputes that identity after exact row/dependency admission, before
interface decoding or hydration. Neither seal grants additional selection. Runtime owns reservation/adoption authority;
parser receipts, admission digests and prepared item descriptions are correlated
data. Preparation uses operation-local compiler/recovery state and actual typed
outputs. Captured source imports demand only actual Context-selected canonical
rows and their exact type closure. The shared current-source validator checks
source bytes, adjacency, packages and interface compatibility. Their qualification
receipt remains distinct from genuinely fresh generated-source evidence; an
admitted owner cannot masquerade as a fresh replacement. Published import lines
retain generated import intent when parsed into a later stage; imports submitted
in the current cell retain authored source intent. The request-local World import
basis hydrates only reached selected TYPE rows before downsweep and rename.
Canonical source-import adjacency authorizes its virtual lexical graph;
implementation TYPE requirements do not become lexical edges. Canonical SOURCE
imports retain their exact owners even when their captured interfaces have no
current source node. Checked-value imports use their separate verified authority;
they do not become canonical SOURCE adjacency merely because GHC resolves them
to HOME modules. Partition actual selected imports using their issuing owners,
then require complete SOURCE-edge coverage. Do not drop unexplained HOME imports
or infer their role from the absence of a source file. Classify
actual lexical edges using the same admitted input basis, rather than the
subset of owners with current source files. Any captured
current source is qualified before hydration or exclusion can hide a conflict.
Authored SOURCE/boot imports keep the current-source route. This path neither
selects Originals from passive rows nor constructs an ExactScope, and TYPE
hydration grants no native readiness. Public-module queries retain their separate
source-provenance contract. A completed
item description is not a published runtime successor. Source request builders
preflight binary framing plus hex expansion against the same daemon receive
budget before appending bulk fields; the transport still charges actual cwd.
Held-cell occurrence lookups follow the submitted root's parsed names, never
the complete occurrence inventory. `TPCWBIND4` keeps runtime variable IDs,
defining scope and the checked row's explicit compiler generation separate.
Exact exported GHC Names/types supply native alias identity; ordinary renaming
preserves authored local shadowing. Captured thin interfaces and package facts
remain explicit operation inputs. Compiler input references describe all names
needed for checking. Runtime input references are a subset selected through
the actual item/native-group witnesses and published declaration runtime roots.
Those roots include all published instance dictionaries, class defaults and
pattern implementations; an unpublished unused helper creates no runtime value
obligation. Earlier captures retain their original scope, seal and stage
witness. `TPCWPREP12` reports typed plans, per-item proofs and an ordered
stage table. Resident expressions use `TPCWPRIVATE2` for executable entries
and `TPCWDISCARD2` for checked pure observations. Each private executable retains
the defining dictionary and family axiom names visible through the target’s
HOME projection, including partial views through declaration joins. Custom templates retain
`TPCWITEM3` and `TPCWDISCARD1`. Declarations use `TPCWORIGINAL1`. The
environment determines the allowed entry kind before linking. The enclosing
manifest binds each item by digest.
Each stage carries its exact compiler
input references separately from its selected runtime references and names its
sealed source, ordered module manifest and certificate under
`stage-<firstOrdinal>/`. Each `TPFRAGMAN` v1 row binds the unit,
module, issued coverage, interface reference and ordered original ordinals
with their exact TPGRP references. Field 60 offers pinned interfaces and
projected groups by SHA-256 and length. `TPFRAGPACK` v1 carries the remaining
bytes once per distinct reference, in first-use order. Both endpoints
validate the complete logical inventory as well as the physical transfer.
The manifest commitment stays the same for full, partial and empty offers.
Field 60 also carries a separate sorted offer for finalized payloads,
package interfaces, package products and World support, dependency and selection
tables. A two-element common file reference
names a physical output. A three-element reference additionally identifies
the length of a digest-matched body held by the host. Both consume the full
logical inventory budget. A held `<sha256>.packages.cbor` supplies its whole
ordered envelope inventory. That stage omits all individual package product
references. The host offers this file only with the complete issued relation
and every required byte pin. A fresh relation still allows partial reuse of
individual envelopes. Package and source evidence belong to the current stage.
The program-wide
union of selected references is derived only for native preparation. A transitive reference may reuse only an exact earlier selected
capture, preserving its original witness. The table grants no runtime
value permission.

The private `TPCWSOURCE8` receipt binds the stage identity and the 32-byte
captured source domain seal at field 10 (zero-based). HOME role masks combine
authored (1), inherited (2) and compiler-protected (4) occurrences. Only a
protected import parsed from the checker itself adds bit 8 alongside bit 4.
Compiler-inserted imports such as automatic Generic and Display support retain
bit 4 alone. The checked value uses bit 8 to select roots within the matching
stage's original canonical custody. Worker-local root labels
stay inside the compiler. Each live stage seals `dependencies.cbor` as its
fresh dependency evidence. Its `TPCWDEPS2` descriptor binds the source domain,
generated source and module rows with their insertion positions, and the
digest and length of one `<sha256>.dependencies.cbor` base. The receipt keeps
current selected Original claims beside `null` for an empty selection or a
`TPCWSELECT2` descriptor binding a `<sha256>.selected.cbor` body by digest,
length and source domain. Both bodies use the common file offer. The input
owner can reuse either encoding after comparing all ordered facts under its
shared byte allowance.

World dependency rows use v4 JSON and `<zero-based root ordinal>/<suffix>`
paths. Only the fresh descriptor can name `@generated-source`. World resolution
rows keep the import key and selected path with an empty `candidates` array.
The ordered capture determines the complete search. Stage issuance checks
support bytes and import winners once through `Tidepool.WorldSources`.
Private expressions retain their generated target in memory. TPCWPREP12
binds each stage path and UTF-8 byte length to the ordered checked source.
Rust consumes every byte exactly once and verifies the common output digest
for that stage. A private item's `PrivateBind` turn carries only binder names,
variant, captures and sites. Its checked item supplies the source range.
Custom templates and declaration stages still require a
physical file checked against its issued snapshot at completion.
Ordinary and exact compilation retain their physical `dependencies.json`.
Exact source selections still embed physical evidence and recheck earlier
filesystem candidates.

For [demand-driven HOME preparation](../../plans/resident-execution/epics/B2-preparation/),
preserve the source issuer separately from cache additions. A stage that
reuses an import must pass its exact capture to the next stage. Equal memo
inputs can come from distinct GHC finalizations. Reuse raw projections only
for live prepared allocations. Check both a warm import and a forced source
recompile over an existing memo when changing this boundary.

The matched `TPCWORLD` version 6 carrier exports three compiler roots:
selected primary rows, occurrences and lexical surface. Its `TPCWREST` version 6
commitment binds these roots, the captured source seal, producer, profile and
runtime query scope to an opaque full runtime Context CID. Rust derives the
selected-primary map from one actual acquired role owner, checking exact scoped
Original/canonical pairs. Haskell verifies the projected CID frontier, selected
row census and physical/semantic TYPE inputs; it does not decode or revalidate
the hidden native graph. Keep canonical certificates, package facts and required
Core metadata for SOURCE admission. The compiler projection grants no native
execution or completed runtime value.

The lexical root carries each scope’s unavailable checked values after recovery.
A nonempty sorted set uses `TPCWLEX5` with the ordered imports, declaration,
observation, offered and installed facades, then the unavailable names. Empty
sets retain the ordinary lexical encoding. Keep original export certificates
complete. Demand, observation and final checking refine unqualified imports
in the same order. A lost value shadows inherited names until a newer binding
or declaration wins. Qualified imports keep their original selection.

Full World correlation stays on requests, lineage, reservations and settlement.
Compiler-input identity includes the exact projected scoped pairs and all
preparation inputs but excludes the opaque full Context CID. Only an actual held
predecessor can lend prepared owners; equal identities alone do not transfer
custody or authority. Observation scaffold names use compiler-input identity;
execution scaffolds retain the full World and plan/reservation correlation.
Cold and successor readers reject older private wire formats together. Genuine
source-publication fixtures still use the existing OriginalProductsProducer
completion with explicit `TPSOURCEBOOTPUBLISHED1` intent; test DATA does not issue
compiler or runtime authority.
`TPCWORLD` custody keeps base, visible value and binding-keyed dependency
rows separate and names each owned image explicitly. Each checked value row
commits its leaf binding and exact transitive TYPE manifest. Dependency counts
belong to distinct live row-fact CIDs, so aliases neither acquire another count
nor release shared custody. Successors check net CID transitions against exact
zero/positive dependency edits before publishing; operands borrow their own
manifest-selected custody. Compare exact bindings and semantic rows across
selected leaves and dependencies before collapsing by module owner. Dependency
custody does not populate the visible namespace, select compiler Originals or
native groups, or widen primary-only readers. Cold block admission verifies the
fixed CIDv1/DAG-CBOR/Blake2b-256 family with declared crypton, every body digest
and root-reachable child membership. A SHA transfer seal cannot replace CID
verification. Integrity controls consume actual Rust Materializer blocks, not
handwritten content addresses; changing this dependency requires a fresh matched
package-profile/provider/boot qualification before rooted reuse.
The logical world retains raw
immutable facts; its universe realization owns NameCache-bound interfaces, and
the active `CompilerScope` holds that realization through END. A realization
reference is the issuing worker's 32-byte lowercase nonce and canonical unsigned
serial. It accelerates lookup, never authorizes execution or promises residency.
Without an actual reference Rust sends the retained Complete owner directly;
only a typed lookup miss permits reconstruction from that same owner. Actual
BEGIN placement remains outside World/request identity, and admission residency
is an observation rather than a lease. Home queries
check only captured source roots with the world-only preprocessing guard;
prepared queries use their exact completed HPT. They never manufacture an
expression checking target or fall back to ambient source after refusal.
The guard admits effective per-file flags only with GHC's checking backend and
without separate bytecode-generation flags:
bytecode generation can compile foreign stubs even when CPP and TH are disabled.
Authenticated source-row names without captured finder-representable paths
produce Unavailable; passive custody can prevent an absence claim but cannot
select an interface or authorize an ambient/package replacement.
Unpublished world directories are released on failure or cancellation through
the existing completion owner, retaining both the primary and cleanup failures.
The masked final publication performs only preforced owner writes. Published
product directories remain with their actual world/worker owner until safe release;
dropping an index entry does not establish release of global GHC state.
Effective source flags preserve the operation's fixed output policy, including
directories, explicit filenames and suffixes. World queries refuse dump files,
IDE outputs and coverage files before load; these are not captured world inputs
or implicitly owned products.
An admitted query stores only its scope-issued world binding. It borrows the
actual payload from the still-held scope after executor and phase checks, so a
retained closed request does not become another raw-source/HPT retention owner.
Optional Worlds and original images share the existing input owner's byte
allowance. World/module/product counts are diagnostics; the original-image
4096-entry limit does not admit or evict Worlds. World charges conservatively include captured custody and
physical source copies; equal seals alone do not prove physical sharing between
world acquisitions. FIFO admission order and charges belong to the existing
universe index. Resident hits and retained-world END do not inventory backing.
Releasing a nonresident world at END recursively removes its owned tree, with
work proportional to that tree; stored charges do not eliminate deletion cost.
A valid oversize world remains held through END, then becomes nonresident.
World metadata uses in-memory interfaces with interface/Core file output disabled.
Retire an unheld private world before deleting its backing; failed cleanup keeps
the actual worker namespace and release evidence until confirmed reap. Worker
RSS rotation still owns total GHC residency, including shared EPS and NameCache.
Opt-in world retention observations use the existing Timing owner and the sole
Rust machine-stderr prefix list. Request events reach the compiler log; scope
release events outside request capture reach the owned daemon stderr log.
Missing observations remain incomplete evidence. Emit admission after ownership
transfer, and keep observations outside atomic publication. Cleanup failure
cannot become a release event; a scope-release event is not a transport END ack.
After index retirement, release observations belong inside the same captured
release action as backing cleanup, so observer cancellation retains that debt.

Exact-scope manifests use strict `TPEXACTSCOPE` version 19 with thirteen fields. The final
fields contain an execution parcel or null, a compiler-purpose authorization
or null, the exact published source selection roots with their issued dependency originals,
an input acquisition, authenticated Original-binding resolutions, and historical native group rows.
Each historical row names the original unit, module, version, interface/native SHA, census
path/SHA, exact group ordinals, and Original artifact ID. A resolved Original-binding
edge targeting this carrier must name that artifact. Its authenticated dependencies can resolve a versioned
group independently of current module ownership. Historical rows add no compiler Names,
module ownership, executable roots, or emitted certificate groups.
Each publication row keeps its public root separate from dependency interface/product pairs.
Normal requests reuse this completed selection; reload inspection still validates current source.
Acquisition is `["fresh-files"]` or `["continue-originals", arenaDescriptors, images]`. Each arena descriptor binds a canonical absolute `/proc/<owner-pid>/fd/<fd>` endpoint and sealed extent; parts select the table index and bounded offset, with their existing positive length. Cold reads verify all four memfd seals, extent, range and SHA on the same opened FD. The host retains the actual files through compiler close; a replacement worker can capture them independently. Durable recovery and exported fixtures use authenticated files, never process endpoints. Each image
binds the compiler producer, unit/module and ordered kind/SHA/length facts;
receiving logical paths and authenticated issuing origins are provenance bound
by the receiving envelope, independently of content identity. Their later drift
does not revoke captured bytes. Closed part kinds
are interface, packages, certificate, Core, native, census and graph. Interface rows have eight fields; their final field declares one
closed artifact role: `["module", certificate path, certificate SHA, optional
Core path, optional Core SHA]`, the same five-field `["native-declaration", ...]`
for native authored originals, `["join"]`, or `["value"]`. Native product
owners require canonical module evidence. Roles never come from module-name spelling.
Protected checked-value purpose paths may differ from their transported interface
paths. Continuation binds them to the same admitted value-role owner and seal,
sharing captured bytes; it never reacquires a missing original from a path.

Each native product row has eleven fields. They give the unit, module, version,
interface SHA, native SHA, native path, selected ordinals, logical path and SHA
of the `TPHOMEOWNERS` version 9 certificate, availability, classification and
Original artifact ID. Only `compiler-original` inputs enter source recipes.
Physical consumers can also use `private-native` inputs. Continuation preserves
the issuer's classification, even for empty selections.

Keep physical coverage, issued availability and executable selection distinct.
Only an explicitly complete census permits `["full-carrier"]` availability or
candidate hydration. `["issued-groups", ordinals]` limits use to those groups.
Either grant may have zero executable roots. Adding disjoint fragments preserves
partial coverage. A stage may recover absent groups from the same canonical Core
while retaining previously issued groups and their edges. An existing group
withheld from the request cannot be prepared again or borrowed from another
issuance.

Resolve each stored Source edge against its own receipt when decoding.
Keep the destination's interface and native digests on the edge. Scope
admission separately checks the available target group and binder.

An Original-binding resolution names its source unit, module, version, ordinal,
global index, target unit and module, both exact artifact/selection pairs,
binder, target version and ordinal, then the source artifact ID. Check each
source observation against its own receipt and the target against the named
artifact. Retain disjoint occurrences and historical issuances through graph
traversal. Only after validating the reached closure may matching physical
observations share a stage coordinate. Conflicting witnesses refuse.

For World requests, `TPCWPRIMARY3` distinguishes interface-only inputs, complete
Original bindings and partial Original bindings. A partial binding carries the
ordered physical ordinals and their nonempty binder identities. Use those facts
to select the defining reference for a present symbol. Rust still checks the
grant at use. For an absent group, a reached source-less import with a partial
Original can use its own retained Core and checked TYPE closure. Recovery adds
no source claim. Keep current compiler roles separate from historical custody.

Canonical module certificates bind the compiler producer, finalized interface
and package bytes, original source digest, exact dependency seals, optional
Core digest, and complete compiler home-unit inventory. The worker checks this
proof against the selected interface closure before hydration. A Core companion
is a separate compiler input: admission captures its encoded bytes without
loading defining Core or granting native execution or lexical imports. Its
recovery owner decodes those bytes only on demand, without replaying source or
Template Haskell.

Encoded artifacts use opaque `ArtifactBytes`, joining strict bytes, their SHA
and length. A receiving request separately owns paths, allowances and byte
budgets. Canonical and local finalization admissions retain their selected
bodies. Materialization writes held bodies into fresh output views; a path alone
does not own bytes. Decoded interfaces and Core retain their existing NameCache
and compiler-epoch owners.

A physical request owns immutable captured home originals, checked interfaces,
certificates, Core and graphs. Scope generations extend that opaque owner; they
cannot replace an admitted owner or expose a partially assembled closure. The
encoded byte budget defaults to four GiB and is configured by the trusted host's
`TIDEPOOL_REQUEST_CAPTURE_BYTES` positive integer. Decoded GHC data is accounted
separately. The compiler universe retains path-free original content and decoded
certificate, sidecar, census and graph facts. Each continuation creates a fresh
receiving allowance, selected paths and current-source observations; no earlier
manifest or scratch observation is inherited. Worker misses read only the
offered sealed arena ranges. Fresh acquisition always reads its offered files.
Inactive content uses union-unique byte accounting, at most 4096 images, and
`TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES` (nonnegative bytes; experimental default
128 MiB, clamped to the request allowance). Eviction prunes associated decoded
facts; live scopes retain their own immutable inputs. Existing worker RSS
admission and rotation bound total decoded GHC residency. Timing counters expose
retained/evicted/receiving bytes, decoded fact counts and content hit/miss events.
Interface decoding uses a disposable captured-file adapter and a
universe-owned memo tied to the GHC NameCache's mutable intern-table cell and
unique issuer character, retaining only its current cache epoch. Identity of a reboxed GHC record is not owner identity.
Neither a retained cache nor an EPS lazy closure may retain a temporary path;
executable GHC make views are separate disposable materializations.

GHC's installed Finder key omits the interface build tag. A shared Finder and
EPS require the same `fullWays (ways flags)` at boot, in active and restorable
HOME flags and for every admitted source. RTS-only settings can vary. Keep
request-specific object and HIE paths out of shared package locations.

Source target identity comes from the requested source's GHC `ModSummary`,
including CPP and implicit `Main`. Carry that issued module through transforms,
candidate selection and retained-context cleanup. Before a generated source has
such a summary, parse its header with GHC under the effective request/template
flags; a malformed header is a refusal, not a basename fallback.

Use `depanalSourceModules` for physical sources and the isolated generated
driver. GHC 9.12 flushes HOME Finder entries during downsweep and probes files
even for cached summaries. Keep captured support out of that walk. For a World,
`WorldSourceGraph` admits GHC headers from held buffers, follows HOME edges and
boot siblings in the captured namespace, and installs those locations in a
Finder with an empty HOME search path. The captured labels are compiler
coordinates. Carry this Finder across TYPE hydration and restore the admitted
lexical views on top. Only an unobstructed namespace miss permits a package
lookup. A committed support graph must cover every active HOME edge of the
current driver, including imports that were absent on the previous turn.
Exact interface summaries belong to the admitted instance and linker graphs.
Physical CPP sources require fresh preprocessing to observe changed includes.

Fresh HOME parsers use unit/module coordinates with the selected source suffix.
Generated error literals participate in GHC family fingerprints, so ordinary
and World compilation share the coordinate issuer. Preserve authored LINE
labels and preprocessing markers. Relocation invariance applies to plain source.
Warnings belong to the actual target summary and its preprocessing lineage.

Captured source lookup and diagnostics must never reopen HOME aliases. Disable
filesystem caret rendering in this context. GHC 9.12's parser can still probe
file existence for explicit LINE labels when collecting extra source files.
These labels carry no selection authority. Reject external file usages during
recompilation checks and keep this distinction in filesystem trace assertions.

Installed packages belong to the matched pinned immutable compiler universe.
Resolve every import in the consuming environment and check its full witness.
A rooted World worker can reuse the digest and length of a successfully read
interface for its boot lifetime only at the exact qualified unit and path.
Keep unqualified files and observation-mode workers on fresh operation-local
reads. Reapply byte limits on reuse. Package objects and shared libraries
are outside request snapshots. Current source selection,
source/dependency and negative-candidate checks remain fresh. Prepared candidate
results retain the issuer's opaque admission through certification and program
retention. Captured originals remain available from their immutable byte owner;
terminal publication does not reopen their origin or materialization paths.
Retention and checked receipt publication capture source evidence before one
terminal proof over their required scopes. That proof shares current scope,
package/import and newly materialized output observations. Discard all
operation-local observations before publication, cancellation recovery or
further compiler work.
`CertifiedOriginalProducts` retains the final fresh dependency evidence after
native output readiness is established. Ordinary, staged and retained publication
issue that evidence directly; the earlier prepared interface inventory cannot
reconstruct the completed product facts. Source selection remains an independent
proof and does not itself establish native readiness.

Execution parcels retain `[SHA, absolute graph-file path]` descriptors and exact
original references. Exact-scope graph paths come from the retained immutable
artifact owner; the request keeps its complete parent custody alive while the
worker consumes them. Their logical paths and digests bind selected identity; owned acquisition transports
the captured graph bytes through arena ranges. Graph producer and complete original
identity checks establish compatibility.
Unchanged `TPEXECUTIONSOURCE` bytes remain independent of the metadata envelope.
Metadata is limited to four MiB. Execution graphs retain their 64 MiB aggregate
and 4096-graph bounds. Authored source is bounded separately at 32 MiB of UTF-8;
other text and metadata keep their existing bounds. Advertised invalid or
oversized parcels are rejected. Resolution evidence retains at most 65,536 rows,
4,096 candidate paths per row and 65,536 candidate paths across all rows; import
and exact-import edges retain their independent budgets.

This is a strict matched worker/frontend migration. Earlier exact-scope versions
before 12 are rejected. Deploy both producers and consumers together and
regenerate fixtures through their owning producers.

Candidate offers use strict `TPMCAN` version 12 with eight fields and seventeen-field
module rows. Its execution parcel uses absolute authenticated graph-file
descriptors; acquired artifact owners may retain them outside the request directory, with the same graph bounds as exact scopes and a separate four MiB
metadata limit. This requires a matched producer/consumer deployment. Each native row retains its exact canonical requirements and sealed
module certificate/Core descriptor and native Census descriptor. Optional proof validation retains metadata
and permits absent Core. Admission captures selected interfaces, certificates,
package sidecars, native products, native ownership censuses and graphs under the request byte budget;
executable promotion also requires Core. Hydration and scope extension consume
that shared owner. Offers remain cache suggestions, checked against the request's
independently admitted compiler producer and complete selected interface closure
before promotion.

## Checked inspection inputs

Resident introspection captures reachable checked value interfaces with its immutable
actor view while owning the session checkout. The `inspection1` exact-scope
purpose seals their module inventory, original bytes and ordered include roots.
It authorizes inspection only; cell checking, prepared execution, certification,
declaration joining and display cannot consume it. Successful answers still
require exact consumed source receipts. Mutable session files and legacy
interfaces do not replace the retained checked certificates.

This is an internal matched worker/frontend migration: previous workers reject
`inspection1`. Existing graph and metadata versions and budgets are unchanged.

## Current source selection of retained originals

`TPEXACTCOMPILE` version 4 retains the fresh source receipt fields, a
separate current source-selection section, and the root's SOURCE import roles.
Each selected row names the exact
unit/module, canonical certificate SHA, interface SHA and source SHA. Current
source evidence records bytes, authored import adjacency and resolution
witnesses. This proof needs no native product or execution-source graph and
never grants native execution or Core-loading authority. Version 2 receipts
are rejected by the matched Rust consumer.

Only actual current imports under a checked request's complete sealed search
order can issue this proof. The worker validates the admitted canonical source
origin, current source and GHC exact-interface compatibility before installing
its source-import graph. Both consumers compare current adjacency with original
imports sealed by canonical issuance. Retained canonical type requirements
alone grant no lexical selection. Fresh dependencies remain fresh; import shapes
do not retain an original child or add compiler execution obligations. Session
implementation anchors use their existing independent checked-value and lexical authorities, never ordinary source-selection rows.
Fresh-source and retained exact imports form one canonical set-valued lexical
row through `preparedHomeRequirements`. Their provenance partition and authored
order do not change adjacency. Ordered source search roots remain a separate
selection contract.
Use the ordered captured roots for a World and the current GHC session's
Finder roots for physical sources. A reused summary's historical preprocessing
flags never grant lookup authority or invalidate the current sealed roots.
Checking publishes its exact receipt at checked completion. Prepared results
retain the typed `ExactCompilation` and current source proof; product certification
publishes their receipt. Observe each operation through its own result and
publication owner rather than assuming they expose identical artifacts.

An explicit import in a submitted cell prologue requests current source
selection. The original GHC parser carries its module and package qualifier
through checking and prepared compilation; aliases and import lists do not
change that demand. Compiler-generated template/program imports retain their
existing exact owners. Using an already captured lexical name, qualified or
unqualified, retains that original identity even if its old source changes or
is absent. This demand check runs before frontend compilation; it is not a
general guarantee about arbitrary Template Haskell or plugin execution.

Native-authored declarations have a separate optimization boundary. The checked
World stage issues their module policy; `RetainedUnfoldings` and every compiler
reuse key consume the same `ModuleUnfoldingPolicy`. Adding resolved retained
inputs must extend that policy, not replace it with a retained-name set.
Ordinary executable definitions, including default methods, keep named calls
through GHC's OPAQUE policy. Authored RULES and explicit specializations are
suppressed inside this native boundary. Imported rules and constructor,
dictionary and selector representation remain available; classification uses
GHC Id details rather than generated name spelling. Rebinding must update both
Core uses and preserved unfolding metadata. Tests must check exact selected
dependency identity and effects as well as returned values, including defaults,
newtype dictionaries, user pragmas, shadowing and warm reuse.

## Matched cell observation migration

Cell observations use `TPCELLOBSERVATIONS` version 3: the five-section payload
retains diagnostic types, nominal heads, expression lifting and the authored
prologue. Binder rows have three fields; expression rows have four.
Neither carries imports reconstructed from type presentation. Native checked
signatures supply the exact type authority.

Parser receipts use `TPCELLPLAN3`, including the parser-owned
action/let/recursive binding form. The parser-only `--cell-plan` operation
supplies syntax decisions. World cell planning uses `TPCELLPLAN10` and parses the
recipe with its projected lexical syntax. The receipt binds
the logical World, producer, recipe and operand seal, and survives END and worker
replacement. Receiving admission validates its current physical realization
separately, then reparses and checks the exact logical receipt and ordered slots.
The runtime retains the original plan allocation and one-shot reservation across
reacquisition; equal parser bytes never issue another execution capability.
Native preparation owns source validation, checking and executable captures. Retired worker fields 31 (`--cell`), 34 (`--turn-pin`) and 45
(`--cell-fold-turn`) are rejected explicitly. Ordinary module compilation,
native installers, catalogs, inspection and activation previews retain their
distinct request paths.

Each executable inference segment has one successful authored frontend.
The renderer selects file or resident storage independently of the expression
checker. A resident header may import declarations and supply value helpers,
their type signatures and defaults. Put types and instances in an imported
module. Validate the parsed header before attaching the cell body and keep
the final typed check for declarations introduced during lowering.
Resident expressions keep the tidied Core roots and ordered orphan and
family-instance owners directly. The private driver cannot define a type,
instance or rule and never enters the HOME interface table. Support and
declaration modules retain their own finalized interfaces. Descriptors retain
actual GHC capture Ids, their types and Name-keyed fixities. Session typechecks
the freshly issued thin interface with the issuing NameCache and substitutes
its HPT globals into later roots before simplification. External readers decode
the captured bytes with their own NameCache before the same typecheck.
Held-world item identities pair the admitted authored source fingerprint with
its reserved ordinal and slot before segment rendering. Original and executable
receipt writers consume that issued identity. Generated instances and retry
rewrites have their own compilation provenance; never hash their rendered source
as a replacement for the admitted authored item.
Planned receipts seal the complete ordered segment plan and each entry's actual
source owner and compiler-issued original group ordinal. Generalized lets retain
their real GHC sigma types. Unresolved action-bound captures require a concrete
same-cell use or annotation and are refused before execution. Bare expressions
are classified by their checked occurrence type. Pure observations retain
their ordered plan, source identity, checked input dependencies and warnings.
They issue no executable root, turn or prepared item. A stage containing only
these observations has no auxiliary roots. Effectful expressions run once
while discarding their unforced result. An action without captures can still
run effects or fail a pattern match and requires its executable entry.
Expression slots have no value generation, capture, interface or runtime result
binding. Use explicit `display` to present a value.
Explicit authored bindings remain public regardless of their spelling.
Per-item product projection and certification remain separate serialization work;
they do not run another authored frontend.

Canonical `TPFINALMODULE` version 3 certificates have thirteen fields. The final
field is `["source-original", imports]` or `["native-authored-declaration", generation]`;
the source list seals original authored import qualifiers, boot flags, and resolved
home owners separately from type requirements; the native form binds the issuer's
protected native declaration reservation. Scope
roles must match that authenticated origin. Canonical certificates keep profile `tidepool-ghc-finalized-module-v1`.
The compiler finalization envelope uses `tidepool-ghc-finalized-module-v2`
with separate source rows and captured selected value-interface rows. Value rows
retain the exact injected interface, package sidecar and nominal requirements;
they grant type closure only, never source, native groups or live bindings. Prior certificate and scope versions are
rejected; deploy the matched issuer and worker and regenerate evidence through
its producers. Canonical origin alone grants neither lexical import authority
nor native execution. Request-local native originals retain their protected
planned declaration and exact finalized owner/source association.

## Checked type signatures

`TPCHECKEDSIGNATURE2` carries a compiler-produced GHC interface declaration,
its exact external Name inventory, and separate presentation text. Generated
annotations use a placeholder which is replaced with `XHsType` before renaming;
the presentation text is never parsed to reconstruct the type. GHC supplies the
interface codec and type hydration, including binder kinds and coercions.

The enclosing checked receipt pins producer identity and the complete payload.
Only those admitted bytes reach the native GHC decoder. Before hydration, the
worker verifies the signature declaration identity and its complete Name census
against the receipt. World cells and observations hydrate the selected HOME
TYPE closure of the active native slots before demand renaming. A request
without helpers contributes no reply or progress roots. Restore the acquired
closure before resolving those Names in each subsequent compiler phase.
Annotation demand grants no lexical import or native execution authority.
The canonical activation witness remains a separate semantic equality contract:
GHC binary bytes are not a canonical type fingerprint.

Pure activation renderers use the ten-field `host-activation-renderer2`
authorization. It seals the original execution-context identity, budget,
protected template digest, original native signature and canonical witness,
complete original instance interface graph, its original target owner, the
issuing World's captured source-domain digest and ordered include roots.
Independent compilations encode a null domain. A private target always requires
a World. The domain narrows prepared-body reuse and grants no extra compiler
or runtime authority. The request contains no mounted value interface, binder or child
generation. Protected target/fingerprint edges expose that graph only to the
renderer instance traversal; they grant no authored imports or lexical names.
The target's canonical interface supplies its original orphan visibility census,
including its own orphan identity. A scoped renamer callback restores that census
before typechecking. The worker compiles only
`Input -> Eff '[] (Text, Bool)`: its single `TidepoolActivationInput` slot is
replaced with the original native type before renaming. The probe solves the
exact `WorkbenchDisplay` constraint; a missing instance permits opaque output.
Missing code for a selected dependency remains unavailable. The final input
argument must match the original canonical witness.

The generated renderer remains a complete HOME product. Its retained Core
support uses the terminal executable worklist shared with World cells. Follow
lowered globals through whole recursive groups, preserving original ordinals.
An imported carrier cannot also emit a HOME product. Only a matching bounded
census can establish that a declared binder was withheld. Leave such edges
unresolved until the executable projection distinguishes a selected dependency
from an unrelated sibling. Unknown binders and broken ownership still fail.

Successful compilation emits an expression turn and the seven-field
`TPEXACTACTIVATIONRENDERER1` receipt. Missing selected original home dependencies
instead emit the six-field `TPEXACTACTIVATIONRENDERERUNAVAILABLE1` result with no
turn or executable packet. Both bind the issuer's original context and input
witness. Other source, authority and infrastructure failures remain failures.
Renderer evidence is retained by the runtime's original program owner; each
child receives its own fresh value interface, mount and affine invocation
admission. No rendered value is cached. Earlier child-bound preview purposes and
receipts are rejected by this matched worker/frontend migration.

Qualified imports from a protected template retain their exact alias and
interface graph; changing or duplicating an import cannot inherit that authority.

This is a strict internal migration. Old three-field printed signatures are
rejected. Deploy the Rust consumer and Haskell worker together and regenerate
compiler-produced artifacts through their owning producers.

## Thin binding interfaces

`TPHOSTBINDINGINTERFACE` version 2 adds a closed purpose after the original
nine fields: `["host-built"]` or `["original-live-input", canonical witness bytes]`.
`TPHOSTBINDINGINTERFACERECEIPT` version 2 adds the matching result after its
original eleven fields. Version 1, unknown purposes, wrong arity, noncanonical
CBOR and trailing bytes are rejected. Witness bytes retain their four MiB bound.

Host-built issuance requires the existing authenticated representation. Original
live-input issuance resolves the original native signature only through the
admitted exact interface environment, independently captures and seals its type,
and compares canonical structure and original owner seals with the offered
witness. The offered native signature must match the supplied original signature
exactly; freshly captured GHC binary signatures are not canonical fingerprints.
The receipt returns the independent sealed witness. Original live-input binders
have no host-builder authority, including Text and JSON input types. Both paths
share the native thin writer and emit no prepared products or source compilation.

## Compiler-issued execution recipes

`TPCERT` uses version 13 for data-only targets and version 14 for native
targets with typed sites and inline witnesses. Version 16 factors a closed
World support table into a digest-named common file with independent witness
indices. Its fresh rows leave the manifest and dependency fields empty for
the receiving stage to bind. Version 17 retains inline HOME rows for live
stages with package occurrences. Both versions use package links v7 with
one ordered `TPCWPKG` v1 table per target. The v4 stage commitment binds
the ordered target labels, table digests and lengths to the current target,
HOME and Original use roots. Reuse each table only for its complete ordered
inputs, preserving repeated import slots. Stage ordinals reflect each
target's position even when two targets share a file. Physical delivery and an exact
file offer produce the same certificate and item commitments. Finite
receipts and inline World stages without package occurrences keep
package links v5. See
[compiler work and authority](../../docs/compiler-work-map.md).
The variants identify ordinary products, live segment
originals, and segment items. A live originals receipt commits to the ordered
module manifest even when the stage issues no new module. `CurrentOriginalInventory` emits immutable modules, native
groups, package availability, captured finalization and execution recipes once
at the segment root. Item receipts carry complete target global witnesses and
only target package additions. Captured future value types remain private; exact
checked-item selection determines their visibility.
Ordinary and segment-original variants retain one closed source-recipe result
after their finalized-module envelope: `["ordinary"]`, `["exact-unavailable", reason]`, or
`["exact-available", SHA]`. An available result binds the immutable
`execution-source.cbor` in the owning compiler output directory. The descriptor
contains no worker-selected path. Metadata keeps its four MiB bound and the
existing graph keeps its independent 64 MiB bound.

The exact compiler issues this graph once. The same object supplies later worker
passes and the receipt sidecar. Frontend admission authenticates its original
source, producer, semantic request, complete native owner inventory, exact
imports and per-original source-import package closure before retaining its
original bytes. Native-global package witnesses are separate evidence and cannot
replace the source-import closure. An advertised missing, corrupt or mismatched
graph is a refusal; exact requests never fall back to ordinary graph issuance.
Ordinary requests have no intra-request graph consumer and retain their existing
single frontend issuer. Unavailable reasons are `no-fresh-originals`,
`incomplete-source-evidence`, `unsupported-source-recipe` and
`unavailable-source-root`.

Native product origins are `fresh`, `cached`, or `retained-core`. Retained
Core is prepared from the original admitted canonical interface/Core pair.
Each World stage includes every executable item root in its worklist.
The reader checks the prologue identity, stage reservations and item proofs.
Use `pprModules` for whole-source inputs. The worklist's `preparedProductIndex`
also includes selected HOME components that cannot issue whole modules.
Later stages may select additional groups and reuse certified prior groups.
Exact-input recovery can extend partial Original inputs and select retained
support for a pure activation renderer. Other inputs require whole products.
The ordinary and activation archive format `TPFRAGARCH`
v1 contains the same manifest and one full pack. Portable archives require
all rows to be complete. A preview archive with selected support also requires
a complete generated driver.
The retained owner keeps its original certificate, source identity, package
imports and dependency seals. It grants neither current source selection nor
a source execution recipe.
Its module row seals the original certificate in the dependency-witness field.
The product field seals the ordinary aggregate or the live stage manifest
according to the issuing variant. Each contextual module version binds the
canonical singleton with its actual coverage. Advertised corrupt
inputs are refusals. Missing defining capability remains native unavailability.
Fresh and retained complete originals share site elaboration and preparation;
package body subsets retain their separate coverage and cannot issue original
home products.

## Original interface requirements

`TPCERT` records each original module's interface-only dependencies as
sorted exact unit/module/SHA-256 rows. Both GHC home usage forms contribute;
self usages are excluded. Every seal must match a fresh same-transaction
interface or the admitted exact interface closure. Authored import adjacency
and executable group/global requirements remain separate evidence.

The durable `TPHOMEOWNERS` version 9 preserves those interface seals and an
explicit optional execution-source digest. Require canonical CBOR and exact
frame consumption in the envelope, header and each group. Package rows are
sorted, unique `[unit, module, SHA-256 text]` triples. The defining owner
and digest must match every package edge. The selected path belongs to the
current `TPCERT` package witness or recovered package selection. Temporary
output directories cannot change the identity of a HOME certificate.

Inventory admission checks the required interface bytes and compiler producer
before adding retention edges. Cold recovery preserves every certified
interface edge. Earlier HOME certificates are rejected. Deploy the matched
worker and frontend and regenerate artifacts through their owning producers.

## Native constructor replies

Prepared schema 19 / execution ABI 10 carries the constructor reply table and
one finite reply-type graph. Earlier prepared schemas are rejected; registered
prepared artifacts must be regenerated through their original compiler producers.
The graph stores scoped expressions, nominal declarations, original constructor
field templates and ordered typed edges. Newtype RHS templates retain their
eta-prefix scope. Recursive and nonregular recursive fields link declarations
without instantiating an expanding field tree.

An intrinsic static reply uses the complete source `DataCon` binder telescope;
its root carries the binder flags/order and body without binder-kind annotations.
Body type arguments, declaration parameter kinds and explicit forall kinds remain
part of the graph. Opening a reply root introduces positional unknowns, and body
scope, nominal identity and exact physical construction evidence remain checked.
Only the exact compiler-issued request-site carrier selects `AtSite`. A non-leading
carrier separately seals its original site and retained payload field while
preserving the closed reply type. Capture authority requires the payload type
to equal the carrier's final closed input. Open
parameters, functions and opaque families retain structural identity without
acquiring host construction authority. Original field kinds and worker layouts
must agree with the existing physical constructor inventory. Fieldless branches
remain available when another branch requires an unsupported payload.

Rust validates and freezes one `Arc<TypeGraph>` backed by `petgraph`, with
read-only graph access. Construction resolves a scoped expression and shared
argument environment on demand. Reachable reply compatibility ignores local
node IDs and diagnostic rendering. Whole ordered site evidence commitment is a
separate contract. Exact wire/content identity still includes diagnostics;
rendered type text never authorizes duplicate reply admission. Closed activation
type bytes and original interface seals retain their separate existing format.

## Native request types

Request-site result types use `TPREQUESTTYPESIGNATURES1` version 1, containing
one native `request-reply` signature and an optional `request-progress`
signature. The complete bundle is limited to four MiB and belongs to the
original site's metadata seal. Progress signatures issue only for the known
progress request/child verbs with their declared input and answer positions;
canonical input witnesses remain separate.

This is a strict sidecar migration: inline typed-site rows now have ten fields,
and JSON rows must include `request_type_signatures` (null for nonrequest or
constructor replies). Seven-, eight- and nine-field inline rows and JSON rows missing
the new field are rejected. Deploy matched worker/frontend binaries and
regenerate retained compiler artifacts through their producers. Request
authority consumers must additionally require original-site native signatures;
decoding an observation alone does not grant that authority.

## Generated fixtures

Recovered package executable bodies come from their defining interface's
original fat Core. Optimizer unfoldings remain frontend metadata; reconstructing
them can change exported allocation and entry contracts. Missing original Core,
unreadable interfaces and incompatible body types retain distinct refusals.
Exact recursive groups and defining group order stay intact. Selected groups
include the transitive private top scope from that same decoded interface;
external sibling dependencies retain the normal demand loop. Final selected emission still checks
the canonical entry signature and evaluatedness.

Recovery retains a component ledger under one target owner. Each canonical
unit carries its exact original version and the retained declaring-context
issuer; equal interface bytes do not prove equal dependency contexts. Cache
copy, owner selection and eviction retain that issuer. Each private component retains its own typed-site arena and completed body; one
constructor-worker unit is shared. Demand growth adds units. Replacing one actual
preparation variant rebuilds target reachability from the current unit facts.
New units issue dependency facts once; the existing bounded executor has one
completion pump for ready units and newly discovered CorePrep references.
At quiescence, component projection supplies actual exact original-package
demand to the same ledger. Final candidate emission checks entry ABI and
conflicting evidence before flattening the stable closure.

A package checkpoint retains up to four completed expansions, covering
the three recurring root sets of the eight-actor history plus a transient
selection. This bounds retained reach and projected code by selection count.
It does not restrict demand. A private branch records only new proposals.
A concurrent publication keeps the current checkpoint's choices and admits
a proposal only when the joined owner and physical units agree. Reuse still
checks the consumer's roots, reach, dependencies and live units. HOME
inputs and the final target program stay with the request.

After changing translation or serialization, run `just fixtures-check`.
Each native corpus producer compiles its declared module/targets and emits
constructor metadata and prepared programs from that same graph. The native
validator checks all requested programs against an independently compiled
GHC oracle. Fixed prepared fixtures and generated effects are declared output
resources consumed at runtime, rather than committed prepared blobs.

Change the owning source or target roster to change a fixture. Buck rebuilds
immutable outputs from complete declared inputs; no source refresh/updater,
ambient compiler cache, or committed metadata fingerprint is the acceptance
owner. Retain actual execution counts and reports separately from compilation.

The shared Haskell `Tidepool.Test.FixturePacket` transport consumes the Rust
`module_candidates::fixture_packets` completion owner. A successful libtest exit
alone does not establish fixture issuance. Completion is one-shot and binds the
specific producer, consumed request bytes, private packet and output hashes.
Genuine compiler captures and structural codec requests retain separate entries;
completion grants no compiler authority. Candidate manifests are delivered from
a verified packet snapshot; their work-owned graph companions retain the original
publication identity and pass independent graph and candidate admission checks.

Mutation tests first admit a genuine envelope through the production parser and
use `CodecFixtureSupport` to retain fields outside the mutation. A file-only
fixture proves fresh acquisition; it cannot prove continuation reuse. Reuse tests
retain live sealed arenas through the complete read sequence, preserve the
issuer-selected semantic rows, and read the adapted envelope through the same
production parser. Logical path placement does not replace producer, owner or
content admission.

## Extractor diagnostics

Diagnostics are opt-in:

| Variable | Purpose |
|---|---|
| `TIDEPOOL_LOG=off\|error\|warn\|info\|debug\|trace` | structured `tidepool-log` worker events; the `full` profile defaults to `debug`; per-identifier native-use rows require `trace` |
| `TIDEPOOL_TIMING=1` | phase timings, nested breakdowns, and counts, correlated by compiler request |
| `TIDEPOOL_TRANSACTION_GC_DIAGNOSTIC=1` | force and measure one major GC after an orderly worker transaction and before END acknowledgment; correlate worker PID and transaction ordinal with daemon RSS; diagnostic experiment only |
| `TIDEPOOL_VARID_AUDIT=1` | report VarId collisions |
| `TIDEPOOL_VARID_AUDIT=<hex>,...` | resolve selected VarIds to names |
| `TIDEPOOL_DANGLING_DEBUG=1` | show unresolved references before allowed session refs are removed |

`TIDEPOOL_TEST_DROP_DC` and `TIDEPOOL_TEST_FORCE_VALIDATION_ONLY` are
fault-injection controls for extractor tests, not debugging defaults.

`tidepool-log` is the owner for exploratory compiler observations. Its JSON
schema is distinct from timing, reuse, memo, retention and request-phase lines,
which are protocol records with independent consumers. Use `Tidepool.Logging`
at call sites instead of adding environment-gated stderr writes. Diagnostic
delivery is best effort and cannot replace a typed compiler result.

For a separate symbol-rich worker and bounded phase-aligned CPU/RSS captures,
see [compiler profiling](../../docs/compiler-profiling.md).

## Worker lifetime

World residency after END is optional. Acquisition reports retained-at-admission
or active-only with the required storage reservation and byte limit; neither is
a permanent worker lease. The shared optional input/backing allowance defaults
to 128 MiB (`TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES`). Original-image counts
bound only original images. World/node/product counts are diagnostics, not heap
limits. Charge source backing once per live lease account and metadata once
per selected payload. Retained Worlds and ordinary original images share
immutable input bodies by digest and length. The World index counts direct
path references for each distinct payload. The ordinary image store reserves
only its additional bodies. Publish both views of the reservation together
under the compiler index gate. Every receiving path still consumes allowance
and needs its own current seal and selection. Bind each proof strictly to its
selected bodies so dropping one row can release its last reference.
Encoded bytes do not measure GHC heap residency. Process RSS
admission and rotation retain that separate responsibility. END restores mutable
attempt state before releasing active custody; failed cleanup remains uncertain
and charged until confirmed worker retirement.

The Rust frontend owns CLI parsing, Unix sockets, daemon configuration, and
process lifecycle. It starts the worker for one typed request, a serial
`--worker-loop-v3`, or a concurrent `--worker-loop-v5`. Each loop request
carries a framed working directory and a framed binary request. Only the
argv transport uses hexadecimal. `Tidepool.WorkerServer` owns framing and
request diagnostics. `Tidepool.GhcPipeline` owns resident compiler state.
`Main` decodes typed requests and admits compiler operations. Completed
compiler products belong to the resident compiler universe. Each request
validates the selected source, policy, dependency and interface versions
before reusing them across scoped requests.
A private RecoveryWorkspace is never attached to retained module versions.
Target display types, checked binder pins and result types belong to the current
frontend attempt. Reusable module products must not retain their lazy capture
computations or the frontend environments those computations reference.
Binding metadata retains fully evaluated group counts, occurrence names and IO
classifications, not a second Core graph. Fresh summaries use simplified top-level
binders; canonical summaries use their issued tidy bindings. Preserve first-match
name lookup and dependency-before-target order. Executable bodies remain with
their finalized owner.
Module reference and package-selection facts are fully evaluated at issuance,
including validation-only products. Fresh references come from desugared Core;
canonical references come from their admitted tidy Core. Keep defining units:
a later request may reuse these facts with a different HOME reachability graph.
The detached facts must not retain ModuleFront through unevaluated selectors.
Completed HOME owners retain immutable selected-owner slices, preserving their
exact context and site alternatives. The fixed compiler universe separately owns
one immutable package checkpoint. Package facts and pure prepared units enter it
only through the actual boot environment and NameCache; request-site-dependent
preparation stays local. Snapshots contain completed cache entries only, never
in-flight loaders or mutable nested caches.

Overlapping World tasks with the same compiler policy and complete original
version may share a running canonical Core-to-STG lowering. Claim work only
inside the executing task to avoid waiting on an unsubmitted job. The active
table forgets the result at settlement. A failed producer releases its peers
to compute independently. Keep proof custody and raw projections private.
Apply the same typed sibling and site-syntax checks as for a completed donor,
using the receiving task's resolver and carrier. Only successful output
publication may retain a new prepared body beyond the request.

Compiler-only completion publishes its recovery at that operation's success.
Prepared output writers claim a one-shot operation before materialization;
source, turn and activation-preview terminals publish only after their required
validation and final writes. A failed writer or terminal cannot replay its claim.
World stages freeze private continuation snapshots; successful whole-output
publication promotes their additions through the existing World commit owner.
END restores and releases attempt state; it is not a publication signal.
A synchronous refusal discards partial additions while preserving previously
completed versions. Each v5 lane carries one transaction at a time on its
inherited duplex socket. BEGIN carries tag 2 followed by the daemon's nonzero
little-endian u64 admission ID. Use that ID in response diagnostics for every
request through END, including on a rearmed lane. Only serial workers issue
transaction ordinals. Planning and input acquisition temporarily borrow
shared access. The first compilation fixes access through compiler scope
release. Ordinary cells share access. Declarations, inspection and general
compiler operations take exclusive access. Avoid upgrades and dependencies
on queued transactions.

Both loops resolve transport paths during field projection against the supplied
absolute working directory. Carry that same directory into ordinary GHC setup
for implicit import roots, dependency evidence and relative preprocessing
options. Checked manifests bind their explicit roots separately and closed
Worlds have no filesystem search paths. Neither loop changes process CWD. V5 fixes RTS
capabilities at startup. Route request diagnostics through
`compilerDiagnostic` and propagate the issuing diagnostic scope to compiler
worker threads. Interpret overlapping RTS and CPU deltas as process
measurements.

After installing every initial lane and the cancellation reader, v5 reports
the number of installed lanes and the live RTS capability count to Rust.
Write this one-time `TPLANE05` acknowledgement on the retained control handle
after any package boot record. Partial setup releases acquired lanes without
announcing readiness.

On cancellation Rust connects a replacement socket to the inherited private
listener and requests a join over the control pipe. The worker interrupts
the handler, then shuts down its socket to wake any borrowed SOURCE calls
that GHC Make must drain. A lane can accept new work only after its old
thread settles. Unsafe cleanup requires process retirement.

GHC Make may observe SOURCE dependencies on module-task threads.
`GhcPipeline.runHeldWorldSource` issues a request- and stage-bound SOURCE-only
borrow before Make; executable acquisition retains the handler-thread API.
The dependency-basis gate covers missing-use discovery through row publication,
then takes the transport gate for the complete framed exchange. Reserved wire
failures poison that exchange without rolling back its sequence or budget.
`runCompileCycle` returns from `load'` before the World stage freezes its basis;
Make tasks must settle before the request handler returns. Terminal processing
then revokes borrowing under the transport gate before reading the remaining
budget and emitting its response. A retained borrow cannot authorize a later
request or stage.

The worker process environment and trusted RTS options are fixed at startup.
The daemon supplies `-I0` for resident workers, retaining allocation-driven GC;
direct finite invocations keep the normal idle-GC default. Idle collections no
longer trigger finalizers or GHC idle deadlock detection between requests; normal
collections still run finalizers. The frontend's request deadlines, cancellation
and process reaping own resident-request liveness.
Restart the daemon after changing extractor diagnostic variables, GHC
configuration, or its watched toolchain stamp.

## Eval library

`Tidepool.Inspection.Display` is a generated source mirror. Edit its handwritten
body in `bridge/protocol/src/templates/Display.hs.in`; `tuple_display.rs` inserts
the complete pinned boxed-tuple family beside the owning class. Refresh it
through the protocol snapshot workflow. The pure display suite exercises actual
tuple values; the compiler suite compares the generated bound with pinned GHC.

`lib/Tidepool` is the model-facing Haskell surface. Prefer familiar Haskell
APIs and types; novelty here directly costs model fluency.

Key modules:

- `Tidepool.Prelude`: default imports and common helpers;
- `Tidepool.Form`: schema-derived operator forms;
- `Tidepool.Async`: authored concurrency;
- `Tidepool.Worktree`, `Shell`, `Cargo`: typed operational helpers;
- `Tidepool.Agent`: coding-agent delegation;
- generated `Tidepool.Effects`: stable effect types and authored verbs.

Pure reusable helpers belong in named library modules. Effect constructors and
wire records belong in `tidepool-protocol`/`tidepool-mcp`, not handwritten
copies in the library.

Runtime-typed handles declare nominal payload roles. Observations preserve the
issued typed handle rather than reconstructing one from an identifier. Public
observation patterns are unidirectional and use distinct private constructor
names. Cover payload coercion and handle reissuance with negative compiler
controls alongside compiled public usage in the existing surface suites.

`ask` and `llm` share the `Schema` vocabulary. `ask` suspends for a caller
reply, which the caller checks; `llm` requests schema-constrained output from
the model provider and parses its JSON response.

## Adding Prelude or library functions

1. Put the implementation in the narrowest appropriate module.
2. Export it explicitly.
3. Add it to auto-imports only when it belongs in the default model-facing
   vocabulary.
4. Extend an existing bundled surface test where possible; do not create a new
   extractor compile for a one-line assertion.
5. Rebuild the extractor if the module is part of the deployed library.

## Recorded design rationale

- **Diagnostic structure loss** (`bridge/haskell/src/Tidepool/DiagJson.hs`,
  `bridge/haskell/src/Tidepool/Introspection.hs`). GHC's `diagnosticCode` (the
  `[GHC-NNNNN]` code) is never extracted as a field by `envelopeToDiag`; it
  reaches Rust only if GHC's own rendering happens to embed it in the message
  text. `InspectionRejected String` discards span and severity even earlier,
  before any wire encoding, unlike the cell-compile path's `Diag` JSON report.
- **Why `matchQuality` splits the sigma type first** (`Introspection.hs`,
  `matchQuality`/`matchesEitherDirection`). Full-sigma `tcMatchTy`/`tcUnifyTy`
  only succeeds on alpha-equivalent polymorphic types and is useless for "is
  this candidate compatible" search, so matching splits off the type body
  (`tcSplitSigmaTy`) and matches bodies symmetrically; predicates gate to
  full-type equality whenever either side has constraints, because body-only
  matching would silently erase predicate evidence.

## Current limits

- Topological recovery can only recover bindings whose dependencies are
  available through prepared recovery or accepted session modules.
- Session-generated modules require the universal Authored module pair
  and stable effect vocabulary. Helpers use `Member` constraints and `Eff`
  rows; no implicit `M` alias is generated. Authors may define explicit aliases.
  Persisted contracts expand effect-row aliases, and GHC enforces compatibility
  at use sites.
- Requests within a transaction are ordered. An admitted job grant bounds
  GHC module make and independent prepared lowering, projection and recovery.
  Module tasks consume acquired typed inputs and leave mutable Session state
  with the request owner.

Add a limit here only when it is present, user-visible, and not already made
unrepresentable by the current API.
