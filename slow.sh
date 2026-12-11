#!/bin/sh
# The slow gate (factorium.toml's `[gate] slow`): what the fast gate lacks,
# run before a promotion moves the base (`agent-cli help gate`). A promotion
# runs it alone on a tip a green landing pushed, and ./gate.sh first on any
# other. Measured 2026-12-11: `truefit model` 2.0s.
set -eu
cd "$(dirname "$0")"

# The model of one apply (truefit.toml: models/Apply.tla) holds its
# properties, and its committed accept and reject traces still pass or break
# as recorded (`truefit --help`, models). It rewrites .truefit/models/*.json.
truefit model
