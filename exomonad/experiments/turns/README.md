# Coding with S1 cartridges

Each cartridge is a Haskell module of specific questions an experienced
reviewer might ask. The harness observes each completed response through
`afterTurn`. It contributes a synthetic `turn-events` entry to the existing
Journal trace. The hook sends no message and adds no tools or context edits.
An agent can still read workspace logs through its existing tools.
The hook is synchronous, so its work counts towards turn latency.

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
its original `AgentSpec`, adding observations on rows with Journal. A reviewer
without that effect retains its ordinary tools and smaller effect row.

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

One Jev call covers all selected questions. The supplied cartridges ask
about assignment constraints only with visible instructions, report quality
only with assistant prose and the code diff only with tracked changes.
An omitted question has no score. For example, an argument rejected before
a command starts can trigger `exomonad_dispatch_refused`. A later correction
can trigger `exomonad_dispatch_repair`. Check both calls and their results
before deciding what to change in the harness.

Use shareable tasks in private, disposable workspaces. Jev sees excerpts of
the instructions, assistant text, commands, results and code changes.
Archives and run logs may contain source and command output. Keep credentials
outside the checkout.

## Run a task

Use the [host setup](../../docs/getting-started.md) and a bounded systemd
user slice. The host needs Jev configured and an existing DeepSeek credential
file. `EXO` is the absolute path to the matched Exomonad executable or a
wrapper preserving stdout and forwarding arguments. Source builds use the
repository's admitted `just --set native_profile production exomonad-run`
entry point.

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

For a standalone example, pass `--example` to `prepare.py` and use
`case/task.md` for the task. Review the candidate before running
`python3 "$experiment/case/exercise.py" grade "$trial/work"`. This runs Python
in a temporary directory with a timeout and cleared environment. It provides
no sandbox.

## Follow the work

The runner submits once, checks the same operation if acknowledgement is
lost and waits for an idle root with a settled head descended from that
input. The interactive deadline starts after startup and the optional
operator probe. Polling issued Harness requests across all actors can
overshoot the round limit. Jev calls are separate.

`summary.json` separates task completion, verified shutdown and annotation
gaps. Read `timeline.jsonl` for original provider requests, ordered calls,
tool settlement, hook decisions and named probabilities. Inspect interesting
turns against the actual task and diff. A judgment is a lead, never a test
receipt. Use `timeline.py RUN_ROOT TRACE --preview 240` with the paths from
the summary for private, bounded previews.

The v2 event replaces the fixed v1 question set and redundant score map.
Use the matching earlier reader for historical v1 traces. Trace line numbers
locate the full exchange. A failed observation can have `recorded=true`
when Jev recorded a request before the failure. Only `coverage=ok` supplies
scores. `TurnEvents.replay` checks the original state and
archive against the selected questions without a provider call. Changing
the questions requires a fresh judgment.

Run the local regression tests with
`python3 -B -m unittest discover -s exomonad/experiments/turns -v`.
