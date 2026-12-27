//! The `hoist` binary: it parses a command into a `Request`, carries it
//! to `handle` (in-process, the feature `local`), and prints its `Answer`
//! with the exit code the answer derives.

use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

use agent_help::{DryRun, Help};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand, error::ErrorKind};

// Apart from the imports above, so its place does not hang on the name.
use hoist_core::{Answer, Develop, Formats, Refusal, Request, VERSION};
#[cfg(feature = "local")]
use hoist_service as service;

#[cfg(not(feature = "local"))]
compile_error!("no transport: build with the feature `local`");

/// hoist: puts a stateless service binary into production on a cloud's virtual machines, from one declared `hoist.toml`.
///
/// A service is one binary, run on the virtual machines of a cloud's scaling group behind a load balancer, with a managed Postgres and an object storage bucket, in one or more regions. Its repository holds one `hoist.toml` saying what that is to look like ([formats](help:formats)); hoist makes the cloud match it, and running it again changes nothing more. hoist itself holds no service's configuration: which variables a service gets in production, and everything else declared of it, is in that service's `hoist.toml`, and a repository without one declares no deployment. hoist orchestrates no containers and steers no traffic but by the load balancer's health check. How hoist itself is checked, and what each file of its repository is for, is [develop](help:develop).
///
/// Every command prints one JSON object on stdout. A refused command prints `{"error": "…", "faults": [{"code", "message", "fix"}]}` and exits non-zero; its codes:
///
/// {table:refusal}
///
/// Run `hoist <command> --help` before a command's first run. Start with `hoist doctor`, then `hoist init` in the service's repository, `hoist check`, `hoist plan`, and `hoist apply`. When the owner asks for a rollout, run `hoist release <version>` and check `hoist status`.
#[derive(Parser)]
#[command(name = "hoist", version = VERSION)]
#[command(verbatim_doc_comment, disable_help_subcommand = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Reads everything hoist needs, changes nothing, and names the fix of each finding.
    ///
    /// It reads the machine `handle` runs on: that `curl` runs, and that the cloud's key is in `TENCENTCLOUD_SECRET_ID` and `TENCENTCLOUD_SECRET_KEY`. It answers `{"findings": [{"finding": "…", "fix": "…"}]}`, an empty list when all is well, and exits 0 either way.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Doctor,
    /// Writes a commented `hoist.toml` for a service into its repository.
    ///
    /// Run it once, at the top of the service's repository, then edit the file it writes and run `hoist check`. It reads and writes `hoist.toml` in `--dir`, on the machine `handle` runs on. The file is the template [formats](help:formats) shows, `{service}` replaced by `--service`.
    ///
    /// It answers the file's path, whether it changed, and, when it did, the command lines that undo it:
    ///
    /// ```json
    /// {"path": "./hoist.toml", "changed": true, "undo": ["hoist init --dir . --service shop --remove"]}
    /// ```
    ///
    /// Run again on the file it wrote, it answers `"changed": false` and no `undo`. `--remove` removes the file only while it is what init writes for that service, and its `undo` writes it again. `--dry-run` answers the same and writes nothing.
    ///
    /// ## Refusals
    ///
    /// - `exists`: a `hoist.toml` is there that is not what init writes; it is never written over.
    /// - `edited`: with `--remove`, the file there has been edited; it is never removed.
    /// - `invalid`: `--service` is not a name hoist takes.
    /// - `io`: the file could not be read or written.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Init {
        /// The service's name: lowercase letters, digits and `-`, a letter first.
        #[arg(long, value_name = "NAME", verbatim_doc_comment)]
        service: String,
        /// The directory of the service's repository; the current one when left out.
        #[arg(long, value_name = "DIR", default_value = ".", verbatim_doc_comment)]
        dir: String,
        /// Removes the `hoist.toml` init wrote, instead of writing it: the undo of `hoist init`.
        #[arg(long, verbatim_doc_comment)]
        remove: bool,
        #[command(flatten)]
        dry_run: DryRun,
    },
    /// Reads `hoist.toml` and answers its service and regions, or every fault in it.
    ///
    /// Run it after each edit of the file. It reads `hoist.toml` in `--dir`, on the machine `handle` runs on, and changes nothing. It answers the service and its regions, in the file's order:
    ///
    /// ```json
    /// {"service": "shop", "regions": ["intl", "cn"]}
    /// ```
    ///
    /// ## Refusals
    ///
    /// - `missing`: there is no `hoist.toml` in `--dir`.
    /// - `malformed`: it is not TOML, or a key is unknown, missing or of the wrong type; one fault, naming the line.
    /// - `invalid`: a rule of [formats](help:formats) is broken; one fault per rule, all at once.
    /// - `io`: the file could not be read.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Check {
        /// The directory of the service's repository; the current one when left out.
        #[arg(long, value_name = "DIR", default_value = ".", verbatim_doc_comment)]
        dir: String,
    },
    /// Answers how the cloud differs from `hoist.toml`, each resource's step, and changes nothing.
    ///
    /// Run it before `hoist apply`, and after it to see the cloud settled. It reads `hoist.toml` in `--dir`, then each region from the cloud with reads only (Describe calls, `GetUserAppId`, a HEAD and a GET of the bucket), through `curl`, signed with the key in `TENCENTCLOUD_SECRET_ID` and `TENCENTCLOUD_SECRET_KEY`; run it as `(eval "$(optokens env <profile>)"; hoist plan)`. A region whose cloud account has its own key is planned alone, `--region <name>`, under that key.
    ///
    /// Every resource of a region is named `<service>-<region>` and tagged `hoist` = `<service>/<region>`: a VPC with a subnet per zone, a security group and its rules, a launch configuration, a public CLB and its TCP listener on `load_balancer.port`, a scaling group behind it, a Postgres and a COS bucket (`<bucket.name>-<AppId>`). A VPC of that name is used even without the tag, and hoist then makes no subnet in it. It answers each region's steps, in the order `apply` takes them:
    ///
    /// ```json
    /// {"plan": [{"region": "intl", "location": "ap-singapore", "steps": [
    ///   {"resource": "vpc", "name": "shop-intl", "action": "ok", "id": "vpc-1a2b3c4d"},
    ///   {"resource": "scaling_group", "name": "shop-intl", "action": "update", "id": "asg-5e6f7a8b",
    ///    "changes": [{"field": "max", "now": "4", "want": "6"}]},
    ///   {"resource": "postgres", "name": "shop-intl", "action": "create"}]}]}
    /// ```
    ///
    /// Each step's `action`: `create` (not there: `apply` makes it), `update` (hoist's, and `changes` differ: `apply` changes them), `ok`, `pending` (being made), `delete` (hoist's, and the file no longer wants it: never deleted, only reported; delete it by hand), `foreign` (its name is taken by one without hoist's tag: never changed), `manual` (it differs in a way `apply` does not change, or was made more than once; `why` says what to do). A `create` step after a `foreign` or `manual` one may wait for it, and says so in `why`.
    ///
    /// A VPC, security group, load balancer or Postgres made more than once (two `apply` at once, or one run again too early) is one `manual` step for each, with its `id`. `apply` changes none of them, and adds nothing to them: a subnet, rule or listener of theirs may show as `create`, or not at all, until one is left. Find the one in use: the Postgres whose address the service's store names and which holds its data (each was made with the password kept, so the password does not tell); the load balancer the scaling group and the service's DNS name; the security group the launch configuration names; the VPC the load balancer, scaling group and Postgres are in. Then delete the others in the console, or take the tag `hoist` off them (one untagged is left alone, and still billed), and run `hoist plan` again.
    ///
    /// ## Refusals
    ///
    /// - `missing`, `malformed`, `invalid`: as `hoist check`.
    /// - `usage`: `--region` names no region of the file.
    /// - `credentials`: the key is not in the environment.
    /// - `cloud`: the cloud refused a call; each region's fault names the action and the cloud's code. `UnauthorizedOperation` means the key's CAM user lacks read access to that service.
    /// - `tool`: `curl` did not run or reach the cloud.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Plan {
        /// The directory of the service's repository; the current one when left out.
        #[arg(long, value_name = "DIR", default_value = ".", verbatim_doc_comment)]
        dir: String,
        /// Plans this region of the file alone; every region when left out.
        #[arg(long, value_name = "NAME", verbatim_doc_comment)]
        region: Option<String>,
    },
    /// Makes the cloud match `hoist.toml`: takes each `create` and `update` step of `hoist plan`, and deletes nothing.
    ///
    /// Run it after `hoist plan` shows what it will do; it makes resources that cost money (instances, a CLB, a Postgres). It reads and writes as `hoist plan` reads, region after region (`--region` for one). Each round reads the region again, plans it, and makes the next step's one call, so a run stopped midway is finished by running it again; while a resource is being made (a CLB, a Postgres) it waits, `HOIST_POLL_MS` milliseconds between reads (5000), what needs it. Applied to a cloud that matches the file, it makes no write.
    ///
    /// Run one `apply` of a region at a time: two at once can each make the same resource, and lose the Postgres password. After one that was stopped, or whose `curl` failed in a create, the cloud may have made what it does not show yet: run `hoist plan` until it shows it, or a few minutes have passed, then `apply` again.
    ///
    /// It changes only what carries hoist's tag. A `foreign` resource is never changed, a `delete` step never taken, a `manual` one left for a person. A Postgres is made with the administrator `hoist` and the password in the optokens Profile `secrets.profile`, Field `POSTGRES_PASSWORD_<REGION>`; when there is none, `apply` makes one and keeps it there before the Postgres is made (`optokens put --now`). It never writes over one kept: to make a new Postgres with another, put that in the Field first (`optokens put <profile> --field-from-stdin <Field> --now`). No instance runs a release until `hoist release` names one; the startup script `apply` writes starts the release the launch configuration names, so `apply` never changes which release runs.
    ///
    /// It answers each region's writes, in order, and its steps after them, as `hoist plan` answers them:
    ///
    /// ```json
    /// {"applied": [{"region": "intl", "location": "ap-singapore",
    ///   "writes": [{"call": "CreateVpc", "resource": "vpc", "name": "shop-intl"}],
    ///   "steps": [{"resource": "vpc", "name": "shop-intl", "action": "ok", "id": "vpc-1a2b3c4d"}]}]}
    /// ```
    ///
    /// `--dry-run` answers the steps `hoist plan` does, and no writes.
    ///
    /// ## Refusals
    ///
    /// As `hoist plan`, and:
    ///
    /// - `cloud`: the cloud refused a write; the message names the writes made before it, and `apply` again goes on from them.
    /// - `tool`: `curl` failed, or `optokens` could not read or keep the Postgres password (then no Postgres is made).
    /// - `unsettled`: a resource was still being made after its last read; run `hoist plan`, then `hoist apply` again.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Apply {
        /// The directory of the service's repository; the current one when left out.
        #[arg(long, value_name = "DIR", default_value = ".", verbatim_doc_comment)]
        dir: String,
        /// Applies this region of the file alone; every region when left out.
        #[arg(long, value_name = "NAME", verbatim_doc_comment)]
        region: Option<String>,
        #[command(flatten)]
        dry_run: DryRun,
    },
    /// The service's secrets, read from 1Password: `check` sees each is there, `run` starts the service with them.
    ///
    /// `[secrets.env]` of `hoist.toml` names each variable of the service's environment and the field of 1Password it is read from ([formats](help:formats)). `hoist apply` puts a startup script in each instance's user data: at each boot it installs this hoist and starts the service as `hoist secrets run … -- /opt/<service>/<service> <[binary].args>`, which reads each field through a service account and gives the values to the service's process alone, never to a file. The script holds the account's token, which hoist takes from `HOIST_OP_TOKEN`; `hoist plan` shows the script only as a fingerprint.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Secrets {
        #[command(subcommand)]
        command: SecretsCommand,
    },
    /// Runs a release's database migration once, on a one-off instance, before the release reaches the scaling group.
    ///
    /// Run it before each release whose binary migrates its store, and before `hoist apply` of that release: the instances of the scaling group never migrate the store at their start, so many of them starting at once do not each run it. The service is an agent-cli tool whose store is Postgres: opening the store runs the migration steps it has not run, its version the one row of `store_version`.
    ///
    /// For each region (`--region` for one) it reads the region as `hoist plan` does, then makes one instance outside the scaling group, of the region's type and image, in hoist's subnet and security group, named `<service>-<region>-migrate` and tagged as hoist's; on it, through the cloud's automation agent (TAT), it installs this hoist and release `--version`'s binary ([formats](help:formats), `[binary]`), and runs `hoist secrets run … -- hoist migrate run --store <[migrate].store> -- <binary> <[migrate].args>`. It reads that answer back and terminates the instance, whatever the migration did. It makes the instance with a timer that terminates it two hours on, should hoist be stopped before it does. It answers each region's store before and after:
    ///
    /// ```json
    /// {"migrated": [{"region": "intl", "location": "ap-singapore", "version": "v1.4.0", "before": 3, "after": 5}]}
    /// ```
    ///
    /// ## The rule of a migration
    ///
    /// A migration must keep the store readable and writable by the release before it: while a release rolls out, instances of the old binary and the new one run against the same store at once. Add a table, a column with a default, an index; drop or rename only in a release after the one that stopped using it. The old binary refuses a store newer than its steps on open (`store_newer`): an instance of it that starts after the migration does not start, so roll the new release out right after.
    ///
    /// ## Refusals
    ///
    /// - `missing`, `malformed`, `invalid`, `usage`, `credentials`, `tool`: as `hoist plan`; `invalid` too when the file has no `[migrate]`.
    /// - `cloud`: the cloud refused a call, or the region has no subnet or security group of hoist's yet (run `hoist apply` first).
    /// - `unsettled`: the instance did not run, or the migration did not end, in time; the instance is terminated.
    /// - `locked`, `migration`, `store`: as `hoist migrate run`, from the instance.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    #[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
    Migrate {
        #[command(subcommand)]
        command: Option<MigrateCommand>,
        /// The release to migrate to: the tag of the GitHub release whose binary runs the migration.
        #[arg(long, value_name = "TAG", required = true, verbatim_doc_comment)]
        version: Option<String>,
        /// The directory of the service's repository; the current one when left out.
        #[arg(long, value_name = "DIR", default_value = ".", verbatim_doc_comment)]
        dir: String,
        /// Migrates this region of the file alone; every region when left out.
        #[arg(long, value_name = "NAME", verbatim_doc_comment)]
        region: Option<String>,
    },
    /// Rolls a release onto each region's instances, a batch at a time, and puts the region back on the release before when a batch fails a check.
    ///
    /// When the owner requests a rollout, wait for the service's release script to publish the asset named in `[binary]` ([formats](help:formats)). Use that GitHub release's tag. The command reads and writes as `hoist apply` does, one region at a time (`--region` for one). Run `hoist apply` first to create the region.
    ///
    /// Run it in the service's repository with `TENCENTCLOUD_SECRET_ID`, `TENCENTCLOUD_SECRET_KEY` and `HOIST_OP_TOKEN` in the environment. For example, if the `shop` optokens Profile holds all three, deploy `v1.4.0` with `(exports=$(optokens env shop) && eval "$exports" && hoist release v1.4.0)`.
    ///
    /// In each region, in order:
    ///
    /// 1. When the file has `[migrate]`, it runs the release's migration as `hoist migrate` does; a refused migration releases nothing.
    /// 2. It sets the launch configuration to the release: its startup script fetches that release's asset into `/opt/<service>` at each boot, and its instance tags `hoist-release` and `hoist-previous` name the release and the one before it. The cloud puts them on each instance it starts; `hoist apply` keeps them, and `hoist status` reads them.
    /// 3. Batch after batch (`--batch`, one by default) it replaces each instance of another release: it scales the group out by the batch, and waits until each new instance is in service and passes the load balancer's check of `health_check` (`/readyz`), at most `--ready-timeout` seconds; an instance takes no traffic before its check passes. Then each old instance is taken out of the load balancer, its service stopped (`systemctl stop`: SIGTERM, and at most 90 seconds to exit before it is killed), and removed from the group, which terminates it.
    /// 4. After each batch it waits `--bake` seconds and reads the load balancer's 5xx ratio over them from the cloud's monitor (`ClbHttp5xx` of `TotalReq`); over `--max-5xx` percent stops the release. The load balancer counts HTTP answers only on an HTTP or HTTPS listener: on the TCP listener `apply` makes, each batch answers `"check": "unmeasured"`, and only the readiness check can stop it. Fewer than 100 requests answer `"quiet"`, not judged.
    ///
    /// A batch that fails a check stops the release: the new instances that never passed are removed, the launch configuration is set back to the release before, and the region rolled back onto it, refused `rolled_back`. Run on a region all of whose instances run the release already, it changes nothing; stopped by a fault midway, it goes on from where it stopped when run again. It answers each region's batches:
    ///
    /// ```json
    /// {"released": [{"region": "intl", "location": "ap-singapore", "version": "v1.4.0", "from": "v1.3.0",
    ///   "migrated": {"before": 3, "after": 5},
    ///   "batches": [{"added": ["ins-2c3d4e5f"], "removed": ["ins-1a2b3c4d"], "errors": {"check": "measured", "errors": 0, "requests": 5120}}]}]}
    /// ```
    ///
    /// ## Refusals
    ///
    /// - `missing`, `malformed`, `usage`, `credentials`, `tool`: as `hoist apply`; `usage` too when the version is not a tag.
    /// - `invalid`: as `hoist check`, and when the group has no room for a batch more than `desired`.
    /// - `cloud`: the cloud refused a call, or `apply` has not made the region; the message says what was written.
    /// - `locked`, `migration`, `store`, `unsettled`: as `hoist migrate`; nothing was rolled.
    /// - `rolled_back`: a batch failed a check, named in the message, and the region is back on the release before.
    /// - `stuck`: a batch failed a check, and the region could not be put back (the first release, or the roll back failed); `hoist status` says what runs.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Release {
        /// The release to roll out: the tag of the GitHub release whose asset the instances run.
        #[arg(value_name = "VERSION", verbatim_doc_comment)]
        version: String,
        /// The directory of the service's repository; the current one when left out.
        #[arg(long, value_name = "DIR", default_value = ".", verbatim_doc_comment)]
        dir: String,
        /// Releases onto this region of the file alone; every region when left out.
        #[arg(long, value_name = "NAME", verbatim_doc_comment)]
        region: Option<String>,
        #[command(flatten)]
        rollout: RolloutArgs,
    },
    /// Rolls each region back onto the release before the one it runs.
    ///
    /// Run it when a release that passed its checks misbehaves. The release before is the one the launch configuration's tag `hoist-previous` names; it is rolled out as `hoist release` rolls one, without a migration, and becomes the current one, the one it replaced the one before. It answers as `hoist release`.
    ///
    /// ## Refusals
    ///
    /// As `hoist release`, and:
    ///
    /// - `no_release`: the region names no release before the current one.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Rollback {
        /// The directory of the service's repository; the current one when left out.
        #[arg(long, value_name = "DIR", default_value = ".", verbatim_doc_comment)]
        dir: String,
        /// Rolls back this region of the file alone; every region when left out.
        #[arg(long, value_name = "NAME", verbatim_doc_comment)]
        region: Option<String>,
        #[command(flatten)]
        rollout: RolloutArgs,
    },
    /// Answers each region's release, and each instance's release, state and health, changing nothing.
    ///
    /// Run it after `hoist release`, and to see what runs. It reads as `hoist plan` reads, and the scaling group's instances, their tags and the load balancer's check of them. Each instance's `state` is the scaling group's (`IN_SERVICE` serves), `healthy` whether the load balancer's check of `health_check` passes on it:
    ///
    /// ```json
    /// {"status": [{"region": "intl", "location": "ap-singapore", "release": "v1.4.0", "previous": "v1.3.0",
    ///   "instances": [{"id": "ins-2c3d4e5f", "release": "v1.4.0", "state": "IN_SERVICE", "healthy": true}]}]}
    /// ```
    ///
    /// ## Refusals
    ///
    /// - `missing`, `malformed`, `invalid`, `usage`, `credentials`, `tool`: as `hoist plan`.
    /// - `cloud`: the cloud refused a call, or `apply` has not made the region.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Status {
        /// The directory of the service's repository; the current one when left out.
        #[arg(long, value_name = "DIR", default_value = ".", verbatim_doc_comment)]
        dir: String,
        /// Reads this region of the file alone; every region when left out.
        #[arg(long, value_name = "NAME", verbatim_doc_comment)]
        region: Option<String>,
    },
    /// Shows one topic of this manual, or all of it.
    ///
    /// `hoist help all` shows the whole manual. With no topic it answers what `hoist --help` does.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Help {
        /// The topic, or `all`.
        #[arg(verbatim_doc_comment)]
        topic: Option<String>,
    },
}

