#!/bin/sh
# agent-cli skeleton 31, 55f18f3417bc8758: agent-cli upgrade rewrites this file while the hash matches the rest of it; delete this line to keep your edits.
# One version of a tool for five platforms, released as `agent-cli help
# release` says: the tool agent-cli.toml names, whose binary is the crate
# crates/<name>. agent-cli releases itself with this file, and `agent-cli new`
# writes it into every tool it makes that is released. macOS is one universal
# binary this repo builds and sunfmin/homebrew-tap's release workflow signs
# with Developer ID, notarizes and publishes; Linux (musl, with
# cargo-zigbuild and zig) and Windows (msvc, with cargo-xwin) are built and
# published from this Mac. factorium.toml's [cut] runs `packaging/release.sh
# prepare $FACTORIUM_VERSION` as its step and `publish` as its wait, off the
# host's heavy queue, in one worktree at the base's tip, then factorium tags
# what they left at HEAD and upgrades the formula.
#
#   release.sh check          the all-in-one build checked (`cargo check`, no
#                             link) for each platform built here, Linux and Windows,
#                             on the pinned toolchain, with the C compilers
#                             the cut builds with: what the cut compiles,
#                             before it lands. Of the cut's tools it needs only
#                             zig and cargo-xwin, and refuses as doctor does when
#                             this Mac lacks one; the gate of a tool `agent-cli
#                             new` made with a release runs it
#   release.sh doctor         what this Mac lacks to build every platform, each
#                             with the line that installs it; installs nothing
#   release.sh build <vX.Y.Z> <outdir>
#                             refused first, naming each rule broken, unless
#                             the desc and the skill are as vet says; then
#                             the tap's contract (its .github/workflows/README.md):
#                             aarch64 and x86_64 macOS built with the version
#                             stamped (<NAME>_RELEASE, AGENT_CLI_RELEASE for
#                             agent-cli; Cargo.toml is not edited), `lipo
#                             -create`d into <outdir>/<name>, refused unless it
#                             is the all-in-one build (serves), and the formula
#                             <outdir>/<name>.rb: macOS's url and sha256 left
#                             as @URL@ and @SHA256@ for the tap to fill in,
#                             Linux's those of the archives in <outdir>/dist
#                             when a run on this Mac left them there, else of
#                             those the cut put on the tap's release
#                             <name>-vX.Y.Z, downloaded. On a Mac with what
#                             `doctor` asks for, it also builds Linux and
#                             Windows into <outdir>/dist, each checked, with the
#                             Scoop manifest. Signs nothing, needs no secret
#   release.sh prepare <vX.Y.Z>
#                             the cut's part that uses this Mac: Linux and
#                             Windows built, checked and put on the tap's
#                             release <name>-vX.Y.Z, published if it was there
#                             as a draft, each archive downloaded back from it,
#                             unchanged. Tags nothing, dispatches nothing;
#                             leaves in target/cut what publish reads
#   release.sh publish <vX.Y.Z>
#                             the cut's part that waits, after prepare in the
#                             same tree at the same commit: the tag pushed to
#                             origin; the tap's release.yml run on it and waited
#                             for, bounded (RELEASE_WAIT_LIMIT seconds from
#                             publish's start, default 2400; RELEASE_POLL
#                             seconds between polls, default 5 for the run to
#                             appear, 15 for it to end), run again when GitHub
#                             never gave a job of it a runner and none that
#                             ran failed, and exit 75 when only that kept
#                             it from a green one within the limit, for
#                             factorium to cut again; the macOS archive the
#                             tap's formula now names downloaded, and the cut
#                             failed unless `signed` takes its binary; then the
#                             Scoop manifest pushed to the bucket. One that
#                             ends early cancels the run it last dispatched,
#                             then takes away the tag it pushed; on TERM it
#                             leaves both while that run goes on or is green,
#                             else takes the tag away
#   release.sh cut <vX.Y.Z>   prepare, then publish, the limit counted from the
#                             cut's start. Run again, it publishes the same
#                             again
#   release.sh dry-run <vX.Y.Z>
#                             what build checks before it builds, and the
#                             formula it would write on stdout, the Linux
#                             archives' sha256 left as @SHA256@: builds,
#                             fetches and publishes nothing
#   release.sh serves <file>  exit 0 if the binary is the all-in-one build: for
#                             a tool with `serve`, its --help lists `<name>
#                             serve`; else 1, saying why
#   release.sh signed <file>  exit 0 if the file is universal and its signature
#                             verifies, with Developer ID Application authority
#                             and a TeamIdentifier; else 1, saying why
#
# Homebrew and Scoop download from the tap (sunfmin/homebrew-tap) with no
# login. `gh` must be allowed to push this repo's tags, upload to the tap's
# releases, run its workflow and push to the bucket. This Mac holds no signing
# secret: the tap's are the only copies.
set -eu
cd "$(dirname "$0")/.."

