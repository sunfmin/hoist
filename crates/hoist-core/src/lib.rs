//! What `hoist` decides: each command as data (a `Request`), what it
//! answers (an `Answer`) and why it refuses (a `Refusal`). Pure: no I/O;
//! Flux checks every function, none trusted or ignored.

// Flux's refinements of the standard library: without them a slice has no
// length Flux knows of. Both are empty outside Flux.
extern crate flux_alloc;
extern crate flux_core;

use serde::{Deserialize, Serialize};

pub mod cloud;
pub mod config;
pub mod init;
pub mod migrate;
pub mod release;
pub mod secrets;

/// The binary's name, as its messages write it.
pub const BINARY: &str = "hoist";

/// The release this hoist is: the one `packaging/release.sh` stamps,
/// `HOIST_RELEASE`, else Cargo.toml's version. `--version` says it, and the
/// startup script installs it on each instance.
pub const VERSION: &str = match option_env!("HOIST_RELEASE") {
    Some(release) => release,
    None => env!("CARGO_PKG_VERSION"),
};

agent_help::binary!(BINARY);

// The format of `hoist.toml`: what each key is, and the rules it is held to.
#[derive(agent_help::Topic)]
#[topic(name = "formats")]
#[doc = include_str!("formats.md")]
#[doc = "```toml"]
#[doc = include_str!("hoist.toml")]
#[doc = "```"]
pub struct Formats;

// How hoist itself is checked, and what each file of its repository is for.
#[derive(agent_help::Topic)]
#[topic(name = "develop")]
#[doc = include_str!("develop.md")]
pub struct Develop;

/// A command, as data: what the binary parsed, and the body of its HTTP call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Request {
    /// `hoist doctor`.
    Doctor,
    /// `hoist init`: writes `hoist.toml` for `service` in `dir`, or with
    /// `remove` removes the one it wrote.
    Init {
        dir: String,
        service: String,
        remove: bool,
        dry_run: bool,
    },
    /// `hoist check`: reads `hoist.toml` in `dir`.
    Check { dir: String },
    /// `hoist plan`: how the cloud differs from `hoist.toml` in `dir`, in
    /// `region` or every region.
    Plan { dir: String, region: Option<String> },
    /// `hoist apply`: makes the cloud match `hoist.toml` in `dir`, in
    /// `region` or every region, or with `dry_run` answers what it would do.
    Apply {
        dir: String,
        region: Option<String>,
        dry_run: bool,
    },
    /// `hoist secrets check`: sees that each reference of `[secrets.env]`
    /// of `hoist.toml` in `dir` is in its vault.
    SecretsCheck { dir: String },
    /// `hoist secrets run`, on an instance: reads each binding's
    /// reference (`NAME=op://…`) and runs `program` with them in its
    /// environment, the token read from `token_url` (the instance's user
    /// data) or else from `HOIST_OP_TOKEN`.
    SecretsRun {
        token_url: Option<String>,
        env: Vec<String>,
        program: Vec<String>,
    },
    /// `hoist migrate`: runs release `version`'s migration once on a
    /// one-off instance of each region of `hoist.toml` in `dir` (or
    /// `region`), against its store.
    Migrate {
        dir: String,
        region: Option<String>,
        version: String,
    },
    /// `hoist migrate run`, on that instance: holds the store's migration
    /// lock while `program` runs, the store's connection string in the
    /// environment variable `store`.
    MigrateRun { store: String, program: Vec<String> },
    /// `hoist release`: migrates to release `version`, then rolls it onto
    /// each region's instances (or `region`'s) as `rollout` says.
    Release {
        dir: String,
        region: Option<String>,
        version: String,
        rollout: release::Rollout,
    },
    /// `hoist rollback`: rolls each region (or `region`) back onto the
    /// release its launch configuration names before the current one.
    Rollback {
        dir: String,
        region: Option<String>,
        rollout: release::Rollout,
    },
    /// `hoist status`: each region's release, and its instances.
    Status { dir: String, region: Option<String> },
}

