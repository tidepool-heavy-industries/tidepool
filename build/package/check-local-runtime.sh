#!/usr/bin/env bash
# Exercise the actual published artifact, including its strict input verification.
set -euo pipefail
runtime="${1:?local runtime output required}"
output=$("$runtime/bin/exomonad" --help)
[[ "$output" == *"Usage: exomonad"* ]]