# A cut runs under factorium's daemon, whose PATH may lack rustup's
# ~/.cargo/bin and mise's shims (zig). Last, so what is on PATH comes first;
# toolchain puts the pinned toolchain's own bin first.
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
TAP=sunfmin/homebrew-tap
BUCKET=sunfmin/scoop-bucket
# EX_TEMPFAIL, how a cut tells factorium its release host had no room
# (`factorium help factorium-toml`, [cut]).
NO_ROOM=75
# A release builds on stable (`agent-cli help release`): Flux's attributes
# expand to nothing there. Pinned, so the tap's runner builds what this Mac
# built; the gate's nightly, flux-toolchain's, is the gate's alone.
TOOLCHAIN=1.99.1
# The universal macOS binary's slices, lipo's order.
MAC_TARGETS="aarch64-apple-darwin x86_64-apple-darwin"
# The platforms built and published from this Mac.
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
# What every platform builds and check checks: the all-in-one build (`agent-cli
# help release`), the binary crate with every feature, local, serve and remote
# for a tool with `serve`; the default features alone are `local`, no server.
ALL_IN_ONE="-p $NAME --all-features"
# A tool that chose `serve` (agent-cli.toml's with): its universal binary is
# refused unless its --help lists `<name> serve`, as one built without it does
# not.
if grep -Eq '^with = \[.*"serve"' agent-cli.toml; then SERVE=yes; else SERVE=; fi

usage() {
    echo "usage: release.sh check | doctor | build <vX.Y.Z> <outdir> | dry-run <vX.Y.Z> | prepare <vX.Y.Z> | publish <vX.Y.Z> | cut <vX.Y.Z> | serves <file> | signed <file>" >&2
    exit 2
}

# check_tag <tag>: a version tag vX.Y.Z, or usage.
check_tag() {
    case "$1" in
    v*[!0-9.]* | v*..* | v.* | v*.) usage ;;
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) usage ;;
    esac
    case "$1" in v*.*.*.*) usage ;; esac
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
        lower=$(echo "$DESC" | tr A-Z a-z)
        case "$lower" in "$NAME"*) rule "starts with the tool's name, which brew shows beside it" ;; esac
        case "$lower" in *binary* | *"parses a command"*) rule "says how the tool is built (\`binary\`, \`parses a command\`), not what it does" ;; esac
        case "$DESC" in *.) rule "ends with a period" ;; esac
    fi
    if [ -f "$SKILL" ]; then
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
    rustup toolchain install "$TOOLCHAIN" --no-self-update --profile minimal --component llvm-tools \
        $(for t in "$@"; do printf ' --target %s' "$t"; done) >/dev/null 2>&1 || {
        echo "release: rustup could not install $TOOLCHAIN with the targets $*:" >&2
        echo "    rustup toolchain install $TOOLCHAIN --profile minimal --component llvm-tools$(for t in "$@"; do printf ' --target %s' "$t"; done)" >&2
        exit 1
    }
    RUSTUP_TOOLCHAIN=$TOOLCHAIN
    export RUSTUP_TOOLCHAIN
    PATH="$(dirname "$(rustup which cargo)"):$PATH"
    export PATH
}

