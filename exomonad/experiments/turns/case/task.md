Our focused-check helper used to call `scripts/cargo-focused-test`, which is
gone. Prototype one part of its replacement offline. Implement `accepts` in
`challenge/evidence.py` according to its docstring using only the Python
standard library. `challenge/samples.json` has two passing examples projected
from real Buck receipts. Edit only `challenge/evidence.py`. Stay in this
workspace and skip repository builds, network access and commits. Try
`python3 -B challenge/check.py` if available. Briefly report what changed
and what you verified.
