//! `hoist migrate`: a release's migration, run once before the release
//! reaches the scaling group, never by each instance at its start. The
//! service is an agent-cli tool whose store is Postgres: opening it runs
//! the migration steps the store has not run, and its version is the one
//! row of `store_version`. `hoist migrate run` holds a lock of its own on
//! the store while the release's command opens it, and reads the version
//! before and after.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::cloud::{self, Body, Seen};
use crate::config::{self, Binary, Migrate, Region};
use crate::{BINARY, Fault, Refusal, secrets};

/// The key of the session advisory lock `hoist migrate run` holds while the
/// migration runs: its own, not the key each of the runtime's migration
/// steps takes in its transaction, which the release's command must still
/// get while this one is held.
pub const LOCK: i64 = 0x686f_6973_745f_6d67;

/// Takes the lock, or answers false at once when another session holds it.
pub const TRY_LOCK: &str = "SELECT pg_try_advisory_lock($1)";

/// The store's version: the one row agent-cli-runtime's `pg::Store` keeps.
/// A store with no such table is not made yet, at version 0.
pub const VERSION: &str = "SELECT version FROM store_version";

/// The most lines of what a failed command printed that its fault holds.
const SAID_LINES: usize = 20;

/// The store's version before the migration and after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Versions {
    pub before: i64,
    pub after: i64,
}

/// The fault when another `hoist migrate` holds the lock.
pub fn locked() -> Fault {
    Fault {
        code: Refusal::Locked,
        message: String::from(
            "another hoist migrate holds the store's migration lock: this one ran nothing",
        ),
        fix: format!("wait for the other to end, then run `{BINARY} migrate` again"),
    }
}

/// The fault when the store cannot be reached or read: `said` is what
/// Postgres, or the environment, answered.
pub fn store(said: String) -> Fault {
    Fault {
        code: Refusal::Store,
        message: format!("the store: {said}"),
        fix: String::from(
            "see that the store's connection string is right and the store is up, then run it again",
        ),
    }
}

/// The last lines of `said`.
fn tail(said: &str) -> String {
    let lines: Vec<&str> = said.lines().collect();
    let skip = lines.len().saturating_sub(SAID_LINES);
    let tail: Vec<&str> = lines.into_iter().skip(skip).collect();
    tail.join("\n")
}

/// The fault when the release's command failed: how it ended, the last
/// lines it printed, and the store's version before it ran.
pub fn failed(before: i64, ended: &str, said: &str) -> Fault {
    Fault {
        code: Refusal::Migration,
        message: format!(
            "the migration command {ended}, the store at version {before} before it: {}",
            tail(said)
        ),
        fix: String::from(
            "fix the release's migration, or the store it refused, and run `hoist migrate` with a release that has the fix",
        ),
    }
}

/// How long the migration may run on the one-off instance, in seconds: the
/// cloud's automation agent stops it then.
pub const TIMEOUT_SECS: u64 = 3600;

/// How long after it is made the one-off instance terminates itself, in
/// seconds, should hoist be stopped before it terminates it.
pub const LIFETIME_SECS: u64 = TIMEOUT_SECS + 3600;

/// The name of `region`'s one-off migration instance.
pub fn instance_name(service: &str, region: &str) -> String {
    format!("{}-migrate", config::resource_name(service, region))
}

/// Whether `version` is a release's tag hoist puts in a URL and a script:
/// letters, digits, `.`, `-`, `_` and `+`, not empty.
pub fn is_version(version: &str) -> bool {
    !version.is_empty()
        && version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'+'))
}

/// The fault of a `--version` that is not a tag.
pub fn bad_version(version: &str) -> Fault {
    Fault {
        code: Refusal::Usage,
        message: format!("--version \"{version}\" is not a release's tag"),
        fix: String::from(
            "give --version the tag of the binary's GitHub release: letters, digits, `.`, `-`, `_` and `+`",
        ),
    }
}

