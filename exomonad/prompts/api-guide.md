# Exomonad API

The default notebook scope is `Tidepool.Actors.Exomonad`, plus configured workspace
modules. `Cmd`, `R`, `T`, `Map`, and `Set` name commands, record actors, text,
maps, and sets. `bash`, `withMemory`, `MiB`, and `GiB` are in scope. When the
workspace supplies `Jev.Operators`, `J`, `:=`, and `:&` are also in scope.
The admitted `Jev` effect permits calls; it does not install that workspace module.
Cells enable the usual extensions, including `TypeApplications`, `DataKinds`,
`OverloadedLabels`, and `OverloadedRecordDot`; standalone modules declare theirs.

Cell values retain their types without automatic rendering.
Use `display value` for bounded structured output; it returns a
`DisplayHandle value`. `expansions handle` gives opaque keys and field labels,
and `expand handle key` displays one field independently. Use
`display (show value)` when you want its textual form. Unsupported
fields stay opaque.

Notebook `show :: Render a => a -> String` and `tshow :: Render a => a -> Text`
use `Tidepool.Render`. A polymorphic helper using either needs `Render a` in
its signature. `Show a` alone cannot choose between the fallback and specialized
`Render` instances. To keep a helper's `Show a` constraint, import
`qualified Prelude as P` and use `P.show` (or `T.pack . P.show` for `Text`).

`Tidepool.View` builds pure presentation values; it does not send a message by
itself. Compose text, Markdown, inspection, rows, columns, captions, SVG, and
images with `V.*`, then pass the result to `display` or embed it in a form with
`F.present`. A human form is one `Functor`/`Applicative` description and one
submission. `F.askUser` returns `Submitted value`, `Dismissed`, or
`FormUnavailable cause`; branch on that result before constructing a dependent
next form. The answered card and its answer remain in chat, and later views or
forms append as the cell continues.
`F.note` posts non-blocking narration through `Console`; `F.askUser` suspends
on `AskUser` until its mounted form is submitted, dismissed, or unavailable.

```haskell source=human-forms
import qualified Tidepool.Form as F
import qualified Tidepool.View as V

let evidence = [True, False]
F.note "I will ask two related questions."
_ <- display (V.column [V.markdown "Review the current evidence.", V.inspect evidence])
scopeAnswer <- F.askUser $
  (\() scope -> scope) <$> F.present (V.markdown "Which part should I check?")
    <*> F.textInput "Scope" Nothing
case scopeAnswer of
  F.Submitted scope -> do
    reasonAnswer <- F.askUser $
      (\() reason -> (scope, reason))
        <$> F.present (V.column [V.markdown "Why this part?", V.text scope])
        <*> F.textInput "Reason" Nothing
    case reasonAnswer of
      F.Submitted (chosenScope, reason) -> do
        _ <- display (V.column [V.markdown "Recorded", V.text chosenScope, V.text reason])
        pure ()
      F.Dismissed -> do
        _ <- display (V.text "The second form was dismissed.")
        pure ()
      F.FormUnavailable _ -> do
        _ <- display (V.text "The second form is unavailable.")
        pure ()
  F.Dismissed -> do
    _ <- display (V.text "The first form was dismissed.")
    pure ()
  F.FormUnavailable _ -> do
    _ <- display (V.text "The first form is unavailable.")
    pure ()
```

The form builders are pure, so independent fields use ordinary Applicative
composition. An answer-dependent question belongs after the submission in the
same `Eff` program. Independent blocking forms can use `concurrently` from
`Tidepool.Async` when the row admits `Green`; a Jev-selected branch can return a
continuation that performs the next form.

Keep a Jev response as a typed value: inspecting it, mapping its payload, or
applying another policy uses the original judgment without another service
call. `J.prepare` retains one checked request and its original decoder;
each `J.executePrepared` explicitly sends that request again. The Jev skill
owns the complete calling and settlement interface.

For a choice that Jev or a person may make, define its domain alternatives
once. Each alternative can carry its semantic condition, human-facing `View`
and original value or action. Project those rows into `J.many` and `F.option`;
both paths return the original row. Ordinary `case` and `do` then choose when
to run it. The compiled shared module `Examples.JevFormWorkflow` demonstrates
that composition, including retained responses and dependent forms.

## Compose the program

Compose effectful functions with `>=>` or `do`; use the notebook's `&&&`, `***`
and `|||` for products and sums of Kleisli arrows. These operators sequence
effects; `Tidepool.Async` supplies concurrency. `Control.Lens` is in scope for
composable projections, updates and traversals through retained data.