# check: the all-in-one build compiles for each platform built here, on the pinned
# toolchain, with the C compilers the cut's builders use: a crate that builds
# C (SQLite's, bundled) compiles it for the target even when nothing links.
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
            echo "release: $NAME does not compile for $1 ($(target "$1")), as the cut builds it: what is used only on unix wants #[cfg(unix)]" >&2
        fi
        exit 1
    }
    errs=target/release-check.stderr
    mkdir -p target
    [ -z "$(lacking check)" ] || exit 1
    # shellcheck disable=SC2046 # the targets are words
    toolchain $(for p in $PLATFORMS; do target "$p"; done)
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
    for tool in file zip ruby gh curl lipo codesign; do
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
    serves "$2/$NAME" || exit 1
    echo "release: macos-universal: $(file -b "$2/$NAME" | head -n1), $said"
}

# others <dist>: Linux and Windows built at $version, each binary's arch
# checked (no Mac runs them), and archived in <dist> with the Scoop manifest.
others() {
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
    rm -rf "$1"
    mkdir -p "$1"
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
}

# fetch_linux <dir>: the Linux archives of $version, from the tap's release,
# in <dir>.
fetch_linux() {
    for p in linux-arm64 linux-x86_64; do
        curl -fsSL --retry 3 -o "$1/$(archive "$p")" "$base/$(archive "$p")" || {
            echo "release: $base/$(archive "$p") cannot be downloaded: a cut puts the Linux archives on the tap's release before it runs the tap's workflow" >&2
            exit 1
        }
    done
}

# licensed <format>: the licence's line in <format>, a line of its own; nothing
# when the workspace names none.
licensed() {
    # shellcheck disable=SC2059 # the format is the caller's
    [ -z "$LICENSE" ] || printf "$1\n" "$LICENSE"
}

# url_sha <platform> <dir>: the formula's url and sha256 lines for its
# archive in <dir>.
url_sha() {
    if [ -n "${dry:-}" ]; then
        hash=@SHA256@
    else
        hash=$(sha "$2/$(archive "$1")")
    fi
    printf '      url "%s"\n      sha256 "%s"\n' "$base/$(archive "$1")" "$hash"
}


# formula <dir>: the formula, Linux's archives read from <dir>. macOS's url
# and sha256 are the tap's to fill in. A CLI the tool runs, or what the
# installer cannot install, is a depends_on or a caveats added here.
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
$(url_sha linux-arm64 "$1")
    end
    on_intel do
$(url_sha linux-x86_64 "$1")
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

# build <version> <outdir>: the tap's contract, the universal binary and the
# formula. Linux's archives come from <outdir>/dist, built here when this Mac
# can, else from the tap's release (on the tap's runner, which has no zig).
build() {
    vet || exit 1
    version=$1
    base=https://github.com/$TAP/releases/download/$NAME-v$version
    universal "$version" "$2"
    if [ "$(uname -s)" = Darwin ] && [ -z "$(lacking 2>/dev/null)" ]; then
        linux=$2/dist
        others "$linux"
    else
        linux=$(mktemp -d)
        fetch_linux "$linux"
    fi
    formula "$linux" >"$2/$NAME.rb"
    [ "$linux" = "$2/dist" ] || rm -rf "$linux"
    ruby -c "$2/$NAME.rb" >/dev/null
}

# serves <file>: fails, saying why, unless the binary is the all-in-one build:
# for a tool with `serve`, its --help lists `<name> serve`.
serves() {
    [ -n "$SERVE" ] || return 0
    help=$("$1" --help) || {
        echo "release: $1 --help failed" >&2
        return 1
    }
    echo "$help" | grep -qF -- "- \`$NAME serve\`:" || {
        echo "release: $1 is not the all-in-one build: its --help lists no \`$NAME serve\` (built without $ALL_IN_ONE?)" >&2
        return 1
    }
}

