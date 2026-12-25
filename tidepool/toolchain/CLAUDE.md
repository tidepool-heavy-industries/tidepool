# tidepool-toolchain — locate, validate, fingerprint, and cache the toolchain

**Charter.** Belongs: locating the `tidepool-extract` binary and the Haskell
stdlib it pairs with (`toolchain.rs`), the extract/stdlib deploy handshake
(also `toolchain.rs`), on-disk path resolution (`paths.rs`), the
source and dependency evidence (`cache.rs`), the ONE policy-bearing compile front
door (`artifacts.rs`), and the structured extract-diagnostics contract
(`diag.rs`, `timing.rs`). Sits between `tidepool-extract-cmd` (the endpoint
and invocation boundary this crate executes through) and `tidepool-runtime` (the
high-level compile/run API and session substrate). Consumers of path,
toolchain, cache and diagnostic modules import `tidepool_toolchain` directly.
The runtime keeps those module imports crate-private and exposes selected
compile APIs, `CompileError` and `PreparedArtifact` at its root. Does NOT belong:
the session substrate, turn supervision, or anything that dispatches over
`RuntimeError`/`SessionError` — those types live in `tidepool-runtime` and
must not be visible here (this crate sits below it). `failclass.rs`'s
`classify_compile` (a pure `CompileError` decision tree) lives here for that
reason; `classify`/`classify_session` stay in `tidepool-runtime`, calling
back into `classify_compile`.

## Compilation and reuse

`artifacts::compile_invocation` is the single policy-bearing compile front door.
It submits each request to the configured compiler and acquires its complete named
physical output through `InvocationOutputLayout`. Single-target and multi-target
layouts derive required metadata, prepared programs, typed-site sidecars, native
module products and paired package provenance from the ordered request targets.
Duplicate targets or unsafe generated names refuse before worker submission.
The existing inventory operation bounds physical reads and downstream decoding;
missing members and inaccessible members retain distinct failures. Cancellation
is a refusal and does not authorize worker submission.

The resident compiler owns dependency-validated module reuse. Native module
candidates and retained entries keep their own certified
reuse boundaries. There is no separate Rust invocation-output memo: a repeated
request enters the compiler even when an unusual zero-product result could have
been reused without it. Matched measurements own any performance claim.

Runtime, exact, authored and retained-entry policies carry a borrowed caller-owned
compiler settlement recipient. It retains independent close evidence through
operation unwind; each known-unsubmitted retry forwards another affine observation
to the same recipient. Actual execution transfers selected sealed input files or owned lookup directories to
the endpoint transaction owner. Cell parsing, declaration joins and original interface
inventory require the same settlement recipient. Protected declaration joins consume
one context-issued interface observation, with its private directory and package
evidence. Strict join protocol 4 attests those interfaces; the retained Rust context
owns native implementations and exact bindings independently. A raw advisory
observation cannot issue an accepted join. Input directory custody follows uncertain
close evidence. Keep `CompilerCloseUnconfirmed` and its completed
action typed, and never replay it. Declared portable fixture actions use their
isolated direct invocation. Native
build actions require the declared action-owned compiler service and its actual
package-source association; endpoint binding must refuse an absent or different
service instead of falling back to direct compilation. The action owner retains
producer outcome and independent compiler-settlement evidence.

Native build actions bind only to the authenticated compiler service owned by
their action; portable prepared fixtures keep their direct worker. The native
module-package CLI preserves that service's endpoint coordinates while clearing
ambient cache selections. Build failures retain disposable-output
diagnostics in private producer scratch. EntryPreparation preserves original
entry output in its reserved stage, and inspection keeps its own raw output;
those owners report their existing paths without diagnostic copies.

Ordinary and exact compilation emit versioned `dependencies.json` with
consumed SHA-256 source evidence, selected home modules and absent
higher-priority import candidates. Cache safety and test-selection completeness
are separate fields. Validate source and negative resolution witnesses before
reuse or publication. Package selection requires its owning compiler proof.