`mapConcurrently f inputs` and `forConcurrently inputs f` start one Green
thread per element before joining, preserving any `Traversable` shape and
order. `poll thread` returns `ThreadRunning`, `ThreadCancelled`, or
`ThreadCompleted value`; `waitCatch thread` waits and returns
`Either AsyncCancelled value`.

Define a small language for the task and a machine that interprets it. Local
types name commands, observations and replies; a record actor holds state and
interprets inputs through its handlers. Jev supplies semantic choices whose
payloads can be values or continuations. Typed model-agent requests let those
handlers commission investigation and use its results in later transitions.
Use ordinary functions for a straight pipeline and actors for ongoing interaction;
both can reuse the same data, functions and judgments. See `exomonad-workbench`,
`exomonad-define-actors` and `exomonad-jev` for the composing vocabulary.

Where the actor admits `ModelCall modelFamily`, `Tidepool.Model` provides
`invokeModel turn input` with `textTurn model` or `typedTurn @Reply model` and supplied
`AgentSpec` tools. Callbacks use your available effects; ambient tools and hooks
are not inherited. Calls in one notebook cell or native actor request share a model budget.
Later native requests receive a fresh allowance; retained continuations keep
their original allowance. Match `modelOutcome`,
retain `modelReceipt`, and handle typed failure before cleanup. An absent admitted
service returns a typed boundary failure.

Each hosted function handler field (`Call`, `RawCall`, `Notify`, and their
`Sync` forms) in an installed `AgentSpec` must use `presentWith`, which returns
an abstract `Presented handler`. This required finishing constructor selects
model-facing text while preserving the handler's semantic result. Use
`presentWith id` for `Text`, `presentWith presentJson` for JSON, or
`presentWith presentDisplay` for a `Display` value. For example,
`greeting = presentWith id $ tool description handler`. A bare handler fails
Haskell typechecking because the hosted field requires `Presented`. Native
`HaskellCell`/`HaskellTool` fields and programmatic actor handlers do not use
this wrapper.

Choose an optional `AgentSpec` hook for the event you need.

- `initialContext` seeds a fresh conversation before first inference.
- `afterTool` observes one executed call, with `toolResultValue` as semantic
  JSON and `toolResultOutput` as selected text. Preexecution refusals skip it.
- `afterTurn` takes a `CompletedTurn -> Eff effects ()` handler. It runs
  once per completed live model round, including final answers, after
  synchronous results settle. Background work may still be running.
  Use `turnAgent` for the executing agent and `completedItems` for that
  round's activity. Recovery skips historical rounds.
  A self-message can wake an idle agent. See `exomonad-agent-spec` for a
  conditional reminder.

## Agent work

Create one idle child with `spawnSubagent context workspace
(defaultSpawnOptions currentModel actualSpec)`. The context is a captured `ForkCtx checkpoint`
or an explicit `FreshCtx prompt`. The workspace is `SameDir`, an opaque
`ExistingWorkspace` handle, or a `ForkWorktree` selected from a committed seed.
The options carry the actual typed `AgentSpec`, an explicit `Model modelFamily`,
instructions, an optional ordinary text label, lifetime, and limits. Each actor's
`currentModel` is its actor-local default selection: the fixed model and launch
effort. Later conversational effort changes do not rewrite this value.
`Exomonad.Models.primaryModel` is the root profile default. Construct other exact
catalog selections with `openAI`, `argon`, or `deepSeek`, using
`Exomonad.Models.catalogIdentity`, a catalog key, and that family's typed options.
A captured context requires `ForkAgent modelFamily`; a fresh context requires
`SpawnAgent modelFamily`. Capture with `checkpoint currentModel name`. Child model
operations default to none; request each required operation explicitly through
`spawnPermissions = modelPermissions [allowModelCall model, allowForkAgent model,
allowSpawnAgent model]` and include its family effect in the child's effects.
Runtime admission checks the exact model and effort for each requested grant.
Labels are
descriptive only; they do not identify actors, workspaces, or groups. `spawnLimits`
is an optional `SpawnLimits` record whose `maximumDescendantDepth` and
`maximumActiveDescendants` fields use opaque `DescendantDepth` and
`ActiveDescendants` quantities. Construct those quantities with
`descendantDepth` and `activeDescendants`; each accepts values from zero through
65,535, and zero forbids descendants. Active descendants include pending
admissions throughout the sponsored subtree. `Nothing` inherits the caller's
attenuated caps, including unbounded width; an explicit cap can only narrow them.