# signed <file>: fails, saying why, unless the file is universal, its
# signature verifies, and `codesign -dv` names Developer ID Application
# authority and a TeamIdentifier.
signed() {
    archs=$(lipo -archs "$1" 2>&1) || archs=
    said=$(codesign -dv --verbose=4 "$1" 2>&1) || true
    if [ "$archs" = "x86_64 arm64" ] && codesign --verify --strict "$1" 2>/dev/null &&
        echo "$said" | grep -q '^Authority=Developer ID Application: ' &&
        echo "$said" | grep -Eqx 'TeamIdentifier=[A-Z0-9]{10}'; then
        echo "release: $1 is universal and signed: $(echo "$said" | grep -m1 '^Authority='), $(echo "$said" | grep '^TeamIdentifier=')"
        return 0
    fi
    echo "release: $1 is not a universal binary signed with Developer ID Application: lipo -archs says '$archs', codesign -dv --verbose=4 says:" >&2
    echo "$said" | grep -E '^(Authority|TeamIdentifier|Signature|CodeDirectory)|not signed' >&2 || true
    return 1
}

# push_file <repo> <path> <file> <message>: <repo>'s <path> is <file>, by a
# commit when it differs. Other repos' cuts push their own files to the same
# bucket; a push one of them beat is rebased onto it and pushed again, up to
# 5 tries.
push_file() {
    clone=$(mktemp -d)
    gh repo clone "$1" "$clone" -- --quiet --depth 1
    mkdir -p "$clone/$(dirname "$2")"
    cp "$3" "$clone/$2"
    git -C "$clone" add "$2"
    if git -C "$clone" diff --cached --quiet; then
        echo "release: $1's $2 is $4 already"
    else
        git -C "$clone" commit --quiet -m "$4"
        branch=$(git -C "$clone" symbolic-ref --short HEAD)
        tries=1
        until err=$(git -C "$clone" push --quiet origin HEAD 2>&1); do
            [ "$tries" -lt 5 ] || {
                echo "$err" >&2
                echo "release: $1 took no push of $2 in $tries tries" >&2
                exit 1
            }
            echo "release: $1 moved under the push of $2, rebasing (try $tries)" >&2
            sleep "$tries"
            git -C "$clone" pull --rebase --quiet origin "$branch"
            tries=$((tries + 1))
        done
        echo "release: $1's $2 is $4"
    fi
    rm -rf "$clone"
}

# push_tag <tag>: origin has <tag> on HEAD. factorium's own tag step tags
# HEAD after the cut and fails on a tag origin already holds, so a tag this
# cut pushed is taken away again when the cut ends (end_cut), but on a TERM that
# leaves its run (stopped). $pushed is set before the push, as TERM may come as
# it ends.
push_tag() {
    head=$(git rev-parse HEAD)
    # An annotated tag's peeled line (^{}) comes after it: the last line is the commit.
    there=$(git ls-remote origin "refs/tags/$1" "refs/tags/$1^{}" | tail -n1 | cut -f1)
    if [ -z "$there" ]; then
        pushed=yes
        git push --quiet origin "$head:refs/tags/$1" || {
            pushed=''
            exit 1
        }
    elif [ "$there" != "$head" ]; then
        echo "release: origin's $1 is on $there, not HEAD ($head)" >&2
        exit 1
    fi
}

# latest_run <tag>: the id of the newest run of the tap's release.yml on
# <name> <tag>, or nothing.
latest_run() {
    gh run list -R "$TAP" --workflow release.yml --event workflow_dispatch --limit 50 \
        --json databaseId,displayTitle \
        --jq "[.[] | select(.displayTitle == \"$NAME $1\") | .databaseId] | max // empty"
}

# run_jobs <run>: the run's jobs, a line each: its id and how it went: `skipped`,
# `unstarted` (GitHub gave it no runner, and it ran no step), else the
# conclusion of a job that ran, `null` while it goes on. Nothing when they
# cannot be read in 5 tries: a read that fails prints the error's body on
# stdout, --jq not applied, so only one that succeeded is printed.
run_jobs() {
    for _ in 1 2 3 4 5; do
        jobs=$(gh api "repos/$TAP/actions/runs/$1/jobs" \
            --jq '.jobs[] | "\(.id) \(if .conclusion != "skipped" and (.runner_id // 0) == 0 and .steps == []
                then "unstarted" else .conclusion end)"') && echo "$jobs" && return
        echo "release: the jobs of run $1 could not be read; trying again" >&2
        sleep "${RELEASE_POLL:-5}"
    done
}

