# Reliable Persona tools and asynchronous work

## Accepted contract

The first live acceptance gate is DeepSeek. Argon and GPT use the same function-tool
contract and receive deterministic adapter tests; their live workflows remain
unqualified until separately executed. Delivery is source-backed local runtime.

Every provider call receives its actual result before the next inference. That
result may be an existing command job or typed request launch receipt. Complete,
durably recorded calls dispatch as they arrive; independent calls remain concurrent
and notebook context operations retain their ordered execution. No synthetic task
registry or generic pending acknowledgment is introduced.

Structured arguments are direct. Haskell uses `{source: string}`; authored raw
handlers use a declared text field. Remove Exomonad's `arguments`/`delivery`
envelope and model-selected delivery. Preserve domain choices such as Bash's
background option. Separate host scheduling/effect access from provider result
delivery in declarations, immutable installation evidence, and consumers.

Jobs, requests, and native Haskell actors own independent work. Their handles can
be shared for observation under existing effect and lifetime rules. Sharing does
not transfer control, extend lifetime, or establish cross-run recovery. Ordinary
long computations and forms wait for their result. Arbitrary notebook work that
must outlive its provider call needs an explicit existing worker owner.

Malformed arguments with an authentic call identity settle through the existing
owned rejection path. Preserve earlier effects and allow the next valid call.
Identity conflicts, provenance errors, storage failures, and uncertain execution
retain their distinct failure boundaries. Never replace invalid JSON with empty
arguments. Retain provider usage even when later call processing fails.

New installation evidence must distinguish this contract. Legacy hosted resume
refuses before reclaim or dispatch; inspection and cleanup remain available.
Generic Harness native/background functionality for other consumers is retained.

Attention subscriptions are explicit and independent of waiting. Ordinary start
plus Await is silent; background work or an explicit watch requests its own
terminal notice. Awaiting, inspecting, or settling a cell never silently cancels
that registration. Multiple explicit subscriptions may produce multiple notices;
each identifies the same retained work. A foreign observer cannot consume the
owner's notice. Removing a subscription does not cancel the work or transfer its
lifetime. Exactly-once inference is not promised.

## Work ownership and deletion gates

| Assignment | Boundary | Required deletion / completion |
|---|---|---|
| Harness contract | Installed encoding, call parsing, execution selection, inference barrier, recovery | Exomonad delivery parsing and scheduling-to-wire-async synthesis; typed per-call refusal and usage preservation |
| Hosted contract | Tool declarations, effect profiles, host projection, actor rejection | Custom-wire projection and envelope wrappers; migrate language and generated consumers together |
| Presentation | Existing Commands interpreter, Shell tools, optional afterTool | Bulk Haskell command formatting, ObservationPresenter/toolsWith; retain canonical output and exact recovery references |
| Test families | Generator, native runner, qualification/performance callers | Duplicated setup lists, mixed execution wrappers, per-case configuration; named homogeneous families with complete discovery coverage |
| Fixtures | Finalization and canonical pinned workspace sources | Stale copied shared modules and repeated catalog construction; preserve intentional authored and supplied inputs |
| Integration | Exact candidate review, joined tests, main publication, live workflow | No acceptance inferred from compilation, source presence, or setup failures |

One native bounded renderer supplies command presentation and small authoritative
facts. Hooks receive the bounded view and existing references. Full output stays
under existing job/output APIs and frozen offsets. Preserve failure/cancellation
wrappers, canonical output, and exact pruning authority.

Mixed test binaries may compile and list. Execution requires a canonical named
family with fixed resources; an exact selector may narrow that family, never
escape it. Aliases select tests only. The suite roster covers every discovered
test exactly once. Separate harnesses are a follow-up that need not block Persona.

Fixture finalization admits FreshScripted inputs before one final catalog/capture;
Authored fixtures preserve their intentional catalog, and Supplied fixtures retain
their exact frozen inputs. Shared source comes from the selected Gitlink resource,
while bespoke scaffolds remain explicit. Generator/resource and source consumers
must join before qualification.

## Discriminating acceptance

- Malformed input yields one refusal, preserves successful siblings and prior
  effects, leaves the actor usable, and permits one execution of a later valid call.
- A gated background command returns its issued job ID. Another tool call and a
  typed helper request are admitted before the command gate opens. Completion is
  a separate notice; the original launch result remains unchanged and appears once.
- Cross-actor observation succeeds while foreign cancellation/control refuses.
  Sharing alone does not retain the resource independently.
- Independent calls start concurrently; the next inference waits for their actual
  results. No whole-response dispatch barrier is added.
- Reload/recovery use issuing evidence. Legacy resume refuses before side effects.
- Large-output and Unicode controls preserve bounded views and canonical retrieval;
  hook failures preserve original results. Compare latency and exclusive machine
  hold time against retained run evidence; do not attribute all observed cost to
  formatting without measurement.