A successful spawn returns an idle `AgentRef`. It has not run inference. Its
first typed request or a human message activates it. A typed request supplies raw
input and request options. `request @Text agent rawInput defaultRequestOptions`
returns an `Either RequestError (Request Text)`; `requestWithProgress` also
returns an independent typed progress handle.

```haskell source=request
Right worker <- spawnSubagent (FreshCtx prompt) SameDir (defaultSpawnOptions currentModel spec)
Right pending <- request @Text worker input defaultRequestOptions
Right answer <- await (result pending)
display answer
```

Here `spec` is the actual typed `AgentSpec` that installs the child's tools and
effects. `@Text` selects the request's reply type, while `input :: Text` is its
raw input; `prompt` is also `Text`. Spawn and request default to actor
ownership. Returning a handle does not transfer ownership. A runtime scope is
an explicit delimiter; a resource joins it only when its options use
`InScope scope`.

`result request` projects a typed `Await` value. Use the single `await` operation
to observe it. `Await` supports ordinary functor, applicative, and traversal
composition; `eitherOf` chooses the first terminal branch, including failure,
while an all-branches wait requires each branch to succeed. Settlement projections
let collectors retain failures as values. Progress is an independent typed
observation. Scope results keep callback and cleanup outcomes separate. For
agent replies, compose these typed waits in one Haskell program instead of
issuing timed model yields to poll the request handles. Use `yield` to observe
the enclosing Haskell tool call if it is pending, or another pending outer
operation when that is the next result you need.

`spawnSubagent context workspace (defaultSpawnOptions currentModel actualSpec)` returns
`Either SpawnError AgentRef`. `request @Answer agent rawInput defaultRequestOptions`
returns `Either RequestError (Request Answer)`. `requestWithProgress @Progress
@Answer agent rawInput defaultRequestOptions` returns an `Either RequestError`
containing the request and an independent `Progress Progress` handle.
`result :: Request a -> Await a`; `await` observes an `Await` as either
`AwaitError` or its typed result.

Use `response :: Request a -> Await (ResponseResult a)` when the full result
matters: it retains the typed value together with its execution receipt and
worktree evidence. `settledResponse` returns the same result inside
`Either ResponseFailure`; `result` projects only its typed value, and
`settlement` projects the value while preserving `ResponseFailure`. An
`AwaitError` remains a separate failure of observation. In record actors,
`R.settlement request` is an event source for
`Either ResponseFailure (ResponseResult a)`.

The short request fence above shows only successful admission and reply. In the
example workspace's optional Project package,
[`Project.WorkflowExamples`](../../.exomonad/workspace/Project/WorkflowExamples.hs)
shows how `admitCandidates` retains admissions in `candidateAdmissions` and the
checkpoint-release outcome in `candidateCheckpointRelease`.
`awaitCandidates` returns either `CandidateObservationFailed AwaitError` or
`CandidateObservationReady` with every `CandidateSettlement`, including
`CandidateSpawnNotAdmitted`, `CandidateRequestNotAdmitted`,
`CandidateResponseUnavailable`, and `CandidateResponseReceived`. The last
contains a full `ResponseResult`; an authored `Blocked` outcome stays inside
its `responseValue`. `scopedCandidates` returns `ScopeOutcome CandidateRunReport`
with `runAdmissions` and `runObservation`, preserving body and cleanup outcomes
separately. `nextCandidateEvent` chooses between a terminal result and a
progress update. `AwaitError`, `ResponseFailure`, and an authored blocked result
remain distinct layers.

The workspace's `Project.Work.WorkspaceEffects` is a local alias of generated
`ActorEffects`. A task, prompt, or label does not select or narrow that installed
profile; the actual supplied `AgentSpec` and runtime grants determine the child's
tools and effects.

For Git project implementation and delivery, `exomonad-project-work` describes
an optional authored workflow for scaffolding, assigning ready work, reviewing
exact candidates, repairing, and integrating with checks. General exploration
and actor programming do not require project roles or group names. Check any declaration details not shown here with targeted introspection before using
them in a workspace.

## Compose commands and judgment

`Cmd.run` returns a retained result. Display it to inspect the outcome, cleanup,
stdout and stderr, including output from failed commands. Use `Cmd.stdout` when
a computation requires successful, complete stdout; it returns an explicit issue
otherwise. `J.ask` batches
judgments over supplied evidence; load `exomonad-jev` for composition. `me` is
lexically captured. `parentAgent` returns your supervisor, or `Nothing` for a
root. `sendMessage recipient text` addresses the chosen actor. `respond value`
settles the active typed request for its caller, who may differ from your supervisor.

