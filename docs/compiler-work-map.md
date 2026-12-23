# Compiler work and authority map

The selected-owner and runtime execution boundaries were reviewed against the
joined domain-owner source through `daef8b8259` (2026-10-23). Source inspection
establishes ownership and callers, not executed acceptance or measured speedups.
G2 remains unqualified; [current state and evidence](../plans/shared-warm-compiler/completion/domain-owners/STATE.md)
tracks exact compilation and execution checkpoints. Historical timing and test
observations below retain their original revisions.

[CompilerSourceSupport](../tidepool/toolchain/src/artifact_inventory/compiler_projection.rs)
owns one [selection](../tidepool/toolchain/src/artifact_inventory/compiler_projection/selected_rows.rs).
Each acquired row supplies its exact interface, optional Original, publication
evidence and native decision. Updating a row maintains the role and recovery
indexes, HOME units, publications and pending decisions together. Each issued
group selection shares its durable bindings and issuer references across
projections. Recovery reacquires the referenced offer for each supported
choice. A binding recorded without a grant stays unsupported, even if a
different offer covers the same group. The compiler
reads the Original when selected and otherwise reads the interface.
Request metadata, execution and World continuation follow that choice.
The retained inventory can hold other acquisitions of the same bytes.
Source narrowing qualifies offers against the direct roots before adding
their required TYPE interfaces. Narrowing and finalization pass exact bindings
to storage, which checks that it still holds them. An output visibility mask
preserves the selected publication birth. An explicit role projection can
withdraw that endorsement. Physical transport adds an advertised implementation
only where needed.

A checked value keeps its issuing TYPE dependencies. A parent cache may
contain the same binding from a different acquisition. Reuse the whole
product only when the leaf and every dependency match the selected
closure. Compatible physical rows can still back dependencies. Borrowing
a row this way cannot issue it as a new value. A value that already has a
producer stays bound to that producer.

A finite request fixes its native choices at launch, including empty choices.
A World can advance its input prefix between checked stages. Each completed
stage retains its own source receipts and native selections. Exact context
recovery authenticates the recorded bindings again.

## Current dataflow

Read this sequence from an authored request to its next usable state. The
observation path shares World acquisition and source validation, then returns
through answer settlement rather than native installation.
Native-demand exchange occurs during compilation; these are ownership
boundaries, not disjoint timing phases.

| Boundary | Authoritative owner and carried facts | Consumer and authority check |
|---|---|---|
| Source/request → compiler inputs | Runtime [source admission](../tidepool/runtime/src/session/source_admission.rs), [cell admission](../tidepool/runtime/src/session/admission.rs) and [inspection](../tidepool/runtime/src/session/inspection.rs) retain the actual source, target lease, current-view observations and ordered cell reservation. | `prepare_cell_program_admitted_inner` in [turn.rs](../tidepool/runtime/src/session/turn.rs) checks preparation admission and execution purpose before dispatch. `run_admitted_compiler_world` / `run_admitted_world_scope_inspection` acquire a World or answer under their own admission. A captured view describes state; it grants neither source access nor execution. |
| Cell submission → parser → reservation | The [session](../tidepool/runtime/src/session/admission.rs) issues a `PrivateCellPreparation` with its readiness snapshot and optional operand, or a `HostCellPreparation` with its published or private target, source and session leases. | [RuntimeWorldCellPlan](../tidepool/runtime/src/session/turn.rs) pairs the parser result with the preparation that chose the World. Reservation checks that same preparation against the intended operation and current session state. |
| Inputs → held compiler World | Rust [CompilerWorldRestoration / CompilerWorld](../tidepool/toolchain/src/compiler_world.rs) retain producer/profile, exact context, compiler-input projection, bindings and lexical facts. Haskell [HeldCompilerWorld](../bridge/haskell/src/Tidepool/GhcPipeline.hs) retains admitted input facts, realization, backing and prepared modules. | [Main.hs](../bridge/haskell/app/Main.hs) dispatches exact-input acquisition to `scopedEnsureWorld`. `runHeldWorldSource` serves cell/observation preparation; `runWorldPublicModule` resolves public modules from captured source selection. Public queries and dependency checks share each immutable `CapturedCompilerFile` digest after its first use. Realization/residency is an observation of a worker admission, not a lease or runtime permission. |
| Source imports → completed import admission | [ImportAdmission](../bridge/haskell/src/Tidepool/ImportAdmission.hs) exposes opaque completed owners; [GhcPipeline](../bridge/haskell/src/Tidepool/GhcPipeline.hs) owns qualification, selected-owner resolution, actual frontend and completion transitions through the private representation. Captured source and scoped request facts precede the actual root's matched driver syntax. | Early matched syntax is DATA for planning and source qualification. After `cpBeforeModule` selectively installs source-less interfaces, preparation resolves exact owners and refines its own parsed module. Successful whole compilation issues the compact completed owner; a parsed or typechecked module alone cannot issue the terminal receipt. |
| World/ordinary request → captured compiler output | Haskell [CompilerRequest](../bridge/haskell/src/Tidepool/CompilerRequest.hs) acquires `PreparedOutputAuthority` before compilation and returns `NativeOutputs` with its product context or explicit `PortableOutputs`. [CompilerProducts](../bridge/haskell/src/Tidepool/CompilerProducts.hs) retains package bodies and captured defining interfaces under the actual producer/profile; World completion also carries the same request's pending dependencies. | Rust [invocation_output.rs](../tidepool/toolchain/src/artifacts/invocation_output.rs) owns named output layouts and `CapturedNativeOutput`. Its internal `Finite` owner denotes live ordinary native extraction, not the retired notebook path; it requires an admitted package-service profile. World capture retains its actual checked program. Portable output cannot issue native products. [Certified products](../tidepool/toolchain/src/certified_products.rs) authenticate the captured bytes. A reply alone cannot seal executable output. |
| Captured output → physical cohort and target selection | [CapturedCompilerStage](../tidepool/toolchain/src/declaration_context.rs) owns the actual operation, captured facts, demanded-row issuer and whole-stage output. `CertifiedProducts` privately pairs that stage with its advancing prefix and authoritative selection. [World native-demand resolver](../tidepool/toolchain/src/compiler_world/native_demand.rs) retains initial request inputs and stage demand; `WorldProgramContinuation` advances source/TYPE inputs separately. | `PhysicalCohortInputs` borrows the issued bundle; `ArtifactInventory::select_native_target` consumes it with the actual ordered prepared-target imports. Item prefixes cannot issue physical capture. `stage_inputs` checks the request/stage/inventory owner; an empty prefix `ReceiptNativeInputDemand` does not reconstruct executable demand. `OriginalBindingSelection::from_world_stage` keeps nominal references separate. `CompiledArtifacts`, compile-input sealing and declaration joins carry `IssuedOriginalOutput` instead of reconstructing selection/view pairs. |
| Selected target → linked code and acquisition | [NativeCodeComponent / NativeCodeRef](../tidepool/repr/src/native_code.rs) own immutable SCCs, canonical bodies and ordered edges. [LinkedNativeTarget / AcquiredNativeClosure](../tidepool/toolchain/src/linked_native.rs) pair the actual target with exact HOME grants, PACKAGE receipt occurrences and retained requirements. [link_native_target](../tidepool/toolchain/src/artifact_inventory/compiler_projection.rs) is the demand producer; unused availability does not become a code root. | HOME grants retain their certified scoped row; PACKAGE grants retain authenticated products and reached receipt/child occurrence choices. Pure `CodeId` equality permits immutable sharing, not acquisition or Current authority. `physical_current_for` checks the actual target, acquired closure and receiving source-map owner before lending Current. Restored prefix handles are historical. The old completion-row and executable package-scope graphs are removed. |
| Linked target → runtime installation | [NativeInstantiationPlan](../tidepool/runtime/src/session/prepared/closed.rs) is a compiled-image projection of the same `LinkedNativeTarget`; it does not reconstruct HOME/PACKAGE topology. `ClosedInstantiationPlan` restricts that projection to code without retained imports. [PreparedMachine native slots](../tidepool/codegen/src/prepared_program/machine/native_slots.rs) reuse dependency instances by live source domain and closed `CodeId`; invocation targets stay fresh. Reuse keeps the original dependency `ProgramFacts`, prepared code owner and source custody. | `admit_turn_code_in` in [resident.rs](../tidepool/runtime/src/session/resident.rs) and `PreparedEngine::install_native_turn` retain the existing transaction/permit boundaries. Each actual acquired occurrence is source-authorized before code/domain reuse; historical absence cannot borrow Current from an equal-code sibling. [BindingTable](../tidepool/codegen/src/binding_table.rs) owns scoped instances. Retained captures still require actual type/generation/live custody; parcels preserve existing instances through their own route. Missing Ordinary issuance refuses before preparation. |
| Successful item → successor/publication/recovery | [CellProgram::item_successor / declaration_item_successor](../tidepool/toolchain/src/compiler_world.rs) issue `CheckedWorldSuccessor` from the actual ordered item, predecessor and installed delta. [CompilerSourceSupport](../tidepool/toolchain/src/artifact_inventory/compiler_projection.rs) carries actual acquired closure owners through input transformations; these are compiler proofs, not an installed-state graph. Runtime [admission.rs](../tidepool/runtime/src/session/admission.rs) owns settlement; [persistent.rs](../tidepool/runtime/src/session/persistent.rs) owns public promotion. | `adopt_checked_world_successor_in` replaces `Tip.exact_context` and `Tip.inspection_world` together under source/target admission, then invalidates the cached compile view. Public promotion commits bindings and the prepared World with the manifest claim. [Exact-context writer/reader](../tidepool/toolchain/src/exact_context.rs) requires version 12 with the acquired input rows and their selected native bindings and offers, separate issued and imported TYPE scope proofs, shared linked components and exact acquired occurrence records. [Recovery hydration](../tidepool/runtime/src/session/recovery_hydration.rs) restores selected facts; graph observation supplies no execution/source authority. The integrated structures still need joined workflow qualification. |