World preparation binds fresh and selected evidence to the ordered capture's
seal. Each home coordinate is a root ordinal and a canonical relative name.
Keep those coordinates out of filesystem calls and interface search paths.
`CapturedCompilerSources::lookup_module` owns the ordered search for both
receipts and inspection. A boot lookup uses the ordinary winner's companion.
A directory at a candidate or a file above it prevents a closed-domain miss.
The wire carries an empty candidate array. Validate the complete search against
the capture once per immutable proof and check each receiving stage's claims.
Each stage owns a sealed range of the checked cell's UTF-8 source.
For resident expressions the generated path is a logical manifest key.
Verify the range against the receipt and use those bytes even if a file
exists at that path. Declarations and custom templates also require the
physical source to match. Only the resident recipe can issue a private
entry, whose turn borrows its source from this stage.

Completed compiler output uses `CompletedSourceEvidence` to retain validated
consumed bytes, import owners and negative resolution witnesses even when
compile-time execution makes replay ineligible. Exact receipts, checked cells
and canonical/native product certification carry that proof without changing
its eligibility flags. Cache publication, source replay recipes and sealed
compile-input reuse keep their stricter eligibility gates. Build actions also
require the declared input closure; completed runtime output does not establish
a hermetic build input proof.
Prepared-fixture and completed-corpus source admission share the caller's
`InventoryOperation`. The private parsed observation owner charges the existing
length-times-64 decode allowance before serde, then lends structural facts to
source-closure checks and consumes them through `CompletedSourceEvidence`.
Parsed facts alone do not authenticate consumed bytes or negative witnesses.
Build-action admission authenticates one completed physical-input/dependency
observation, then checks captured invocation text against its generated-source
witness. These adjacent checks do not issue a later filesystem observation;
exact receipts, later certification and standalone corpus validation retain
their independent authentication boundaries.
Standalone corpus validation creates one operation at its action boundary rather
than resetting a budget for each validation.

The native Suite corpus integration test uses completed source observations
and the same declared-source-tree guard for its run-owned output. This checks
observed Haskell bytes and import choices without converting compile-time
execution into a replay recipe or a hermetic Buck fixture.

`source_root_manifest` and `source_roots_identity` still own whole-source-revision
identities for workspace capture and reload. Those identities describe a source
snapshot; they do not determine which files a compiled program consumed.
Build-action and corpus declaration membership instead walks the complete selected
namespace without reading unused source contents. Keep alias, cycle and metadata
failures strict; consumed bytes and negative imports still require their existing
evidence authentication. Whole-source identity callers continue hashing contents.

Host authentication and private materialization use `host_work` checkpoints in
the owning compiler scope, including between bounded reads and owner-lock polls.
Interruption remains a refusal through optional reuse lookups; it cannot admit
physical work as a miss. A partial validation stage stays operation-local and
is discarded on refusal. Once an immutable result is fully validated, a late
stop cannot revoke its retained owner; cancelled consumers still lack publication
permission. Checkpoints are cooperative and do not preempt a syscall or decode.

## Physical source admission

An ordinary product and an activation preview use the physical
`ExactCompilationRequest` that issued their inputs and native selection.
Check every `TPEXACTCOMPILE` v4 witness. Inspection may observe separate
projections of one source. When a product consumes that source, all matching
witnesses must agree on its dependencies, selected owners and import roles.
A snapshot's location and the order of receipts carry no selection authority.

Only `WorldProgramContinuation` advances the checked prefix across items.
Its `TPCWSOURCE8` witnesses bind the actual World reservation and stage.
Each item admits its own checked entry, selected types, package demand and
executable closure using that prefix and the original request. Available
module and site censuses cannot select an item's execution context.

Offer application consumes the prepared offer and final placed request, capturing
its complete distinct nonzero Val-owner selection before execution. The applied
owner keeps that immutable request and required selection through certification;
program item derivatives retain the same original selection. Optional candidate
search limits cannot truncate a complete selection. Retained original-entry
certification obtains an explicit empty selection only from its validated format,
which excludes resident injection. Preparation refusals retain request evidence
without claiming compiler submission, stderr or a worker outcome.

