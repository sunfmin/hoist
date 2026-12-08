# 0002: hoist reaches Tencent Cloud through curl, and changes only what carries its tag

## Context

The owner decided, on 2026-12-04, that a service's resources on Tencent Cloud are built or checked from hoist.toml, "不靠控制台手点": a VPC and subnets ("已有则用"), a security group, a launch configuration and scaling group, a CLB and listener, a TencentDB for PostgreSQL and a COS bucket. hoist tags what it makes and touches only that; it never deletes on its own, only reports in `plan`; its calls are signed with TC3-HMAC-SHA256, the endpoint chosen by site.

## Decision

- **Through curl.** Every call is an HTTPS request made by `curl`, from one module (agent-cli: reach other systems through their CLIs), its headers, body and key on curl's stdin, never its command line. hoist signs API calls itself, over `sha2`; COS has no TC3 API, so curl signs it with `--aws-sigv4`, which COS takes. The key is read from `TENCENTCLOUD_SECRET_ID` and `TENCENTCLOUD_SECRET_KEY`; the two sites are two accounts, so `--region` runs one region under its own key.
- **Named and tagged.** A region's resources are named `<service>-<region>`, at most 55 characters (a scaling group's limit), and tagged `hoist` = `<service>/<region>`. One of that name without the tag is `foreign`: no write names it, and what needs it waits. The VPC alone is used untagged ("已有则用"), and then hoist makes no subnet in it.
- **Nothing deleted.** What is hoist's and the file no longer wants is a `delete` step, never taken; a difference no simple call changes (a Postgres' size, a scaling group's VPC) is `manual`.
- **One write a round.** `apply` reads the region, plans it, makes the next step's one call, and reads again until nothing it can take is left. Within one `apply`, a step taken that the cloud does not show yet is waited for, never taken twice. A stopped `apply` is finished by running it again.
- **One `apply` of a region at a time**, which the person running it sees to. Two at once, or one run again before the cloud shows a create (its answer may have been lost), can make a resource twice: of the creates, only the load balancer's takes an idempotency token, and only a launch configuration's, a scaling group's and a bucket's name is refused a second time. A lock or a claim in COS was weighed and left: the documents do not say that of two conditional PUTs at once one fails, a stopped run would need a person or a guess at the cloud's delay to free it, and a paused run could still write its password late.
- **The Postgres password**, which `CreateInstances` needs, is kept in the Field `POSTGRES_PASSWORD_<REGION>` of the optokens Profile `secrets.profile`. `apply` reads it (`optokens get --fresh`) before the call, and uses the one kept; only when there is none does it make one and keep it (`optokens put --now`). A password kept is never written over, and no Postgres is made while optokens cannot read it or push it, so an `apply` stopped anywhere and run again never loses it, and no agent sees it. Two at once that both find none kept can: the Field then holds the later one's. A Postgres made again after a person deleted it takes the password kept, unless they put another in the Field first.

API calls cost nothing; the resources do. A plan reads a region in about a dozen calls, within the cloud's 20 calls a second per action, so hoist keeps no budget table of calls.

## Consequences

- Another cloud is a module beside this one; `plan`'s steps and `apply`'s loop stay.
- Putting the release on the instances, draining and rollback are later work: until then an instance runs no release.