`PreparedOutputAuthority` obtains native provenance from the active
`CompilerScope`'s process producer and validated service-package association;
missing configuration refuses. [CanonicalProducerIdentity](../tidepool/toolchain/src/artifact_inventory.rs)
is SHA-256 of stable producer bytes, distinct from endpoint identity. The current
matched readers accept TPCERT 13 and 14 for inline receipts and 16 and 17
for World stages with external tables. [HOME receipts and exact scope](finalized-module-artifacts.md)
separate the TPHOMEOWNERS 9 fragment evidence from the TPEXACTSCOPE 19
selection of issued groups. Live World preparation uses TPCWSOURCE8 and
TPCWPREP12 over [worker request v36](../tidepool/extract-cmd/src/request.rs).
The ordered stage manifest identifies each interface and projected group
independently. The request pins the bytes the host can supply. The compiler
writes each missing body once, in first-reference order, into a separately
authenticated pack. A second offer pins finalized outputs, package
payloads, support tables and source evidence by digest and size. A common
output receipt identifies physical files
by path and digest, adding the offered length when the receiver supplies the
bytes. Both routes charge the logical file size and enter the same artifact
validation. Only a fully admitted cell's final stage can
supply a subsequent offer. Ordinary archives contain the same manifest and a full pack. [World row resolution](../tidepool/repr/src/execution_schema/world_modules.rs)
owns transfer validation and accounting.

Planning takes the logical World digest, ordered lexical imports and optional
declaration module directly from the submitting World. The rooted parser
can issue a plan without acquiring that World's physical realization.
Preparation acquires the exact inputs, derives the syntax again, checks the
plan against the recipe and operand, and validates the reserved slots.
A successful parse confers no source or execution authority.

Bound requests carry two length-prefixed frames, the working directory and
the versioned binary request. The daemon applies the current execution grant
and late product placement before writing those frames to the worker. Direct
command-line arguments still use hex. The v35 launcher marker fences the v3
resident loop, and the socket and bound stdio protocols require matched peers.

Each live stage names its captured source domain by a 32-byte seal in
TPCWSOURCE8. TPCWDEPS2 identifies the same domain, an immutable base and
the two rows and insertion positions for the generated source and module.
A stage selecting source Originals keeps the current owner, certificate,
interface and source claims in its receipt. TPCWSELECT2 identifies their
evidence by digest, length and source domain. An empty selection carries
no descriptor. Both the fresh base and selected body can travel through the
file offer. Their paths use a zero-based root ordinal and a relative suffix.
Only the fresh descriptor includes a generated target.