The physical cell request captures produced value interfaces once. Its private
inventory may contain later outputs; item views select current and preceding type
outputs by ordinal, while runtime value authority comes only from completed prior
items. Complete new-product native offers are issued from that physical custody
before item type filtering, then carried unchanged into the item selections.
Final value capture adds source/template authority to the same owned bytes
and interface certificate. Sparse generation numbers do not determine visibility.

A bound segment retains its physical compiler selection. Its cursor owns the
admitted prefix and executable demand; item admission stages support and value
results before advancing both. Compiler receipt, binder, table and target checks
belong to `PreparedCellProgram`. Contextual sealing consumes those observations
after physical compiler close and preserves independent host cancellation.
`IssuedOriginalOutput` owns completed-output closure construction from its sealed
selection and inputs. Publication preserves the producer's offered subset;
authored certification demands its complete original. Neither operation accepts
an independently supplied artifact view. Retained graph admission and context
recovery keep their own authenticated owners; they do not manufacture a physical
output. `AuthoredCompilation` carries its required output, producer and completed
source evidence directly from successful assembly, with typed revalidation
failures retained by the compiler transaction.
World certificate selection comes from the stage's checked import authority,
which includes the operation's actual input even when unused. Item projection
preserves those certified input interfaces; only same-request produced interfaces
are narrowed to the item's ordinal prefix. Runtime demand comes from the actual
target imports and stage witnesses. Do not pass it as another compiler-interface
selector: importing a value interface does not select its executable value.

Use the requested World environment to check every item in an executable
stage. Resident execution requires `TPCWPRIVATE2`. The checked entry belongs
to the actual prepared target. The stage certifies its support modules and
keeps the generated driver out of HOME custody. Check private retained slots
against the target's exact global index and selected interface, then require
the live checked row before execution. Preview borrows the same execution's
source seal, direct imports and instance witnesses. Its `TPCWPRIVATE1` target
recipe is independent of the executable receipt version. Carry the checked
interface graph from display issuance through authorization and linking.
Require the physical preview seal before decoding a mixed `TPFRAGARCH`
archive, then match the generated driver and retained support to the exact
source admission. A fragment offer only saves a transfer. Each manifest
issues coverage for its exact ordered group references. Preserve the
separate complete singleton requirement for module candidates.
Custom templates keep the `TPCWITEM3` Original group contract. Reject mixed or substituted receipts.

A pure observation can advance the ordered prefix without a native entry
only when its receipt (`TPCWDISCARD2` for resident, `TPCWDISCARD1` for
custom) agrees with the checked expression lift and normalized segment.
Its stage still admits the captured compiler inputs. An empty binding list
alone carries no such proof.

Candidate publication starts once after every item of the segment seals and
rechecks mutable source observations. Cancellation refuses program handoff and
stops remaining writes; completed atomic candidate records remain suggestions.
Whole-program and value publication keep their existing atomic owners. A fresh admission operation authenticates
physical artifacts afresh; an existing shared owner needs no repeated immutable
byte observation or proof memo.

Fresh checked TYPE rows carry immutable payloads and use paths as aliases.
Keep each value leaf private to its issuer. Within a cell, share dependencies
only for the same qualified binding and issued facts. Preserve existing
materialized rows when borrowed. Declaration joins, durable packets, graphs
and recovery still require actual files. Detached custody retains selected rows,
directories and payloads without retaining a compilation, file descriptor,
or sibling metadata. Physical compiler requests pack those
payloads into request-owned arenas and move the arenas and descriptor directories
into the existing transaction before submission. Confirmed END releases transport;
uncertain settlement retains it. Cold rematerialization changes physical descriptor
identity, never logical World, row, or operand identity. Complete compilation inputs
preserve their exact owner frontier;
only subsets of the same issued fact handles may be removed. Selection keeps
source precedence, and a whole owner containing any excluded or shadowed fact
must yield only its selected facts. Equal paths, hashes or artifact IDs cannot
equate independently issued physical facts.

