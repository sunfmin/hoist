#!/bin/sh
# agent-cli skeleton 28, 93a8b11970caaf9f: agent-cli upgrade rewrites this file while the hash matches the rest of it; delete this line to keep your edits.
# The Postgres a store's `postgres` tests run, the major version below, found
# on the PATH or where pixi installs it; with none, it refuses naming the line
# that installs it.
#
#   tests/postgres.sh              prints the directory of its initdb, pg_ctl
#                                  and postgres; a gate runs it first, so a
#                                  host without it is told so once
#   tests/postgres.sh start <dir>  makes a throwaway cluster in <dir>, made
#                                  if not there, started on a unix socket
#                                  there, and prints its connection string;
#                                  a <dir> too long for the socket's path is
#                                  refused before anything is made;
#                                  first it removes this user's System V
#                                  shared-memory segments no process is
#                                  attached to and whose creator is dead.
#                                  Its data is a copy (a clone where the
#                                  filesystem has them) of a template made
#                                  once per Postgres version and initdb line
#                                  in ${XDG_CACHE_HOME:-~/.cache}/agent-cli/
#                                  postgres; with none there, it runs initdb
#                                  and offers a copy of what that made
#   tests/postgres.sh stop <dir>   stops the cluster in <dir>; its caller
#                                  removes <dir>
set -e
major=18
install="pixi global install postgresql=$major"
bin=
for dir in "$(dirname "$(command -v initdb 2>/dev/null || echo /none/initdb)")" "$HOME/.pixi/bin"; do
    [ -x "$dir/initdb" ] && [ -x "$dir/pg_ctl" ] && [ -x "$dir/postgres" ] || continue
    have=$("$dir/postgres" --version | sed -n 's/^postgres (PostgreSQL) \([0-9]*\).*/\1/p')
    if [ "$have" != "$major" ]; then
        echo "postgres: the tests run PostgreSQL $major, and $dir/postgres is ${have:-of no version it says}. Install it: $install" >&2
        exit 1
    fi
    bin=$dir
    break
done
if [ -z "$bin" ]; then
    echo "postgres: the tests run PostgreSQL $major, and no initdb, pg_ctl and postgres are on the PATH or in ~/.pixi/bin. Install it: $install" >&2
    exit 1
fi
# Copies the data directory $1, which no process writes to, to $2, not there
# yet. On macOS one clonefileat(2) (syscall 462, its directories AT_FDCWD, -2)
# clones it whole, for far less CPU than `cp -c`, which clones its thousand
# files one by one; no command makes that call on a directory, so macOS's perl
# does. clonefile(2) discourages it for directories: it blocks every change
# under $1 until it ends, which Apple's engineers say can stall the system on
# a big tree others use, and is fine where the caller knows its size and place
# (developer.apple.com/forums/thread/818372). This one is small and nothing
# changes it. The call makes all of $2 or nothing, so where it is refused
# (another filesystem, no perl, Linux) `cp` starts clean.
copy() {
    perl -e 'exit !($^O eq "darwin" && syscall(462, -2, $ARGV[0], -2, $ARGV[1], 0) == 0)' "$1" "$2" 2>/dev/null ||
        cp -cR "$1" "$2" 2>/dev/null || { rm -rf "$2" && cp -R "$1" "$2"; }
}
case "${1:-}" in
"")
    echo "$bin"
    ;;
start)
    # The longest path a unix socket may have, which Postgres would refuse
    # only once its data is made.
    limit=103
    if [ "$(uname)" = Linux ]; then limit=107; fi
    socket="$2/s/.s.PGSQL.5432"
    length=$(($(printf %s "$socket" | wc -c)))
    if [ "$length" -gt "$limit" ]; then
        echo "postgres: the socket $socket is $length bytes, over the $limit a unix socket's path may have: start the cluster in a shorter directory (TMPDIR, for a test's)" >&2
        exit 1
    fi
    # A postmaster killed without a clean shutdown leaves its segment, one of
    # the 32 a macOS host allows (kern.sysv.shmmni), until no initdb starts:
    # "could not create shared memory segment: No space left on device". Only
    # a segment with both marks goes, so a live cluster's is never touched.
    # Where `ipcs -mop` does not answer in macOS's columns, none is removed.
    ipcs -mop 2>/dev/null |
        awk -v me="$(id -un)" '$1 == "m" && $5 == me && $7 == "0" && $8 ~ /^[0-9]+$/ { print $2, $8 }' |
        while read -r id creator; do
            kill -0 "$creator" 2>/dev/null || ipcrm -m "$id" 2>/dev/null || true
        done
    mkdir -p "$2/s"
    # The template is named by the full version and the initdb line, so a
    # new release or a changed line makes a new one. Starts that find none
    # each run initdb, and each offers a copy of its data, unstarted: one
    # symlink names the template, and `ln -n` makes it for only one of them,
    # so no lock is held and none is left by a killed start.
    initdb="-A trust -U postgres --no-locale -E UTF8"
    version=$("$bin/postgres" --version | sed -n 's/^postgres (PostgreSQL) \([0-9.]*\).*/\1/p')
    cache="${XDG_CACHE_HOME:-$HOME/.cache}/agent-cli/postgres"
    template="$cache/$version-$(echo "$initdb" | cksum | cut -d' ' -f1)"
    if [ -d "$template" ]; then
        made="$cache/$(readlink "$template")"
        copy "$made" "$2/data"
    else
        # shellcheck disable=SC2086 # the line is words
        "$bin/initdb" $initdb -D "$2/data" >"$2/initdb.log" 2>&1 ||
            { cat "$2/initdb.log" >&2; exit 1; }
        offer="${template##*/}.$$"
        if mkdir -p "$cache" 2>/dev/null && copy "$2/data" "$cache/$offer"; then
            # A link whose template is gone (a cleaned cache) is replaced.
            if [ -L "$template" ] && [ ! -e "$template" ]; then rm -f "$template"; fi
            ln -sn "$offer" "$template" 2>/dev/null || rm -rf "${cache:?}/$offer"
        fi
    fi
    "$bin/pg_ctl" -w -o "-k $2/s -c listen_addresses= -F" start -D "$2/data" -l "$2/log" >/dev/null ||
        { cat "$2/log" >&2; exit 1; }
    echo "host=$2/s user=postgres dbname=postgres"
    ;;
stop)
    "$bin/pg_ctl" -w -m immediate stop -D "$2/data" >/dev/null 2>&1 || true
    ;;
*)
    echo "postgres: usage: $0 [start <dir> | stop <dir>]" >&2
    exit 2
    ;;
esac
