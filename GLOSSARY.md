# Glossary

- **service**: one stateless binary hoist puts into production, named by `service.name` in its hoist.toml.
- **region**: one whole copy of a service in one cloud location: its scaling group, load balancer, Postgres and bucket. A `[[region]]` table; its name is hoist's, its `location` the cloud's.
- **release**: one version of the service's binary, a GitHub release whose asset hoist puts on the instances.
- **plan**: what `apply` would change to make the cloud match hoist.toml, read from both and changing nothing.
- **apply**: changes the cloud until it matches hoist.toml; applied again with nothing changed, it changes nothing.
- **step**: one resource in a plan, and what `apply` does to it: `create`, `update`, `ok`, `pending`, `delete`, `foreign` or `manual`.
- **hoist's tag**: `hoist` = `<service>/<region>`, on every resource hoist makes; hoist changes nothing without it.
- **foreign**: a resource of hoist's name without hoist's tag: never changed, and nothing is made beside it.
- **drain**: taking an instance out of the load balancer and waiting for its open requests to finish before it is stopped.
- **rollback**: putting the release that ran before back on a region's instances, as an `apply` of that release.
