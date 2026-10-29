# Subtask 3.3.1 — Retain local run inputs and verify strict reopen

Status: source-only implementation/qualification pending. The path retains its
historical name; portable frozen-bundle qualification is deferred.
Parent: [Task 3.3](../TASK.md).

Verify the existing run owner's fresh capture and strict reopen separately.
Fresh startup automatically compiles captured sources; same-run reopen must refuse
missing/changed/inaccessible retained inputs without recapturing current workspace
or reconstructing authority from ambient paths. Validate before stopping a live
host. Preserve durable memory, runtime Originals, exact source facts and admitted
reload as a separate operation.

Issue the compiler-service declaration only after final run/bin copies. Follow all
production consumers of retained binaries, library inputs, assets and tools; keep
run-owned Nix closure roots independent of compiler-service epoch roots. Verify
partial failure, epoch replacement, missing retention, final retirement and late
refusal through actual owners. A hash or a cache hit alone is not lifetime retention.

Use the parent's pass/fail histories and existing counted runners/CLI. Remove old
prepared-deployment launch branches and only-prepared acceptance prerequisites;
keep genuine source identity, cleanup, no-replay and missing-evidence controls.
Record exact current-source products and nonzero outcomes. No portable descriptor
or new retention service is a prerequisite.
