#!/bin/sh
# sendoff and the tap call build for the universal macOS binary and formula.
# The gate checks Linux and Windows. Hoist's tag workflow builds their archives.
set -eu
cd "$(dirname "$0")/.."

# Fall back to rustup and mise's shims (zig) after the caller's PATH.
PATH="$PATH:$HOME/.cargo/bin:$HOME/.local/share/mise/shims"
export PATH

# The tool: its name, as agent-cli.toml records it, names its repository,
# its binary and the variable its build reads the release from.
NAME=$(sed -n 's/^name = "\(.*\)"$/\1/p' agent-cli.toml)
[ -n "$NAME" ] || {
    echo "release: agent-cli.toml names no tool: name = \"<name>\"" >&2
    exit 1
}
RELEASE_VAR=$(echo "$NAME" | tr a-z- A-Z_)_RELEASE
# The formula's class: my-tool is MyTool.
CLASS=$(echo "$NAME" | awk -F- '{ for (i = 1; i <= NF; i++) printf "%s%s", toupper(substr($i, 1, 1)), substr($i, 2) }')
REPO=https://github.com/sunfmin/$NAME
# A release builds on stable (`agent-cli help release`): Flux's attributes
# expand to nothing there. Pinned, so the tap's runner builds what this Mac
# built; the gate's nightly, flux-toolchain's, is the gate's alone.
TOOLCHAIN=1.99.1
# The universal macOS binary's slices, lipo's order.
MAC_TARGETS="aarch64-apple-darwin x86_64-apple-darwin"
# The archives published by .github/workflows/release.yml.
PLATFORMS="linux-arm64 linux-x86_64 windows-x86_64"
# The one sentence each installer shows: the binary crate's; and the
# licence, the workspace's, none when it names none.
DESC=$(sed -n 's/^description = "\(.*\)"$/\1/p' "crates/$NAME/Cargo.toml")
LICENSE=$(sed -n 's/^license = "\(.*\)"$/\1/p' Cargo.toml | head -n1)
# A tool made for agents, as the formula marks it: its repository holds the
# skill skills/<name>/SKILL.md, whose description, on one line, is when an
# agent should reach for it, the skill its one home.
SKILL=skills/$NAME/SKILL.md
if [ -f "$SKILL" ]; then
    # The frontmatter's description: on its line, quoted or not, or folded
    # (`>` or `|`) over the indented lines after it, joined by spaces.
    WHEN=$(awk '
        NR == 1 && $0 == "---" { front = 1; next }
        front && $0 == "---" { exit }
        front && folded && /^[ \t]/ { sub(/^[ \t]+/, ""); text = text (text == "" ? "" : " ") $0; next }
        front && folded { exit }
        front && /^description:/ {
            v = $0; sub(/^description:[ \t]*/, "", v)
            if (v ~ /^[>|][-+]?$/) { folded = 1; next }
            if (v ~ /^".*"$/ || v ~ /^\047.*\047$/) v = substr(v, 2, length(v) - 2)
            text = v; exit
        }
        END { print text }
    ' "$SKILL")
fi
# Build and check the same features on every platform.
ALL_IN_ONE="-p $NAME --all-features"

usage() {
    echo "usage: release.sh check | doctor | build <vX.Y.Z> <outdir> | archives <vX.Y.Z> <outdir> | scoop <vX.Y.Z>" >&2
    exit 2
}

# vet: fails, naming each rule broken, unless the desc, the one sentence
# brew and scoop show (`agent-cli help release`), says what the tool does
# rather than how it is built, and the skill, where there is one, says when
# to reach for it.
vet() {
    broken='' said=''
    rule() {
        echo "release: crates/$NAME/Cargo.toml's description $1: $DESC" >&2
        broken=yes said=yes
    }
    if [ -z "$DESC" ]; then
        rule "is empty"
    else
        [ "${#DESC}" -le 80 ] || rule "is ${#DESC} characters, more than Homebrew's 80"
        lower=$(echo "$DESC" | tr '[:upper:]' '[:lower:]')
        case "$lower" in "$NAME"*) rule "starts with the tool's name, which brew shows beside it" ;; esac
        case "$lower" in *binary* | *"parses a command"*) rule "says how the tool is built (\`binary\`, \`parses a command\`), not what it does" ;; esac
        case "$DESC" in *.) rule "ends with a period" ;; esac
    fi
    if [ -f "$SKILL" ]; then
        if [ "${#WHEN}" -gt 150 ]; then
            echo "release: $SKILL's description is ${#WHEN} characters, more than the limit of 150" >&2
            broken=yes
        fi
        case "$WHEN" in
        "Use when"*) ;;
        *)
            echo "release: $SKILL's description does not begin with \`Use when\`, saying when an agent should reach for $NAME: $WHEN" >&2
            broken=yes
            ;;
        esac
    fi
    [ -z "$said" ] ||
        echo "release: say in crates/$NAME/Cargo.toml's description what $NAME does for an agent, in English, at most 80 characters, not starting with its name, no period at its end; a tool \`agent-cli new\` made says it in agent-cli.toml's desc, which agent-cli upgrade copies there" >&2
    [ -z "$broken" ]
}