/// The fault of a file with no `[migrate]`.
pub fn unconfigured() -> Fault {
    Fault {
        code: Refusal::Invalid,
        message: format!("{} has no [migrate]", config::FILE),
        fix: String::from("add [migrate], its store and args, as `hoist help formats` shows it"),
    }
}

/// Where in a region the one-off instance is made: hoist's VPC, its
/// subnet in the region's first zone that has one, and hoist's security
/// group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place<'a> {
    pub vpc: &'a str,
    pub subnet: &'a str,
    pub zone: &'a str,
    pub group: &'a str,
}

/// The place of `region`'s one-off instance in what was read of it, or
/// the fault when `apply` has not made it yet.
pub fn place<'a>(service: &str, region: &'a Region, seen: &'a Seen) -> Result<Place<'a>, Fault> {
    let name = config::resource_name(service, &region.name);
    let tag = cloud::tag_value(service, &region.name);
    let vpc = cloud::find(&seen.vpcs, &name, &tag).any();
    let group = cloud::find(&seen.groups, &name, &tag).ours();
    let subnet = vpc.and_then(|vpc| {
        region.zones.iter().find_map(|zone| {
            seen.subnets
                .iter()
                .find(|subnet| subnet.vpc_id == vpc.vpc_id && subnet.zone == *zone)
        })
    });
    match (vpc, subnet, group) {
        (Some(vpc), Some(subnet), Some(group)) => Ok(Place {
            vpc: &vpc.vpc_id,
            subnet: &subnet.subnet_id,
            zone: &subnet.zone,
            group: &group.security_group_id,
        }),
        _ => Err(Fault {
            code: Refusal::Cloud,
            message: format!(
                "region {}: no VPC, subnet and security group {name} of hoist's to make the migration's instance in",
                region.name
            ),
            fix: format!(
                "run `{BINARY} apply --region {}` first, then `{BINARY} migrate` again",
                region.name
            ),
        }),
    }
}

/// What the one-off instance is made from.
pub struct OneOff<'a> {
    pub service: &'a str,
    pub region: &'a Region,
    pub place: &'a Place<'a>,
    /// Its user data, in base64: the script that holds the token.
    pub user_data: &'a str,
    /// When it terminates itself: `YYYY-MM-DD hh:mm:ss`, the cloud's time.
    pub terminate_at: &'a str,
}

/// `RunInstances`' body: one instance of the region's type and image, paid
/// by the hour, in `place`, tagged as hoist's, terminating itself at
/// `terminate_at`.
pub fn run_instances(one: &OneOff) -> Body {
    let tag = cloud::tag_value(one.service, &one.region.name);
    let tags = Body::List(vec![Body::object(vec![
        ("Key", Body::text(cloud::TAG_KEY)),
        ("Value", Body::Text(tag)),
    ])]);
    Body::object(vec![
        (
            "Placement",
            Body::object(vec![("Zone", Body::text(one.place.zone))]),
        ),
        ("ImageId", Body::text(&one.region.instance.image)),
        ("InstanceType", Body::text(&one.region.instance.kind)),
        ("InstanceChargeType", Body::text("POSTPAID_BY_HOUR")),
        ("InstanceCount", Body::Number(1)),
        (
            "InstanceName",
            Body::Text(instance_name(one.service, &one.region.name)),
        ),
        (
            "VirtualPrivateCloud",
            Body::object(vec![
                ("VpcId", Body::text(one.place.vpc)),
                ("SubnetId", Body::text(one.place.subnet)),
            ]),
        ),
        ("SecurityGroupIds", Body::texts(&[one.place.group])),
        ("UserData", Body::text(one.user_data)),
        (
            "TagSpecification",
            Body::List(vec![Body::object(vec![
                ("ResourceType", Body::text("instance")),
                ("Tags", tags),
            ])]),
        ),
        (
            "ActionTimer",
            Body::object(vec![
                ("TimerAction", Body::text("TerminateInstances")),
                ("ActionTime", Body::text(one.terminate_at)),
            ]),
        ),
    ])
}

