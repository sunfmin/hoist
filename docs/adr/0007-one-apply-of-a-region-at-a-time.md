# 0007: One apply of a region at a time, and the Postgres password kept is the one used

## Context

hoist keeps no state of its own (ADR 0001), so what an `apply` has taken is known to that run alone. A second one beside it, or one run again before the cloud shows a create (whose answer may have been lost), plans the same create again. Of the creates, only the load balancer's takes an idempotency token, and only a launch configuration's, a scaling group's and a bucket's name is refused a second time.

## Decision

- **One `apply` of a region at a time**, which whoever runs it sees to. Two at once, or a rerun before the cloud shows a create, can make a resource twice.
- **A resource made twice is reported, never chosen between.** Each VPC, security group, load balancer or Postgres of hoist's name and tag, when there is more than one, is a `manual` step with its id; `apply` writes to none, and what needs it waits. Not `delete`: that says the file does not want it, and one of them is in use.
- **The password** is in the Field `POSTGRES_PASSWORD_<REGION>` of the optokens Profile `secrets.profile`. `apply` reads it (`optokens get --fresh`) before `CreateInstances` and uses the one kept; when there is none, it makes one and keeps it (`optokens put --now`).
- A password kept is never written over, and no Postgres is made while optokens cannot read it or push it, so an `apply` stopped anywhere and run again never loses it, and no agent sees it. Two at once that both find none kept can lose it: the Field then holds the later one's.

A lock or a claim in COS was weighed and left. Tencent's documents do not say that of two conditional PUTs at once one fails; a stopped run would need a person, or a guess at the cloud's delay, to free it; and a paused run could still write its password late.

## Consequences

- A Postgres made again after a person deleted it takes the password kept, unless they put another in the Field first.
- `models/Apply.tla` and the simulation (`tests/sim`) hold what is promised; the two cases that are not are kept as the model's counterexamples.
