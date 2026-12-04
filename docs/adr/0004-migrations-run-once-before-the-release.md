# 0004: a release's migration runs once, before the release, on a one-off instance

## Context

The owner decided, on 2026-12-04: the service runs as many instances of one stateless binary, an agent-cli tool whose store is a managed Postgres. "多实例时，数据库迁移必须在发布前单独跑一次，不能每台机器启动时各跑一遍"; it runs on a temporary instance, or a one-off task outside the scaling group, with the new release's binary, under the database's advisory lock, and answers the store's version before and after. A migration must stay compatible with the release before it, which runs beside the new one while a release rolls out.

## Decision

- **`hoist migrate --version <tag>`, before the release.** For each region it makes one instance outside the scaling group (`<service>-<region>-migrate`, hoist's tag, in hoist's subnet and security group), runs the migration there through the cloud's automation agent (TAT), reads its answer, and terminates it whatever happened. The managed Postgres is reachable only inside the VPC, so the migration runs there, never on the machine that runs hoist. The instance is made with a timer that terminates it should hoist be stopped first.
- **What migrates is the release's own binary.** agent-cli-runtime's `pg::Store` runs the steps a store has not run when it is opened; `[migrate]` of hoist.toml names the variable of `[secrets.env]` holding the store's connection string and the binary's arguments for a command that opens it. hoist owns no migration step.
- **One at a time, by a lock of hoist's own.** `hoist migrate run`, on the instance, takes a session advisory lock (`pg_try_advisory_lock`) on a key of its own, not the key each of the runtime's steps takes in its transaction, which the binary must still get. A second migration while one holds it runs nothing and is refused `locked`.
- **Compatible with the release before it.** The rule is `hoist migrate --help`'s: add, never drop or rename, in the release that migrates; drop in a later release.

## Consequences

- The instance needs the network to GitHub (hoist's and the release's archives) and to 1Password, as every instance of the scaling group does.
- Which release the scaling group runs, and rolling it out, stay `apply`'s and later work; `migrate` changes only the store.
