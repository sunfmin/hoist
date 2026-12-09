//! `hoist.toml`, the one file that says what a service is to look like in
//! production: its template, which `hoist init` writes, and its reader,
//! which answers the file as a `Config` or every fault in it at once.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::{Fault, Refusal, secrets};

/// The file's name, in the service's repository.
pub const FILE: &str = "hoist.toml";

/// The format's version this hoist reads.
pub const VERSION: u32 = 1;

/// The longest name hoist takes, of a service or a region.
pub const NAME_MAX: usize = 40;

/// The longest name of a resource hoist makes, `<service>-<region>`: the
/// cloud's limit on a scaling group's name, the shortest of them.
pub const RESOURCE_NAME_MAX: usize = 55;

/// The least storage, in GB, a Postgres is given.
pub const STORAGE_MIN: u32 = 10;

/// The template, `{service}` standing for the service's name: every key,
/// each commented. `hoist help formats` shows it.
pub const TEMPLATE: &str = include_str!("hoist.toml");

/// What the placeholder in `TEMPLATE` is.
const PLACEHOLDER: &str = "{service}";

/// What stands for `binary.port` in an argument of `binary.args`.
pub const PORT: &str = "{port}";

/// The file `hoist init` writes for the service `service`.
pub fn template(service: &str) -> String {
    TEMPLATE.replace(PLACEHOLDER, service)
}

/// A `hoist.toml` that parses and keeps every rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub service: String,
    pub binary: Binary,
    pub secrets: Secrets,
    pub migrate: Option<Migrate>,
    pub regions: Vec<Region>,
}

/// Where each release's binary comes from.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "source", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Binary {
    /// The asset `asset` of a release of the GitHub repository `repo`;
    /// with `token`, the variable of `[secrets.env]` that holds a GitHub
    /// token, fetched through GitHub's API with it, as a private
    /// repository's release is (`crate::secrets::download`). `args` are
    /// what the binary is started with, `PORT` in one standing for `port`.
    GithubRelease {
        repo: String,
        asset: String,
        port: u16,
        #[serde(default)]
        token: Option<String>,
        args: Vec<String>,
    },
}

impl Binary {
    /// The arguments the service is started with: `args`, each `PORT` in
    /// them as `port`.
    pub fn args(&self) -> Vec<String> {
        let Binary::GithubRelease { args, port, .. } = self;
        let port = port.to_string();
        args.iter().map(|arg| arg.replace(PORT, &port)).collect()
    }
}

/// The service's database migration, run once before each release by
/// `hoist migrate` (`crate::migrate`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Migrate {
    /// The variable of `[secrets.env]` that holds the store's connection
    /// string.
    pub store: String,
    /// The binary's arguments for a command that opens the store, and so
    /// runs each migration step it has not run.
    pub args: Vec<String>,
}

/// Where the binary's environment comes from.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "source", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Secrets {
    /// An optokens Profile, and the service's environment: each variable a
    /// reference to a field in 1Password, read at each instance's start
    /// (`crate::secrets`).
    Optokens {
        profile: String,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
}

impl Secrets {
    /// `[secrets.env]`: each variable's name, and its reference.
    pub fn env(&self) -> &BTreeMap<String, String> {
        let Secrets::Optokens { env, .. } = self;
        env
    }
}

/// The clouds hoist runs a region on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cloud {
    /// Tencent Cloud's international site.
    TencentcloudIntl,
    /// Tencent Cloud's mainland China site.
    TencentcloudCn,
}

/// One region the service runs in: a whole copy of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub name: String,
    pub cloud: Cloud,
    pub location: String,
    pub zones: Vec<String>,
    pub instance: Instance,
    pub scaling: Scaling,
    pub load_balancer: LoadBalancer,
    pub postgres: Postgres,
    pub bucket: Bucket,
    pub ingress: Vec<Ingress>,
}

/// The virtual machine each instance is.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    #[serde(rename = "type")]
    pub kind: String,
    pub image: String,
}

