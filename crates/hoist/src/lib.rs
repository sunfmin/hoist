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
use hoist_core::{Answer, Formats, Refusal, Request, VERSION};
#[cfg(feature = "local")]
use hoist_service as service;

#[cfg(not(feature = "local"))]
compile_error!("no transport: build with the feature `local`");

/// hoist: puts a stateless service binary into production on a cloud's virtual machines, from one declared `hoist.toml`.
///
/// A service is one binary, run on the virtual machines of a cloud's scaling group behind a load balancer, with a managed Postgres and an object storage bucket, in one or more regions. Its repository holds one `hoist.toml` saying what that is to look like ([formats](help:formats)); hoist makes the cloud match it, and running it again changes nothing more. hoist orchestrates no containers and steers no traffic but by the load balancer's health check.
///
/// Every command prints one JSON object on stdout. A refused command prints `{"error": "…", "faults": [{"code", "message", "fix"}]}` and exits non-zero; its codes:
///
/// {table:refusal}
///
/// Run `hoist <command> --help` before a command's first run; start with `hoist doctor`, then `hoist init` in the service's repository, `hoist check`, `hoist plan`, and `hoist apply`.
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
    /// Each step's `action`: `create` (not there: `apply` makes it), `update` (hoist's, and `changes` differ: `apply` changes them), `ok`, `pending` (being made), `delete` (hoist's, and the file no longer wants it: never deleted, only reported; delete it by hand), `foreign` (its name is taken by one without hoist's tag: never changed), `manual` (it differs in a way `apply` does not change; `why` says what to do). A `create` step after a `foreign` or `manual` one may wait for it, and says so in `why`.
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
    /// It changes only what carries hoist's tag. A `foreign` resource is never changed, a `delete` step never taken, a `manual` one left for a person. A Postgres is made with the administrator `hoist` and a password `apply` makes and keeps, before the Postgres is made, in the optokens Profile `secrets.profile`, Field `POSTGRES_PASSWORD_<REGION>` (`optokens put --now`); no instance yet runs the release.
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
    /// - `tool`: `curl` failed, or `optokens` could not keep the Postgres password (then no Postgres is made).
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
    /// `[secrets.env]` of `hoist.toml` names each variable of the service's environment and the field of 1Password it is read from ([formats](help:formats)). `hoist apply` puts a startup script in each instance's user data: at each boot it installs this hoist and starts the service as `hoist secrets run … -- /opt/<service>/<service>`, which reads each field through a service account and gives the values to the service's process alone, never to a file. The script holds the account's token, which hoist takes from `HOIST_OP_TOKEN`; `hoist plan` shows the script only as a fingerprint.
    #[command(next_help_heading = "Run by the agent", verbatim_doc_comment)]
    Secrets {
        #[command(subcommand)]
        command: SecretsCommand,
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

/// The manual: every command, and the refusal codes.
fn help() -> Help {
    Help::new(Cli::command())
        .table::<Refusal>("refusal")
        .topic::<Formats>()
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
