# tidepool-runtime — compile/run API and resident sessions

This crate owns the high-level Haskell compile/run facade, resident sessions,
session checkout, turn supervision, and classification of runtime/session
failures.

Native diagnostics separate image preparation, resolution, provenance,
installation, execution, capture and collection under the existing invocation timing owner. Nested
sequences are inclusive, not additive. Current old-space allocation includes
uncollected objects; last-major live bytes establish reachability only at that
collection and are unavailable before the first collection. `NotDue` and
`NotQuiescent` preserve collection policy state and are not successful collections.
The eight-actor measurement format uses schema 2 for these distinct heap gauges;
historical schema 1 reports require their original producer/parser revision.

Toolchain discovery, validation, fingerprinting, diagnostics, timing, and the
native module-candidate reuse belong to `tidepool-toolchain`. The corresponding
modules re-exported here are compatibility surfaces, not policy boundaries.

Compiled targets, their certified native closure and constructor metadata form one
installation input; compiler integration tests install that complete result through
the production installer. Engine fixtures may bootstrap a self-contained
`PreparedProgram`, but extracted targets from multi-module output require their
issued closure. Site evidence belongs to the defining group or installed engine,
not necessarily the entry program.

For resident actor cells, capture the sealed linked target, shared image
registry and current apply pin with prefix admission. Run Cranelift outside
checkout only as each executable item is reached. Prepared images carry no
live installation authority. Reacquire the machine to check the exact item,
linked target, predecessor, live slots and helper pin, then install and run.
Host payloads use the same preparation path. The original checked carrier
requires its executable step. Reused interfaces and activation previews
require an already validated pure, closed plan. Each source admission
reuses that exact plan and checks its own live source. Capturing TYPE
evidence alone needs no images.
The actor's `native_images_ms` measures the wait for preparation independently
of GHC requests and checkout time.

Generic apply support has an engine-owned pin and is projected from issued
compiler helpers. Validate every acquired dependency's PACKAGE grant and selected
children; equal code identities do not equate acquisitions. Intrinsic `Static`
constructor reply rows carry type facts, while site-dependent replies carry a
separate authority obligation. The support must retain no user turn or source
custody. Heap constructors can be ownerless even when their fields retain native
closures. Binding identity comes from the ordinary installing program or the
issued checked/host interface, independently of descriptor ownership. Handle
adoption checks liveness, and heap reachability retains nested native code.
Host-built values keep their installation carrier pinned through binding.

Session state has one mutable owner at a time. `SessionRegistry` controls
checkout admission; `PersistentSession` owns the resident execution contract;
frontends choose whether admission waits or fails immediately. JIT resource
ownership remains below this layer in `tidepool-codegen`.

Checkout epochs fence stale timeout, panic, or cancellation settlement; every
path settles exactly once. Temporary root chunks keep stable addresses;
reusable DAG handles remain rooted until parent publication, and no borrowed
heap view may survive collection or forcing. Static-region indices select
candidates only; exact object/tag validation and transactional installation
and retirement are authoritative.

`session::workbench` owns frontend-neutral source classification,
meta-command tokenization, canonical resident turn templates, and
ordered cursors that retain completed execution evidence. Actor request envelopes,
authenticated tool calls and checkpoint coordinates belong to `exomonad-actor`.
Frontends own command meaning, execution
settlement, presentation, provider loops, and lifecycle policy.

See [Following a notebook cell](../../docs/notebook-execution.md) for the
handoffs between the actor, compiler, machine and publication. Keep a
single-use receipt together with the resource it settles. Move the pair
on handoff or abandonment. Use explicit projections when a cloneable view
would lose obligations, since Rust method lookup through `Deref` can silently
select the view's `clone()` on a non-cloneable receipt.

An admitted cell publishes its declarations and authored bindings together on
successful completion. Authenticated Expression items issue no capture bindings,
value interfaces or retained result roots. Only an effectful expression needs a native entry. Source custody and
ordered World completion still require the ordinary runtime checks. Neither
binding names nor a frontend flag determine publication. Failure or cancellation
before publication publishes no cell names. An accepted terminal reply may
publish the authenticated completed prefix only after its actual checked root
frame retires. It does not complete the interrupted item's captures or its unrun
suffix; reply acceptance alone does not certify publication.
Neither failure nor rejection rolls back earlier external effects; preserve effect receipts rather than
inferring that a missing binding means nothing happened. Exact transport
retries return retained receipts, while newly submitted source is new intent.
Keep workbench observation formatting separate from execution and authority;
retain full results and expose expansion without rerunning effects.