A World resolution records the import qualifier, module, boot flag and
selected path. Its candidate list must be empty. The compiler checks the
winner against [the captured sources](../bridge/haskell/src/Tidepool/WorldSources.hs).
The host [derives the search](../tidepool/toolchain/src/execution_source.rs)
independently. Within each root it tries `.hs`, `.lhs`, `.hsig` and `.lhsig`
in order. A SOURCE import uses the boot companion of the ordinary winner.
An explicit external package import skips HOME search. A retained search
proof requires the same file pin, role and captured domain. The host charges
its logical search work and checks current claims, source choices, graph
and roles on every request.

Publication and completion verify the target against its issued source.
For resident expressions, the checked observation supplies the stage's
UTF-8 byte range. The host verifies the range against the manifest and
source receipt without opening a corresponding file. Other targets use
their physical source. The
captured namespace owns support bytes and negative lookups for the life of
the World. Exact requests outside a World keep physical candidate lists
and filesystem checks.

Successful dependency publication can retain one closed support graph.
Each member pairs its immutable source and resolved, diagnostic-free header
with the actual ordered HOME edges. A receiving stage binds its own output
locations. The new driver's ordinary imports must still select and reach
that exact set. An extra source, a boot edge or a diagnostic that needs the
whole graph takes the ordinary discovery path. Captured modules cannot
use external response files for compiler options.

With the same ordered qualified imports, an unshadowed driver can also
reuse the support graph's dependency rows and HOME digests. This requires
the appropriate unfolding policy and source selection. GHC still checks
the actual target and its imports. The worker inserts the two observed target rows
into the retained order and verifies the source again at publication. The host keeps a checked index with the pinned base
and borrows its rows through the generated insertions. Ordinary recovery
keeps a complete filesystem document.

On initial qualification the worker can borrow a committed sibling's
diagnostic-free headers and ordered HOME edges. The selected primary,
dependency policy and physical owner set must agree. The receiving driver
still checks reachability and exclusions and supplies its own locations.
The same ticket scan offers canonical bodies for independent version checks.
The sibling supplies no mutable header table or installed HOME details.

A successor can keep its predecessor's raw interface decoder when the
authenticated primary selection is unchanged. On full admission, a worker
can borrow that decoder from a retained World with the same primary,
producer, profile and source domain. The decoder accepts only its selected
seals. Each admission checks its own input token and uses a separate layer
for visible values and operands. The last matching World releases the shared
layer. A closed canonical selection may retain
its exact HOME allocations when GHC tied the details in the worker boot
context. This keeps the previous target, temporary Finder and diagnostic
hooks out of lazy interface details. Hydration selects overlapping inputs
before checking declarations. Current lexical imports, package choices,
interface compatibility and body demand are checked separately.

For an ordinary single generated target, a complete checked memo roster
and the same installed HOME details allow the existing deferred frontend
to run directly. This leaves no Make mutation or post-load barriers.
A partial roster or a different allocation goes through Make. Both paths
check the target under the same plugin policy and diagnostics.

A canonical body miss can borrow from a committed sibling under the same
worker, producer, profile and captured source domain. The first local miss
takes a stage-local snapshot of eligible donors. Each exact version selects
its own compatible donor. A newer incomplete plan cannot hide one. Raw
projections come from the selected donor and still need site checks.

A resident expression is a leaf outside Make. After checking it in the
selected environment, GHC tidies its Core once. Its private driver hands
the roots to CorePrep and carries the imported orphan and family-instance
owners into each entry. It issues no driver interface. Declarations and
custom templates keep their ordinary module interfaces.

After checking a generated segment, the compiler keeps the transitive
helper groups of all typed roots in their original order. It removes private
checker declarations and dictionaries together when neither the remaining
Core nor observation metadata depends on them. Extra type, instance, rule
or foreign roots retain ordinary module processing. Named captures still
issue their own value interfaces. A discard can have no value interface and
still require the driver's authenticated native entry and its dependencies.

For package recovery the checkpoint can carry one completed package-only
extension. The first projection establishes current demand. Matching roots,
types, reachability, retained generations and live body authorities let
recovery attach the closed package graph before the final projection. It
retains no live recovery worklist or completed Core selection. A captured
package interface can lend its declaration index within the issuing GHC
name cache. The loader resolves each demanded parent under current authority.
Work staged by a failed output writer stays private.

The compiler and host must upgrade together. Finite compilation and cold
recovery continue to use their own self-contained evidence.

A submission can consist of one executable stage, optionally preceded
by one checked import or pragma prologue. All the executable items share
one complete scaffold. The worklist follows the union of their roots
through lowered globals, keeping each reached recursive group intact and
preserving original ordinals. This applies to fresh support and to support
recovered from the admitted canonical interface and Core. Retained
generations terminate the walk. Each item still acquires its own exact
closure. The host checks the prologue owner, reservation and stage
membership before certifying a slice. A later stage can demand exports
absent from the first stage, so prefixes with declarations, multiple
executable stages, prior-stage recovery and exact-input recovery still
require whole products.

A verified rebind of the same prepared body can reuse its detached names,
symbols and group ordinals even when no lowered groups can transfer.
The receiving compilation resolves current identities, site evidence and
group eligibility. A structural match alone grants no executable groups.

A held HOME projection can supply an alternative to a sibling selection.
Only reached groups enter the receiver's local projection. A prepared
package unit may lend its encoded site-free groups when the current
symbol assignments, authorities and envelope still match. The receiving
selection determines the order, roots and grants. The native linker can
also reuse a closed component rooted in an issued HOME binding. It checks
each local and external import slot, including its export and occurrence.
An ambiguous mapping or a changed edge follows the ordinary linker.

Package recovery takes its local HOME groups from the same target selection.
It keeps the full defining identities and module context. Admitted nonlocal
groups are imports. If an auxiliary root or local edge needs a HOME binder
outside that partition, ordinary recovery supplies the diagnostic or body.

A validated package expansion can also carry the selected group's projection
graph. The receiving target checks the package boundary, live components,
producer envelope and possible HOME, Original and retained-name conflicts.
It projects its own entry and attaches the issued package graph as a unit.
When the receiver offers an interface it holds, a matching observation of the
installed file, digest and size can establish custody without reading it again.
A changed length takes the physical route. An offer cannot replace the source
observation.

An executable item selects the final projection validated by its own
stage. Its certificate can carry that projection's executable digest,
ordered global witnesses and Original uses directly. Another projection
with identical bytes cannot supply the proof. The item still checks physical
package custody and derives its own retained inputs.