/// What a command answers: the one JSON object it prints.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Answer {
    /// `doctor`'s answer: each finding with its fix.
    Doctor { findings: Vec<Finding> },
    /// `init`'s answer: the file, whether it changed, and how to undo it.
    Init {
        path: String,
        changed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        undo: Option<Vec<String>>,
    },
    /// `check`'s answer: the service, and its regions in the file's order.
    Checked {
        service: String,
        regions: Vec<String>,
    },
    /// `plan`'s answer: each region's steps.
    Planned { plan: Vec<RegionPlan> },
    /// `apply`'s answer: each region's writes, and its steps after them.
    Applied { applied: Vec<RegionApplied> },
    /// `secrets check`'s answer: the vault, and each variable whose
    /// reference is in it; never a value.
    SecretsChecked { vault: String, checked: Vec<String> },
    /// `migrate`'s answer: each region's store, before and after.
    Migrated { migrated: Vec<RegionMigrated> },
    /// `migrate run`'s answer: the store's version before and after.
    Versions(migrate::Versions),
    /// `release`'s and `rollback`'s answer: each region's batches.
    Released {
        released: Vec<release::RegionReleased>,
    },
    /// `status`'s answer: each region's release and instances.
    Status { status: Vec<release::RegionStatus> },
    /// A refused command: what went wrong, every fault at once.
    Refused { error: String, faults: Vec<Fault> },
}

/// One region's plan: its steps, in the order `apply` takes them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionPlan {
    pub region: String,
    pub location: String,
    pub steps: Vec<cloud::Step>,
}

/// What `apply` did in one region: each write it made, in order, and the
/// region's steps once it was done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionApplied {
    pub region: String,
    pub location: String,
    pub writes: Vec<Write>,
    pub steps: Vec<cloud::Step>,
}

/// One write `apply` made: the call, and the resource it was for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Write {
    pub call: String,
    pub resource: cloud::Kind,
    pub name: String,
}

/// What `migrate` did in one region: release `version`'s migration, and
/// the store's version before and after it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionMigrated {
    pub region: String,
    pub location: String,
    pub version: String,
    #[serde(flatten)]
    pub versions: migrate::Versions,
}

/// What `doctor` found, and the line that fixes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub finding: String,
    pub fix: String,
}

/// One reason a command was refused: its code, what happened, its fix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    pub code: Refusal,
    pub message: String,
    pub fix: String,
}

/// Why `hoist` refused a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, agent_help::Help)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// The arguments do not parse: the message names what is wrong, and the command's `--help` says what it takes.
    Usage,
    /// There is no `hoist.toml` in the directory: `hoist init` writes one.
    Missing,
    /// `hoist.toml` is not TOML, holds a key the format does not, lacks one it needs, or holds a value of the wrong type: the message names the line.
    Malformed,
    /// `hoist.toml` reads, but breaks a rule of the format: each fault names the key and the rule.
    Invalid,
    /// `hoist init` found a `hoist.toml` that is not what it writes, and never writes over it.
    Exists,
    /// `hoist init --remove` found a `hoist.toml` that is not what init writes for the service, and never removes it.
    Edited,
    /// A file could not be read or written: the message says which and why.
    Io,
    /// `plan` or `apply` found no cloud credentials in its environment: the fix names the variables.
    Credentials,
    /// The cloud refused a call: the message names the region, the action and the cloud's own code and message.
    Cloud,
    /// A program hoist runs (`curl`, `optokens`) is missing, failed, or answered what hoist cannot read.
    Tool,
    /// `apply` made its writes but the cloud did not settle within its rounds: run it again.
    Unsettled,
    /// A reference of `[secrets.env]` is not in 1Password: the message names the variable and the reference, never a value.
    Secret,
    /// Another `hoist migrate` holds the store's migration lock: this one ran nothing. Wait for it to end, then run it again.
    Locked,
    /// The release's migration command failed: the message holds what it printed and the store's version before it. Nothing else ran.
    Migration,
    /// The store could not be reached or read: the message says what Postgres answered.
    Store,
    /// A release stopped on a check (a new instance not ready in time, or the load balancer's 5xx ratio over its bound), and the region is back on the release before.
    RolledBack,
    /// A release stopped on a check, and the region could not be put back: there was no release before, or the roll back failed. The message says what runs.
    Stuck,
    /// `rollback` found no release before the current one to go back to.
    NoRelease,
}