/// How a release rolls, and what stops it.
#[derive(clap::Args)]
struct RolloutArgs {
    /// How many instances are replaced at a time: the scaling group needs room for that many more than `desired`, within `max`.
    #[arg(long, value_name = "N", default_value_t = 1, verbatim_doc_comment)]
    batch: u32,
    /// How long, in seconds, each new instance has to pass the load balancer's check before the release stops.
    #[arg(long, value_name = "SECS", default_value_t = 600, verbatim_doc_comment)]
    ready_timeout: u64,
    /// How long, in seconds, it waits after each batch before it reads the 5xx ratio: the cloud's monitor counts a minute at a time, a few minutes late.
    #[arg(long, value_name = "SECS", default_value_t = 300, verbatim_doc_comment)]
    bake: u64,
    /// The most 5xx answers, in percent of the load balancer's requests over a bake window, before the release stops.
    #[arg(
        long = "max-5xx",
        value_name = "PERCENT",
        default_value_t = 1,
        verbatim_doc_comment
    )]
    max_5xx: u32,
}

impl RolloutArgs {
    fn rollout(self) -> hoist_core::release::Rollout {
        hoist_core::release::Rollout {
            batch: self.batch,
            ready_secs: self.ready_timeout,
            bake_secs: self.bake,
            max_5xx: self.max_5xx,
        }
    }
}

