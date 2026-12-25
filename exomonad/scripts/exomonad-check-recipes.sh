#!/usr/bin/env bash
# The ordinary local host owns recipe selection and execution.
set -euo pipefail
workspace="${1:?usage: exomonad-check-recipes.sh WORKSPACE}"
[[ $# -eq 1 ]] || { echo 'error: expected WORKSPACE' >&2; exit 2; }
root=$(cd -- "$(dirname -- "$0")/../.." && pwd)
exec bash "$root/scripts/buck2-run.sh" run --local-only -c remote.enabled=false -c tidepool.profile=production \
  //build/package:local_runtime -- check --workspace "$workspace" --recipes