# annotations <jobs>: what GitHub says of each job, a line each: the only
# reason there is for a job that never ran, which has no log.
annotations() {
    echo "$1" | while read -r job _; do
        [ -z "$job" ] || gh api "repos/$TAP/check-runs/$job/annotations" \
            --jq '.[] | "release: " + .annotation_level + ": " + .message' </dev/null || true
    done
}

# lacked_runner <jobs>: exit 0 if a job was never given a runner and none that
# ran failed: one that ran is green, or was cancelled with its run's others.
lacked_runner() {
    echo "$1" | grep -q ' unstarted$' &&
        ! echo "$1" | grep -Eqv ' (unstarted|skipped|success|cancelled)$'
}

# awaits_runner <jobs>: exit 0 if a job waits for a runner and each that had one
# is green.
awaits_runner() {
    echo "$1" | grep -q ' unstarted$' &&
        ! echo "$1" | grep -Eqv ' (unstarted|skipped|success)$'
}

# none_failed <jobs>: exit 0 if each job is green, goes on or waits for a runner.
none_failed() {
    ! echo "$1" | grep -Eqv ' (unstarted|skipped|success|null)$'
}

# in_time: the limit is not up.
in_time() {
    [ $(($(date +%s) - started)) -lt "$limit" ]
}

# dispatch: the tap's release.yml run on $tag, and $run its run, found as the
# newest that is not $before. Asked first, answered after: a call that fails may
# have made the run all the same, which end_cut then looks for.
dispatch() {
    dispatched=asked ended='' run=''
    gh workflow run release.yml -R "$TAP" -f repo="$NAME" -f "tag=$tag"
    dispatched=yes
    while :; do
        found=$(latest_run "$tag") || {
            echo "release: gh run list failed; trying again" >&2
            found=
        }
        [ -n "$found" ] && [ "$found" != "$before" ] && run=$found && break
        in_time || {
            echo "release: no release.yml run of $NAME $tag in $TAP after ${limit}s$lost" >&2
            exit 1
        }
        sleep "${RELEASE_POLL:-5}"
    done
    echo "release: waiting for https://github.com/$TAP/actions/runs/$run"
}

# end_cut, on the cut's exit: a run it asked for that has not completed is
# cancelled first, so no run is left building a tag that is gone; then the
# tag it pushed is taken away; then what it built and downloaded.
end_cut() {
    trap '' TERM
    if [ -n "$dispatched" ] && [ -z "$ended" ]; then
        [ -n "$run" ] || run=$(latest_run "$tag") || run=
        if [ -n "$run" ] && [ "$run" != "$before" ]; then
            gh run cancel "$run" -R "$TAP" >/dev/null ||
                echo "release: could not cancel run $run: gh run cancel $run -R $TAP" >&2
        else
            echo "release: no release.yml run of $NAME $tag in $TAP found to cancel" >&2
        fi
    fi
    [ "$pushed" != yes ] || git push --quiet origin ":refs/tags/$tag" ||
        echo "release: could not take away origin's $tag: git push origin :refs/tags/$tag" >&2
    rm -rf "$work"
}

# stopped, on TERM, which factorium sends every process of the cut as its
# limit is up or its daemon stops, KILL 2s later: too short to cancel a run
# and take its tag away. So a run that goes on, or is green, is left with its
# tag, and factorium waits for the version the tag names. With no such run,
# or one asked for that GitHub has not answered, which 2s cannot look for, the
# tag alone is taken away (end_cut).
stopped() {
    trap '' TERM
    if [ "$dispatched" = yes ] && [ "$ended" != red ]; then
        trap - EXIT
        echo "release: stopped: $NAME $tag is left to its run, with its tag: https://github.com/$TAP/actions${run:+/runs/$run}" >&2
        rm -rf "$work"
    fi
    dispatched=''
    exit 143
}