Original program provenance owns lazy activation renderer specialization. Its
slots key issued canonical witness and protected recipe/budget; original context
facts stay with one retained owner. Renderer compilation and asynchronous waiting
hold no machine checkout. Reacquisition validates the mounted input and fresh
affine admission before invocation. Only `Clean` or `NotStarted` compiler
settlement permits publication or retry; successful code survives its first
consumer's exit. Unconfirmed closure and producer panic wake waiters with terminal
refusal without admitting another producer. Runtime compilation stamps the complete
renderer action, including errors, before returning; only a matching issued clean
failure may retry. An unissued error cannot authorize retry, and terminal refusals
retain the primary action error alongside their close observation. Renderable slots publish only after
native target, reachable original-group images and literal storage are prepared.
They retain immutable native custody, never rendered values or scoped installation
plans. Each consumer resolves imports and source domains against its fresh scope
before installation. Ready installation retains the same immutable plan and its
images. It refuses a different code/selection owner before installation, without
compiling or reconstructing the plan from registry presence. Opaque and unavailable
outcomes retain no native image bundle.

Closed ordinary native code pairs a checked restriction of that same plan with
its actual installing source transaction and existing lexical scope. An open or
unsealed ordinary output cannot borrow checked source authority. Checked execution
requires its actual runtime prefix and selected physical source membership;
historical HOME rows keep their recorded provenance. Checked targets prepare
their executable closure, including byte producers. Complete immutable
subtrees can be reused. The scope's native slot permits select installations
only below fresh groups. Live instances retain their original ProgramFacts.
Constructor admission and retained HOME obligations still cover the complete
selected evidence, including descendants behind live instances.
Root startup installs the already prepared entry in its admitted
scope. Recovery defers this installation until ownership transfers. Explicit
prepared-source startup still mints a separate fresh domain.

Compiled turns retain immutable provenance selections and context identities.
Compiler stages can contain several runtime items. Stage input selection owns
incoming values; the sealed item prefix owns earlier values produced within
that stage. Retained-slot authorization must consume the relevant owner and
actual completed runtime value, never infer selection from pooled custody.
Initial notebook facade imports are selected once from issued declaration
projections before World birth or durable publication. The scope retains their
exact interface bindings and derives imports from those selections. Recovery
authenticates the recorded selections against the stored context; available
interfaces never select imports. Changing the selection requires a new scope. A first authored declaration
may reuse its inherited stored initial context as a serialization baseline after
the graph checks store owner, domain, lineage and receipt identity. That receipt
does not create a semantic declaration parent.

The scope's exact declaration context comes from its issued projection. Keep
request imports in the live World. A completed value or discard can acquire
native code without publishing a declaration. On World eviction carry those
exact native owners forward separately, then attach them to the next admitted
primary. Native custody must never select lexical inputs or request imports.

Installation creates fresh runtime execution observations and still resolves
current lexical domains, generations, bindings and snapshots. Static plans
must not retain runtime provenance or renderer owners: a renderer can retain its
compiled turn, so that reverse ownership would create a cycle. Reconstructing
compiler inputs issues a new plan owner; borrowing or owning the same immutable
inputs preserves its plan.

Recovery publication reuses canonical interface references emitted by native
product materialization only for the exact artifact identity in that same
compiler context. Domain snapshot version 4 requires the compiler's HOME
fragment store. The materialization owner confirms durable fragments and
independent interfaces before the domain can record their references. A
fragment transaction alone never publishes a domain or advances a generation.
Private authored and public joined recovery records retain full-body live-binding
custody requirements independently of selected executable groups. An interface-only
lexical projection does not discharge the retained original body's lifetime needs.

