# 0005: a release rolls onto a region a batch at a time, and a failed check rolls it back

## Context

The owner decided, on 2026-12-04: once factorium cuts a new version, it is to replace the instances one at a time without stopping the service, and go back by itself when something is wrong. The service answers `/readyz` behind the load balancer and exits gracefully on SIGTERM. Tencent Cloud's monitor counts HTTP answers (`ClbHttp5xx`, `TotalReq`) on a layer-7 listener alone; the listener `apply` makes is TCP, the service ending TLS itself.

## Decision

- **The release is the launch configuration's.** `hoist release <version>` sets its instance tags `hoist-release` (and `hoist-previous`, the one before) and its startup script, which fetches that release's asset. The cloud tags each instance it starts, so which instance runs which release is read from the cloud; hoist keeps no state of its own. `apply` keeps the release the launch configuration names.
- **A batch at a time, new before old.** It scales the group out by a batch, waits for each new instance to pass the load balancer's check of `/readyz`, then takes each old one out of the load balancer, stops its service (SIGTERM, at most 90 seconds), and removes it. The migration (`hoist migrate`) runs first.
- **A failed check rolls back.** A new instance not ready in time, or a 5xx ratio over its bound after a batch, stops the release, and the region is rolled back onto the release before.
- **No 5xx ratio on a TCP listener.** On it each batch answers `unmeasured`, never passed; only the readiness check guards the release until the listener is layer 7.

## Consequences

- `hoist rollback` is a release of `hoist-previous`; `hoist status` reads the tags and the load balancer's check of each instance.
- A release needs room for one batch more than `desired` within `max`.
- A release run again after a fault goes on from the instances still of another release.
