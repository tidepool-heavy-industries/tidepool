# Subtask 2.1.2 — Preserve helper and callback custody

Status: existing delayed-child/checkpoint controls joined; core joined histories
remain required. Parent: [runtime contract](../TASK.md).

The root owns checked completion. A child or callback borrows its actual issued
identity and backing through spawn, suspension, return and later use; it does not
copy affine root completion or rediscover authority from the ambient active item.
Synchronous and independently continuing child lifetimes remain distinct.

Preserve the existing token/checkpoint and source backing needed by real helpers,
typed requests and published callbacks. Shared-machine mode remains the production
default. Releasing one actor's roots cannot destroy a legitimate retained callback.

Acceptance exercises helper start/finish, a child completing after its parent turn,
and callback invocation after publication followed by failed suffix. Include exact
stale/foreign refusal. These controls do not qualify final session removal or
justify a dedicated-mode rewrite; broader lifetime optimization is deferred.