#[derive(Subcommand)]
enum SecretsCommand {
    /// Sees that each reference of `[secrets.env]` is in 1Password, and prints no value.
    ///
    /// Run it after editing `[secrets.env]`, and before `hoist apply`. It reads `hoist.toml` in `--dir`, then each field from the vault its references name, signed in with the service account's token in `HOIST_OP_TOKEN`; run it as `(eval "$(optokens env <profile>)"; hoist secrets check)`. It changes nothing, and answers the vault and each variable found, never a value:
    ///
    /// ```json
    /// {"vault": "shop", "checked": ["APNS_KEY", "DATABASE_URL"]}
    /// ```
    ///
    /// With no `[secrets.env]` it answers `{"vault": "", "checked": []}` and reads nothing.
    ///
    /// ## Refusals
    ///
    /// - `missing`, `malformed`, `invalid`: as `hoist check`.
    /// - `secret`: a reference is not in the vault; one fault per one missing, naming its variable and its reference.
    /// - `credentials`: `HOIST_OP_TOKEN` is not set, or 1Password refused it or its vault.
    /// - `tool`: 1Password could not be reached.
    #[command(verbatim_doc_comment)]
    Check {
        /// The directory of the service's repository; the current one when left out.
        #[arg(long, value_name = "DIR", default_value = ".", verbatim_doc_comment)]
        dir: String,
    },
    /// Starts a command with each secret in its environment: run by the startup script on each instance, not by the agent.
    ///
    /// Each `--env NAME=op://<vault>/<item>/<field>` is read from 1Password, all from one vault, and the command after `--` is run in place of hoist with them in its environment, without the token. The token is read from the startup script at `--token-url` (the instance's user data, from the cloud's metadata), else from `HOIST_OP_TOKEN`; with no `--env` it reads nothing. It prints nothing once the command runs; only when it cannot does it answer a refusal, which names no value.
    ///
    /// ## Refusals
    ///
    /// - `usage`: an `--env` is not `NAME=<reference>`, the references name two vaults, or there is no command, or it does not run.
    /// - `secret`, `credentials`, `tool`: as `hoist secrets check`.
    #[command(verbatim_doc_comment)]
    Run {
        /// Where the startup script holding the token is read from: the instance's user data.
        #[arg(long, value_name = "URL", verbatim_doc_comment)]
        token_url: Option<String>,
        /// A variable and its reference, `NAME=op://<vault>/<item>/<field>`; given once per variable.
        #[arg(long, value_name = "NAME=REFERENCE", verbatim_doc_comment)]
        env: Vec<String>,
        /// The command to run, and its arguments, after `--`.
        #[arg(last = true, value_name = "COMMAND", verbatim_doc_comment)]
        command: Vec<String>,
    },
}

