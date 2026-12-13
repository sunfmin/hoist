#!/usr/bin/env bash
# agent-cli skeleton 24, 979bb3c732f96cea: agent-cli upgrade rewrites this file while the hash matches the rest of it; delete this line to keep your edits.
# The definition of "may land": the same wherever it runs.
set -euo pipefail
cd "$(dirname "$0")"

# The whole gate runs on rustup's nightly that the installed flux-toolchain
# names, the one Flux runs on, whatever the shell that started it has on its
# PATH: a Homebrew `cargo` ahead of rustup's lacks rustup's components. It
# moves when the toolchain moves; verify.sh refuses one rustup lacks, naming
# the line that installs it. Flux's attributes expand to nothing elsewhere, so
# a release still builds on stable.
PATH="$HOME/.cargo/bin:$PATH"
RUSTUP_TOOLCHAIN=$(./verify.sh --toolchain)
export PATH RUSTUP_TOOLCHAIN

cargo fmt --all --check

# Flux runs first, alone, before anything else is built: run beside the tests
# it shares the cores with every one of them, and how long it took says more of
# them than of it. verify.sh stops a solver query of one function past twenty
# seconds as an error naming it, checks on past an error so one run names every
# slow function, and times each function; with --gate it fails unless every
# function of every Flux crate is checked, none trusted or ignored.
./verify.sh --gate

cargo clippy --workspace --all-targets --quiet -- -D warnings

# The workspace compiles for Linux and Windows, as the cut builds them, on
# the release's own toolchain: this Mac builds only macOS above, and a use of
# `std::os::unix` unguarded by `#[cfg(unix)]` would fail only the cut.
# release.sh is the one home of the platforms and the toolchain.
packaging/release.sh check >/dev/null

# The documents: each registered under its kind, within its budget, and what
# it points at there (`docfit check --help`).
docfit check

# Every tie truefit judges without the real system, in one run (`truefit
# check --help`): each stand-in found, under tests/standins/ or a directory
# truefit.toml's `[contract] standins` adds, declared and answering its
# cases; each promise a decision makes checked by its test. A tool with
# neither passes. The real programs, the models and the simulations are none
# of it: `truefit next --all` names what they owe, at idle. A truefit older
# than 0.1.44, the first with `check`, is refused here naming the
# upgrade, never run in an older step's place.
truefit_said=$(truefit --version 2>&1) || truefit_said="no truefit: $truefit_said"
truefit_has=$(printf '%s\n' "$truefit_said" | sed -n 's/^truefit \([0-9]*\.[0-9]*\.[0-9]*\).*/\1/p')
if [ "$(printf '%s\n' 0.1.44 "$truefit_has" | sort -t. -k1,1n -k2,2n -k3,3n | sed -n 1p)" != 0.1.44 ]; then
    echo "gate: \`truefit check\` needs truefit 0.1.44 or newer, and this is: $truefit_said. Upgrade it: brew upgrade sunfmin/tap/truefit (or brew install sunfmin/tap/truefit); a CI that installs it from a pinned tap commit (TAP_REV in .github/workflows/gate.yml) moves that commit to one that has it." >&2
    exit 1
fi
truefit check

# Each model truefit.toml declares, and the traces that back it, checked
# here where no promotion stage checks them: no factorium.toml, or one whose
# `[gate] slow` names no script (`agent-cli help gate`). Both are read as it
# runs; the record it rewrites is regenerated.
if grep -q '^[[:space:]]*\[\[model\]\]' truefit.toml &&
    ! grep -q '^[[:space:]]*slow[[:space:]]*=.*\.sh' factorium.toml 2>/dev/null; then
    truefit model >/dev/null
fi

# The tests, the real binary's among them, run by slimfit in place of
# `cargo nextest run`: it holds the change to its baseline (`slimfit help
# factorium`).
slimfit check

# The doctests, which nextest does not run.
cargo test --quiet --doc --workspace
