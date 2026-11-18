# A bounded model call from Haskell

Use `Tidepool.Model` for a bounded piece of reasoning over explicit input, with
only the tools you supply. Use Jev when a typed question or distribution over
retained evidence is the useful result. `invokeModel` does not include the
actor's conversation, tools, hooks or workspace contents. Supply the actual
input evidence; a path or revision alone does not supply its contents.

The complete authored recipe is `Examples.ModelCallWorkflow` and
`checks/model-call-example.hs`, discoverable through its registered examples for
`Tidepool.Model.invokeModel`, `textTurn`, `withModel` and `withLimits`. Its
`noToolsTurn` uses `defaultSpec { specTools = NoTools }` and narrows
`defaultLimits` to `requestLimit = Just 1` and `toolLimit = Just 0`.
`invokeWithModel model input` returns `ModelResult Text` using an explicit
`Model modelFamily`. The library exports static `OpenAI`, `Argon` and `DeepSeek`
family types. The effect row must contain `ModelCall modelFamily`; Rust checks
the exact catalog entry and effort against the actor's immutable permissions.
A bounded helper can use a different provider from its parent conversation.
The notebook's `currentModel` has type `Model OpenAI`, `Model Argon` or
`Model DeepSeek` for its selected conversation. Use these published family names
in signatures; reusable helpers quantify `modelFamily` and state
`KnownFamily modelFamily` where needed.

In an ordinary asynchronous program, call
`ModelExample.invokeWithModel model input`. In a synchronous notebook, use
`synchronousWithModel model input`, which lifts the ordinary program through
`raiseContextOrdered` while retaining the caller's ambient effect row.
The shared source module lists its imports and extensions. Load it from the
selected source root before running the registered cells. Each invocation is
fresh model work; selecting another admitted choice and invoking again makes
another request. Frozen catalog checks and provider credentials remain separate
from the authored choice.

Retain the original `ModelResult` before presenting a projection. Inspect
`modelOutcome` as `Either ModelFailure a` and `modelReceipt` separately on both
success and failure. The recipe's `report` projects exact invocation and parent
cell identities, request identities, and measured usage into ordinary data.
A missing receipt remains `Nothing`; it does not mean zero usage. A present
receipt can accompany budget exhaustion, provider failure or a malformed final
answer. Preserve the typed failure for control flow, including
`ModelBudgetExceeded`, `ModelBoundary` and `ModelCleanupFailed`.

The owning notebook cell or native actor request's host limits bound this
narrower turn and aggregate nested invocations. A persistent Record actor gets
a fresh allowance for its next native request; existing model continuations
retain their original allowance. Reported token usage is observed after a response, and missing
usage is counted separately; a token breaker is not a precharged cost ceiling.
NoTools exposes zero callbacks. A refusal or exhausted budget is an outcome to
inspect, not permission to retry repeatedly or widen the actor's authority.

For application evidence, retain the explicit input, exact selected source
identity, `ModelResult`, any decision derived from it and observed downstream
outcomes. A receipt refers to retained host evidence; it does not certify a
claim's truth or that a proposed action ran. Keep continuation functions in
Haskell and serialize only their metadata. For a complete Jev distribution
with original payloads, read `.exomonad/workspace/skills/exomonad-jev/SKILL.md` and its registered `choiceWeights`
example; it also shows recording and exact-request replay without executing
those payloads.