#[derive(Subcommand)]
enum MigrateCommand {
    /// Runs a command holding the store's migration lock, and answers the store's version before and after: run on the one-off instance by `hoist migrate`, not by the agent.
    ///
    /// It connects to the store whose connection string is in the environment variable `--store` and takes a session advisory lock of hoist's own; while another `hoist migrate run` holds it, it runs nothing and refuses `locked`. Holding it, it reads the store's version (the one row of `store_version`, 0 while that table is not made), runs the command after `--` (the release's binary, which migrates the store as it opens it) with the same environment, reads the version again, and lets the lock go:
    ///
    /// ```json
    /// {"before": 3, "after": 5}
    /// ```
    ///
    /// What the command prints is not printed; when it fails, the refusal holds its last lines.
    ///
    /// ## Refusals
    ///
    /// - `usage`: there is no command after `--`.
    /// - `locked`: another `hoist migrate run` holds the lock; nothing ran.
    /// - `migration`: the command did not run, or exited non-zero; the message holds its last lines and the version before it.
    /// - `store`: `--store` is not set, or the store could not be reached or read.
    #[command(verbatim_doc_comment)]
    Run {
        /// The environment variable that holds the store's connection string (`postgres://…` or `host=… dbname=…`).
        #[arg(long, value_name = "NAME", verbatim_doc_comment)]
        store: String,
        /// The command that migrates the store, and its arguments, after `--`.
        #[arg(
            last = true,
            required = true,
            value_name = "COMMAND",
            verbatim_doc_comment
        )]
        command: Vec<String>,
    },
}

