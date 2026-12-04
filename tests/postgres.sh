#!/bin/sh
# The Postgres a store's `postgres` tests run, the major version below, found
# on the PATH or where pixi installs it; with none, it refuses naming the line
# that installs it.
#
#   tests/postgres.sh              prints the directory of its initdb, pg_ctl
#                                  and postgres; a gate runs it first, so a
#                                  host without it is told so once
#   tests/postgres.sh start <dir>  makes a throwaway cluster in <dir>, an
#                                  empty directory, started on a unix socket
#                                  there, and prints its connection string
#   tests/postgres.sh stop <dir>   stops the cluster in <dir>; its caller
#                                  removes <dir>
#
# Keep <dir> short: a unix socket's path is at most 103 bytes on macOS.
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
case "${1:-}" in
"")
    echo "$bin"
    ;;
start)
    mkdir -p "$2/s"
    "$bin/initdb" -A trust -U postgres --no-locale -E UTF8 -D "$2/data" >"$2/initdb.log" 2>&1 ||
        { cat "$2/initdb.log" >&2; exit 1; }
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