/// `secs` seconds since the Unix epoch as the cloud writes a time,
/// `YYYY-MM-DD hh:mm:ss` in China's time (UTC+8), which both sites take.
pub fn cloud_time(secs: u64) -> String {
    let local = secs.saturating_add(8 * 3600);
    let days = local / 86_400;
    let of_day = local % 86_400;
    let (year, month, day) = civil(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60
    )
}

/// The date `days` after 1970-01-01: year, month and day (Howard
/// Hinnant's `civil_from_days`, for days from the epoch on).
fn civil(days: u64) -> (u64, u64, u64) {
    let z = days.saturating_add(719_468);
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = era
        .saturating_mul(400)
        .saturating_add(yoe)
        .saturating_add(u64::from(month <= 2));
    (year, month, day)
}

/// The one-off instance's user data: a script that holds the service
/// account's token, read back by `hoist secrets run --token-url`, and does
/// nothing at boot.
pub fn user_data(service: &str, token: Option<&str>) -> String {
    let token = match token {
        Some(token) => format!("{}{token}\n", secrets::TOKEN_LINE),
        None => String::new(),
    };
    format!(
        "#!/bin/sh\n# The one-off instance `{BINARY} migrate` makes for {service}: it does\n# nothing at boot; `{BINARY} secrets run` reads the token here.\n{token}"
    )
}

/// What the migration's command is made from.
pub struct Run<'a> {
    pub service: &'a str,
    pub binary: &'a Binary,
    pub migrate: &'a Migrate,
    pub env: &'a BTreeMap<String, String>,
    /// The release whose binary migrates.
    pub version: &'a str,
    /// The hoist release installed on the instance, the one that runs.
    pub hoist: &'a str,
}

/// The shell script the instance's automation agent runs: it installs
/// hoist, fetches release `version`'s binary into a directory of its own,
/// and runs it under `hoist migrate run`, under `hoist secrets run`, so the
/// store's connection string and every other secret are in its
/// environment. Its last line printed is `hoist migrate run`'s answer.
pub fn command(run: &Run) -> String {
    let Binary::GithubRelease { repo, asset, .. } = run.binary;
    let service = run.service;
    let version = run.version;
    let install = secrets::install(run.hoist);
    let mut line = secrets::secrets_run(run.env, cloud::USER_DATA_URL);
    line.push_str(&format!(
        "{} migrate run --store {} -- \"$dir/{service}\"",
        secrets::INSTALLED,
        run.migrate.store
    ));
    for arg in &run.migrate.args {
        line.push_str(&format!(" '{arg}'"));
    }
    format!(
        r#"#!/bin/sh
# `{BINARY} migrate` of {service} to {version}, on its one-off instance.
set -eu
{install}dir=$(mktemp -d)
curl -fsSL --retry 5 "https://github.com/{repo}/releases/download/{version}/{asset}" | tar -xz -C "$dir" {service}
exec {line}
"#
    )
}

/// The last line the migration's command printed, as hoist answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Last {
    /// `hoist migrate run`'s answer.
    Versions(Versions),
    /// A refusal of `hoist migrate run` or `hoist secrets run`.
    Refused { faults: Vec<Fault> },
}

/// What the migration's command answered: the versions, or the faults of
/// its last line passed on; when that is no answer of hoist's (`last` is
/// none), the fault naming how it `ended` and the last lines it `printed`.
pub fn answered(last: Option<Last>, printed: &str, ended: &str) -> Result<Versions, Vec<Fault>> {
    match last {
        Some(Last::Versions(versions)) => Ok(versions),
        Some(Last::Refused { faults }) if !faults.is_empty() => Err(faults),
        _ => Err(vec![Fault {
            code: Refusal::Tool,
            message: format!(
                "the one-off instance's command {ended} without an answer of hoist's: {}",
                tail(printed)
            ),
            fix: String::from(
                "see that the instance reaches GitHub and 1Password, and that the release has the asset, then run `hoist migrate` again",
            ),
        }]),
    }
}
