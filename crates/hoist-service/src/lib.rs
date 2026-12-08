//! `hoist`'s effect crate: `handle` answers every command. It reads the
//! world, asks `hoist_core` what to do, and does it; the binary calls it
//! in-process, and with `serve` a server calls it for a client.

mod apply;
mod curl;
mod migrate_run;
mod one_off;
mod rollout;
mod secrets;
mod tc3;
mod tencent;

use std::{
    fs,
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use hoist_core::{
    Answer, Fault, Finding, Refusal, Request, VERSION,
    config::{self, Config},
    init::{self, Init, Step},
    migrate, release,
};

/// Answers `request`: the one function every command runs through.
pub fn handle(request: Request) -> Answer {
    match request {
        Request::Doctor => Answer::Doctor { findings: doctor() },
        Request::Init {
            dir,
            service,
            remove,
            dry_run,
        } => run_init(&dir, &service, remove, dry_run),
        Request::Check { dir } => check(&dir),
        Request::Plan { dir, region } => plan(&dir, region.as_deref()),
        Request::Apply {
            dir,
            region,
            dry_run,
        } => apply(&dir, region.as_deref(), dry_run),
        Request::SecretsCheck { dir } => match load(&dir) {
            Ok(config) => secrets::check(&config),
            Err(answer) => answer,
        },
        Request::SecretsRun {
            token_url,
            env,
            program,
        } => secrets::run(token_url.as_deref(), &env, &program),
        Request::MigrateRun { store, program } => migrate_run::run(&store, &program),
        Request::Migrate {
            dir,
            region,
            version,
        } => run_migrate(&dir, region.as_deref(), &version),
        Request::Release {
            dir,
            region,
            version,
            rollout,
        } => run_release(&dir, region.as_deref(), Some(&version), rollout),
        Request::Rollback {
            dir,
            region,
            rollout,
        } => run_release(&dir, region.as_deref(), None, rollout),
        Request::Status { dir, region } => status(&dir, region.as_deref()),
    }
}

/// What `doctor` finds missing: curl, and the cloud's credentials.
fn doctor() -> Vec<Finding> {
    let mut findings = Vec::new();
    let curl = Command::new(curl::PROGRAM)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !curl.is_ok_and(|status| status.success()) {
        findings.push(Finding {
            finding: format!(
                "`{}` does not run: plan and apply reach the cloud through it",
                curl::PROGRAM
            ),
            fix: String::from("install curl 7.75 or later (its --aws-sigv4), on the PATH"),
        });
    }
    if let Err(fault) = tencent::credentials() {
        findings.push(Finding {
            finding: fault.message,
            fix: fault.fix,
        });
    }
    findings
}

/// `hoist plan`: each region read and planned, changing nothing.
fn plan(dir: &str, only: Option<&str>) -> Answer {
    let (reached, script) = match ready(dir, only) {
        Ok(ready) => ready,
        Err(answer) => return answer,
    };
    let mut plan = Vec::new();
    let mut faults = Vec::new();
    for client in reached.clients() {
        match apply::plan(&client, &script) {
            Ok(region) => plan.push(region),
            Err(fault) => faults.push(fault),
        }
    }
    if !faults.is_empty() {
        return Answer::refused(faults);
    }
    Answer::Planned { plan }
}

/// `hoist apply`: each region in turn converged, or with `dry_run` planned.
fn apply(dir: &str, only: Option<&str>, dry_run: bool) -> Answer {
    if dry_run {
        return match plan(dir, only) {
            Answer::Planned { plan } => Answer::Applied {
                applied: plan
                    .into_iter()
                    .map(|region| hoist_core::RegionApplied {
                        region: region.region,
                        location: region.location,
                        writes: Vec::new(),
                        steps: region.steps,
                    })
                    .collect(),
            },
            refused => refused,
        };
    }
    let (reached, script) = match ready(dir, only) {
        Ok(ready) => ready,
        Err(answer) => return answer,
    };
    let mut applied = Vec::new();
    for client in reached.clients() {
        match apply::apply(&client, &script) {
            Ok(region) => applied.push(region),
            Err(fault) => return Answer::refused(vec![fault]),
        }
    }
    Answer::Applied { applied }
}

/// `hoist migrate`: release `version`'s migration run on a one-off
/// instance of each region in turn, stopping at the first refused.
fn run_migrate(dir: &str, only: Option<&str>, version: &str) -> Answer {
    if !migrate::is_version(version) {
        return Answer::refused(vec![migrate::bad_version(version)]);
    }
    let reached = match reachable(dir, only) {
        Ok(ready) => ready,
        Err(answer) => return answer,
    };
    let (user_data, command) = match migration(&reached.config, version) {
        Ok(Some(prepared)) => prepared,
        Ok(None) => return Answer::refused(vec![migrate::unconfigured()]),
        Err(fault) => return Answer::refused(vec![fault]),
    };
    let migration = one_off::Migration {
        version,
        user_data: &user_data,
        command: &command,
    };
    let mut migrated = Vec::new();
    for client in reached.clients() {
        match one_off::migrate(&client, &migration) {
            Ok(region) => migrated.push(region),
            Err(faults) => return Answer::refused(faults),
        }
    }
    Answer::Migrated { migrated }
}

/// What release `version`'s migration runs from: the one-off instance's
/// user data, in base64, and its command; none when the file has no
/// `[migrate]`.
fn migration(config: &Config, version: &str) -> Result<Option<(String, String)>, Fault> {
    let Some(migration) = &config.migrate else {
        return Ok(None);
    };
    // A migration's store is a secret, so the instance needs the token.
    let token = secrets::token()?;
    let user_data = STANDARD.encode(migrate::user_data(&config.service, &token));
    let command = migrate::command(&migrate::Run {
        service: &config.service,
        binary: &config.binary,
        migrate: migration,
        env: config.secrets.env(),
        version,
        hoist: VERSION,
    });
    Ok(Some((user_data, command)))
}

/// `hoist release` of `version` (its migration first, when the file has
/// `[migrate]`), or with none `hoist rollback`: each region in turn,
/// stopping at the first refused.
fn run_release(
    dir: &str,
    only: Option<&str>,
    version: Option<&str>,
    rollout: release::Rollout,
) -> Answer {
    if let Some(version) = version.filter(|version| !migrate::is_version(version)) {
        return Answer::refused(vec![migrate::bad_version(version)]);
    }
    let (reached, script) = match ready(dir, only) {
        Ok(ready) => ready,
        Err(answer) => return answer,
    };
    let prepared = match version.map(|version| migration(&reached.config, version)) {
        Some(Ok(prepared)) => prepared,
        Some(Err(fault)) => return Answer::refused(vec![fault]),
        None => None,
    };
    let mut released = Vec::new();
    for client in reached.clients() {
        let release = rollout::Release {
            version,
            rollout,
            script: &script,
        };
        let migrate = |version: &str| match &prepared {
            Some((user_data, command)) => {
                let migration = one_off::Migration {
                    version,
                    user_data,
                    command,
                };
                one_off::migrate(&client, &migration).map(|migrated| Some(migrated.versions))
            }
            None => Ok(None),
        };
        match rollout::region(&client, &release, migrate) {
            Ok(region) => released.push(region),
            Err(faults) => return Answer::refused(faults),
        }
    }
    Answer::Released { released }
}

/// `hoist status`: each region's release and instances, reading only.
fn status(dir: &str, only: Option<&str>) -> Answer {
    let reached = match reachable(dir, only) {
        Ok(ready) => ready,
        Err(answer) => return answer,
    };
    let mut status = Vec::new();
    let mut faults = Vec::new();
    for client in reached.clients() {
        match rollout::status(&client) {
            Ok(region) => status.push(region),
            Err(fault) => faults.push(fault),
        }
    }
    if !faults.is_empty() {
        return Answer::refused(faults);
    }
    Answer::Status { status }
}

/// What a command reaches the cloud with: the file, holding only the
/// regions the command runs on, the cloud's credentials, and how long it
/// waits between reads.
struct Reached {
    config: Config,
    credentials: tencent::Credentials,
    poll: Duration,
}

impl Reached {
    /// Each region the command runs on, in the file's order.
    fn clients(&self) -> impl Iterator<Item = tencent::Client<'_>> {
        self.config.regions.iter().map(|region| tencent::Client {
            config: &self.config,
            region,
            credentials: &self.credentials,
            poll: self.poll,
        })
    }
}

