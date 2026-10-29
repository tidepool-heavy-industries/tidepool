# Persona self-editing and specialist delivery

## Accepted outcome

Deliver a reliable Persona workflow through the matched local source-backed
runtime, supporting long-lived notebooks,
Haskell-defined file editing, request-bound specialist replies, and retained
documentation navigation. Preserve authored memory and source when starting
the next session. Notebook compilation, installed tool execution, source
publication, and inference settlement remain distinct operations.

Current scope and execution status live in the [interactive core plan](../g3-plan/README.md)
and [checkpoint](../g3-plan/wave-1-checkpoint.md). Prepared catalog/workspace
deployment is removed. Portable delivery and frozen-bundle qualification are
deferred; they do not gate local startup or the early main development checkpoint.

## Implementation contracts

- Complete session value selections have one opaque, ordered, validated owner.
  Applying an offer consumes the mutable command and produces an applied offer
  with a required selection and immutable physical request. Output placement
  precedes this transition. Certification cannot substitute an absent selection
  with an empty one. Validated retained entries that exclude session injection
  retain an explicit empty selection without fabricating a compiler invocation.
- Optional candidate policy never truncates required compiler inputs. Existing
  byte/work budgets remain separate. Derived program offers retain original
  input selection; generated item interfaces remain produced outputs.
- Preparation refusal uses the existing bounded diagnostic owner and records
  non-submission, exact attempted inputs when retained, and incomplete evidence
  explicitly. Evidence-retention failure cannot replace the primary cause.
- Persona's synchronous read_file, write_file, edit_file, and preview_edit are
  ordinary authored tools. Reuse Persona.Patch and Tidepool.File. Replace/edit
  requires the earlier observed version; preview and commit use the same
  preparation. The filesystem owner issues path/version/durability from the
  actual publication. Never reread to construct a write receipt or retry a
  visible publication whose durability is uncertain.
- Preflight prepares a spec without running handlers, hooks, or startup.
  Ordinary spawn validates before allocation; retained validation is optional.
  Runtime grants and availability are checked at their owning boundaries.
  The actor environment composes its actual intrinsic interpreter support once
  for application workbenches and execution-boundary capture. Validation and
  raw spawn must consume that same composition. Phase-restricted startup remains
  separate; interpreter availability does not grant authority.
- A JSON reply request retains its exact schema and compiled Haskell decoder.
  Prepare the provider schema during reply registration, before logical request
  submission, and carry it with that decoder rather than preparing it again at
  activation. Unsupported schemas must not publish a pending request.
  Validate raw provider arguments before projection and FromJSON, then claim
  settlement. A request's terminal admission excludes unfinished or uncertain
  owned work, preserves completed unread results, and cannot settle another
  activation. A closed activation never invokes a second claim callback.
  Exact operation replay precedes stale-capability checks. A distinct submission
  to settled A may report AlreadySettled while A has no active successor; an old
  A capability presented while B is active must refuse without affecting B.
  The request registry enforces the chosen reply mode at every claim entry.
  Ordinary respond and route callbacks cannot bypass JSON-tool admission for a
  request created with requestWithReplyTool. Its admitted overlay uses a private
  typed entry into the same claim owner; ordinary Haskell requests are unchanged.

## Decisions for implementation

- Keep the useful typed Create/Replace file operation. Wrap it in an ordinary
  object input at the hosted write_file boundary, as required by provider
  function schemas; do not add a schema-normalization exception. Validate the
  entire Persona tool surface before testing individual calls.
- Preserve exact filesystem publication receipts. The changed filesystem wire
  requires matched Haskell/native runtime inputs and a fresh session; it cannot
  be delivered by copying new modules into an incompatible running host.
- Generic JSON records must preserve every field. The protocol schema owner
  refuses lossy payload-bearing singleton positional sums and object mappings
  with duplicate keys or missing/repeated fields. Intentional transparent and
  nullary encodings remain distinct. Check exact JSON facts, not only round trips
  through a shared defective encoder and decoder.
- Retained inspection composition belongs to the authored capture owner, not to
  a recursive native receipt protocol. A typed capture result makes the real
  hosted test independent of incidental display wording.