Run a shell string with `Cmd.run (Cmd.bashCommand "git status --short")`;
`[bash|...|]` is a literal Bash quotation that constructs the same `Command`.
Use `Cmd.withArguments` to pass dynamic values as positional arguments.

```haskell source=command
result <- Cmd.run (Cmd.bashCommand "git status --short")
display result
```

`Cmd.run command = Cmd.start command >>= Cmd.await` preserves the continuation until terminal
completion, including nonzero exits. `Cmd.observe` returns bounded status normally;
observation never detaches. Default starts are invocation-owned. Use
`Cmd.background` for an actor-owned start with completion notice, or `Cmd.detach`
to transfer an existing owned job explicitly. Reads never rerun commands;
outcome, output completeness and cleanup remain separate facts.
Reports omit source provenance unless requested. Wrap a command in
`Cmd.withSource` when its report needs the starting directory, Git revision and
dirty state; this runs a separate admitted source probe before the command.
Ordinary `Cmd.run`, `Cmd.start` and `Cmd.background` avoid that extra process.
The direct `bash` tool's `background: true` path requests source capture for its
completion notice, so it runs the extra probe; `Cmd.background` does so only when
the command is wrapped in `Cmd.withSource`.

For retained command-evidence composition see the compiled
`.exomonad/workspace/checks/background-command-example.hs`. Record-actor handlers
remain serialized while suspended: never await their own mailbox's next handler.

`R.attach` connects a later operation to an Event sink from `R.self`.
Handle refusal and retain cleanup; see `exomonad-define-actors`.

## Discover missing information

Start with this guide and assignment. Projects created by this version of
`exomonad new` install topic guides under `.exomonad/guides/` and skills under
`.exomonad/workspace/skills/<name>/SKILL.md`. Read them when workspace files are accessible.

When the admitted notebook lists `Introspection`, use qualified
`Tidepool.Introspection.info` and `Tidepool.Introspection.typeOf` to inspect a
name's structured declaration or canonical type. A `NameQuery` carries a scope
(`CurrentScope` or `PublicModule "Project.Work"`), a namespace (`AnyName`,
`ValueName`, `TypeName`, or `ConstructorName`), and the name.
`currentScopeView` observes the current view's provenance, `scopeBindings`
enumerates one admitted scope's published value bindings, `rowFit` observes an
identifier's fit against the executing actor's row, and `typeOfExpression` or
`typeSearch` runs compiled probes. Prefer `info` or `typeOf` for a named
function's polymorphic signature; an expression probe may require concrete
effect and result types. Bind an effectful query with `<-`, then display its
result. `scopeBindings` reports the binding count of
that admitted scope in `refsObserved` and may truncate `refs` at
`refsLimit`; `typeSearch` stops at its limit, so a count equal to the limit is
a lower bound. Enumerating a public module's exports is deliberately absent
from this surface until the non-compiling world query is wired. A no-match
result covers the attempted query; it does not establish that the capability
is absent. Inspect close candidates, qualify the name, or query the owning
module with `info`.

```haskell source=introspection
import qualified Tidepool.Introspection as Introspection
detail <- Introspection.info
  (Introspection.inModule "Tidepool.Actors.Exomonad" "requestWithReplyTool")
display (show detail)
```

The fence above is the compiled `info` example. The five query verbs
(`currentScopeView`, `rowFit`, `typeOfExpression`, `typeSearch`, `scopeBindings`)
are compiled in the `IntrospectionFrontDoor` prepared fixture. The toolchain
prepared-fixture test executes the fixture's `result` entry, so this is
artifact execution evidence, not a published fence; the `frontDoor` function
itself is compiled but not invoked.

Effect names are not module names:

| Admitted effect | Operation in `Tidepool.Effects.Core` | Reads |
|---|---|---|
| `FsRead` | `readFile` | Workspace file text, with typed `FsError` failure |
| `Source` | `readSourceModule` | A module in the request's captured source generation, returning revision identity and source text |

`Tidepool.Source.sourceLines` selects lines from a retained source result;
`Tidepool.Actor.Source` owns record-actor event sources. For checked file
updates, the existing compiled recipe
`.exomonad/workspace/checks/file-snapshot-example.hs` uses `Tidepool.File`.
The scaffolded `.exomonad/guides/workbench.md` describes the notebook and its retained results. `polymorphic`
inspection results need call-site constraints; `unknown` results need type
information. `status` offers `summary`,
`detailed`, `watches`, `recovery`, `lineage`, `trace` and `bindings` without
compiling a cell.

Examples cite tested fixtures, not current-workspace proof. Follow an exact
locator for omitted code; never execute truncated examples.