## Immutable build fixtures

`tidepool_prepared_fixture` in `build/haskell/prepared_fixture.bzl` invokes
`tidepool-toolchain`'s `prepared-fixture` binary through `build_prepared_fixture`.
One action compiles one module and its complete ordered target set against a
pinned compiler deployment/package closure and explicit source directory trees.
The CLI binds the configured frontend directly, clears inherited compiler and
package selection, and uses private scratch as its current directory. Admission
checks complete source evidence against the declared trees before export.
Fixture requests select typed portable output before native original projection.
The worker closes reachable home and package bindings through its existing
prepared recovery. The portable export owner refuses every remaining executable
import before exporting programs. Ordinary extraction retains native-original
boundaries; portable output cannot carry resident, candidate or exact inputs.
The GHC compilation owner replaces package-database flags with the libdir's
pinned global database before loading packages. User databases and ambient
`GHC_PACKAGE_PATH` entries cannot add packages to direct, resident or corpus
compilation. Native oracle actions select that same global database explicitly.

Build actions never read or publish the runtime module-candidate store,
runtime build-products directory. Production readers
validate every requested prepared program, typed-site sidecar, metadata and
self-contained portable result before export. Native product certification stays
on the native output path. The directory
contains `meta.cbor`, `<target>.prepared.cbor` and `<target>.asks.json` for every
target. `PreparedFixtureInfo` exposes that directory and the target artifacts.
Test runners supply it as a runtime resource. Source-bound certificates remain
at the original compilation paths and are discarded with action scratch.
The fixture CLI uses `BUCK_SCRATCH_PATH` for action scratch when supplied,
resolving relative paths from the launch directory before changing directories.
Standalone invocation defaults to that launch directory.
Failed fixture CLI actions retain their scratch and name it in stderr. The
existing failure-artifact owner preserves the raw compiler report, stderr,
status and request; the CLI prints every typed diagnostic and source span.
These files are diagnostic observations and cannot hydrate fixture authority.

## Retained runtime originals

Production entries reserve an exclusive `<entry>.preparing` container beneath
its caller-owned durable output parent before compiler execution. Raw outputs,
stdout, stderr and status remain there after uncertain submission or sealing
failure. Sealing authenticates and syncs that complete original before renaming
the same container to its final path. An unfinished identity with uncertain or
completed submission refuses recompilation. A proven zero-submission refusal
may release only its own unused reservation.

Entry schema 6 carries only a frozen ordered source selection and self-contained
original output. Native catalogs, packaged builtin entries and linked catalog
dependencies are unsupported. Earlier entry schemas require regeneration with
the matching reader. Completed-original reopening validates the exact source,
compiler package profile and physical output without executing source.

## Native handoff acceptance

Native availability, executable demand and retained graph custody are distinct.
A new complete product receives its dependency closure from the inventory owner
using the compiler request's exact issued availability. Carry that evidence into
issuance before validation; do not attach it afterward or reconstruct it from
all retained artifacts. Temporary private issuance must restore the caller's
namespace and executable roots while retaining the exact dependency bindings.
Certified admission keeps issued availability attached to its opaque owner;
only a demanded key may consume its checked exact closure. A carrier-only view
cannot authenticate that offer's Group proof. Raw inherited constraints of a new
product still require their original receiving-view validation; an issued input
miss cannot enter fresh graph issuance. Regressions cross `bind_segment` and
actual target admission, rather than querying a carrier view as an offer owner.
Adding issued offer custody preserves the receiving namespace exactly. Historical
canonical interfaces may coexist in separate authenticated scopes; uniqueness
applies to selected compiler roles, not every retained payload. Compiler input
joins carry each surviving role's issuer binding rather than resolving equal
payload IDs against the receiving inventory.
Recorded native choices follow that selected original and canonical binding
pair. Another issuer's equal payload role retains its immutable dependencies as
custody; it does not contribute a competing current input choice.

