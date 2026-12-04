# Glossary

- **service**: one stateless binary hoist puts into production, named by `service.name` in its hoist.toml.
- **region**: one whole copy of a service in one cloud location: its scaling group, load balancer, Postgres and bucket. A `[[region]]` table; its name is hoist's, its `location` the cloud's.
- **release**: one version of the service's binary, a GitHub release whose asset hoist puts on the instances; the one a region runs is named by its launch configuration's instance tag `hoist-release`, and `hoist release` rolls another on.
- **plan**: what `apply` would change to make the cloud match hoist.toml, read from both and changing nothing.
- **apply**: changes the cloud until it matches hoist.toml; applied again with nothing changed, it changes nothing.
- **step**: one resource in a plan, and what `apply` does to it: `create`, `update`, `ok`, `pending`, `delete`, `foreign` or `manual`.
- **hoist's tag**: `hoist` = `<service>/<region>`, on every resource hoist makes; hoist changes nothing without it.
- **foreign**: a resource of hoist's name without hoist's tag: never changed, and nothing is made beside it.
- **drain**: taking an instance out of the load balancer and waiting for its open requests to finish before it is stopped.
- **rollback**: putting the release that ran before back on a region's instances, as a `release` of that one: by `hoist rollback`, or by `release` itself when a batch fails a check.
- **batch**: the instances a release replaces at once: as many new ones started and passing the load balancer's check, then as many old ones drained and removed.
- **secret**: one variable of the service's environment, declared in `[secrets.env]` as a reference to a field in 1Password (`op://<vault>/<item>/<field>`); its value is read at each instance's start and given to the service's process alone.
- **migration**: running the steps a release's binary has that its store has not, once per release, on a one-off instance outside the scaling group (`hoist migrate`), under a lock only one holds; it keeps the store usable by the release before it.
- **startup script**: what `apply` puts in the launch configuration's user data: at each boot it installs hoist and starts the service through `hoist secrets run`; it holds the service account's token, never a secret's value.
