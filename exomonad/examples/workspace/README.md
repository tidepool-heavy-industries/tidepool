# Example Exomonad workspace

This directory owns the project scaffold: the agent specification, prompts,
workbench guide and pinned Jev flake. `exomonad new <path>` writes these files,
generates the project configuration and installs the recorded shared workspace
under `.exomonad/workspace`. Use that generated project with
`exomonad check --workspace <path>`; add `--recipes` to execute its configured
checks.

The project files (agent spec, prompts and workbench guide) come from this
template. Generic Haskell modules and skills come from the committed
`.exomonad/workspace` Gitlink, retained in the release's original Git bundle.
To ship a generic skill change, commit it in `exomonad-default-workspace`, then
update this repository's Gitlink. Regenerate the native graph with
`scripts/buck2-first-party.py` to record that Gitlink in
`build/native-workspace-gitlink.json`. Publish the workspace commit before
publishing its parent pin. The native skill-discovery and scaffold controls read
the actual declared bundle; edits to this example's skill tree alone do not
change newly installed workspaces. The shared modules, configuration, recipes
and recipe data used by native tests come from that same recorded commit.

## Typed tools

[`AgentSpec.hs`](.exomonad/AgentSpec.hs) composes the records in
[`Project/Tools.hs`](../../../.exomonad/workspace/Project/Tools.hs). The shell record uses
[`Project/Shell.hs`](../../../.exomonad/workspace/Project/Shell.hs) to present typed command
observations and retained output. These presenters are part of their tools.
Every installed function tool chooses its model-facing text explicitly:
`presentWith id` for `Text`, `presentWith presentJson` for JSON, or
`presentWith presentDisplay` for an existing `Display` rendering.

The spec has no blanket after-tool monitor. Execution owners use the
[recursive-work procedure](.exomonad/RECURSIVE-WORK.md): scaffold a shared boundary,
admit ready children, integrate checked results and repeat locally. The installed
routing and review actors handle ordinary progress, questions and bounded repair.
Task-specific semantic decisions have explicit inputs and bounded effects.

The installed [workspace skills](../../../.exomonad/workspace/skills/) describe
the shared interfaces. Its [check modules](../../../.exomonad/workspace/Project/Checks.hs)
and [configuration](../../../.exomonad/workspace/config.toml) define the shared
checks. Local project configuration selects which recipes run with `--recipes`.