- Named test families enforce fixed resources, nonzero executed counts, selector
  membership, and complete ownership. Missing compiler inputs fail rather than skip.
- The joined production DeepSeek workflow starts source-backed Persona, edits and
  tests code, joins a helper review, runs background work, recovers from bad
  arguments, reloads, preserves memory, and confirms shutdown. Then run the command
  soak. Record source, artifacts, commands, counts, logs, and performance separately.

## Current implementation wave

The implementation base is `6cebdfc8d7460b457488ce15da43c38011a8311d`.
Launch admission, publication, and reload settlement are the first joined Persona
gate. The compiler and feedback refactors qualify independently and must not
postpone that gate. Each parcel compiles its production and test consumers and
executes focused controls before integration.

| Parcel | Structural replacement | Discriminating acceptance |
|---|---|---|
| Source-backed launch | One source/journal admission with distinct fresh and retained reopen paths; one host configuration derivation from frozen workspace, explicit CLI model/reasoning, and installed resources | Genuine Persona seed reaches the provider; authored, supplied, recovery and model-free fixtures preserve their actual input/journal owners |
| Declaration publication | Closed captured and resolved declaration bases replace independent optional context/baseline fields | Cold incarnation change conservatively recompiles; initialized reuse succeeds; family omission, durable commit and recovery checks run independently of reuse assertions |
| Compatible source installation | Opaque source proposal and its matching compiler World remain one affine operation through compiler END and atomic commit | Competing proposals, cancellation, stale baselines and mismatched completions cannot expose a new context with an old World; initial/spawn/bootstrap and late additive consumers use the same owner |
| Reload settlement | Affine native terminal claim before closing forward work; one exact-entry abort and proof-authenticated settlement checkout | Sibling cleanup cannot steal the claim; cancellation restores and wakes cleanup; acknowledgment follows checkout restoration; issued work settles, trailing items do not run, next call uses new generation |
| Compiler phase ownership | Separate retained interface custody, phase-bound selection and temporary instance views | Preserve physical GHC home identity and ordinary/SOURCE/Session distinctions through successful and refused Make histories; delete caller restore/advance/rebind plumbing |
| Compiler failure ownership | One request-local typed cause and phase owner replaces independent failure refs and final precedence reconstruction | Preserve specific failures and asynchronous cancellation through GHC Make, with original unclassified exceptions as fallback and separate cleanup evidence |
| Public workflow acceptance | Thin integration harness uses the declared local runtime and public CLI/operator HTTP; typed launch/shutdown reports | First driver covers startup, background work, independent notebook progress, malformed-call survival and stop. Helper, cancellation, reload and restart require separate executed histories |
| Async construction | Out-of-line operation-specific future factories preserve existing boxed ownership | Unchanged admission/cancellation semantics; compare construction and poll stack separately; retain the test stack allowance until a controlled default-stack pass |

Keep model-free journal creation at its existing compiler owner; a shared config
constructor does not turn it into a hosted run. Preserve CLI model and effort
overrides. Fixture authoring occurs before capture; no unrestricted mutation of
admitted host configuration remains.

Complete declaration family evidence belongs to its exact authenticated compiler
context and remains distinct from selected lexical instances. A historical receipt
does not certify a changed public context. Reuse is retained, with correctness
and reuse measured separately.

Compatible additive source installation remains supported. Conflicting source
replacement uses reload. Delete the context-only publication followed by a
caller-owned World refresh. The publication owner carries the exact proposed
context, current binding and lexical evidence, and source/target custody into
compiler preparation. Only that operation's settled completion can publish its
context, selected sources, visibility epoch and World together. Preserve existing
durable store failure and cancellation distinctions.

Fresh notebook imports of modules that executed compile-time quotations remain
unsupported under the current source policy. An available compiled Original does
not authorize replay or bypass source qualification. Preserve compiled tool use;
test the refused import without quotation replay or changes to prior public state.
Safe quotation reuse is outside this Persona tranche.

Bootstrap is a distinct admitted phase: native installation can advance its
bindings before source publication. Carry immutable compiler-issued selections
request-locally, then stage the snapshot-bound proposal at actual bootstrap
settlement under the existing affine bootstrap seal. Do not put pending authority
inside cloneable installed-tool metadata or recapture a stale proposal. Prepare
fixed tool sources in the public context before activation-private execution;
attach the request message after its input preview is available.

Before repairing cold recovery, compare warm reuse, cold reuse and a forced new
join through real continuation. Stored Core and interface availability do not
authorize executable Original selection. Reuse existing compiler-issued offers
and exact carrier associations if the evidence supports that path. Closed
declarations should resume; exact unavailable live dependencies refuse without
replaying effects or rejecting independent entries merely because they share
an Original. A fresh Persona run need not wait for cold recovery qualification.