At an exact, saturated package call, the selected function body can prove
a lifted parameter unused. The entry projection substitutes a lifted rubbish
argument for a closed lazy local and removes the thunk only when no other
reference survives. The signature, import slots, site metadata and selected
package owners remain part of the program contract.

When Rust selects the reachable native closure, it carries the actual
occurrences and their ordered import slots. An inherited edge within a single
issued closure already has both endpoints checked. A crossing to another
owner requires a new check. Recovery validates the recorded rows independently.

Package occurrences below support HOME groups can travel as a closed
subset of an earlier receipt. Adoption requires the same issued owner and
the same set of incoming roots. A partial selection, competing allocations
or a current receipt keeps the ordinary per-occurrence checks. The held
indexes can skip an entire receipt only if an actual HOME owner already
retains that exact subset and it covers every row of the receipt.

The Rust installer follows physical dependencies of a checked execution
entry. Acquired components outside that closure still participate in
constructor validation. A resident engine can provide its existing apply
helper after the current selection passes validation. Batch installation
checks constructor conflicts across the entire ordered input before committing
metadata once.

For a saturated call to an evaluated global with an exact entry signature
and concrete result contract, the installer can supply the entry address and
defining environment from the verified batch or native lease. The closure
itself stays in a traced root. An ordinary handle or parcel uses the dynamic
dispatcher. Count the resolver calls separately from the compiled slots.

An issued Rust view carries separate membership for selected roots and
for all retained roots. Reopening the view can reuse those memberships.
A physical projection keeps the exact source acquisitions for the selected
IDs. The final batch collects file parents in contribution order, even for
a repeated contribution, and projects them onto the merged view once.

A bounded World file offer may retain a parsed package body with its pinned
envelope. The receiver charges the original parse work and checks its own
interface, dependency and use witnesses. Neither an equal allocation nor a
digest alone can reuse the parse. No new witness crosses the wire.

Admission resolves each newly projected input against the issuing selection.
A stored input keeps its generation, World reference, source group or package
evidence. Replaying it never resolves the name again against a later scope.
Certification can fill in a missing package witness on a fresh edge. A HOME
binding that conflicts with that classification causes a refusal.

The compiler caches forced group evidence under the exact prepared body and
projection context. Reusing a source version can still add groups. On success
the worklist publishes that growth for the versions it actually acquired.
A later cell can reuse a subset or request more groups. A whole-module
request still enumerates the original roster and projects missing groups.
This cache affects compilation cost only. Each cell certifies its own
selection and each live closure keeps its issued references.

The compiler issues `["TPFRAGMAN", 1, rows]`. Each row contains the
unit, module, coverage (`complete` or `selected`), an interface reference
`[length, sha256]` and ordered `[originalOrdinal, length, sha256]`
references to exact TPGRP 2 payloads. A selected row must be nonempty.
The receiver checks each ordinal and binder against the current owner.
`["TPFRAGPACK", 1, bodies]` contains the distinct missing byte strings
in first-reference order, starting with each row's interface. An offered
body can satisfy a different selection. Its presence never changes the
coverage or authorizes the source. The receiving operation charges the
expanded inventory even when every byte is held.

The normalized singletons **TPMOD 1** and **TPSLICE 1** keep their
distinct commitments for complete and selected coverage. Assembling a
subset or collecting all its payloads cannot turn a selected receipt into
a complete one. Fresh rows require unique source evidence. Retained Core
requires the inherited canonical certificate, producer, package imports
and dependency seals. Candidate admission requires a complete singleton.

An activation preview uses the same support worklist as a single executable
World stage. The generated renderer is complete. Starting at its lowered
globals, the compiler follows references across retained Core, taking each
reached recursive group together. Type checking still sees the original
instance environment, including evidence that an instance was absent.
Only the executable projection can tell whether a withheld dependency
prevents rendering. An invalid census or a failed lookup of issued code
remains a compiler error.

The archive format is `["TPFRAGARCH", 1, [mode, manifestBytes, packBytes]]`.
Both modes require a full pack. `portable` permits only complete rows.
`preview` requires both selected support and a complete row. A sealed
preview request admits exactly one fresh, complete renderer at the generated
source owner. All other rows require retained Core evidence. Ordinary
publication rejects preview archives. Deploy the matched compiler and host
together. Earlier live manifests, packs and mixed preview envelopes are
incompatible. Durable normalized singleton identities and TPGRP 2 stay stable.

A World stage can separate a closed set of fresh support modules from its
single fresh target. TPCERT16 names a digest and size for a support file in
the same stage. Group and witness indices are local to that file. The
receiving stage binds each support row to its current manifest and dependency
evidence. The support version context covers the ordered support certificate,
native singleton seals and package sidecar seals. The target retains the full
World, plan, admission, stage and producer context. When HOME rows stay
inline, a stage with package occurrences uses TPCERT17. Its nine fields
end in the package links, without a support reference. Both forms can
carry selected support.

In both World forms, package links v7 bind an ordered directory of
target labels and table descriptors. Each descriptor names a
`<sha256>.packages.cbor` common file containing TPCWPKG v1 occurrences,
ordered import slots and physical products for one target. The compiler
matches ordered code owners and neutral group bytes in the preceding
generation under the existing byte allowance. Repeated tables share files.
Each target gets a disjoint ordinal range in stage order. The receiver
checks local imports before applying offsets and checks target, HOME and
Original roots against their target's range. A v4 stage commitment binds
the directory and those roots. Item selections bind that commitment. File offers change physical
delivery only. Ordinary receipts and inline World stages with no package
occurrences retain the TPCERT13 or TPCERT14 inline format. The receiver
checks both copies of the product table. Deploy the matched World reader
and writer together. TPCERT17 requires the stage owner to resolve the
relation and is excluded from the standalone reader.

TPCWPREP12 allows all table offers together to deliver the stage's
product envelopes. The host offers each table only when all its issued
product and interface pins fit in one retention generation. The checked
program commits to the sorted canonical envelope digests in either transfer
mode. A partial hit transfers the tables physically and can offer individual
products. A stage cannot combine held tables with individual product
references. The live format requires a matched producer and receiver.
The offline report reader can still inspect historical links v6 captures.