- Keep the scripted researcher tutorial small and complete. Edge-case lifecycle
  controls belong beside it, through the same real Harness-issued request token.
  Use a custom decoder control to distinguish schema validity from authored
  semantic validity. Do not depend on a live model spontaneously making errors.

## Ownership and integration

Extend the owning compiler, filesystem, request, Harness and actor-host boundaries.
Use the current [reliability plan](persona-reliability-wave.md) for active work
assignments. Compile production/test consumers early and execute counted checks.
Review exact candidates and joined production consumers; preserve live sessions,
authored memory, source and other workers' WIP. Integrate source through Git, then
verify exact Harness/shared-workspace pins from their canonical remotes. A local
object or source override is not public delivery.

## Acceptance

- Cross 129 distinct retained Val owners through the actual resident path and
  reuse old/new bindings. Check owner cardinality, not just Haskell name count.
  Generated selections cover order, sparse generations, duplicates, invalid
  identities, empty selection, and derived-offer isolation.
- Mutation calibration must detect the restored old cap, disabled semantic
  duplicate rejection, and replacement of the primary refusal by an
  evidence-retention failure. Independently assert selected-owner set equality
  in the actual history. Report executed mutations separately from invariants
  that were only asserted.
- File histories cover stale reads, prepare/commit interference, create races,
  deletion, intentional content restoration, ambiguous/overlapping anchors,
  later-edit refusal without writes, resolved destinations, and uncertain
  durability without replay. Installed file calls after a notebook compile
  refusal must execute with zero additional compiler requests.
- Run a Web-only child through the real Harness with controlled model and Web
  responses. Complete two requests with distinct schemas; separately exercise
  invalid correction, duplicate/stale submission, pending work, cancellation,
  queued next requests, and absence of successor inference after settlement.
- Retained document selection survives source mutation and consumed display
  expansion keys without refetching. Verify complete examples, exact-reference
  attachments, omission receipts, and stale-view refusals.
- Repair release fixtures through the public operations they claim to test:
  authenticated retirement, ordinary-input continuation, and distinct base versus
  synchronous invocation effects. Preserve cleanup and no-effect assertions.
- Execute the local core workflow with the existing Persona on DeepSeek Flash/high:
  actual file changes, typed helper review, source reload, failed-cell continuation,
  strict same-run restart and observed stop. Retain exact runtime/source identity,
  receipts, compiler counts and cleanup; component passes do not qualify it.

## Finish order

1. Compile the joined production and test consumers and run the meaningful focused
   controls above through public owners. Preserve their failure and cleanup
   assertions, exact counts and pending boundaries.
2. Publish exact dependency pins and an honest early main checkpoint. This shares
   the in-progress design and reviewed source without declaring workflow acceptance.
3. Repair the malformed outer tool-input failure through its actual admission
   consumer and distinguish refusal from completed or uncertain tool effects.
   Continue the remaining reliability work in its owning plan.
4. Execute the deterministic 100-command history and a real coding task with
   memory cases, file effects, typed helper request/reply/retirement and reload.
   Use synthetic disposable memory fixtures; preserve the authored memory bytes.
5. Verify strict same-run restart with current actor identity and normal stop
   through physical host/compiler/socket/source settlement. Never replay an
   uncertain effect to manufacture success.

Stage new Persona runs from the actual authored source, prompts and complete
memory/notes. Review the staged diff and compile it through the local runtime.
Preserve drafts as drafts: a saved file does not prove compilation or activation.
Do not replace an authored specialist with the tutorial seed. Runtime input,
source and profile identity must match the evidence claimed for each run.

The coordinator's private handoff retains exact artifacts, commands, receipts and
pending selectors. Public status distinguishes source readiness, counted checks
and actual workflow acceptance. A new compiler architecture, authority bypass,
second document registry or changed replay semantics requires a bounded reproducer
and explicit scope decision. Preserve typed failures and original evidence;
resource refusals require admission fixes rather than bypasses.

## Deferred

No new compiler architecture, patch parser, document registry, or automatic
memory policy. A pinned package discovery index is a
separate measured experiment. Broader findings need an exact reproducer and
proposal; they do not silently expand this delivery.