/// A scaling group's instance count: `min <= desired <= max`, `max` at
/// least 1. `Scaling::new` is its only constructor.
#[flux_rs::refined_by(min: int, desired: int, max: int)]
#[flux_rs::invariant(min <= desired && desired <= max && 1 <= max)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scaling {
    #[field(u32[min])]
    min: u32,
    #[field(u32[desired])]
    desired: u32,
    #[field(u32[max])]
    max: u32,
}

impl Scaling {
    /// The count, or none when it breaks `min <= desired <= max` or `max`
    /// is 0.
    #[flux_rs::sig(fn(min: u32, desired: u32, max: u32) -> Option<Scaling[min, desired, max]>)]
    pub fn new(min: u32, desired: u32, max: u32) -> Option<Scaling> {
        if min <= desired && desired <= max && max >= 1 {
            Some(Scaling { min, desired, max })
        } else {
            None
        }
    }

    pub fn min(self) -> u32 {
        self.min
    }

    pub fn desired(self) -> u32 {
        self.desired
    }

    pub fn max(self) -> u32 {
        self.max
    }
}

/// The load balancer in front of a region's instances.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoadBalancer {
    pub port: u16,
    pub health_check: String,
}

/// A region's managed Postgres: its spec read as cores and memory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Postgres {
    pub version: String,
    pub cores: u32,
    /// In GB.
    pub memory: u32,
    pub storage_gb: u32,
}

/// `spec`, `<cores>C<memory in GB>G`, as cores and GB: none when it is not
/// so.
fn size(spec: &str) -> Option<(u32, u32)> {
    let (cores, memory) = spec.strip_suffix('G')?.split_once('C')?;
    Some((count(cores)?, count(memory)?))
}

/// `text` as a count from 1, digits alone.
fn count(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| *n >= 1)
}

/// The name of every resource hoist makes for `region` of `service`.
pub fn resource_name(service: &str, region: &str) -> String {
    format!("{service}-{region}")
}

/// A region's object storage bucket.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bucket {
    pub name: String,
}

/// One port the security group opens to the instances.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ingress {
    pub port: u16,
    pub from: String,
}

