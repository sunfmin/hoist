`hoist.toml` is the one file that says what a service is to look like in production; `hoist init` writes it, and every other command reads it.

It lives at the top of the service's repository. hoist reads it whole on every run and keeps no other record of what it wants: what the cloud holds is read from the cloud each time.

## Its rules

- Every key below is required but `binary.token`, `ingress`, `secrets.env` and `[migrate]`, which may be left out; `binary.token` and `[migrate]` are shown commented out, and `binary.token` and `migrate.store` must each be a variable of `[secrets.env]`. A key not below, a value of the wrong type, or text that is not TOML is refused as `malformed`, naming the line.
- A file that reads is then held to every rule its comments state (a name's characters, `min <= desired <= max`, a health check path starting with `/`, an IPv4 CIDR, a Postgres storage of at least the least); each rule broken is one `invalid` fault, all of them at once.
- `[secrets.env]` is every variable hoist gives the service's process: one not named there, hoist does not set, whatever the optokens Profile holds. Each is a reference to 1Password, never a plain value: a setting that is no secret goes in `binary.args`, or in a field of the vault.
- `{service}` in the file below stands for the name given to `hoist init --service`.
- Run `hoist check` after editing it: it answers the service and its regions, or every fault.

## The file `hoist init` writes

