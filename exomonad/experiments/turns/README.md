# Coding with S1 cartridges

Each cartridge is a Haskell module of specific questions an experienced
reviewer might ask. The harness observes each completed response through
`afterTurn`. It contributes a synthetic `turn-events` entry to the existing
Journal trace. A follow-up can use the mailbox to suggest a better way to
read source or flag a repeated obstacle. A separate `afterTool` hook can
attach short advice to a successful shell result.
An agent can still read workspace logs through its existing tools.
Both hooks are synchronous and count towards turn latency.

## Work in the notebook

The lead and each worker get one persistent `haskell` tool. It runs cells
in order with context edits. Use the same tool to try a pure predicate,
fork work, or revise the next model context. Independent actors can still
work in parallel.

For one assignment, `run.py` starts and stops the trial. For several rounds,
run `exomonad init --no-attach` once in the prepared workspace. Send each
assignment to the same lead with
[operator input](../../docs/operator-http.md#local-model-input). Have the lead
review and merge the workers' commits, then fork the next batch from the new
HEAD. Ordinary project merges need no reload. Finish the session with
`exomonad stop --run-id RUN`.

`prepare.py` copies the trial modules into `.exomonad`. To try a change to
`exomonad/experiments/turns/Browse.hs`, for example, copy the reviewed file
to `.exomonad/Browse.hs` and ask the lead to call its synchronous `reload`.
Active dependent work or a changed tool surface can block reload by default.
Inspect the receipt before retrying. A changed source selection preserves
the conversation but starts a fresh notebook. Have the lead import the
module again and check the new behavior in its own notebook.

## Read source in slots

The trial overlays `Project.Tools` in the first source root. It adds `browse` and `recall_page`
to the shell, notebook, review and reload tools. The shared submodule stays
at its original revision. A slot is a name chosen by the actor for a page
it wants to keep in view. For example, use `implementation` and `test` while
checking an assertion against its implementation.

A successful read of a new range in the same slot can replace earlier
page results with their locations and retained operation references. The
read and the context edit run in an ordinary synchronous Haskell tool.
The edit takes effect at successful settlement. Both page tools run in
response order, so a recall and a new read in the same response see a
consistent sequence. Other tools can still be in flight. Only editable,
identifiable earlier results in recent history are candidates. Failed reads leave the earlier page in place.
The original result is historical evidence even if the file later changes.
The actor can read the current file again with `browse` or retrieve the
earlier contents by passing the reference object in the marker directly to
`recall_page`. This calls `inspectResult` and checks the original receipt.
Recall leaves the current slot alone.

Check the next issued provider request to see what the actor actually
received. A staging message alone proves little. Compare input and cached
tokens across that edit. Replacing an early result can cost more uncached
input even when the new request is smaller.

## Teach the harness a heuristic

Edit the list in the relevant module under `Cartridges/`. Pick a unique
lowercase snake_case name. Ask about one recognizable situation and name
the evidence. For example, `masked_failure` asks whether a later successful
command concealed an earlier failure in the same shell invocation. A zero
exit code by itself cannot settle that question.

* **Engineering** covers diagnosis, repair, verification and completion.
* **Tidepool** covers ownership, provenance, typed state and repeated work.
* **Exomonad** covers notebook use, command lifecycle and coordination.

Select or compose modules in `Cartridges.hs` before preparing the next task.
The project prefix keeps local names distinct. Keep at least one question
applicable on every turn. Update the named examples in the optional
`checks.hs` probe if you remove one of the groups it exercises.
The installer copies the source tree to the disposable workspace. The compiled spec wraps
its original `AgentSpec`, installing both hooks on rows with Journal. A reviewer
without that effect skips both hooks. All profiles share the project tool record.

`TurnContext` assembles the state once for the whole Jev query.

* `current` comes directly from the hook. Call identities pair results before
  clipping. An absent result can mean background work is still in flight.
* `previous` comes from one `reflect 32` read, enough to keep the first
  instruction in view for a typical 25-round task. Only the last six
  completed responses before the exact request ID go into the query.
  `instructions` contains the last two visible user messages through that
  request. Older instructions can fall out of the window. The `history` field
  distinguishes a missing anchor, an unbound conversation and a failed read.
* `changes` is a bounded excerpt of the current tracked Git diff from HEAD.
  This is cumulative across the task. It excludes the harness directory and
  untracked files. An unavailable diff is null. When a task is about a
  new file and its diff matters, commit an empty file at that path in the
  disposable starting point.

One grouped Jev call covers the first pass. The supplied cartridges ask
about assignment constraints only with visible instructions, report quality
only with assistant prose and the code diff only with tracked changes.
Notebook questions require a visible notebook call in the current turn.
The selector also recognizes `haskell_sync` in recordings from the shared
workbench. Mentions in prose, arguments and results don't count. Check-result
questions require a paired tool result. A diff describes the patch so far. Credit a
particular turn with an edit only if its own calls support that attribution.
An omitted question has no score. For example, an argument rejected before
a command starts can trigger `exomonad_dispatch_refused`. A later correction
can trigger `exomonad_dispatch_repair`. Check both calls and their results
before deciding what to change in the harness.

## Ask a follow-up when the evidence warrants it

`Cartridges.Review` asks whether the agent is examining test coverage or
making several attempts to answer the same question. With shell results in
both the latest turn and recent history it also asks whether the agent is
paging through source. A score of at least 0.8 buys a closer look. This
allows productive work through. The second pass asks about both risk and
progress, such as a repeated diagnostic versus a newly isolated cause.

The hook records the selected `review_labels` in `turn-events` before asking
the follow-up. Empty means skip. Otherwise the selected topics share a
single `turn-review` call and Journal entry with the same request key. Both
passes use the same reflection and diff. The review gets up to 1,400
characters per earlier excerpt and 3,600 per current excerpt, up from 320
and 1,200 in the first pass. Check the truncation flags. The extra room is
for reading an assertion beside its inputs or comparing two diagnostics.

The coverage topic only records evidence. On a continuing turn, the
repetition topic can advise a different approach. It requires strong
evidence (at least 0.8) of the same obstacle and its first recurrence in
view. Evidence of a new fact or a survey of different targets must be weak
(at most 0.2 for each). Missing answers cannot clear those checks.

On the first pair of broad source reads in view, the survey topic can remind
the agent about `browse` and `recall_page`. Both pages must show code and
the agent must be moving on. A side-by-side comparison, an existing slot
or a reason to prefer the shell suppresses that advice. An unresolved
repeated obstacle takes priority.

With strong evidence of a guess, the agent gets a reminder to check the
definition. A decision beyond the assignment takes priority. The hook alerts
the parent if one exists, or asks the root to name the missing choice.
This uses ordinary mailbox delivery. A `turn-guidance` entry records the
request, target and admission outcome. Check subsequent issued requests for
presentation. The agent continues working and the hook never sends on a
finishing turn. The first recurrence is a judgment over a rolling window,
so a longer task may see another reminder.

## Carry a review into the next task

Read the patch, reproduce the failure independently and compare the timeline
with the commands that actually ran. Turn a concrete review comment into a
small change for the next workspace. A missing regression belongs in the
project tests. A judgment that needs context can become a Jev question.
For example, a path test can succeed after opening the wrong database. Put
a valid second database at the ambiguous path and check the selected identity.

For a claim about missing coverage, separate “does a test use these bytes?”
from “what would make that test fail?” A table of malformed paths might
already contain the proposed input and accept any parse error. Search the
exact input and inspect the assertion before adding a duplicate case.

This distinction also suggests a way to compose questions. First ask whether
the agent is about to claim a case is absent. On a positive answer, use the
specific input to find candidate tests, then ask about the assertions with
those excerpts in view. A clipped turn history alone cannot establish absence.
That follow-up belongs in the project policy if repeated reviews justify it.

For an intervention, edit `Cartridges/Advice.hs`. The base tool hook gets
first choice, including any selection made with `focus`. Only an unchanged
result from a multiline Bash script with complete, clean, successful command
facts can reach `Project.Watchdog.watchWith`. Its own short-output gate can
still skip a quiet Python script that writes a file. The aim is to sample
opportunities for feedback. It does not detect every edit. When consulted,
Jev judges the condition and whether the evidence positively supports it.
This is a separate request from the turn archive. Advice is derived text
beside the original result. It cannot block an action or establish that a
test passed. Review what the next turn could see before keeping a hint.
Remove a hint that repeatedly distracts or merely restates the assignment.

Use shareable tasks in private, disposable workspaces. The turn query sends
Jev excerpts of instructions, assistant text, commands, results and code
changes. The watchdog supplies full current and recent tool arguments and
bounded result text.
Archives and run logs may contain source and command output. Keep credentials
outside the checkout.

## Run a task

Use the [host setup](../../docs/getting-started.md) and a bounded systemd
user slice. The host needs Jev configured and an existing DeepSeek credential
file. `EXO` is the absolute path to the matched Exomonad executable or a
wrapper preserving stdout and forwarding arguments. Source builds use the
repository's admitted `just exomonad-run`
entry point. After a successful init, the runner uses the run’s retained
executable for the probe, operator input, cleanup and evidence. An interrupted
init still uses the launcher to stop the session by its recorded run ID.

```sh
umask 077
experiment="$PWD/exomonad/experiments/turns"
trial=$(mktemp -d)
"$EXO" new "$trial/work"
python3 "$experiment/prepare.py" "$trial/work" --credential "$DEEPSEEK_FILE" \
    --systemd-slice "$SLICE"
# Add the task's sources and commit the starting point in the disposable project.
"$EXO" check --workspace "$trial/work"
python3 -B "$experiment/run.py" --exomonad "$EXO" --workspace "$trial/work" \
    --output "$trial/results" --task "$TASK_FILE" \
    --probe "$experiment/checks.hs" --max-rounds 25 --timeout 900
git -C "$trial/work" status --short
git -C "$trial/work" diff
```

For a task in Tidepool itself, start each job from the last **reviewed**
commit. Use a disposable full clone with the pinned submodule initialized
and no push remote. Keep its history, flake and shared workspace intact.
Generate the default scaffold separately with the matched `exomonad new`.
Copy only its `.exomonad/{AgentSpec.hs,config.toml,prompts,guides}` into the
clone and commit locally before `prepare.py`. Record both the source commit
and the prepared HEAD. Give the agent both IDs and name the source files
that define the task. The private installed hook can differ from the checked-in
example while you iterate. Keep that overlay out of the patch you integrate.
Compare against the prepared HEAD and inspect untracked files.
Run the actual project checks in an admitted checkout after reviewing
the candidate. Give the actor the same division of responsibilities so a
missing build environment does not send it looking for another test runner.

For a standalone example, pass `--example` to `prepare.py` and use
`case/task.md` for the task. Review the candidate before running
`python3 "$experiment/case/exercise.py" grade "$trial/work"`. This runs Python
in a temporary directory with a timeout and cleared environment. It provides
no sandbox.

## Split a change across checkouts

Give the lead a question that benefits from shared reasoning and independent
edits. For example, decide which parts of the source checkout each worktree
operation must preserve, then assign one test file per worker. Have the lead
settle the common invariant before capturing its context. Give each worker
the prepared commit, its own paths, a local check and a reason to report
a blocker. A captured worker has the lead's earlier conversation too.

The trial supplies `Project.Forks`. Its `forkTasks` uses each task's source
commit as the base of a separate worktree and delegates the batch to
`Project.WorkflowExamples.admitCandidates`. One checkpoint serves the whole
batch. The provider allows seven concurrent inferences so six workers can
run while the lead continues. The lead can inspect admission and checkpoint
release separately, then use `awaitCandidates` on the original admissions.

For a one-file split, bind the prepared commit as `base` and write the common
contract once. The `joined` recipe builds its task list in a pure notebook
item before launching the batch in the next item.

```haskell
let job (path, goal) = task path goal [path] "Commit only the assigned file and respond with its candidate." base
```

Map `job` over the assignments. Check for repeated paths and missing work
before you call `forkTasks`. The task already conveys the path and source to
each worker. Keeping the lead's survey short also keeps every capture small.

For an implementation and an independent test, agree on the public entry
point and observable behavior before forking. Leave the examples, oracle
and algorithm to the respective writers. Keep their drafts separate until
both commits arrive. Worktrees share Git refs, so this takes cooperation.
Run the test commit against the starting point and the proposed fix. If
integration changes a test, compare its assertions with the submitted tree.
The `coverage_bypass` question flags a switch from observing a result to
calling an internal helper directly. `coverage_masked` asks whether two
independent failures could each satisfy the same rejection assertion.
Try removing one cause at a time before drawing a conclusion.

After committing, a worker can use `candidateHere` to get the commit from
its own bound checkout. Pass the checks it actually ran and the checks
still owed. Each worker must settle its request with `respond`. Ending a
turn with prose leaves that request open. The worker's claim and the
checkout observed at submission are separate evidence.

After `import Project.Forks`, collect the batch without dropping a refusal.

```haskell
observed <- awaitCandidates (candidateAdmissions batch)
let report = reviewSubmissions observed
```

Only `ReadyForReview` clears the batch for diff review. Match each
`Submitted job worker receipt` against the original assignments in order.
The commit in `responseValue receipt` differs from the task's source and
matches the clean checkout observed at submission. Check its parent, paths
and diff before merging.

`IncompleteBatch` keeps every problem alongside the usable replies, each
in task order. Resolve the failures before treating the batch as complete.
`ObservationFailed` carries the await error. Keep the original admissions
so you can inspect the outstanding requests without spawning another batch.

Exercise both outcomes without inference.

```sh
"$EXO" check --workspace "$trial/work" --recipe Project.ForkChecks.mixed
"$EXO" check --workspace "$trial/work" --recipe Project.ForkChecks.joined
```

`mixed` keeps the submitted commit visible alongside a missing commit, a
stopped worker and a typed blocker. It replays each failure alone and beside
a valid submission so one refusal cannot hide a missing check. It also pairs
the workers' claims with the recorded checkouts to distinguish a blocker,
a mismatched commit and uncommitted edits.

`joined` records the finalized worktrees before the first reply, then
receives six submissions in reverse order. It checks that every response
came from a distinct recorded checkout and verifies assignments, commits,
merge parents and final file entries.

For a live assignment, review each candidate against its submission evidence
and inspect the actual diff. When accepted commits are disjoint and share
a base, a Git octopus merge can join them. Verify the parents and compare
the resulting tree with the union of the approved changes before taking
the patch back to the source checkout.

## Follow the work

The runner submits once and checks the same operation if acknowledgement is
lost. Once the root's settled head descends from that input, the runner
checks all workspace agents for pending inference, undelivered inputs and
unfinished rounds. It reads active and queued typed requests through the
operator graph, then checks that the same heads and input counts are still
settled. A worker may stay live for another assignment.

This observation covers a fresh, single-assignment run. Finish background
jobs and timers inside the assignment. No observation can exclude work
scheduled for later. The lead should inspect typed outcomes before finishing.
A settled reply can report a blocker or a candidate that still needs review.
The interactive deadline starts after startup and the optional operator probe.
Polling issued Harness requests across all actors can overshoot the round
limit. Jev calls are separate.

`summary.json` separates task completion, verified shutdown and annotation
gaps. Read `timeline.jsonl` for original provider requests, ordered calls,
tool settlement, hook decisions and named probabilities. Inspect interesting
turns against the actual task and diff. A judgment is a lead, never a test
receipt. Use `timeline.py RUN_ROOT TRACE --preview 240` with the paths from
the summary for private, bounded previews.

Use `response.transport` to see the requested and returned model, reasoning
effort, dispatch, end condition and timing. Total time includes queue time.
For a dispatched response with a positive body duration and a usable completion
time, `stream` is the approximate half-open interval
`[completion - body_elapsed_ms, completion)` in Unix milliseconds.
`response.overlaps` lists the request IDs of other measured streams active
during that interval. Look up those rows for the actors, incarnations and
bounds. These intervals describe observed streaming. GPU time is unknown.

The `streams` field on stderr counts requests with usable intervals
(`measured`) and without them (`unmeasured`). `peak` counts simultaneous
requests, even when several have identical intervals. `union_ms` counts
wall time covered by at least one stream, `overlap_ms` counts time covered
by at least two, and `total_ms` adds up individual durations. With no
measurements only `unmeasured` can be nonzero.

For example, two streams from 0 to 100 ms and a third from 50 to 150 ms
give `peak=3`, `union_ms=150`, `overlap_ms=100` and `total_ms=300`. The
50 ms shared by all three count once toward overlap.

`response.usage` reports input, cached, output and reasoning tokens from
Harness usage events. Reasoning is part of output. An unreported total can
still have individual counters. Zero is a measurement and null is unknown.
A transport event alone cannot establish usage.

The reader projects v3 transport and usage events independently by request ID.
A missing event leaves that projection `missing`. Multiple events are
`ambiguous`. A malformed event makes the projection `invalid` with an
`invalid_count`, even if another event is valid. In those last two cases
valid alternatives remain in `attempts` or `observations`. The timeline
keeps one row per inference and excludes ambiguous intervals from overlaps.

Each timeline row has a separate `review` with its own trace lines, coverage,
scores and failure. A legacy primary lacks a review selection. An empty
selection means `skipped`. For a selected review, the reader checks the
request, actor, incarnation, disposition and ordered labels against the
validated primary. A missing, failed, duplicate or invalid review leaves
primary scores intact and counts as a gap on any completed turn. Use the
instrumented spec for every model agent whose work enters this experiment.
The reader never infers which questions should have fired from the scores.

The v2 event replaces the fixed v1 question set and redundant score map.
Use the matching earlier reader for historical v1 traces. Trace line numbers
locate the full exchange. A failed observation can have `recorded=true`
when Jev recorded a request before the failure. Only `coverage=ok` supplies
scores. Rebuild the first plan with `TurnEvents.plan` on its archived state
and pass that plan and archive to `TurnEvents.replay`. Select topics from
those scores with `Review.select`. Rebuild the second plan with
`TurnEvents.reviewPlan` on those topics and the second archive’s state.
Replay checks the exact questions and evidence without a provider call.
Changed questions require a fresh judgment.

Run the local regression tests with
`python3 -B -m unittest discover -s exomonad/experiments/turns -v`.