Resolve carried selections through the owner's preferred-input path before
deriving fallbacks from current executable roots. Classify a supplied proof using
its own carrier and group graph against the selected canonical binding for that
request. Broader
custody cannot supply missing groups or veto an exact proof. Ambient discovery
belongs only to the absence of a supplied or selected proof.

`CompilerSourceSupport` carries issued roles, graph custody and immutable native
offers together through context publication and retained values. Its fields and
constructor are private; domain operations carry selected issuer bindings rather
than accepting independently reconstructed projections and views. Selected
interface queries borrow admitted canonical rows and their derived home-unit
classification. A restricted support derives classification from its own rows;
changing only original reuse policy preserves the same canonical facts.
`OriginalCompilerInputs` is a separate baseline-dependent private contribution:
authenticate its own scoped role associations at issuance, then close its type
dependencies against the receiving context and protected requirements at request
construction. A missing baseline role cannot be supplied by private custody.
Activation reuses carried offers unchanged; fresh complete issuance belongs to
certified physical outputs and their exact request-owned dependency choices. Narrowing type
or execution selection does not reissue body availability. Requests consume
carried offers; they do not census broader context custody. Context snapshots
record exact offer selections and Empty/Partial/Full mode. Reopening authenticates
those references and preserves the recorded mode, even when a partial graph can
now qualify as complete. Recorded Full validates its complete exact carrier and
canonical edge in its issuing graph, including proofs with no compiler namespace.
Current request compatibility remains a separate check after restoration.
Narrowing retains each offer referenced by an availability contribution or
an acquired group choice. Each supported choice records its exact offer ID.
Recovery checks the group against that reacquired offer and its carrier.
A selected binding without an offer remains unsupported after recovery. Intersect permissions
with prior same-issuance contributions instead of recreating them from broader
custody. Source-root relevance pruning belongs to explicit narrowing, not support
accumulation. Cold keyed projection may reuse only unchanged fact leaves; changed
permission rows enter the closing fact owner through their issued delta.
Context snapshots use version 12 and publication native facts use version 4.
They retain selected source scope, native
availability and references to the linked components and acquired occurrence
records held by compiler prefixes. Restore authenticates exact product and source
custody and ordered occurrence choices through the linked owner. Decoded records
grant no source claim, runtime instance or execution progress. Regenerate older
contexts and runtime domain snapshots. Readers refuse them before child hydration.

A HOME recovery receipt names one canonical interface, one ordered edge header
and the exact sequence of TPGRP body and witness digests. Publish the immutable
rows in the root's fragment store before recording the manifest. Verify existing
rows against the issued bytes and confirm durability even when every row
is already present. Extending a selection issues a new receipt while unchanged
rows keep their keys. Cold transport reassembles only those rows and checks
both product and certificate commitments. Candidate-cache publication and
acquisition use their own unsynced store. Never open a durable database in
scratch mode or satisfy a missing row from another store.
Key the interface and package witness separately in recovery. A compiler file
pair uses the witness digest because the checked witness also seals the interface.

A snapshot's one native-fact owner supplies its roles, offers, availability and
encoded map receipts. Context materialization transfers their verified map-root
frontier instead of encoding those maps again. Destination presence comes only
from the actual previous context receipt; the owner's top descriptor is not
stored by a context unless reachable as nested provenance. Cold reconstruction
must reproduce the recorded native map roots before supplying a later baseline.

Compiler transport combines authenticated body availability while retaining each
offer's exact issued graph. Equal payload IDs and ordinals can belong to distinct
issuance scopes; transport neither selects nor collapses those bindings. Full
availability requires an individual offer's complete proof. Combining issued
subsets cannot create Full. The inventory owns execution selection through exact
root and carrier choices, and refuses any remaining demand ambiguity.
An interface-only role may consume an existing Full body's exact canonical and
carrier qualification without selecting an Original role or executable roots.
Transport retains dependency rows by exact certified artifact identity. Its
direct compiler advertisement selects only rows matching the current original
or canonical binding, and refuses distinct qualifying payloads for that one
compiler owner. Historical dependency custody does not compete merely because
the module or cached native owner is equal.
Multiple qualified histories for the same payload remain available; a demanded
execution binding requires an exact choice among their carrier and group issuers.
Target admission uses exact offered graph candidates before explicit execution
root qualification. Retained custody cannot fill an empty or partial request
offer, including dependency-only originals absent from its compiler namespace.
Fresh product bodies and explicit issued Group roots retain their own authority;
absence of a request offer is not permission to recover one from custody.

