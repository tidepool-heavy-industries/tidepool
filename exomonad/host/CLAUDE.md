# exomonad-host — Exomonad runtime composition

This package owns the Exomonad host, provider integration and operator interfaces.
`exomonad-cli` owns the `exomonad` binary. `exomonad-node` owns the retained-view
command protocol and its `exomonad-view-helper` binary.
`src/exomonad.rs` owns CLI/project defaults, tmux startup and environment
forwarding. `src/actor_host.rs` composes the actor runtime, worktrees, provider
attachment and hosted workbench. Provider transport belongs to the pinned
Harness runtime; actor identity and authority belong to `exomonad-actor`;
compilation and machine sessions belong to `tidepool-runtime`.

`exomonad-model-turn` owns the retained model service. The host selects the
transport and enforces actor grants. `exomonad-run-state` owns status and trace
records shared with the independent `exomonad-run-map` reader.

`exomonad-assets` embeds actor Haskell, prompts, scaffold defaults and browser
source provenance. `exomonad-workspace` validates and captures authored inputs.
The `tidepool` facade supplies its build-owned stdlib. `tidepool-toolchain` owns
source-bundle emission, materialization and validation. Development identity
covers the ordered pair of stdlib and actor roots; source capture must validate
both against the exact build-owned identity.

Fresh startup captures configuration, prompts and ordered source roots into its
run. `FrozenWorkspace::capture` owns fresh admission; `reopen` requires the
retained selection and never substitutes current project files. Lost accepted
source or compiled originals refuse recovery. The source service owns explicit
reload publication separately from boot selection.

Validate authored browser policy before admitting run resources or issuing its
compiler. Keep static origin/authentication-reference checks separate from
run-time asset, credential and network observations; the host revalidates its
captured concrete inputs before serving requests.

Workspace capture, inspection and drift exclude the exact `.exomonad/state`
tree used for durable memory. Other authored directories named `state` remain
inputs. Keep accepted source, installed tools and shared writable files distinct.

Native Codex goals are unavailable to every actor. Preserve explicit effort
selection and the shared prompt prefix. Context publication, integration,
delivery and recipient incorporation are separate outcomes; unavailable or
unconfirmed evidence must remain visible. Use the provider owner's tracing
for cache diagnostics.

Intentional host drain and successful resource cleanup are separate outcomes.
The host publishes an immutable receipt for its exact issued generation before
using the dedicated expected process exit. Systemd accepts that exit without
crash/OOM failure coupling. Natural application completion publishes the same
generation receipt with a distinct reason and retains process exit zero.
A root-preparation failure before forest admission records the joined browser shutdown,
compiler settlement and host lease release for its own epoch. The startup cause
remains a failure. A host run that fails after admission records its observed forest
and application cleanup with the `host_run_failed` termination reason. The original
failure remains its process outcome. During an intentional stop, a retained failure
is recorded as `intentional_drain_failed` and keeps the expected drain process exit.
Schema 1 retains earlier termination reasons,
and readers refuse reasons they do not recognize.
Canonical stop still validates the receipt, physical
host lease release and compiler retirement independently. Retained actor cleanup
keeps the final stop result failed while independent eligible owners settle.
Optional resource-observation publication failure joins that aggregate after
authenticated compiler selection; it never prevents independent cleanup.
Missing receipts, failed publication and lost compiler owners never become
success through process absence. Host restart may issue a fresh owner after
the exact selected service reports confirmed resource retirement, even when
execution failed. Canonical stop records that failure as `compiler_service`
and independently records `compiler_retirement` before releasing the compiler
controller and run slice. The prior owner keeps its original failure report.

Startup observation carries the supervisor-selected root and its terminal result
independently of browser attachment. The graph and exact retirement event feed
the same snapshot owner. Root terminals are sticky for that incarnation; only
explicit root replacement resets readiness. Persist the initial watch snapshot
as well as changes, and check the latest selection before admitting queued
readiness. A matching root terminal before readiness remains the typed primary
startup cause through host exit and cleanup settlement.