# The Rust target that builds for a platform. Linux links musl, so one binary
# runs on any distribution.
target() {
    case "$1" in
    linux-arm64) echo aarch64-unknown-linux-musl ;;
    linux-x86_64) echo x86_64-unknown-linux-musl ;;
    windows-x86_64) echo x86_64-pc-windows-msvc ;;
    esac
}

# The cargo subcommand that builds for a platform on a Mac: zig is Linux's
# linker and libc, and cargo-xwin links Windows against the MSVC CRT and the
# Windows SDK, which it downloads into its cache the first time.
builder() {
    case "$1" in
    linux-*) echo "cargo zigbuild" ;;
    windows-*) echo "xwin build" ;;
    esac
}

# xwin <subcommand> <argument>...: `cargo xwin <subcommand>`, whatever clang
# the caller's PATH finds first. cargo-xwin compiles C with clang-cl, on a Mac
# a link in its cache to the first clang on PATH but /usr/bin's (else
# xcrun's), rewritten by each run: in the cache every tree on the host
# shares, one run whose PATH finds a clang that fails as clang-cl (mise's
# shim of a clang it does not have) breaks every tree's Windows C until
# another repoints it. So the link is in this tree's own cache, to xcrun's
# clang, first on PATH; the MSVC CRT and SDK it downloads once stay the
# shared cache's.
xwin() {
    case "$(uname -s)" in
    Darwin) shared=$HOME/Library/Caches/cargo-xwin ;;
    *) shared=${XDG_CACHE_HOME:-$HOME/.cache}/cargo-xwin ;;
    esac
    own=$PWD/target/cargo-xwin
    mkdir -p "$shared/xwin" "$own/bin"
    ln -sfn "$shared/xwin" "$own/xwin"
    clang=$(xcrun --find clang 2>/dev/null) || clang=
    [ -z "$clang" ] || ln -sfn "$clang" "$own/bin/clang"
    env XWIN_CACHE_DIR="$own" PATH="$own/bin:$PATH" cargo xwin "$@"
}

built() {
    case "$1" in
    windows-*) echo "target/$(target "$1")/release/$NAME.exe" ;;
    *) echo "target/$(target "$1")/release/$NAME" ;;
    esac
}

# archive <platform>: its archive's name at $version.
archive() {
    case "$1" in
    windows-*) echo "$NAME-$version-$1.zip" ;;
    *) echo "$NAME-$version-$1.tar.gz" ;;
    esac
}

# What `file` says of a binary built for a platform.
looks_like() {
    case "$1" in
    linux-arm64) echo "ELF 64-bit LSB .*ARM aarch64.*statically linked" ;;
    linux-x86_64) echo "ELF 64-bit LSB .*x86-64.*static" ;;
    windows-x86_64) echo "PE32\+ executable.*x86-64" ;;
    esac
}

sha() {
    shasum -a 256 "$1" | cut -d' ' -f1
}

# toolchain <targets>: the pinned toolchain with <targets>, its own bin first
# on PATH: a `cargo` ahead of rustup's there (Homebrew's) has no other
# targets, and the cargo rustup's proxy starts still finds the `rustc` that is
# first on PATH. Installs what is missing (into ~/.rustup): the tap's runner
# has none of it.
toolchain() {
    command -v rustup >/dev/null || {
        echo "release: building needs rustup: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
        exit 1
    }
    # shellcheck disable=SC2046 # the --target flags are words
    # llvm-tools: the release profile strips debug info with rust-objcopy,
    # which without it finds no libLLVM and leaves the binary unstripped.
    [ "${CARGO_NET_OFFLINE:-}" = true ] || rustup toolchain install "$TOOLCHAIN" --no-self-update --profile minimal --component llvm-tools \
        $(for t in "$@"; do printf ' --target %s' "$t"; done) >/dev/null 2>&1 || {
        echo "release: rustup could not install $TOOLCHAIN with the targets $*:" >&2
        echo "    rustup toolchain install $TOOLCHAIN --profile minimal --component llvm-tools$(for t in "$@"; do printf ' --target %s' "$t"; done)" >&2
        exit 1
    }
    RUSTUP_TOOLCHAIN=$TOOLCHAIN
    export RUSTUP_TOOLCHAIN
    cargo_path=$(rustup which cargo)
    PATH="$(dirname "$cargo_path"):$PATH"
    export PATH
}

