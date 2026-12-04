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
use hoist_core::{Answer, Formats, Refusal, Request};
#[cfg(feature = "local")]
use hoist_service as service;

#[cfg(not(feature = "local"))]
compile_error!("no transport: build with the feature `local`");

/// What `--version` says: the release `packaging/release.sh` stamps,
/// `HOIST_RELEASE`, else Cargo.toml's version.
const VERSION: &str = match option_env!("HOIST_RELEASE") {
    Some(release) => release,
    None => env!("CARGO_PKG_VERSION"),
};

/// hoist: puts a stateless service binary into production on a cloud's virtual machines, from one declared `hoist.toml`.
///
/// A service is one binary, run on the virtual machines of a cloud's scaling group behind a load balancer, with a managed Postgres and an object storage bucket, in one or more regions. Its repository holds one `hoist.toml` saying what that is to look like ([formats](help:formats)); hoist makes the cloud match it, and running it again changes nothing more. hoist orchestrates no containers and steers no traffic but by the load balancer's health check.
///
/// Every command prints one JSON object on stdout. A refused command prints `{"error": "…", "faults": [{"code", "message", "fix"}]}` and exits non-zero; its codes:
///
/// {table:refusal}
///
/// Run `hoist <command> --help` before a command's first run; start with `hoist doctor`, then `hoist init` in the service's repository.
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
    /// It reads the machine `handle` runs on. It answers `{"findings": [{"finding": "…", "fix": "…"}]}`, an empty list when all is well, and exits 0 either way.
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