Decoded tables carry no authority. After successful program admission the
World can retain one generation of immutable Original facts. Reacquisition
requires the current source observation, canonical interface, native edges and
package custody. Each turn still issues its own compiler roles, executable
selection and installation permissions. Durable records carry the existing
self-contained products and need no live support file to reopen.

The matched worker and host use `TPREQ036`. The resident recipe supplies
the authored cell, preamble and one effect row. GHC uses the recipe tag to
select the checker and prepares a support header for imports, defaults
and the row signature. The executable statements stay in the parser plan
and are parsed at their cell locations under the selected flags.

The resident compiler checks all statements of one executable segment as
a single expression against the selected effect row. The scoped GHC check
returns the zonked expression and its evidence together. Individual items
share that evidence during lowering. Binding-only segments skip the expression
checker import. Bare expressions use the protected row-polymorphic checker.

A `TPCWPRIVATE1` entry owns its reachable local groups in the prepared program.
The receipt binds the source and program digests and the orphan and family
instance witnesses used by activation preview. External slots retain the
selected support and value owners. A published value still has its own thin
interface. Fresh consumers use its issuing name cache and checked in-memory
interface, and a cold consumer decodes the ordinary binary representation.

The private `PrivateBind` payload omits the stage source. The runtime gets
it from the checked stage and rejects a second source in the item payload.
A checked pure expression has an ordered item without a native target. Its `TPCWDISCARD2` proof must agree with the checked lift and segment.
Custom templates retain the paired `TPCWITEM3` and `TPCWDISCARD1` formats.
An effectful expression or wildcard bind still executes and can suspend.
The continuation carries the decision to discard the result through resume.
Neither path needs to present an unused value. A binding or declaration
still publishes through its own checked operation.

Every item advances the ordered position. If there is no primary update,
binding occurrence delta or change in query scope, the next position shares
the restoration and worker residency hint. Residency is rechecked on use.

The initial request fixes external native acquisition and its inventory owner.
Each accepted item can advance compiler source/TYPE support and retain its exact
native predecessor without changing that initial owner.
`WorldProgramContinuation::pending_successor` shares immutable predecessor state;
`admit_native_item` prepares source support, optional value TYPE support and native
completion, then replaces the continuation after the final checkpoint. Selected
source-owner support uses a persistent set. Its accounting charges logical new
keys, not all internal persistent-tree allocations or process memory.

[CertifiedPackageCodeProduct](../tidepool/toolchain/src/certified_products/package_code.rs)
retains the authenticated envelope SHA-256 separately from its ordered-import
product identity. Materialization uses that envelope digest; restoration checks
the referenced bytes and reconstructs the same identities. Issuance also retains
the private artifact descriptor. Captured-product admission and explicit acquired
payload custody reuse it instead of rebuilding it. Executable `CodeId` derives
from canonical bodies and closed ordered dependencies, not an acquisition cohort.
This trades retained
descriptor/owner storage for removed query work; no timing improvement is inferred.

Original/Canonical products now retain exact package-interface byte custody.
[PackageInterfaceCustody](../tidepool/toolchain/src/certified_products/package_code.rs)
captures admitted output bytes or independently verified package selections;
its subset operations preserve exact owner/seal obligations without granting
compiler roles or executable demand. During HOME recovery,
[ParsedHomeCertification](../tidepool/toolchain/src/certified_products.rs) decodes
the certificate once, exposes package seals for custody restoration, then moves
the same witness into verified ownership after authentication. The production
[recovery reader](../tidepool/toolchain/src/recovery_artifacts.rs) consumes that
parsed owner; the former two-decode receiving path is no longer current.

The actor entry points are in
[resident_workbench.rs](../exomonad/actor/src/resident_workbench.rs):
`actor_compile_view` captures the runtime view with source inputs;
`publish_private_execution` submits the completed private execution for
publication. [Owned workbench execution](../exomonad/actor/src/resident_actor/owned_workbench.rs)
keeps that publication task under the actor owner. Public reload enters through
[owned_workbench/reload.rs](../exomonad/actor/src/resident_actor/owned_workbench/reload.rs).
These callers still need joined workflow qualification; finding them is not a
passing reload or discovery result.

Failure evidence follows its actual output owner.
`CompilationOutputOwner::retain_failure` in [artifacts.rs](../tidepool/toolchain/src/artifacts.rs)
distinguishes disposable scratch copying from durable Original/inspection output;
hosted diagnostics use tracing, while build/inspection callers report retained
paths on stderr. Diagnostic-write failure preserves the primary typed error.
[OwnedChildLifecycle](../tidepool/extract-cmd/src/frontend.rs) retains the observed
child result before cleanup and keeps cleanup/publication failures separate.
These reports describe execution and resource settlement independently.

## Distinctions to preserve

| Fact | Issuing/retaining owner | What it does not establish |
|---|---|---|
| Exact compiler roles and selected interfaces | [CompilerSourceSupport / SelectedCompilerRows](../tidepool/toolchain/src/artifact_inventory/compiler_projection.rs) | Lexical visibility, native body demand or live value access merely from TYPE inputs |
| Authored source permission versus original instance adjacency | [SourceLexicalScope / ExactDeclarationContext](../tidepool/toolchain/src/declaration_context.rs) | Source permission from compiler TYPE closure; complete display instance evidence merely from an admitted native entry |
| Immutable graph and exact historical binding | [Exact context](../tidepool/toolchain/src/exact_context.rs), [artifact inventory](../tidepool/toolchain/src/artifact_inventory.rs) | Selection of every retained alternative; logical/image equality cannot replace issued binding identity |
| Physical bytes and acquisition lifetime | Artifact views, captured compiler outputs and retained image plans | Compiler roles, executable roots or runtime instance authority |
| Narrow signature-selected TYPE evidence | `SelectedTypeInterfaces` in [declaration_context.rs](../tidepool/toolchain/src/declaration_context.rs), privately issued from actual signature/witness owners | Generic context access, SOURCE mutation, executable demand or completed instance evidence |
| World primary context paired with request inputs | `WorldPrimaryInputs` in [declaration_context.rs](../tidepool/toolchain/src/declaration_context.rs), retained by World restoration and continuation | World-only operations on a generic request, or replacement of initial native-demand ownership by a later TYPE overlay |
| Joined interface materialization | [CertifiedJoinedInterface::materialize](../tidepool/toolchain/src/recovery_artifacts.rs) consumes its owned interface/sidecar bytes; raw path-based Joined materialization APIs have been removed | Capture of every external package root named by that sidecar, or native/source authority from interface bytes |
| Native availability versus demand | `IssuedNativeOffer`, `RequestNativeAvailability`, `ResolvedNativeDemand` in [declaration_context.rs](../tidepool/toolchain/src/declaration_context.rs) | Full permission from partial offers, or execution from an authenticated but unselected dependency |
| Linked code versus acquired permission | [NativeCodeComponent](../tidepool/repr/src/native_code.rs) describes immutable code; [AcquiredNativeCode / LinkedNativeTarget](../tidepool/toolchain/src/linked_native.rs) carry actual scoped grants and ordered receipt choices | Acquisition, Current source membership or mutable instance identity from pure `CodeId`; nominal metadata and PACKAGE payload custody do not add compiler roles or executable roots |
| Runtime instance and source permission | [BindingTable](../tidepool/codegen/src/binding_table.rs), source/target leases and checked runtime admission | Reuse of another installation's mutable state because immutable code is shared |
| Successful execution versus publication | Checked prefix completion and public manifest claim | Published names after failure/cancellation, or reversal of external effects already executed |

