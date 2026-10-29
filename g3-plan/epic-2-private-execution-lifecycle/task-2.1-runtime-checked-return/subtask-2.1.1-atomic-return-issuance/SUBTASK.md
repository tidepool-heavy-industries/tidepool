# Subtask 2.1.1 — Preserve the exact checked-return issuer

Status: bounded joined foundation; no new wholesale migration dispatched.
Parent: [runtime contract](../TASK.md).

Runtime admission/source owners issue the selected item's return authority at
their actual transition. Preserve failure atomicity, exact identity and existing
proof-authenticated retirement semantics. A hole string or observer cannot issue
permission. Never mutate another reservation or already committed progress while
handling a refusal. Keep callbacks/destructors outside authority locks.

The core needs ordinary return, source-reload refusal, exact stale/foreign
refusal and no new tail/after_tool from cancellation. Use the existing production
constructors and inspect the real owner. Any change requires a bounded core
counterexample and affected caller verification; the prior proposed global
return-grant migration is not a prerequisite for delivery.