/// What reaches `only`, or every region of the file; or the answer refusing
/// the command.
fn reachable(dir: &str, only: Option<&str>) -> Result<Reached, Answer> {
    let mut config = load(dir)?;
    if let Some(only) = only {
        let names: Vec<String> = config.regions.iter().map(|r| r.name.clone()).collect();
        config.regions.retain(|region| region.name == only);
        if config.regions.is_empty() {
            return Err(Answer::refused(vec![Fault {
                code: Refusal::Usage,
                message: format!("--region {only} is not a region of {}", config::FILE),
                fix: format!("give --region one of: {}", names.join(", ")),
            }]));
        }
    }
    let credentials = tencent::credentials().map_err(|fault| Answer::refused(vec![fault]))?;
    Ok(Reached {
        config,
        credentials,
        poll: tencent::poll(),
    })
}

/// What `plan`, `apply` and `release` need: what reaches the cloud, and what
/// the launch configuration's user data is written from (which needs the
/// service account's token when the file names secrets); or the answer
/// refusing the command.
fn ready(dir: &str, only: Option<&str>) -> Result<(Reached, secrets::Script), Answer> {
    let reached = reachable(dir, only)?;
    let script =
        secrets::user_data(&reached.config).map_err(|fault| Answer::refused(vec![fault]))?;
    Ok((reached, script))
}