Async cancellation controls currently need exact reply-owner evidence. Compare
the selected static reply contract and its authenticated JSON layout against
installed candidates before changing authority or canonicalization. Never infer
the codec from ambient/latest metadata. Keep this parcel unjoined until its
compiled controls pass.

The public protocol harness uses the existing authored Persona seed. Real live
qualification uses the retained Persona workspace, not a replacement fixture.
The local runtime owns the compiler and runtime resources; there is no separate
descriptor or operator preparation step. Remove obsolete FrozenOperator
launch scripts and migrate useful report checks; preserve historical cleanup debt.

## Async completion consolidation

The supported agent workflow is start once, retain a typed handle, compose or
repeat observations, and receive explicitly requested attention through the
existing actor inbox. Work ownership, immutable completion, output availability,
and delivery acknowledgement remain distinct. Cancellation of observation does
not itself cancel someone else's work; invocation and actor lifetime still own
their resource cleanup. A command outcome must survive failed output collection
or presentation.

There are three current unbounded consumers: `Cmd.await` through
`CommandWaitWith`, generic Await through a retained command-report snapshot, and
named Bash through `RenderCommandObservation(-1)`. The report path collects
output before publishing readiness. Model-facing settlement/watch notices are
currently removed from the registry into an event channel that the running host
ignores; successful channel publication does not establish inbox acceptance.

The accepted implementation publishes terminal outcome and cleanup facts once,
through the existing shared Await and retained watch snapshots. Output collection
is explicit and never delays readiness. Migrate protocol, authored callers,
generated consumers, and every unbounded command observation together.
Ready snapshots never receive later report enrichment. Retained terminal
snapshots survive source-request release and actor retirement. An explicitly
captured report retains its data; a later uncaptured output read may return typed
unavailable. Do not infer an output lease from a job identifier.

Terminal presentation consumes the carried completion value and attaches bounded
output or its typed refusal. It never discards that value and resamples live job
status. Finite observation may report later cleanup progress as a separate fact.

After migration, delete `CommandWaitWith`, unbounded waiting inside the renderer,
and implicit watch/wait takeover of automatic notification policy, including
`claim_transient_watch_wake`. Keep convenience functions only as compositions of
the common wait and explicit projections. Finite status observation remains
observational. Keep distinct per-job and per-subscription identities where their
lifetimes differ; deleting a boolean must not lose the event it protected.

Model-facing notices use the existing inbox/delivery owner with explicit
acceptance and uncertainty. Replace the silently discardable observer handoff;
do not add another notification registry, infer delivery from a channel send, or
promise recovery of running commands across host restart.

Required controls include silent wait and notifying background work through every
terminal consumer; Await followed by failure/cancellation with the independent
notice intact; overlapping and foreign observers; completion while report
collection is blocked; output failure without outcome loss; retained snapshots
after source release; and actual inbox/provider delivery with exact incarnation,
notice identity and refusal/uncertainty evidence. The public Persona history must
observe the completion notice, independent notebook progress and confirmed stop.

The native owner migrates completion publication and snapshots. The Haskell owner
migrates convenience functions and authored consumers to shared Await. The delivery
owner replaces the existing notice transfer with inbox acceptance, preserving
pending or unconfirmed custody on refusal. Independent review checks the joined
boundaries before the public protocol history and real Persona qualification.

## Publication and current evidence

Publish an early development checkpoint after bounded joined checks and publication
of the exact selected dependency commits. Fast-forward canonical GitHub main;
preserve unrelated working changes and history. Document remaining qualification
honestly. The early checkpoint includes the shared function-result contract and
joined malformed-call survival, subsequent-call and cancellation controls. Full
reliability acceptance requires the joined DeepSeek workflow gate.

The last live Persona runtime was `f5ad57ab4263678eaf5f95a3df3144d2f6c2bb17`:
source-backed check/init succeeded; 21 Bash calls settled without automatic
bindings, then malformed call 22 terminated the actor. No coding/helper/reload
workflow or command soak completed. Normal shutdown was observed. The five-case
notebook cohort passed at d0 with compiler and process cleanup confirmed, without
a separate hosted-runtime release receipt. Evidence is retained privately under
`/srv/swarm/evidence/inanna/persona-reliability-wave-20261029`.

At the current base, diagnostic execution reached genuine Persona initialization,
all memory sections and the provider, then failed an obsolete ten-tool expectation
(the installed surface has twelve tools). The publication fixture incorrectly
expected reuse across cold machine-incarnation creation. The retained-identity
fixture reached reload and exposed competing terminal cleanup ownership. These
are failed checks, not release qualification. The historical RequestSite compiler
phase conflict did not reproduce and is not established as repaired. Current wave
evidence is retained under
`/srv/swarm/evidence/inanna/persona-ownership-wave-20261030`.

Portable packaged deployment, cross-run job recovery, control-ownership transfer,
and detached form APIs are outside this wave.