Notebook items advance in source order: a later declaration can use a binding
introduced by an earlier statement in the same cell. GHC owns name resolution and
type diagnostics; frontends must not infer a second declaration order from source text.
Notebook compilation first admits physical targets and checked-item receipts,
then prepares existing cumulative declaration projections under one compiler
ticket. The ticket closes normally before contextual item sealing, prefix
assembly and candidate publication. `PreparedRuntimeCell` retains its physical
scratch owner and checked facts across that boundary; the settled product carries
its issuer's explicit `HostAdmissionCancellation` after END. Cell publication uses
that observer, so a caller cannot substitute another stop edge.
Convenience callers use `compile_cell_program_admitted`, which owns the same
prepare/close/seal pipeline. Ticket owners use `prepare_cell_program_admitted`
and pass the opaque owner-issued `CompilerTransactionSettled` product to
`finish_cell_program_admitted`. Reporting action/close observations cannot
authorize publication. Prepared cells and renderers retain their exact compiler
scope origin; another scope cannot publish them even if its own close is clean.
Nested uncertainty is aggregated by the compiler owner.

Only a completed private runtime frontier can issue a frozen World execution.
It retains the actual World association, private scope lease and selected completed
values together. Recovered compiler facts do not establish live values or completed
execution. Repeated freezing preserves the same selected binding identities; a
publication retry refreshes only its public merge baseline.

Execution intent retains the exact original declaration and value identities.
A declaration publication captures its relevant public predecessors before
issuing an affine join reservation. Reservation and durable allocation changes
do not alter declaration facts or compiler-view currency. Relevant public changes
require compiler recertification against the retained private intent; metadata
changes retain the same receipt and reservation while applying the delta to the
latest complete durable graph. Owner retirement or private-intent mutation is
terminal. Abandoned, refused and cancelled reservations remain burned without
rerunning private execution. Binding-only capture issues no join reservation.
Recovery declarations remain an append-only causal DAG:
parents and implementation references identify previously issued declarations.

SessionLib owns one durable reservation fence for disjoint Lib and Val module
namespaces. Numeric generations may overlap across namespaces; an issued identity
never repeats within either namespace. Cold attachment and captured initialization
burn both counters through the persisted ceiling before local issuance, and a
confirmed lease excludes the prior incarnation's tail. Value requests reserve
their complete range before exposing compiler authority, independently of heap
binding publication or selected compiler contexts. Original interfaces remain
immutable even after heap loss or a killed producer. Recovery store format 3
establishes this shared fence; declaration-only format 2 is refused without
migration because its ceiling cannot certify issued value identities.

Host mounts consume their actual thin-interface or checked-carrier reservation
and require a fresh visible term name before transfer. Installation never
retracts or recompiles a declaration to make that name available. Checked World
values use their own admitted private overlay instead. Capture the actual host
constructor when selecting the observed input type. Private interface preparation
projects only that prototype into the request-local World and checks its issuing
machine, epoch and authority. Replacing the cache entry cannot change an admitted
input. A checked constructor has no reusable interface until retained. The exact
recipient projection stays with the interface request through issuance and
sealing. Retain the original prototype and the sender's separate display and
execution evidence.
At mount, validate the request owner, private World and frontier before spending
the reservation. These TYPE selections never advance the authored SOURCE basis
or establish payload publication.

Notebook generations qualify public recovery ownership independently of actor
incarnation and declaration allocation. Reload inserts a fresh public owner and
atomically selects its complete source, installation and prompt references through
the existing RunRecoveryStore transaction. It never transfers the prior owner or
advances the machine admission epoch. Source admission has a separate lexical-scope
owner: fencing it refuses fresh compilation, installation and binding publication
while retained code, pure continuation and receipt observation keep their custody.
An already-issued checked return may discard its captures only with the exact
parked owner selected before cutoff and sealed by actual source retirement.
Discard releases custody without advancing the compiler prefix or authorizing
another item. Expressions have no value generation or capture bindings and settle
through the existing zero-binding completion. Explicit authored bindings publish
regardless of their spelling. Native return completion,
compiler completion, and failed or skipped suffixes remain separate facts.
Actual source work carries its original prerequisites through compiler END;
unconfirmed cleanup retains that obligation. A frontend's scoped admission hook
may carry its exact bootstrap owner into the same compiler transaction, but does
not replace the concrete runtime gate or authorize work merely by being absent.
Unknown durable publication requires the existing explicit owner-reopen recovery;
it never reopens a captured alias or manufactures prospective runtime readiness.
Startup incarnation transfer selects the actual active generation
and carries those exact references through its existing transaction and epoch fence.
Source links are derived projections, not another publication decision.