/// `hoist.toml` in `dir`, read and checked, or the answer refusing it.
fn load(dir: &str) -> Result<Config, Answer> {
    let path = init::path(dir);
    let text = match read(&path) {
        Ok(Some(text)) => text,
        Ok(None) => return Err(Answer::missing(path)),
        Err(answer) => return Err(answer),
    };
    config::parse(&text).map_err(Answer::refused)
}

/// `hoist init`: decides from the file there, then writes, removes or
/// leaves it, unless `dry_run`.
fn run_init(dir: &str, service: &str, remove: bool, dry_run: bool) -> Answer {
    let path = init::path(dir);
    let existing = match read(&path) {
        Ok(existing) => existing,
        Err(answer) => return answer,
    };
    let asked = Init {
        dir,
        service,
        remove,
    };
    let (step, answer) = init::decide(&asked, existing.as_deref());
    if dry_run {
        return answer;
    }
    let done = match step {
        Step::Write(text) => write(Path::new(&path), &text),
        Step::Remove => fs::remove_file(&path),
        Step::Nothing => Ok(()),
    };
    match done {
        Ok(()) => answer,
        Err(error) => Answer::io(format!("{path}: {error}")),
    }
}

/// `hoist check`: reads the file and answers its service and regions.
fn check(dir: &str) -> Answer {
    match load(dir) {
        Ok(config) => Answer::Checked {
            service: config.service,
            regions: config
                .regions
                .into_iter()
                .map(|region| region.name)
                .collect(),
        },
        Err(answer) => answer,
    }
}

/// The text of `path`, none when it is not there.
fn read(path: &str) -> Result<Option<String>, Answer> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Answer::io(format!("{path}: {error}"))),
    }
}

/// Writes `text` to `path` whole: to a file beside it, flushed, renamed
/// over it, so a kill leaves no half-written file.
fn write(path: &Path, text: &str) -> io::Result<()> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(format!(".{}.tmp", std::process::id()));
    let beside = Path::new(&beside);
    let mut file = fs::File::create(beside)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(beside, path).inspect_err(|_| {
        let _ = fs::remove_file(beside);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rename that fails (here, onto a directory that holds a file)
    /// errs, and takes the file it wrote beside the path away with it.
    #[test]
    fn a_failed_write_leaves_nothing_beside_the_path() {
        let dir = std::env::temp_dir().join(format!("hoist-service-write-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("hoist.toml");
        fs::create_dir_all(path.join("held")).unwrap();

        assert!(write(&path, "service = \"x\"\n").is_err());

        let mut left: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        left.sort();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left, ["hoist.toml"]);
    }
}