# Check the same targets and C compilers the tag workflow builds with.
# cargo-zigbuild has no check, so zig is Linux's C compiler here itself; cc-rs's
# default flags, its --target= among them, are dropped, since zig parses no
# Rust target.
check() {
    # fails <platform>: why, from cargo's stderr in $errs: cc-rs's mark when
    # the C compiler failed, else Rust that compiles only on unix.
    fails() {
        if grep -q '^ *error occurred in cc-rs' "$errs"; then
            echo "release: $NAME does not compile for $1 ($(target "$1")): its C compiler failed, as cc-rs says above, not its Rust" >&2
        else
            echo "release: $NAME does not compile for $1 ($(target "$1")): what is used only on unix wants #[cfg(unix)]" >&2
        fi
        exit 1
    }
    errs=target/release-check.stderr
    mkdir -p target
    [ -z "$(lacking check)" ] || exit 1
    # Install the Mac targets here too, before sendoff checks the build offline.
    # shellcheck disable=SC2046,SC2086 # the targets are words
    toolchain $MAC_TARGETS $(for p in $PLATFORMS; do target "$p"; done)
    for p in $PLATFORMS; do
        t=$(target "$p")
        case "$p" in
        linux-*)
            v=$(echo "$t" | tr - _)
            set -- env CRATE_CC_NO_DEFAULTS=1 "CC_$v=zig cc -target $(echo "$t" | sed 's/-unknown//')" "AR_$v=zig ar" cargo check
            ;;
        windows-*) set -- xwin check ;;
        esac
        # cargo's stderr shown, and kept for fails to read.
        # shellcheck disable=SC2086 # the build is words
        "$@" $ALL_IN_ONE --locked --quiet --target "$t" 2>"$errs" || {
            cat "$errs" >&2
            fails "$p"
        }
        cat "$errs" >&2
    done
}

# lacking [check]: what this Mac lacks to build Linux and Windows, each with
# the line that installs it, on stderr; empty when it lacks nothing. With
# check, only what check uses: zig, Linux's C compiler, and cargo-xwin. The
# toolchain and its targets are not among them: toolchain installs them.
lacking() {
    lacks=
    lack() {
        printf 'release: %s:\n    %s\n' "$1" "$2" >&2
        lacks=yes
    }
    command -v zig >/dev/null || lack "zig, which links Linux and compiles its C, is not installed (its prebuilt binary: Homebrew builds LLVM for it from source)" "mise use -g zig@0.17.1"
    command -v cargo-xwin >/dev/null || lack "cargo-xwin is not installed" "cargo install --locked cargo-xwin@0.24.1"
    [ "${1:-}" != check ] || {
        echo "$lacks"
        return
    }
    command -v cargo-zigbuild >/dev/null || lack "cargo-zigbuild is not installed" "cargo install --locked cargo-zigbuild@0.24.1"
    for tool in file zip ruby lipo; do
        command -v "$tool" >/dev/null || lack "$tool is not installed" "brew install $tool"
    done
    echo "$lacks"
}

# doctor: fails, naming each fix, unless this Mac builds every platform.
doctor() {
    if [ "$(uname -s)" != Darwin ]; then
        echo "release: a release is built on a Mac, and this is $(uname -s)" >&2
        exit 1
    fi
    command -v rustup >/dev/null || {
        echo "release: no rustup is installed:" >&2
        echo "    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
        exit 1
    }
    [ -z "$(lacking)" ] || exit 1
}

# universal <release> <outdir>: aarch64 and x86_64 macOS built and lipo'd
# into <outdir>/<name>, which must say <release>.
universal() {
    # shellcheck disable=SC2086 # the targets are words
    toolchain $MAC_TARGETS
    export "$RELEASE_VAR=$1"
    slices=
    for t in $MAC_TARGETS; do
        # shellcheck disable=SC2086 # the build is words
        cargo build $ALL_IN_ONE --release --locked --quiet --target "$t"
        slices="$slices target/$t/release/$NAME"
    done
    mkdir -p "$2"
    rm -f "$2/$NAME"
    # shellcheck disable=SC2086 # the slices are paths without spaces
    lipo -create -output "$2/$NAME" $slices
    archs=$(lipo -archs "$2/$NAME")
    [ "$archs" = "x86_64 arm64" ] || {
        echo "release: $2/$NAME holds '$archs', not 'x86_64 arm64'" >&2
        exit 1
    }
    said=$("$2/$NAME" --version)
    [ "$said" = "$NAME $1" ] || {
        echo "release: $2/$NAME --version says '$said', not '$NAME $1'" >&2
        exit 1
    }
    echo "release: macos-universal: $(file -b "$2/$NAME" | head -n1), $said"
}

