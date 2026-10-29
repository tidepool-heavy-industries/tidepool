# Persona reliability and simplification wave

Status: implementation authorized at `822454f7bc` (production code `63ec26be0b`).
[README](README.md) owns supported behavior; the
[checkpoint](wave-1-checkpoint.md) records source, artifacts and executed results.
Actual source-only startup passed, but Persona's coding task failed after 35 tool
calls with compiler-input descriptor exhaustion. Startup is not delivery acceptance.

## Accepted boundaries

- Ordinary commands return job IDs without automatic `jobN` notebook bindings.
  Explicit Haskell bindings remain available through typed job lookup.
- After-tool pruning selects provider presentation. Canonical output, semantic
  values and effect receipts stay in the existing result store; hidden Text
  bindings and their compiler/publication work are deleted.
- Explicit restart uses current operator commands and exact actor identity.
  Cross-service proxy migration remains unsupported; stale selections and
  uncertain operations are retained, never silently reset or replayed.
- Fresh source capture, strict same-run reopening, memory, helpers, typed requests,
  source reload, equal-surface ReplaceSpec and committed callbacks remain supported.
  Prepared deployment, seamless stateful actor replacement and portable delivery
  remain outside this local core.

## Implementation owners

Six isolated Sol worktrees implement the bounded changes. The coordinator owns
integration and the live workflow; an Astra-high peer reviews exact candidates and
joined production consumers. No worker edits another checkout or launches Persona.

| Lane | Replacement and deletion contract | Discriminating acceptance |
|---|---|---|
| Command IDs | Remove Haskell and Rust automatic retention, its protocol operation, special Job HOST carriers and orphaned bookkeeping. `lookupJob` / `tryLookupJob` use existing status authority. | Sync/timed/background commands, output/stdin/cancel, explicit binding, unknown and foreign handles; no automatic binding preparation. |
| Result projection | Keep original receipt output and typed after-tool metadata. Validate exact hosted operation/item locators; represent unavailable references explicitly. Apply selection after canonical persistence. Delete hidden Text retention and orphaned actor carriers. | Real Store lookup returns the original after provider pruning; mismatch/unbound/failure/cancellation, multiple items and idempotent projection. |
| TYPE backing | Carry accepted incoming physical TYPE rows through projection with exact issuer facts. Use existing physical-owner traversal and keyed row lookup; retain selected rows only. | Warm production host preparation/projection/use, cold reuse, producer-drop lifetime, crossed authority, multiple sources and existing bounded-work controls. |
| Resource errors | One arena-to-compile conversion preserves I/O and errno. Repair related recovery-I/O adapters through the sole evidence classifier. | Real isolated-child descriptor exhaustion at arena creation and endpoint reopen; infrastructure classification, strict contract controls and preserved effect outcomes. |
| Startup observation | Share init/restart observation of the exact issued Host pane plus existing run/generation status. Missing observation is not proof of death or cleanup. | Early host exit with Compiler alive, lost pane, stale status, readiness, timeout and incomplete ordered settlement. |
| Qualification friction | Supply rooted public-check resources; reject configured checks with zero counted assertions; correct stale fixtures and actionable proxy guidance. | Actual public workspace checks, zero/positive/failing assertion histories, combined cleanup failure and existing same-service proxy controls. |

Integrate the previously reviewed typed startup aggregate and compiler-owned
environment/named-boot-field candidates only with their complete base-to-tip
changes and remaining fixture results. The environment candidate's initial 7/9
Rust result is not acceptance of its two failing fixtures.

TYPE and resource-error owners coordinate separate materialization hunks.
Command and pruning deletions join before final orphan-carrier removal. Generated
protocol/build files come from their owning generators. Shared workspace changes
use an isolated authored-source commit and explicit gitlink update.

## Interface constraints

`ToolResult.toolResultHandle` becomes `Maybe ResultHandle`. Rust distinguishes a
hosted operation/item from an unbound invocation, without an empty-string sentinel
or another ID registry. Direct operator output remains original. A wrong echoed
handle rejects the annotation, preserving completed tool and hook effects.
Projection covers successful, failed and cancelled receipts, including nested
wrappers; it never overwrites canonical Store data.

Arena I/O uses existing `CompileError::Io`. Wrapped evidence I/O receives
`CompilerEvidenceFailure::Io { raw_os_error }`; matching readers migrate together.
Unreadable paths and original causes remain typed. Digest, authority and arena
contract refusals do not become I/O errors. Optional candidate acquisition keeps
its existing separate policy; unconfirmed cleanup still retires an unsafe actor.

TYPE custody does not infer authority from equal bytes or retain whole incoming
graphs. Its cost includes physical-owner/cache traversal and selected-key lookup;
no constant-cost claim is made for arbitrary physical history.

## Joined delivery gate

Compile changed production/test consumers early and run focused nonzero checks.
Retain exact source, input identity, commands, counts, outcomes and cleanup. Run an
independent adversarial review after integration and repair its scoped findings.

One matched production runtime must then complete:

1. Public Persona source/AgentSpec checking and fresh startup.
2. A deterministic 100-command history, including background/cancelled work,
   output lookup, explicit job binding and later notebook execution.
3. The live Persona coding task: synthetic memory cases, file effects, typed
   helper request/reply/retirement and source reload, preserving existing memory.
4. Failed-cell nonpublication with retained output/effect receipts and subsequent
   progress, plus the applicable supported cancellation/callback/lifecycle controls.
5. Same-run restart, exact current actor input and no uncertain replay.
6. Production stop with physical host/compiler/socket/source settlement.

Observe descriptor usage throughout, arena issuance, retained backing, bytes
hashed, memory and latency. Keep the current descriptor limit. Distinguish repeated
dependency materialization from genuinely new retained values; a short successful
run or a post-failure descriptor count alone is insufficient.

## Resource and escalation boundaries

Admit builds using actual aggregate memory and scratch headroom; keep active caches
warm and close idle owned daemons after their final review. Preserve failed-run
evidence and user WIP. New code uses fresh matched run inputs, never rewritten old
run products. The coordinator performs any live lifecycle action.

Hold broader storage/cache redesign, systemd notification redesign, automatic
proxy migration and unrelated lifecycle consolidation. Reopen a held mechanism
only for a concrete remaining failure and a bounded discriminating observation.
Unqualified historical compiler/stack controls remain visible in the checkpoint;
they neither establish a current CLI failure nor count as passing evidence.