/// The manual: every command, and the refusal codes.
fn help() -> Help {
    Help::new(Cli::command())
        .table::<Refusal>("refusal")
        .topic::<Formats>()
        .topic::<Develop>()
}

/// What the binary prints: Markdown help, or one JSON answer.
enum Printed {
    Help(String),
    Answer(Answer),
}

/// Runs `hoist` with `args`, its own name first: prints its one answer on
/// stdout and returns its exit code.
pub fn main(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let (text, code) = match run(args) {
        Printed::Help(markdown) => (markdown, 0),
        Printed::Answer(answer) => (json(&answer), answer.exit_code().get()),
    };
    // A reader that closed early (a broken pipe) is a quiet end.
    let _ = write!(io::stdout().lock(), "{text}");
    ExitCode::from(code)
}

/// Parses `args` and answers them.
fn run(args: impl IntoIterator<Item = OsString>) -> Printed {
    let help = help();
    let command = match help.clap() {
        Ok(command) => command,
        Err(error) => return Printed::Answer(Answer::usage(error.to_string())),
    };
    let matches = match command.try_get_matches_from(args) {
        Ok(matches) => matches,
        // `--help` and `-h`, at any depth: clap answers from the manual.
        // `--version` and `-V`: `hoist <version>`.
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            return Printed::Help(error.to_string());
        }
        Err(error) => return usage(error),
    };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => return usage(error),
    };
    // Carries a request to `handle` in this process.
    #[cfg(feature = "local")]
    let local = service::handle;
    let transport = local;
    let request = match cli.command {
        Command::Help { topic } => {
            let markdown = match topic {
                None => help.index(),
                Some(topic) => help.topic_help(&topic),
            };
            return match markdown {
                Ok(markdown) => Printed::Help(markdown),
                Err(error) => Printed::Answer(Answer::usage(error.to_string())),
            };
        }
        Command::Doctor => Request::Doctor,
        Command::Init {
            service,
            dir,
            remove,
            dry_run,
        } => Request::Init {
            dir,
            service,
            remove,
            dry_run: dry_run.dry_run,
        },
        Command::Check { dir } => Request::Check { dir },
        Command::Plan { dir, region } => Request::Plan { dir, region },
        Command::Apply {
            dir,
            region,
            dry_run,
        } => Request::Apply {
            dir,
            region,
            dry_run: dry_run.dry_run,
        },
        Command::Secrets {
            command: SecretsCommand::Check { dir },
        } => Request::SecretsCheck { dir },
        Command::Secrets {
            command:
                SecretsCommand::Run {
                    token_url,
                    env,
                    command,
                },
        } => Request::SecretsRun {
            token_url,
            env,
            program: command,
        },
        Command::Migrate {
            command: Some(MigrateCommand::Run { store, command }),
            ..
        } => Request::MigrateRun {
            store,
            program: command,
        },
        Command::Migrate {
            command: None,
            version,
            dir,
            region,
        } => Request::Migrate {
            dir,
            region,
            version: version.unwrap_or_default(),
        },
        Command::Release {
            version,
            dir,
            region,
            rollout,
        } => Request::Release {
            dir,
            region,
            version,
            rollout: rollout.rollout(),
        },
        Command::Rollback {
            dir,
            region,
            rollout,
        } => Request::Rollback {
            dir,
            region,
            rollout: rollout.rollout(),
        },
        Command::Status { dir, region } => Request::Status { dir, region },
    };
    Printed::Answer(transport(request))
}

/// The answer to arguments clap refused.
fn usage(error: clap::Error) -> Printed {
    Printed::Answer(Answer::usage(error.to_string().trim_end().to_owned()))
}

/// `answer` as one line of JSON.
fn json(answer: &Answer) -> String {
    match serde_json::to_string(answer) {
        Ok(line) => format!("{line}\n"),
        Err(error) => format!("{{\"error\": \"{error}\"}}\n"),
    }
}

#[cfg(test)]
mod tests {
    /// The one test a tool needs for its manual.
    #[test]
    fn the_manual_is_whole() {
        agent_help::check(&super::help()).unwrap();
    }

    /// clap refuses a malformed command tree here, not when a run reaches it.
    #[test]
    fn the_command_tree_is_well_formed() {
        <super::Cli as clap::CommandFactory>::command().debug_assert();
    }
}
