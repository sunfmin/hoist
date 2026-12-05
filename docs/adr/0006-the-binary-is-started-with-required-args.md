# 0006: the binary is started with `[binary] args`, required, `{port}` for its port

## Context

The startup script's unit started the service as `/opt/<service>/<service>`, bare. An agent-cli service started bare prints its help and exits: imealagent serves only as `imealagent serve --listen <addr:port>`. Under `Restart=always` it would restart every 5 seconds and never pass `/readyz`, so every `hoist release` would stop on the readiness check (hoist#22). `[binary] port` said which port the binary listens on, but nothing told the binary so.

## Decision

- **`[binary] args`, the arguments the service is started with.** The unit's `ExecStart` runs `/opt/<service>/<service>` with them, after `hoist secrets run … --`.
- **Required, not defaulted.** The format has no `args` that suits every service: a default of none starts an agent-cli service bare, the fault above, and would pass `hoist check` silently. A service with no arguments writes `args = []`. A file written before this is refused as `malformed` until it says its arguments.
- **`{port}` stands for `binary.port`.** The port has one home; the template's example is `args = ["serve", "--listen", "0.0.0.0:{port}"]`.
- **Each argument one word the unit can carry.** An argument that is empty or holds a space or `'` is put in `"`; one holding `"`, `\`, `%` (a systemd specifier), `$` (a variable) or a control character, or that is `;`, is refused as `invalid` rather than escaped.

## Consequences

- Each existing `hoist.toml` needs an `args` line before its next `hoist check`.
- An argument needing a refused character cannot be given here; the binary reads it from its environment (`[secrets.env]`) instead.
