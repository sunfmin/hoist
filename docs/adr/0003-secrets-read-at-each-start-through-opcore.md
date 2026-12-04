# 0003: an instance reads the service's secrets from 1Password at its start, through opcore

## Context

A service's instances need secrets (a database password, an APNs key, a model API key, a signing key) that are never in an image, a configuration or a repository. The owner's rule: secrets go only through optokens and 1Password, and a Rust tool reads 1Password through opcore, a service account in-process, never the `op` CLI. The service account's token reaches the instance through the cloud's instance metadata or its user data, and reads one vault alone.

## Decision

- **Declared by reference.** `[secrets.env]` of hoist.toml maps each variable of the service's environment to a field, `op://<vault>/<item>/<field>` (or with a section), all in one vault. hoist.toml holds no value.
- **Read at each start, into the process alone.** `apply` writes a startup script into the launch configuration's user data. At each boot it installs the hoist that wrote it and starts the service as a systemd unit whose command is `hoist secrets run --env NAME=<reference>… -- /opt/<service>/<service>`: hoist signs in through opcore, reads each field, and execs the service with them in its environment, without the token. Neither the script nor the unit holds a value.
- **The token in user data, read from the metadata.** The token is a comment of the startup script, taken from `HOIST_OP_TOKEN` at `plan` and `apply`; `hoist secrets run` reads it back from the instance's user data at the cloud's metadata address, never from a file hoist writes. Tencent Cloud's user data is not encrypted: whoever may describe the launch configuration may read it, the same people who run `apply`, and the token reads only the service's vault.
- **Never shown.** No answer, fault or plan holds a value or the token: `plan` shows the script as a fingerprint, `secrets check` answers the variables found, and a missing one is a `secret` fault naming the variable and its reference.

## Consequences

- A new token, or a new `[secrets.env]`, is an `update` of the launch configuration: instances made after it start with it; those running keep theirs until they are replaced.
- The instance needs the network to 1Password at each start; a start that cannot reach it does not start the service, and systemd tries again.
- Encrypting the token in user data (with the cloud's KMS and an instance role) is later work.
