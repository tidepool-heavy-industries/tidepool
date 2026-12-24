"""Small public check for the two captured examples and one cleanup refusal."""

import json
from pathlib import Path

from evidence import accepts

pure, owned = json.loads(Path(__file__).with_name("samples.json").read_text())
binary = pure["execution"]["binary_contract"]
assert accepts(binary, pure["test"], pure) is True
assert accepts(binary, owned["test"], owned) is True
owned["execution"]["compiler_cleanup_status"] = "unknown"
assert accepts(binary, owned["test"], owned) is False
print("3 checks passed")
