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

## Publication and current evidence

Publish an early development checkpoint after bounded joined checks and publication
of the exact selected dependency commits. Fast-forward canonical GitHub main;
preserve unrelated working changes and history. Document remaining qualification
honestly. The early checkpoint includes the shared function-result contract and
joined malformed-call survival, subsequent-call and cancellation controls. Full
reliability acceptance requires the joined DeepSeek workflow gate.

The implementation base is `d0f1456004bd79d89a4ef7d47d8e22f259f80f0b`.
The last live Persona runtime was `f5ad57ab4263678eaf5f95a3df3144d2f6c2bb17`:
source-backed check/init succeeded; 21 Bash calls settled without automatic
bindings, then malformed call 22 terminated the actor. No coding/helper/reload
workflow or command soak completed. Normal shutdown was observed. The five-case
notebook cohort passed at d0 with compiler and process cleanup confirmed, without
a separate hosted-runtime release receipt. Evidence is retained privately under
`/srv/swarm/evidence/inanna/persona-reliability-wave-20261029`.

Portable packaged deployment, cross-run job recovery, control-ownership transfer,
and detached form APIs are outside this wave.
