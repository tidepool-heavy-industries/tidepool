#!/usr/bin/env bash
set -euo pipefail
PACKAGE_BIN=$(cd -- "$(dirname -- "$0")" && pwd)
PACKAGE_ROOT=$(cd -- "$PACKAGE_BIN/.." && pwd)
exec "$PACKAGE_ROOT/share/exomonad/runtime-tools/bin/python3" -I \
  "$PACKAGE_ROOT/share/exomonad/qualification.py" exec-local-runtime \
  "$PACKAGE_ROOT/share/exomonad/runtime-inputs.json" -- "$@"