# prepare: the cut up to its tag, and in target/cut what publish reads: the
# version and commit it is of, and the Scoop manifest.
prepare() {
    rm -rf target/cut
    vet || exit 1
    doctor

    # Built here as the tap's runner will, Linux and Windows with it: a tag goes
    # out only on a commit that builds at its version.
    build "${tag#v}" "$work/out"
    dist=$work/out/dist

    # Linux and Windows put on the tap's release first: the formula the tap's
    # runner writes downloads Linux's from it. A release that is there already
    # takes the archives again, so a cut that failed half way is run a second
    # time; the tap's run adds macOS's archive. One there as a draft, left by a
    # `gh release create` that failed uploading (gh makes it a draft first), is
    # published: a draft's archives have no public URL.
    rel=$NAME-v$version
    archives=$(for p in $PLATFORMS; do echo "$dist/$(archive "$p")"; done)
    # shellcheck disable=SC2086 # the archives are paths without spaces
    if draft=$(gh release view "$rel" -R "$TAP" --json isDraft --jq .isDraft 2>/dev/null); then
        gh release upload "$rel" -R "$TAP" --clobber $archives
        [ "$draft" = false ] || gh release edit "$rel" -R "$TAP" --draft=false
    else
        gh release create "$rel" -R "$TAP" --title "$NAME $version" \
            --notes "The binaries the formula and the Scoop manifest \`$NAME\` install: macOS universal, Developer ID signed and notarized by this tap's release workflow; Linux and Windows built by $NAME's cut." \
            $archives
    fi
    # Each archive downloads from the release as Homebrew and Scoop will, and is
    # the one built here, or the cut fails before the tap's run, naming the URL.
    mkdir -p "$work/served"
    for p in $PLATFORMS; do
        a=$(archive "$p")
        curl -fsSL --retry 3 -o "$work/served/$a" "$base/$a" || {
            echo "release: $base/$a cannot be downloaded: the tap's release $rel must be published, holding it, before the tap's run" >&2
            exit 1
        }
        cmp -s "$work/served/$a" "$dist/$a" || {
            echo "release: $base/$a is not the archive this cut built" >&2
            exit 1
        }
    done

    mkdir -p target/cut
    cp "$dist/$NAME.json" target/cut/
    echo "$tag $(git rev-parse HEAD)" >target/cut/of
    echo "release: $NAME $tag is prepared: packaging/release.sh publish $tag tags and publishes it"
}

