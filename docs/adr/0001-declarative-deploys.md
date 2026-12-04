# 0001: hoist declares a service's production and converges the cloud to it

## Context

The owner decided, on 2026-12-04: a production backend is one stateless binary, an agent-cli tool, run on virtual machines in a cloud's scaling group behind a load balancer, with a managed Postgres and object storage; no Kubernetes, no Postgres of our own. Two regions: Tencent Cloud's international site in Singapore, and its mainland China site. Every tool we build is an agent-cli tool. Of a tool to put such a service online safely: "那 hoist 也做吧".

## Decision

hoist is that tool, for any such service, not one product.

- It is declarative. A service's repository holds one hoist.toml saying what production is to look like; `hoist help formats` is its manual. `plan` answers how the cloud differs from the file, `apply` makes the cloud so, and running either again on an unchanged file and cloud changes nothing.
- hoist keeps no state of its own: what is wanted is read from the file, what is there from the cloud, on every run.
- It does not orchestrate containers, and steers no traffic but by the load balancer and its health check (`/readyz`); DNS is outside it.
- `hoist init` writes the commented file; it writes over nothing, and `--remove` is its undo.
- The file is versioned (`version = 1`); a version hoist does not know is refused.

hoist reads the file with the `toml` crate, not a reader of its own: TOML is no small format (agent-cli's rule is to own a small format's reader), and Flux still checks every function of hoist-core that decides from what it reads.

## Consequences

- A field added to the format is added to the template, which is both what `init` writes and what `help formats` shows; a field the file holds that hoist does not know is refused, so a typo is never ignored.
- Clouds are an enum; a cloud other than Tencent Cloud's two sites is a change to it.