The full runtime-context commitment, narrow compiler-input identity and native
demand are separate facts. `CompilerWorldRestoration` retains runtime blocks as
well as the compiler projection; narrowing Haskell inputs does not remove all
Rust graph work. Observations such as `last_admission_residency` may already be
stale after END. Preserve the issued owners through the next consumer instead
of reconstructing them from module names, generation labels or retained catalogs.

Exact retained graph identity includes explicit custody seeds even when they also
appear among selected roots. Strict restoration preserves both frontiers. Live
compiler merges retain existing custody seeds and only convert displaced roots
to custody; removing overlap changes an otherwise unchanged snapshot. Physical
output `certified_groups` enumerates that output's demand issuer. Inherited source
implementations are inspected through the completed target's
`native_source_products`, including exact binding scope.

## Remaining boundaries and routes

- **Target selection:** `AuthenticatedTargetImports::issue` in
  [certified_products.rs](../tidepool/toolchain/src/certified_products.rs)
  validates ordered observations against the actual shared prepared target.
  `ArtifactInventory::select_native_target` in
  [artifact_inventory.rs](../tidepool/toolchain/src/artifact_inventory.rs)
  selects existing exact occurrences from a completed physical cohort and
  retains each ordered import with its exact link. `with_certified_groups`
  checks those slots against issued rows rather than choosing logical matches.
  Finite targets and `admit_native_target_products` in
  [artifacts.rs](../tidepool/toolchain/src/artifacts.rs) consume that owner;
  typed entries must belong to the actual target. `CheckedTypedEntry` authenticates
  the generated owner, exact Original member and prepared entry. Target admission
  and `PreparedCheckedItemOutput::capture` consume its same-target proof alongside
  the plan, root, item and receipt checks. Native entry capture does not require a
  complete original instance environment; display and source publication retain
  that separate requirement. Target selection cannot issue a new group or replace
  sealed dependency edges. Nominal metadata remains separate from executable
  occurrence selection.
- **Source authority:** `admit_turn_code_with_images_in` in
  [resident.rs](../tidepool/runtime/src/session/resident.rs) refuses Ordinary
  code without its issued original, then checks that the sealed original
  matches the actual prepared bundle. Ordinary, activation-preview and host
  prototype installation restrict the existing native plan and capture the
  installing source transaction's origin; prototypes with request sites refuse.
  Execution instead requires `current_native_sources` plus validated retained
  source custody in
  [persistent.rs](../tidepool/runtime/src/session/persistent.rs).
  `NativeInstallationSources::current` now requires those facts rather than
  filling absent current facts with Unknown. This repairs the former handoff
  gap in canonical source. Scoped Ordinary effect and captured-source cutoff
  passes belong to their recorded predecessor revision in the ledger;
  they do not qualify the finite → public World journey or full launch.
- **Import admission:** generated roots carry immutable captured bytes, path and
  producer-associated import origins; ordinary source derives Authored imports
  from the actual driver, preserving admitted CPP. `ScopedImportAdmission` binds
  the admitted finite scope or World identities to the request, incarnation and
  full root. Its private `MatchedImportDriver` retains syntax correspondence and
  current-source selection DATA before actual owner resolution.
  [GhcPipeline.hs](../bridge/haskell/src/Tidepool/GhcPipeline.hs) keeps the existing
  source selectors, canonical validators and finite/World hydration policies.
  It acquires the actual downsweep root parse once, then reuses that owner for
  quotation planning, current-source qualification and the three frontend paths.
  `parseModuleWithImportRoot` guards the full Module, source kind, canonical path,
  source fingerprint and effective language/extensions/safety/import-path policy;
  an hs-boot summary remains a separate parse. After `cpBeforeModule` installs
  precisely demanded source-less interfaces, `prepareImportAdmission` resolves
  selected Modules and carries the existing `CheckedValueImportAuthority` into
  `PreparedImportAdmission`. A selected checked import must have that full Module
  installed in the HPT and cannot select a boot interface. The closed refiner
  consumes the same owned driver. Narrowed
  and qualified descendants must preserve their parent's selected owner and
  import restriction. Frontend summary rebinding preserves the parsed body and
  occurrence lineage; callers cannot pair a replacement AST with that proof.
  Prepared evidence is recorded only after the actual owned frontend succeeds.
  Checked completion additionally requires its unique successful target and
  candidate revalidation; PreparedStg/PreparedProducts completion follows successful
  executable compilation and the relevant final checks. `ExactCompilation`
  structurally owns finite completion, while World inputs retain their correlated
  World completion. Terminal projections retain compact consumed decisions and
  perform no Finder resolution; the successful parsed owner is released from the
  attempt reference. Completion keeps checked imports outside canonical SOURCE
  roles, refuses any checked/consumed-SOURCE overlap and requires exact equality
  between selected nonchecked HOME imports and the consumed SOURCE census. SOURCE
  wire evidence and `exactImports` are unchanged; checked TYPE custody retains its
  independent issuer. The detached import-intent parser/selection route is removed.
  This boundary is source-reviewed, with checked-value and carried-World TYPE
  controls executed at their recorded revisions. Broader ordinary and runtime
  histories remain execution obligations. Relevant
  controls include `moduleHeaderCompilation`, `generatedScaffoldImports`,
  `checkedCommandValue` and `worldCarriedImportTypes`; migrated callers and linked
  test executables alone do not establish their passing behavior.
