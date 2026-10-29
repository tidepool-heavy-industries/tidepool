# Task 3.3 — Local source-only startup and live Persona

Status: approved implementation underway; no source-only joined or live acceptance.
Parent: [Epic 3](../EPIC.md). [Delivery gates](../../execution-waves.md) order work;
[checkpoint](../../wave-1-checkpoint.md) owns exact source and failure evidence.
Portable frozen bundles are deferred. Prepared catalog/workspace deployment is
being deleted, not retained as a compatibility fallback or launch prerequisite.

## One run owner, two entry contracts

Extend the existing workspace/source capture and run-launch owners. A fresh run
captures the selected authored sources/configuration and build-owned library inputs,
then compiles automatically. Preserve ignored/untracked authored input, source-root
order, exact runtime Originals and compiler identity. Exclude only the owning
durable-memory/output trees; do not exclude arbitrary authored directories by name.
Keep the existing Persona and durable memory; coding with DeepSeek Flash/high is
the primary local workflow. Credential authority remains with its existing owner.

Same-run reopen validates the retained run before stopping an existing host or
allocating its successor. Missing, changed, inaccessible or unsupported retained
input is a refusal, not permission to recreate capture from the current workspace,
configuration, deployment environment or an old prepared pointer. An explicit
source reload is a separate admitted operation. Restart preserves durable memory,
committed state and uncertainty; it does not redispatch uncertain effects or
promise every transient notebook value. Fresh capture and reopen must have distinct
owning entry paths so a missing manifest cannot choose fresh behavior accidentally.

After all executable copies reach their final run/bin paths, issue and retain the
compiler-service declaration against those actual paths and bytes. Validate that
selection before launch admission/readiness. Retain the complete run-owned closure:
host/view helper, compiler frontend/worker, runtime libraries and dynamic dependencies,
source/configuration, prompts/browser assets and declared tool executables. Nix
store inputs need run-lifetime retention independent of compiler-service epoch
roots. Retiring one service epoch cannot make an admitted run impossible to reopen;
run retirement must release only its own retention after actual owners settle.
Do not build a second deployment registry or infer authority from matching names.

## Concrete pass/fail acceptance

| Production history | Pass condition; otherwise fail |
|---|---|
| Fresh local launch | No prepared catalog/workspace deployment is supplied. Actual CLI captures sources, compiles, initializes selected Persona/tools/context and executes the first cell using its ordinary runtime/profile |
| Final retained compiler selection | Declaration is issued after final copies and authenticates retained frontend/worker paths and bytes. A missing, replaced or mismatched retained artifact refuses before readiness |
| Strict reopen | Same run ID reopens retained accepted source/configuration, memory and assets despite unrelated workspace/env drift. Missing or tampered capture, declaration, tool or dependency refuses before stopping the existing host; no recapture or fallback |
| Partial fresh admission | Copy/capture/compile/retention failure publishes no Ready actor or false launch success. Exact partial resources remain owned until cleanup settles; retry cannot import leftovers as accepted source |
| Closure lifetime | Run-owned Nix/tool/asset retention survives compiler-service shutdown and a later epoch; restart works from retained paths. Missing retention is a failure even if an ambient cache currently masks it |
| Ordinary coding | Several cells and shell/file effects yield expected results; a typed helper accepts two requests, replies and finishes; durable memory and bounded reload/equal-surface ReplaceSpec remain usable |
| Failure and cancellation | Failed-cell bindings/declarations stay unpublished, prior public state and output/effect receipts survive, independently committed displays/callbacks survive even within that cell, and ordinary settlement permits the next cell without trailing work/after_tool |
| Unsafe native restart | Further native use refuses; explicit same-run restart preserves accepted state and Pending/Unknown outcomes without uncertain-effect replay |
| Live local delivery | Existing Persona uses DeepSeek Flash/high on the recorded candidate for bounded actual coding, helper/shell work, memory, reload and restart, with truthful terminal/cleanup evidence |

[3.3.1](subtask-3.3.1-frozen-cohort-contract/SUBTASK.md) owns the run-retention and
reopen checks; [3.3.2](subtask-3.3.2-roster-audit/SUBTASK.md) maps these and the
[core matrix](../task-3.2-fast-runtime-actor-matrix/TASK.md) to real selectors/runs.
Reuse counted native runners and the actual CLI; migrate meaningful existing
qualification controls while deleting prepared-only requirements and dead rosters.
No new generic qualifier or hand-authored compatibility descriptor is needed.

## Evidence and unresolved blockers

Compile affected consumers and execute nonzero exact selections on the joined
source. Record source/profile, binary and captured-input hashes, selected compiler,
retained dependency roots, exact commands/results, provider/model/effort without
credentials, cleanup and bounded work/effect limits. A scripted Persona test is not
a real provider run. Independent scoped review must challenge the joined owners,
complete deletion and refusal histories before local delivery is accepted.

The dc935 native startup stack failures and held bootstrap InterfacePhaseHomeConflict
failures remain unresolved; source-only simplification is not evidence of their
repair. Test runtime, explicitly enlarged hosted-test stacks and actual CLI workers
are distinct. Verify real local startup/profile rather than raising test limits
or attributing a regression without evidence. Candidate compilation, candidate
execution, joined checks and local live acceptance remain separate.
