# Subtask 3.3.1 — One frozen qualification cleanup/roster contract

Status: cleanup/roster machinery implemented; exact candidate validation and full
frozen qualification remain open. Parent: [task contract](../TASK.md).
Proposed implementer: Sol high; reviewer: the parent task/epic owner.
Source anchors: c07fc9f467; use named functions after migration.

## Dependency and owned boundary

Independent of hosted run readiness; any missing A->B->C selector registration waits for its actual executable history and roster audit.

Own `build/package/qualification.py:64–88,213–362,3147–3260` and
`scripts/tests/test_native_bundle_qualification.py`. Read-only isolated-libtest
producer schema and run_owned_qualification_runner. Do not alter Harness recovery
semantics. Bounded migration checks have their own [Task 3.4](../../task-3.4-migration-contract-checks/TASK.md);
this qualification parcel does not implement a syntax/style gate.
All upstream issuance, format and refusal contracts in the parent are read-only
unless this parcel explicitly owns their migration.

## Replacement and deletion gate

Preserve the implemented confirmed domain cleanup, aggregate process status and
runner-reaped acceptance checks. Verify actual host reload/startup registration
and binary/resources. Audit missing new histories separately; source registration
is not a passing frozen run. Keep one qualification owner and existing obligations.

Do not reintroduce a duplicated aggregate classifier or omit required cleanup.
Historical cohort/flag counts are not current evidence; inspect the exact roster.
The actor notebook native target is separate from this frozen host cohort roster. Do not add aggregate fields to case input records, weaken missing-evidence refusal, or rewrite frozen descriptors. Reaped gating is defense in depth, not a reproduced normal runner failure.
Use the parent's exact deletion searches plus manual production-caller review.
No stub, fallback to a competing classifier, or test-only authority bridge counts
as completion. If a compiling migration requires a larger atomic change, escalate
to the epic owner to join parcels; do not add an adapter to hide it.

## Acceptance and handoff

Python regressions: missing/false reaped; missing/unconfirmed domain fields; real aggregate shape; roster uniqueness/resource ownership. All relevant existing tests pass. This checkpoint does not permit hosted/provider qualification before both fast matrices and joined review.

```sh
swarm-build bash scripts/dev-shell.sh python3 -m unittest discover -s scripts/tests -p test_native_bundle_qualification.py
```

New G3 selectors are required additions, not existing test passes. Run the owning
parent's other affected controls and compile changed test consumers. Record exact
base/tip, commands, nonzero execution, deleted routes, logs and remaining scope
in this directory. Review the first interface with one actual consumer before
expanding migration. A parcel checkpoint does not accept its parent task while
other legacy decision-makers remain. Full hosted execution still requires both joined matrices and the independent deletion audit.

