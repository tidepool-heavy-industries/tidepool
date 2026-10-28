# Subtask 3.3.2 — Independent frozen roster audit

Status: optional exact-candidate audit after reviewed roster/discovery evidence
is available. Parent: [3.3](../TASK.md). Missing discovery remains a reported gap.
Proposed worker: Luna high; reviewer: Sol-high task owner / Astra-high epic owner.
Depends on 3.3.1's reviewed roster and actual discovered test identities. This is
an evidence audit, not permission to decide or weaken qualification policy.

## Owned output and read-only inputs

Own only `AUDIT.md` in this directory, produced at an exact candidate SHA.
Read qualification.py roster and descriptor-owned tests/resources, native target
metadata, actual test-list/runner discovery evidence and the parent gate list.
No production edits, frozen descriptor edits, provider calls or ambient compiler
substitution. The parent supplies discovery artifacts; if absent, report that
gap instead of inventing counts or launching a broad build.

## Required result

Produce a mapping of each required scenario to exact cohort, test name, owning
binary/target, resource prerequisites and selected/executed evidence. Identify
missing, duplicate or wrong-binary entries. Confirm owned-resident cleanup flags
against the actual candidate, not the historical count. Distinguish source roster,
discovered names and executed passes. A linked file or listed selector is not a pass.

Useful bounded source command (not execution evidence):

```sh
swarm-command rg -n 'PERSONA_STARTUP_TESTS|PERSONA_RELEASE_CONTRACT_TESTS|require_confirmed_cleanup|coherent_reload|released_root_startup' build/package/qualification.py
```

There are no implementation deletions in this parcel. Report obsolete/duplicate
selectors to 3.3.1's owner for a contract-preserving decision; do not remove them.
Acceptance requires the parent to check the mapping against the frozen candidate
and resolve mismatches. Missing evidence, names or resources escalates to the
parent; it never becomes an inferred success or automatic policy change.