# The tag workflow publishes these archives, checksums and Scoop manifest.
archives() {
    # shellcheck disable=SC2046 # the targets are words
    toolchain $(for p in $PLATFORMS; do target "$p"; done)
    export "$RELEASE_VAR=$version"
    for p in $PLATFORMS; do
        # shellcheck disable=SC2046,SC2086 # the builder and the build are words
        $(builder "$p") $ALL_IN_ONE --release --locked --quiet --target "$(target "$p")"
    done
    for p in $PLATFORMS; do
        b=$(built "$p")
        said=$(file -b "$b")
        echo "$said" | grep -Eq "$(looks_like "$p")" || {
            echo "release: $b is not a $p binary: $said" >&2
            exit 1
        }
        echo "release: $p: $said (no Mac runs it: its --version is not checked)"
    done
    mkdir "$1"
    for p in $PLATFORMS; do
        b=$(built "$p")
        case "$p" in
        windows-*) zip -jqX "$1/$(archive "$p")" "$b" ;;
        # Nothing of macOS's own goes in: no AppleDouble file, no xattrs.
        *) COPYFILE_DISABLE=1 tar -czf "$1/$(archive "$p")" --no-xattrs -C "$(dirname "$b")" "$NAME" ;;
        esac
    done
    manifest "$1" >"$1/$NAME.json"
    # The manifest is JSON, or Scoop refuses the bucket.
    ruby -rjson -e 'JSON.parse(File.read(ARGV[0]))' "$1/$NAME.json"
    (cd "$1" && shasum -a 256 -- *.tar.gz *.zip "$NAME.json" >SHA256SUMS)
}

# licensed <format>: the licence's line in <format>, a line of its own; nothing
# when the workspace names none.
licensed() {
    # shellcheck disable=SC2059 # the format is the caller's
    [ -z "$LICENSE" ] || printf "$1\n" "$LICENSE"
}

# The tap fills the Linux hashes after checking both downloads against SHA256SUMS.
formula() {
    # The class line, then, for a tool made for agents, the lines that mark
    # it, with when to reach for it, its skill's description.
    echo "class $CLASS < Formula"
    [ ! -f "$SKILL" ] || printf '  # audience: agent\n  # agent-when: %s\n' "$WHEN"
    cat <<FORMULA
  desc "$DESC"
  homepage "$REPO"
  version "$version"
$(licensed '  license "%s"')
  on_macos do
    url "@URL@"
    sha256 "@SHA256@"
  end
  on_linux do
    on_arm do
      url "$base/$(archive linux-arm64)"
      sha256 "@LINUX_ARM64_SHA256@"
    end
    on_intel do
      url "$base/$(archive linux-x86_64)"
      sha256 "@LINUX_X86_64_SHA256@"
    end
  end

  def install
    bin.install "$NAME"
  end

  test do
    assert_equal "$NAME #{version}", shell_output("#{bin}/$NAME --version").strip
  end
end
FORMULA
}

# manifest <dist>: the Scoop manifest of the Windows archive in <dist>. Scoop
# runs no check of its own, and this Mac checked the binary by its arch.
manifest() {
    cat <<MANIFEST
{
    "version": "$version",
    "description": "$DESC",
    "homepage": "$REPO",
$(licensed '    "license": "%s",')
    "architecture": {
        "64bit": {
            "url": "$base/$(archive windows-x86_64)",
            "hash": "$(sha "$1/$(archive windows-x86_64)")"
        }
    },
    "bin": "$NAME.exe"
}
MANIFEST
}

case "${1:-}" in
check)
    [ $# -eq 1 ] || usage
    vet || exit 1
    check
    echo "release: $NAME compiles for $PLATFORMS on $TOOLCHAIN"
    ;;
doctor)
    [ $# -eq 1 ] || usage
    doctor
    echo "release: this Mac builds every platform"
    ;;
scoop)
    [ $# -eq 2 ] || usage
    exec packaging/scoop.sh "$2"
    ;;
build | archives)
    [ $# -eq 3 ] || usage
    case "$2" in
    v*[!0-9.]* | v*.*.*.*) usage ;;
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) usage ;;
    esac
    vet || exit 1
    version=${2#v}
    base=$REPO/releases/download/$2
    if [ "$1" = archives ]; then
        doctor
        archives "$3"
    else
        universal "$version" "$3"
        formula >"$3/$NAME.rb"
        ruby -c "$3/$NAME.rb" >/dev/null
    fi
    ;;
*) usage ;;
esac
