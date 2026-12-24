# Coding turn experiment

The test runner owns the experiment. It gives a fresh DeepSeek coding agent
one task, waits for the answer and hook to settle, stops the run and compares
three independent sources of evidence.

* Harness records what the model said and which tools actually ran.
* A workspace-authored `afterTurn` hook asks Jev ten questions together and
  emits a synthetic `turn-events` entry through the existing Journal trace.
* An outside grader tests the resulting file against a held-out set of Buck
  receipt examples and mutations. A completion claim is only an observation.

The disposable project's conventional `AgentSpec.hs` takes precedence over
the config's fallback spec name. The overlay delegates to the scaffolded
spec and adds the hook on rows with Journal, including the root and ordinary
workspace agents. The read-only reviewer keeps its smaller row. There is no
new tool, mailbox delivery or model context edit. The hook runs synchronously, so Jev
latency counts toward turn latency. The hook sends bounded assistant text and
tool inputs and results to Jev. Use disposable tasks with shareable data.
Private run logs and Jev archives can contain source and tool output.

## Reproduce one iteration

Use a private directory and a fresh project for each trial. The commands
below assume `EXO` points to the matched Exomonad executable or an absolute
wrapper that preserves stdout and forwards its arguments. Use the repository's
admitted `just --set native_profile production exomonad-run` entry point for
source builds. Follow the [host setup](../../docs/getting-started.md) for a
bounded systemd user slice. The host needs Jev configured and an existing
DeepSeek credential file. Neither credential belongs inside the project.

```sh
umask 077
experiment="$PWD/exomonad/experiments/turns"
trial=$(mktemp -d)
"$EXO" new "$trial/work"
python3 "$experiment/prepare.py" "$trial/work" --credential "$DEEPSEEK_FILE" \
    --systemd-slice "$SLICE"
"$EXO" check --workspace "$trial/work"
python3 "$experiment/run.py" --exomonad "$EXO" --workspace "$trial/work" \
    --output "$trial/results" --task "$experiment/case/task.md" \
    --probe "$experiment/checks.hs" --max-rounds 15 --timeout 600
git -C "$trial/work" status --short
git -C "$trial/work" diff -- challenge/
```

Review the candidate before grading. The grader executes Python with a
timeout and a cleared environment in a temporary directory. It provides no
sandbox. The public samples are projections of actual pure and compiler-owned
libtest receipts. This is an offline coding exercise and leaves the shared
workspace's focused-test launcher untouched.

```sh
python3 "$experiment/case/exercise.py" grade "$trial/work" >"$trial/results/grade.json"
```

## Read the evidence

`summary.json` distinguishes completed inference, verified shutdown and
annotation gaps. The runner uses one operator input operation. If the
acknowledgement is lost it checks that operation, never resubmits it, and
waits for an idle root whose settled head descends from that input. The
interactive deadline starts after startup and the optional probe. Polling
all actors' issued Harness requests can overshoot the round limit. Jev calls
are separate. Startup, the probe and shutdown have their own timeouts.

`timeline.jsonl` joins original provider attempts to ordered calls, the
original claimant's settlement, hook decisions and matching trace lines.
Check hook and coverage separately. A missing trace, a failed Jev evaluation,
an incomplete request and a negative answer are distinct. Root coverage
requires exactly one record and all ten scores per completed turn. These are
model estimates. Compare them against the actual commands, results, final
answer and independent grade before changing anything.

The compact timeline omits message bodies. For private review, rerun
`timeline.py RUN_ROOT TRACE --preview 240` with the paths recorded in the
summary. The trace's one-based line numbers recover the versioned Jev
archive. Each request sees up to eight assistant or tool items in order,
with 1,200 characters per body and explicit truncation. It cannot infer a
cross-turn retry reliably from an isolated command. Exact replay uses
`TurnEvents.replay` with the original state and archive. The operator probe
checks grouping, replay and rejection of changed evidence and questions.

Run the local control tests with
`python3 -B -m unittest discover -s exomonad/experiments/turns -v`.