- **TYPE and lexical support:** `readWorldImportBasis` in
  [GhcPipeline.hs](../bridge/haskell/src/Tidepool/GhcPipeline.hs) retains exact
  carried TYPE entries separately from lexical roots/edges. In
  [ExactScope.hs](../bridge/haskell/src/Tidepool/ExactScope.hs),
  `readWorldTypeInputs` follows only exact Context-selected requirement edges and
  partitions Original and `CheckedValueEvidence` rows for the existing checked
  interface decoder. Checked values keep their authenticated role and owner;
  hydration adds neither visible bindings, authored source permission nor native
  grants. `readWorldImportBasis` retains its stricter lexical admission checks.
  Prior-stage native products retain their issued source contribution; completing
  a later target preserves the same occurrence instead of reconstructing it from
  an owner name. Original/Canonical custody and Joined/Value pinned external-root
  observations remain distinct. Predecessor TYPE/support passes do not qualify
  this joined closure repair or runtime publication and recovery.
  Haskell's private `WorldCellPrefix` keeps actual HMI objects and the recursive
  home-interface usage closure required by successful Originals, including
  staged value interfaces when genuinely used. `restoreWorldCellPrefixHomes`
  restores those HPT/Finder owners separately from the justified lexical
  `ModuleGraph`; an interface dependency does not become a lexical import.
  `advanceWorldCellPrefix` maps captures to slots by typed `SessionModule`
  (kind plus generation), so `Lib.Gn` and `Val.Gn` cannot collide by generation
  alone. Captured values must be `ValMod` in the current item window. Repeated
  observations preserve the already-held compatible HMI owner before considering
  a fresh finalized observation; this source policy has no independent execution
  claim here.
- **Passive prepared modules:** both optimization selections classify admitted
  candidates and canonical World originals before entering module preparation.
  Observing those retained owners does not reinstall the phase environment.
  Residual memo reuse and actual Make/frontend work keep `cpBeforeModule`,
  SOURCE/boot knots and the existing after-load and completion revalidation.
  `PhasePreparationWork` records passive observations separately from checked
  and Make preparations on the prepared result, independently of logging.
- **Source-scope separation:** [SourceLexicalScope](../tidepool/toolchain/src/declaration_context.rs)
  carries admitted source permission independently of the broader original
  compiler/instance adjacency. Output-issued `OriginalExecutionEvidence` owns
  the exact target, execution context and complete/missing instance census.
  Its borrowed `CompletedOriginalExecution` view admits display and source
  publication; a retained or restored context cannot produce that view.
  Ordinary output obtains source scope through actual completed
  source admission and matching canonical output; exact output consumes its
  checked source admission. Generated import-role receipts preserve authored,
  inherited and protected occurrences separately from exact import authorization.
  TYPE-only support extensions add no source scope. Value and source publication
  project admitted roots through their own source closure; retained unrelated
  compiler facts do not become public roots. Both World and finite publication
  retain a checked value's nominal dependencies as TYPE artifact edges without
  adding that value to the accumulated lexical graph. Original-output admission
  issues an instance-empty leaf only for this preparation's actual checked-value
  authority and matching selected thin interface. SOURCE receipt membership is
  neither required nor sufficient for that authority; missing or mismatched
  selected interfaces refuse. Thin interfaces contain no instances, while real
  canonical source adjacency and missing-owner refusals remain unchanged.
  Same-cell prior-stage values have a separate issuer:
  `ProducedValueTypeInterfaces` and exact prior-produced TYPE anchoring. They are
  not rows in `CheckedValueImportAuthority`, which covers admitted base-World
  values and the operation operand. Observe their selected compiler roles, not
  a presumed checked-value instance leaf or mere artifact custody. The
  [SourceScope/Context9 contract](../plans/shared-warm-compiler/completion/linked-code-ownership/source-scope.md)
  is implemented in the joined source, including separate snapshot facts and
  restore validation against actual selected support. The selected facade import
  route requires its actual selected interface plus immutable adjacency; it does
  not grant fresh SOURCE authority. Recovery restores native offers and acquired
  closures against the held exact selection and attaches the authenticated owners
  without repeating live custody-growth composition. Baseline rebinding follows
  the same rule: exact seeds and proof scopes must remain equal. The full staged
  history at `5e5a37fff8` passes cold attachment, subsequent World bootstrap and
  cold consumer execution without replaying effects. Later output-owner changes
  require their own joined execution evidence.
- **Native candidates versus selection:** `NativeInputSelection` retains closed
  permission rows and all eligible exact candidates. Receiving two historical
  bodies with one canonical interface leaves the native body choice open. Nominal
  native demand and finite native compilation require a unique implementation.
  Finite type inspection transports the selected compiler roles, including
  checked value interfaces. A pure activation renderer decides independently
  for each owner. A unique complete implementation can answer fresh demand.
  A partial or competing offer keeps its historical edges. Fresh demand can
  use the original execution's sealed defining Core only when the selected
  canonical interface permits preparation and no Original role fixes the
  implementation. Otherwise the owner still requires a unique candidate. Exact native demand carries resolved
  Original bindings and its actual inventory operation through group certification.
  Membership, namespace and issued group permission remain independent checks.
  TYPE additions may expose an already-held candidate without granting new native
  permission. Candidate refresh depends on both retained rows and exact offers;
  unchanged row storage alone is not proof of an unchanged candidate set.
- **Acquired-prefix work:** `AcquiredNativeClosures::append` in
  [compiler_projection.rs](../tidepool/toolchain/src/artifact_inventory/compiler_projection.rs)
  retains actual immutable owners, shared component/closure records and a
  payload-only PACKAGE custody index. Repeated actual owners are idempotent;
  equal scalar records do not substitute live grants. `group_owner` lends one
  intact held witness for a new exact HOME demand only when product issuance
  and closed code agree; an already owned witness is not reselected. The old
  global completion-row conflict index is removed. A separate smaller-target
  custody follow-up remains unqualified; selected code does not prove minimal
  physical retention. No end-to-end timing saving is established.