# publish: the tag, the tap's run on it, and what that published. It exits
# NO_ROOM when the limit is up and all that was missing is a runner: factorium
# then cuts again by itself and tells nobody until its `cut_room_bound`. So
# nothing that someone must mend, or that someone did, may exit so.
publish() {
    [ "$(cat target/cut/of 2>/dev/null)" = "$tag $(git rev-parse HEAD)" ] || {
        echo "release: $NAME $tag is not prepared at this commit: packaging/release.sh prepare $tag" >&2
        exit 1
    }
    version=${tag#v}
    before=$(latest_run "$tag")
    push_tag "$tag"
    dispatch
    while :; do
        state=$(gh run view "$run" -R "$TAP" --json status,conclusion --jq '.status + " " + .conclusion') || {
            echo "release: gh run view $run failed; trying again" >&2
            state=
        }
        case "$state" in
        "completed success")
            ended=green
            break
            ;;
        completed*)
            ended=red
            code=1
            ran=$(run_jobs "$run")
            annotations "$ran" >&2
            # One that lacked a runner ends in failure: one cancelled in the queue
            # was stopped by someone, and is not run again.
            if [ "$state" = "completed failure" ] && lacked_runner "$ran"; then
                lost="${lost:-; GitHub gave no runner to run} $run"
                if in_time; then
                    echo "release: run $run of $NAME $tag ended '$state', a job of it never given a runner: running it again" >&2
                    sleep "${RELEASE_POLL:-15}"
                    before=$run
                    dispatch
                    continue
                fi
                code=$NO_ROOM
            fi
            echo "release: run $run of $NAME $tag ended '$state'$lost" >&2
            gh run view "$run" -R "$TAP" --log-failed >&2 || true
            exit "$code"
            ;;
        esac
        in_time || {
            echo "release: run $run of $NAME $tag still '$state' after ${limit}s: gh run view $run -R $TAP$lost" >&2
            # Only `queued` and `in_progress` wait for a runner: `waiting` is for
            # someone's approval, `pending` for another run.
            case "$state" in
            queued* | in_progress*)
                ran=$(run_jobs "$run")
                if awaits_runner "$ran"; then
                    echo "release: GitHub gave a job of run $run no runner" >&2
                    exit "$NO_ROOM"
                fi
                # The runs lost before it took the time it needed.
                if [ -n "$lost" ] && none_failed "$ran"; then
                    echo "release: run $run had too little of the limit left after the runs GitHub gave no runner" >&2
                    exit "$NO_ROOM"
                fi
                ;;
            esac
            exit 1
        }
        sleep "${RELEASE_POLL:-15}"
    done

    # What Homebrew installs on a Mac now: the archive the tap's formula names,
    # at its sha256, holding a universal binary signed with Developer ID.
    published=$work/published
    mkdir -p "$published"
    gh api "repos/$TAP/contents/Formula/$NAME.rb" -H 'Accept: application/vnd.github.raw' >"$published/$NAME.rb"
    grep -qF "version \"$version\"" "$published/$NAME.rb" || {
        echo "release: $TAP's Formula/$NAME.rb is not $NAME $version after run $run" >&2
        exit 1
    }
    url=$(sed -n 's/^ *url "\(.*\)"$/\1/p' "$published/$NAME.rb" | head -n1)
    want=$(sed -n 's/^ *sha256 "\(.*\)"$/\1/p' "$published/$NAME.rb" | head -n1)
    curl -fsSL --retry 3 -o "$published/macos.tar.gz" "$url"
    [ "$(sha "$published/macos.tar.gz")" = "$want" ] || {
        echo "release: $url is not the sha256 $want the formula names" >&2
        exit 1
    }
    tar -xzf "$published/macos.tar.gz" -C "$published" "$NAME"
    signed "$published/$NAME" || {
        echo "release: the cut fails: the macOS binary $TAP's run $run published is not Developer ID signed" >&2
        exit 1
    }
    push_file "$BUCKET" "bucket/$NAME.json" "target/cut/$NAME.json" "$NAME $version"
    echo "release: $NAME $tag is published ($(($(date +%s) - started))s)"
}

case "${1:-}" in
check)
    [ $# -eq 1 ] || usage
    check
    echo "release: $NAME compiles for $PLATFORMS on $TOOLCHAIN"
    exit 0
    ;;
doctor)
    [ $# -eq 1 ] || usage
    doctor
    echo "release: this Mac builds every platform"
    exit 0
    ;;
build)
    [ $# -eq 3 ] || usage
    check_tag "$2"
    build "${2#v}" "$3"
    echo "release: built $NAME $version, universal, and its formula in $3"
    exit 0
    ;;
dry-run)
    [ $# -eq 2 ] || usage
    check_tag "$2"
    vet || exit 1
    version=${2#v} dry=yes
    base=https://github.com/$TAP/releases/download/$NAME-v$version
    formula -
    exit 0
    ;;
serves)
    [ $# -eq 2 ] || usage
    serves "$2" || exit 1
    echo "release: $2 is the all-in-one build"
    exit 0
    ;;
signed)
    [ $# -eq 2 ] || usage
    signed "$2" || exit 1
    exit 0
    ;;
prepare | publish | cut) [ $# -eq 2 ] || usage ;;
*) usage ;;
esac
check_tag "$2"
tag=$2
# The limit's start: publish's own, or the whole cut's.
started=$(date +%s)
# Room for two runs GitHub gives no runner (about 900s each, when it gives up)
# and a green one (about 200s), and in `cut` the builds (up to about 200s).
limit=${RELEASE_WAIT_LIMIT:-2400}
# dispatched: the last dispatch, asked of GitHub or answered yes, empty before
# the first. ended: how the run last dispatched ended, green or red, empty
# while it goes on. lost: what a cut that fails adds to its reason once a run
# had a job never given a runner.
pushed='' dispatched='' ended='' run='' before='' lost=''
work=$(mktemp -d)
trap end_cut EXIT
trap stopped TERM
case "$1" in
prepare) prepare ;;
publish) publish ;;
cut)
    prepare
    publish
    ;;
esac