Changes here need a history crossing offer, dependent-product admission, private
handoff and subsequent compilation. Carry independently issued overlapping
closures through transport, source selection and target admission. Cover equal
payloads with distinct carrier or group scopes, repeated proofs, reversed joins,
Full with no demand, and divergent carried availability and selected demand.
Check exact scoped execution and refusal of unqualified ambiguous demand,
unavailable dependencies and conflicting selected products or interfaces. Run
the owning toolchain target and a real actor/compiler consumer on the join.
Histories assert demanded identities and edges, physical work, and lifetime
through the real owner operation; internal parent counts or diagnostic rendering
are observations, not the behavioral contract. Investigate a failing oracle
against that producer-to-consumer contract before changing its expectation.
When mutating serialized production evidence for refusal tests, first establish
that an unchanged decode/re-encode preserves the original bytes. Generic Serde
value types may use codec-specific protocols for tags and links; a mutation must
not corrupt unrelated fields and mask the intended refusal.

Fixture imports read exact binder identities from authenticated original-group
definitions. Ordinals and naming patterns do not issue binder identity.

## Execution failure diagnostics

Missing selected-original custody retains its exact `ArtifactId` through
certification, recovery and `CompilerEvidenceFailure::MissingRetainedCustody`.
It remains `VersionSkew`, distinct from missing canonical custody, wrong-owner
evidence or unavailable filesystem observation. The alpha diagnostic format
adds the closed `missing_retained_custody` variant; older readers refuse unknown
variants and require the matching binary. No fallback reconstructs custody.

The isolated libtest runner's `--output-dir` owns one fresh diagnostic root per
case and explicitly sets `TIDEPOOL_TEST_DIAGNOSTIC_SCOPE=1`. Only that mode keeps
original compiler scratch under the case root after successful compilation,
through later native execution and case settlement. Requests are recorded before
compiler execution, so timeout or hard termination preserves pending inputs.
Ordinary production and build-action scratch retain their normal cleanup.

The runner's `--compiler-diagnostics off` independently sets
`TIDEPOOL_TEST_COMPILER_DIAGNOSTICS=off`: automatic compiler transaction capture
is disabled and scratch uses its ordinary lifetime, while hosted lifecycle
evidence and the selected trace/timing profile remain enabled. The default
`capture` preserves transaction diagnostics. Failure-path evidence retention
remains independent of this automatic-capture choice.

`CompilerDiagnosticCapture` records bounded hashes and consumed-source copies
before consumers execute; raw compiler products stay at their original paths.
The hash walk covers at most 128 MiB, 4096 entries and depth 16; the existing
source diagnostic owner separately bounds copied sources to 128 MiB. For
World transactions, preserve the captured source owner and the transaction's
file offer through diagnostic completion. Include both fresh and selected
inputs. Only an absent proof file can be satisfied from the offer. Reports
mark omissions. Original outputs are the workload's compiler outputs rather
than duplicate success copies, and are retained intact until the consuming case
settles. Diagnostics neither authorize imports nor relocate certificates.

Only the runner removes successful case evidence, after process/service cleanup
and any hosted/owned-compiler cleanup reports are confirmed. Failure, timeout,
interruption and unknown cleanup retain the case directory and its report.
Owned-resident tests that create compiler input trees use
`artifacts::test_support::compiler_input_directory`: the runner owns those source
and entry parents from construction, including when automatic transaction
capture is disabled. A local temporary ancestor must not erase retained entries.