- **Ordinary bootstrap versus World notebook compilation:**
  `agent_spec/preparation.rs::compile_installer` uses a retained prepared entry
  when available, otherwise the explicit developer/fixture
  `compile_unprepared_installer` → `run_turn` path. The ordinary actor
  `prepare_checked_host_cell` requires an actual World-owned `CellProgram`;
  the old basis enum, finite checked-cell constructor and runtime `check_cell`
  route are deleted. Checked executable items carry a mandatory sealed typed
  entry. Ordinary native products retain their separate receipt/source witness
  and may legitimately lack a notebook entry. Tests cannot manufacture checked
  authority by calling the deleted finite issuer.
- **Remaining production binding/retraction route:**
  `resident.rs::bind_prepared`, reached by nonchecked completion and
  `mount_host_handle_prepared`, can call
  `persistent.rs::bind_replacing_decls_in` → `retract_value_heads_in` →
  `SessionLib::prepare_retraction_in`. An attached generation candidate then
  reaches declaration validation and `run_inspections_strict` in
  [session/mod.rs](../tidepool/runtime/src/session/mod.rs). This is a concrete
  remaining finite mechanism. Direct `run_admitted_inspections` callers are
  tests; their presence does not establish a second ordinary query route.

## Receiving G2 work

The [G2 contract](../plans/shared-warm-compiler/completion/g2-completion.md)
owns acceptance; [linked-code ownership](../plans/shared-warm-compiler/completion/linked-code-ownership/README.md)
owns the current implementation tranche. One physical issuer, an advancing
compiler prefix, one immutable code graph and actual acquired/source owners feed
the existing installer. This supersedes the old completion-scope repair plan.
Implementation and focused predecessor results do not qualify the current
ordinary journey, snapshot recovery or frozen bundle.
The [consolidated review checkpoint](../plans/shared-warm-compiler/completion/linked-code-ownership/review-checkpoint.md)
records the current `c92fb6217b` run: preparation and callback assertions clear,
but the initial runtime history refuses duplicate lexical owner Lib.G1. The
component fixture and compiler-test setup failures are recorded separately.

| Boundary | Remaining acceptance |
|---|---|
| Compiler boundary qualification | At `0197741519`, affected production/cfg compilation passes. The [checked-value type-closure leaf](/srv/swarm/evidence/inanna/g2-sol-tranche-20261022/validation/linked-0197-checked-value-one.log) executes 1/1 and reaches all four explicit/inferred and normal/delayed branches, complete TYPE closure, owner refusals and the SOURCE/TYPE distinction. Nested actual-candidate 1/1 and codec 4/4 passes retain their separate scope. The [Context9 control](/srv/swarm/evidence/inanna/g2-sol-tranche-20261022/validation/linked-1d5c-context-nine-one.log) passes 1/1 at `1d5c7d86f8`, covering omitted fields, missing roots, restore and unchanged reuse. Broader snapshot histories remain unqualified; earlier target/TYPE/prefix/package/support results belong to their recorded predecessor sources. |
| Runtime selection/publication | Current runtime production compilation is not an executed runtime history. Staged World, runtime recovery from acquired-owner/Context9 snapshots, Text/Display, acknowledgement and ordinary publication remain unqualified. The native target-proof and checked-import completion boundaries are source-reviewed; their component results do not qualify the ordinary journey. V's warm lane owns exact source pins and terminal reports. |
| World expression reservation | Expressions have generation-free placement and zero capture binders or Val interfaces. Admission digests bind each fresh parser allocation, while clones retain the same identity. All items require typechecking and authenticated source and prefix. Executable items also require a native entry and site checks. Pure discards require their checked-only proof. Focused semantic histories cover bare/effectful execution, callback lifetime and cleanup. |
| Native build and custody qualification | Native actions require `bind_owned` and declared compiler-service resources; portable actions remain direct. Qualify actual catalog production and the exact frozen bundle through [package qualification](../build/package/qualification.py). Retain exact-source limits on custody/recovery passes. |
| Joined ordinary workflow | Execute finite source → installer → public World → repeated package-using cells, A retirement and new B execution with genuine captured-A refusal. Qualify discovery, private inputs, reload and caller loss before selected Persona startup and real DeepSeek smoke on one bundle. |

The [linked-code verification plan](../plans/shared-warm-compiler/completion/linked-code-ownership/verification.md)
names the early staged World controls: toolchain preparation first, then the
small runtime history through declaration prefixes, first package-free and
package-bearing demand, forced Display, real effects and a fresh public consumer.
Their selected-demand observations are separate from immutable carrier availability;
they do not infer graph identity from scoped acquisition IDs. These are acceptance
contracts, not passing evidence for the ownership migration.

G2 includes ordinary-workflow correctness. The G2 contract assigns the full
force/fork/callback/process-recovery matrices and full campaign M1–M3 to G3;
unsupported operations must refuse explicitly.

## Evidence and measurement

The [verification ledger](../plans/shared-warm-compiler/completion/tests/verification-ledger.md)
owns commands and result dispositions at their recorded revisions. The
[campaign acceptance matrix](../plans/shared-warm-compiler/qualification/ACCEPTANCE.md)
separates semantic, work-counter, performance, frozen-release and deployment
claims. Use [package qualification](../build/package/README.md) for exact bundle
acceptance. Earlier finite-path inventories and checkpoint prose remain in Git;
they do not describe current pending work.
Cold reacquisition and producer removal are separate observations. A removal
control must observe the actual scoped producer root; a synthetic source token's
parent directory cannot establish that the producer's artifacts were removed.
Earlier canonical cold-check results do not qualify that removal boundary.

Historical measurements remain available in the private
[b108 stage table](/srv/swarm/evidence/inanna/overnight-release-20261018/compiler-work-invariant-atlas-joined-v2-b108-actual/STAGE-TABLE.md),
[admission-tail timer review](/srv/swarm/evidence/inanna/overnight-release-20261018/admission-tail-instrumentation-review.md)
and [baseline terminal receipt](/srv/swarm/evidence/inanna/admission-analysis-review-20261018/overnight-20d7-baseline/BASELINE13-TERMINAL.json).
Their figures belong to their original source/workload, not this map's revision.

Follow [compiler profiling](compiler-profiling.md) for matched producers,
workload history, interval attribution and retained evidence. Nested host spans,
worker stages and outer service times overlap; do not add inclusive timings.
Structural deletion, fewer observed operations and measured latency improvement
are separate conclusions. Use [property testing](property-testing.md) for
independent ownership, reuse and recovery histories.