/// The file as TOML reads it, before its rules are checked.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    version: u32,
    service: RawService,
    binary: Binary,
    secrets: Secrets,
    #[serde(default)]
    migrate: Option<Migrate>,
    region: Vec<RawRegion>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawService {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRegion {
    name: String,
    cloud: Cloud,
    location: String,
    zones: Vec<String>,
    instance: Instance,
    scaling: RawScaling,
    load_balancer: LoadBalancer,
    postgres: RawPostgres,
    bucket: Bucket,
    #[serde(default)]
    ingress: Vec<Ingress>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPostgres {
    version: String,
    spec: String,
    storage_gb: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScaling {
    min: u32,
    desired: u32,
    max: u32,
}

/// Reads `text`, a `hoist.toml`: its `Config`, or every fault in it. A file
/// TOML cannot read into the format's keys is one `malformed` fault, since
/// past it nothing more is known; every rule it breaks is an `invalid`
/// fault, all of them at once.
pub fn parse(text: &str) -> Result<Config, Vec<Fault>> {
    let raw: Raw = match toml::from_str(text) {
        Ok(raw) => raw,
        Err(error) => return Err(vec![malformed(error.to_string())]),
    };
    let mut faults = Vec::new();
    if raw.version != VERSION {
        let message = format!("version {} is not {VERSION}", raw.version);
        faults.push(invalid(message, format!("set `version = {VERSION}`")));
    }
    check_name("service.name", &raw.service.name, &mut faults);
    check_binary(&raw.binary, raw.secrets.env(), &mut faults);
    secrets::check(raw.secrets.env(), &mut faults);
    if let Some(migrate) = &raw.migrate {
        check_migrate(migrate, raw.secrets.env(), &mut faults);
    }
    if raw.region.is_empty() {
        let fix = "add a `[[region]]` table, as `hoist init` writes one";
        faults.push(invalid(String::from("no region"), String::from(fix)));
    }
    let mut regions = Vec::new();
    for region in raw.region {
        check_joined(&raw.service.name, &region.name, &mut faults);
        if let Some(region) = check_region(region, &regions, &mut faults) {
            regions.push(region);
        }
    }
    if !faults.is_empty() {
        return Err(faults);
    }
    Ok(Config {
        service: raw.service.name,
        binary: raw.binary,
        secrets: raw.secrets,
        migrate: raw.migrate,
        regions,
    })
}

fn malformed(message: String) -> Fault {
    let message = format!("{FILE} does not read: {}", message.trim_end());
    let fix = String::from("fix the key it names, as `hoist help formats` shows it");
    Fault {
        code: Refusal::Malformed,
        message,
        fix,
    }
}

pub(crate) fn invalid(message: String, fix: String) -> Fault {
    Fault {
        code: Refusal::Invalid,
        message,
        fix,
    }
}

/// Whether `name` is a name hoist takes: lowercase letters, digits and
/// `-`, a letter first, 1 to `NAME_MAX` characters.
pub fn is_name(name: &str) -> bool {
    let Some(first) = name.bytes().next() else {
        return false;
    };
    if name.len() > NAME_MAX || !first.is_ascii_lowercase() {
        return false;
    }
    for c in name.bytes() {
        if !c.is_ascii_lowercase() && !c.is_ascii_digit() && c != b'-' {
            return false;
        }
    }
    true
}

fn check_name(key: &str, name: &str, faults: &mut Vec<Fault>) {
    if !is_name(name) {
        let message = format!("{key} \"{name}\" is not a name");
        let fix = format!(
            "make {key} lowercase letters, digits and `-`, a letter first, at most {NAME_MAX} characters"
        );
        faults.push(invalid(message, fix));
    }
}

/// The resources' name, `<service>-<region>`, within the cloud's limit.
fn check_joined(service: &str, region: &str, faults: &mut Vec<Fault>) {
    let name = resource_name(service, region);
    if name.len() > RESOURCE_NAME_MAX {
        let message = format!(
            "region \"{region}\": its resources' name \"{name}\" is longer than {RESOURCE_NAME_MAX}"
        );
        let fix = format!(
            "shorten service.name or region.name: together, with the `-` between, at most {RESOURCE_NAME_MAX} characters"
        );
        faults.push(invalid(message, fix));
    }
}

/// `[binary]`: its repo `<owner>/<repository>`, its port one, its token,
/// if any, a variable of `env`, and each argument one the service's unit
/// can carry.
fn check_binary(binary: &Binary, env: &BTreeMap<String, String>, faults: &mut Vec<Fault>) {
    let Binary::GithubRelease {
        repo,
        port,
        token,
        args,
        ..
    } = binary;
    for arg in args.iter().filter(|arg| secrets::unit_arg(arg).is_none()) {
        let message = format!(
            "binary.args: \"{arg}\" holds `\"`, `\\`, `%`, `$` or a control character, or is `;`"
        );
        let fix = String::from(
            "give binary.args without `\"`, `\\`, `%`, `$` or control characters, none of them `;`",
        );
        faults.push(invalid(message, fix));
    }
    if let Some(token) = token.as_ref().filter(|token| !env.contains_key(*token)) {
        let message = format!("binary.token \"{token}\" is not a variable of [secrets.env]");
        let fix = String::from("name a variable of [secrets.env] holding a GitHub token");
        faults.push(invalid(message, fix));
    }
    let owned = match repo.split_once('/') {
        Some((owner, name)) => !owner.is_empty() && !name.is_empty() && !name.contains('/'),
        None => false,
    };
    if !owned {
        let message = format!("binary.repo \"{repo}\" is not `<owner>/<repository>`");
        let fix = String::from("set binary.repo to the GitHub repository, `<owner>/<repository>`");
        faults.push(invalid(message, fix));
    }
    check_port("binary.port", *port, faults);
}

/// `[migrate]`: its store a variable of `env`, each argument one the
/// migration's script can quote.
fn check_migrate(migrate: &Migrate, env: &BTreeMap<String, String>, faults: &mut Vec<Fault>) {
    if !env.contains_key(&migrate.store) {
        let message = format!(
            "migrate.store \"{}\" is not a variable of [secrets.env]",
            migrate.store
        );
        let fix = String::from(
            "set migrate.store to the variable of [secrets.env] that holds the store's connection string",
        );
        faults.push(invalid(message, fix));
    }
    for arg in &migrate.args {
        if arg.contains('\'') || arg.chars().any(char::is_control) {
            let message = format!("migrate.args: \"{arg}\" holds a `'` or a control character");
            let fix = String::from("give migrate.args without `'` or control characters");
            faults.push(invalid(message, fix));
        }
    }
}

fn check_port(key: &str, port: u16, faults: &mut Vec<Fault>) {
    if port == 0 {
        let message = format!("{key} is 0");
        faults.push(invalid(message, format!("set {key} to a port, 1 to 65535")));
    }
}

/// Checks one region, given those before it: the region, when it keeps
/// every rule, else none, its faults pushed.
fn check_region(raw: RawRegion, before: &[Region], faults: &mut Vec<Fault>) -> Option<Region> {
    let at = format!("region \"{}\"", raw.name);
    let count = faults.len();
    check_name("region.name", &raw.name, faults);
    for region in before {
        if region.name == raw.name {
            let fix = String::from("give each `[[region]]` a name of its own");
            faults.push(invalid(format!("{at} is named twice"), fix));
        }
    }
    if raw.zones.is_empty() {
        let fix = String::from("name at least one availability zone in `zones`");
        faults.push(invalid(format!("{at}: no zones"), fix));
    }
    let RawScaling { min, desired, max } = raw.scaling;
    let scaling = Scaling::new(min, desired, max);
    if scaling.is_none() {
        let message = format!("{at}: scaling min {min}, desired {desired}, max {max}");
        let fix = String::from("make min <= desired <= max, max at least 1");
        faults.push(invalid(message, fix));
    }
    check_port(
        &format!("{at}: load_balancer.port"),
        raw.load_balancer.port,
        faults,
    );
    if !raw.load_balancer.health_check.starts_with('/') {
        let path = &raw.load_balancer.health_check;
        let message = format!("{at}: load_balancer.health_check \"{path}\" is not a path");
        let fix = String::from("start load_balancer.health_check with `/`, as `/readyz`");
        faults.push(invalid(message, fix));
    }
    if raw.postgres.storage_gb < STORAGE_MIN {
        let gb = raw.postgres.storage_gb;
        let message = format!("{at}: postgres.storage_gb {gb} is under {STORAGE_MIN}");
        let fix = format!("set postgres.storage_gb to {STORAGE_MIN} or more");
        faults.push(invalid(message, fix));
    }
    let size = size(&raw.postgres.spec);
    if size.is_none() {
        let spec = &raw.postgres.spec;
        let message = format!("{at}: postgres.spec \"{spec}\" is not `<cores>C<memory>G`");
        let fix = String::from("write postgres.spec as cores and memory in GB, as `2C4G`");
        faults.push(invalid(message, fix));
    }
    for rule in &raw.ingress {
        check_port(&format!("{at}: ingress.port"), rule.port, faults);
        if !is_cidr(&rule.from) {
            let message = format!("{at}: ingress.from \"{}\" is not an IPv4 CIDR", rule.from);
            let fix = String::from("write ingress.from as an IPv4 CIDR, as `10.0.0.0/8`");
            faults.push(invalid(message, fix));
        }
    }
    if faults.len() != count {
        return None;
    }
    let (cores, memory) = size?;
    Some(Region {
        name: raw.name,
        cloud: raw.cloud,
        location: raw.location,
        zones: raw.zones,
        instance: raw.instance,
        scaling: scaling?,
        load_balancer: raw.load_balancer,
        postgres: Postgres {
            version: raw.postgres.version,
            cores,
            memory,
            storage_gb: raw.postgres.storage_gb,
        },
        bucket: raw.bucket,
        ingress: raw.ingress,
    })
}

/// Whether `text` is an IPv4 CIDR: four octets, then `/` and 0 to 32.
pub fn is_cidr(text: &str) -> bool {
    let Some((address, prefix)) = text.split_once('/') else {
        return false;
    };
    let Ok(prefix) = prefix.parse::<u8>() else {
        return false;
    };
    if prefix > 32 {
        return false;
    }
    let mut octets = 0;
    for octet in address.split('.') {
        if octet.parse::<u8>().is_err() || octets >= 4 {
            return false;
        }
        octets += 1;
    }
    octets == 4
}