impl Refusal {
    /// The exit code a command refused for this reason exits with.
    pub fn exit_code(self) -> ExitCode {
        match self {
            Refusal::Usage => ExitCode::new(2),
            Refusal::Missing => ExitCode::new(3),
            Refusal::Malformed => ExitCode::new(4),
            Refusal::Invalid => ExitCode::new(5),
            Refusal::Exists => ExitCode::new(6),
            Refusal::Edited => ExitCode::new(7),
            Refusal::Io => ExitCode::new(8),
            Refusal::Credentials => ExitCode::new(9),
            Refusal::Cloud => ExitCode::new(10),
            Refusal::Tool => ExitCode::new(11),
            Refusal::Unsettled => ExitCode::new(12),
            Refusal::Secret => ExitCode::new(13),
            Refusal::Locked => ExitCode::new(14),
            Refusal::Migration => ExitCode::new(15),
            Refusal::Store => ExitCode::new(16),
            Refusal::RolledBack => ExitCode::new(17),
            Refusal::Stuck => ExitCode::new(18),
            Refusal::NoRelease => ExitCode::new(19),
        }
    }
}

/// An exit code: 0 for an answer, 1 to 125 for a refusal, so it never
/// reads as a signal or a shell's own code.
#[flux_rs::refined_by(code: int)]
#[flux_rs::invariant(code <= 125)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitCode {
    #[field(u8[code])]
    code: u8,
}

impl ExitCode {
    /// What every answer that is not a refusal exits with.
    pub const ANSWERED: ExitCode = ExitCode { code: 0 };

    /// The only way to make an exit code: Flux refuses one past 125.
    #[flux_rs::sig(fn(code: u8{code <= 125}) -> ExitCode[code])]
    pub const fn new(code: u8) -> ExitCode {
        ExitCode { code }
    }

    /// The code, for the process to exit with.
    pub fn get(self) -> u8 {
        self.code
    }
}

impl Answer {
    /// The answer when the arguments did not parse: `message` says why.
    pub fn usage(message: String) -> Answer {
        let fault = Fault {
            code: Refusal::Usage,
            message,
            fix: format!("run `{BINARY} --help`, then the command with what it takes"),
        };
        Answer::refused(vec![fault])
    }

    /// The answer when a file could not be read or written: `message`
    /// says which and why.
    pub fn io(message: String) -> Answer {
        let fault = Fault {
            code: Refusal::Io,
            message,
            fix: String::from(
                "make the file readable and its directory writable, then run the command again",
            ),
        };
        Answer::refused(vec![fault])
    }

    /// The answer when `path` is not there.
    pub fn missing(path: String) -> Answer {
        let fault = Fault {
            code: Refusal::Missing,
            message: format!("there is no {path}"),
            fix: format!(
                "run `{BINARY} init --service <name>` there, or `--dir` the directory that holds it"
            ),
        };
        Answer::refused(vec![fault])
    }

    /// A refusal naming every fault at once.
    pub fn refused(faults: Vec<Fault>) -> Answer {
        let error = match (faults.len(), faults.first()) {
            (1, Some(fault)) => fault.message.clone(),
            _ => String::from("the command was refused: see each fault"),
        };
        Answer::Refused { error, faults }
    }

    /// The exit code: derived here, so a local run and a remote call exit
    /// the same.
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Answer::Refused { faults, .. } => match faults.first() {
                Some(fault) => fault.code.exit_code(),
                None => ExitCode::new(1),
            },
            _ => ExitCode::ANSWERED,
        }
    }
}
