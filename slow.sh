#!/bin/sh
set -eu
cd "$(dirname "$0")"

# The model of one apply (truefit.toml: models/Apply.tla) holds its
# properties, and its committed accept and reject traces still pass or break
# as recorded (`truefit --help`, models). It rewrites .truefit/models/*.json.
truefit model
