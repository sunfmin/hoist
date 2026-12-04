//! `hoist release`, `rollback` and `status`: which release a region runs,
//! and rolling another onto its instances a batch at a time. The release is
//! the launch configuration's: its instance tags name it and the one before
//! it, and the cloud puts them on each instance it starts, so hoist reads
//! from the cloud alone which instance runs which release.

use serde::{Deserialize, Serialize};

use crate::cloud::{self, Body, Tag};
use crate::config::{self, Region};
use crate::{BINARY, Fault, Refusal, migrate};

/// The instance tag naming the release an instance was started with.
pub const RELEASE_TAG: &str = "hoist-release";

/// The instance tag naming the release before it, which `rollback` puts back.
pub const PREVIOUS_TAG: &str = "hoist-previous";

/// How long the service has to exit after SIGTERM, in seconds, before
/// systemd kills it: the bound on draining an instance.
pub const STOP_SECS: u64 = 90;

/// The fewest requests in a bake window of which a 5xx ratio is judged.
pub const MIN_REQUESTS: u64 = 100;

/// The lifecycle state of an instance the scaling group serves with.
pub const IN_SERVICE: &str = "IN_SERVICE";

/// How a release rolls: `batch` instances at a time; each new one must pass
/// the load balancer's check within `ready_secs`; after each batch it waits
/// `bake_secs` and reads the load balancer's 5xx ratio, at most
/// `max_5xx` percent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rollout {
    pub batch: u32,
    pub ready_secs: u64,
    pub bake_secs: u64,
    pub max_5xx: u32,
}

/// The releases a launch configuration names: the one it starts, and the
/// one before it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Releases {
    pub current: Option<String>,
    pub previous: Option<String>,
}

/// The value of the tag `key` in `tags`.
fn tag(tags: &[Tag], key: &str) -> Option<String> {
    tags.iter()
        .find(|tag| tag.key == key && !tag.value.is_empty())
        .map(|tag| tag.value.clone())
}

/// The release an instance of `tags` was started with.
pub fn release_of(tags: &[Tag]) -> Option<String> {
    tag(tags, RELEASE_TAG)
}

/// The releases of a launch configuration's instance tags.
pub fn releases(tags: &[Tag]) -> Releases {
    Releases {
        current: tag(tags, RELEASE_TAG),
        previous: tag(tags, PREVIOUS_TAG),
    }
}

/// The releases once `version` is released over `now`: the one before is
/// what ran, unless `version` is what ran already.
pub fn over(now: &Releases, version: &str) -> Releases {
    let previous = if now.current.as_deref() == Some(version) {
        now.previous.clone()
    } else {
        now.current.clone()
    };
    Releases {
        current: Some(String::from(version)),
        previous,
    }
}

/// The launch configuration's `InstanceTags`: hoist's tag of the region,
/// and the releases.
pub fn instance_tags(service: &str, region: &str, releases: &Releases) -> Body {
    let pair = |key: &str, value: &str| {
        Body::object(vec![("Key", Body::text(key)), ("Value", Body::text(value))])
    };
    let mut tags = vec![pair(cloud::TAG_KEY, &cloud::tag_value(service, region))];
    if let Some(current) = &releases.current {
        tags.push(pair(RELEASE_TAG, current));
    }
    if let Some(previous) = &releases.previous {
        tags.push(pair(PREVIOUS_TAG, previous));
    }
    Body::List(tags)
}

/// One instance of a scaling group: the release it was started with, its
/// lifecycle state, and whether the load balancer's check passes on it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub id: String,
    pub release: Option<String>,
    pub state: String,
    pub healthy: bool,
}

impl Member {
    /// Whether it serves `version`: in service, of that release, and
    /// passing the load balancer's check.
    pub fn ready(&self, version: &str) -> bool {
        self.state == IN_SERVICE && self.healthy && self.release.as_deref() == Some(version)
    }
}

/// Whether an instance in `state` is leaving the group already.
fn leaving(state: &str) -> bool {
    matches!(state, "REMOVING" | "DETACHING" | "IN_STANDBY")
        || state.starts_with("REMOVING")
        || state.starts_with("DETACHING")
}

/// The members still to replace for `version`: each not of that release,
/// not leaving already, in the group's order.
pub fn stale<'a>(members: &'a [Member], version: &str) -> Vec<&'a Member> {
    members
        .iter()
        .filter(|member| member.release.as_deref() != Some(version) && !leaving(&member.state))
        .collect()
}

/// The members not among `before`: the ones a scale-out started.
pub fn added<'a>(members: &'a [Member], before: &[String]) -> Vec<&'a Member> {
    members
        .iter()
        .filter(|member| !before.contains(&member.id))
        .collect()
}

/// What the load balancer's 5xx ratio was over a bake window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "check", rename_all = "snake_case")]
pub enum Errors {
    /// Its 5xx answers of its requests.
    Measured { errors: u64, requests: u64 },
    /// Too few requests to judge a ratio of.
    Quiet { requests: u64 },
    /// The load balancer measured nothing: a TCP listener counts no HTTP
    /// answers (only an HTTP or HTTPS one does).
    Unmeasured,
}

/// The ratio read from the sums of 5xx answers and of requests, none when
/// the load balancer answered no points.
pub fn errors(sums: Option<(u64, u64)>) -> Errors {
    match sums {
        None => Errors::Unmeasured,
        Some((_, requests)) if requests < MIN_REQUESTS => Errors::Quiet { requests },
        Some((errors, requests)) => Errors::Measured { errors, requests },
    }
}

/// Whether `errors` is over `max_percent` of its requests.
pub fn too_many(errors: Errors, max_percent: u32) -> bool {
    match errors {
        Errors::Measured { errors, requests } => {
            errors.saturating_mul(100) > requests.saturating_mul(u64::from(max_percent))
        }
        Errors::Quiet { .. } | Errors::Unmeasured => false,
    }
}

/// One batch of a roll: the instances it started and those it replaced,
/// and the 5xx ratio after it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub errors: Errors,
}

/// What `release` (or `rollback`) did in one region.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionReleased {
    pub region: String,
    pub location: String,
    pub version: String,
    /// The release that ran before.
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated: Option<migrate::Versions>,
    pub batches: Vec<Batch>,
}

/// What `status` read of one region.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegionStatus {
    pub region: String,
    pub location: String,
    pub release: Option<String>,
    pub previous: Option<String>,
    pub instances: Vec<Member>,
}

/// The ids hoist rolls a region's instances with, read from `apply`'s
/// resources.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fleet<'a> {
    pub configuration: &'a cloud::LaunchConfiguration,
    pub group: &'a cloud::AutoScalingGroup,
    pub balancer: &'a str,
    pub listener: &'a cloud::Listener,
}

/// The fleet of `region` in what was read of it: hoist's launch
/// configuration, scaling group and load balancer, and its listener on the
/// file's port; the fault when `apply` has not made them.
pub fn fleet<'a>(
    service: &str,
    region: &'a Region,
    seen: &'a cloud::Seen,
) -> Result<Fleet<'a>, Fault> {
    let name = config::resource_name(service, &region.name);
    let tag = cloud::tag_value(service, &region.name);
    let configuration = cloud::find(&seen.configurations, &name, &tag).ours();
    let group = cloud::find(&seen.scaling_groups, &name, &tag).ours();
    let balancer = cloud::find(&seen.balancers, &name, &tag).ours();
    let port = u64::from(region.load_balancer.port);
    let listener = seen.listeners.iter().find(|listener| listener.port == port);
    match (configuration, group, balancer, listener) {
        (Some(configuration), Some(group), Some(balancer), Some(listener)) => Ok(Fleet {
            configuration,
            group,
            balancer: &balancer.load_balancer_id,
            listener,
        }),
        _ => Err(Fault {
            code: Refusal::Cloud,
            message: format!(
                "region {}: no launch configuration, scaling group, load balancer and listener {name} of hoist's to release onto",
                region.name
            ),
            fix: format!(
                "run `{BINARY} apply --region {}` first, then the command again",
                region.name
            ),
        }),
    }
}

/// The fault when a batch of `batch` does not fit the group: one more
/// instance each while it rolls, at most `max`.
pub fn too_big(region: &str, batch: u32, desired: u64, max: u64) -> Option<Fault> {
    let fits = batch >= 1 && desired.saturating_add(u64::from(batch)) <= max;
    if fits {
        return None;
    }
    Some(Fault {
        code: Refusal::Invalid,
        message: format!(
            "region {region}: a batch of {batch} needs room for {} instances, and the scaling group's max is {max}",
            desired.saturating_add(u64::from(batch))
        ),
        fix: format!(
            "give --batch at least 1 and at most {}, or raise [region.scaling] max and `{BINARY} apply`",
            max.saturating_sub(desired)
        ),
    })
}

/// Why a roll stopped on a check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failed {
    /// New instances did not pass the load balancer's check in time.
    NotReady { ids: Vec<String>, secs: u64 },
    /// The 5xx ratio after a batch was over the bound.
    Errors { errors: Errors, max_percent: u32 },
}

impl Failed {
    /// What happened, in words.
    pub fn said(&self) -> String {
        match self {
            Failed::NotReady { ids, secs } => format!(
                "new instances {} did not pass the load balancer's check within {secs}s",
                ids.join(", ")
            ),
            Failed::Errors {
                errors,
                max_percent,
            } => match errors {
                Errors::Measured { errors, requests } => format!(
                    "the load balancer answered {errors} 5xx of {requests} requests, over {max_percent}%"
                ),
                _ => format!("the load balancer's 5xx ratio was over {max_percent}%"),
            },
        }
    }
}

/// The fault when release `version` stopped on `failed` and the region is
/// back on `from`.
pub fn rolled_back(region: &str, version: &str, failed: &Failed, from: &str) -> Fault {
    Fault {
        code: Refusal::RolledBack,
        message: format!(
            "region {region}: release {version} stopped: {}; the region is back on {from}",
            failed.said()
        ),
        fix: format!(
            "see why {version} failed (`{BINARY} status`, the instance's journal), fix it, and release one with the fix"
        ),
    }
}

/// The fault when release `version` stopped on `failed` and the region
/// could not be put back: `why` says what stood in the way.
pub fn stuck(region: &str, version: &str, failed: &Failed, why: &str) -> Fault {
    Fault {
        code: Refusal::Stuck,
        message: format!(
            "region {region}: release {version} stopped: {}; it was not rolled back: {why}",
            failed.said()
        ),
        fix: format!(
            "run `{BINARY} status --region {region}`, then `{BINARY} release` of a release that works"
        ),
    }
}

/// The fault of `rollback` when the region names no release before.
pub fn no_previous(region: &str) -> Fault {
    Fault {
        code: Refusal::NoRelease,
        message: format!(
            "region {region}: its launch configuration names no release before this one"
        ),
        fix: format!("run `{BINARY} release <version>` of the release to run"),
    }
}

/// The body of `GetMonitorData` of `metric` of the listener, over `secs`
/// seconds up to `now` (the Unix epoch's seconds), a point a minute.
pub fn monitor(fleet: &Fleet, metric: &str, now: u64, secs: u64) -> Body {
    let dimension =
        |name: &str, value: Body| Body::object(vec![("Name", Body::text(name)), ("Value", value)]);
    let dimensions = Body::List(vec![
        dimension("loadBalancerId", Body::text(fleet.balancer)),
        dimension(
            "loadBalancerPort",
            Body::Text(fleet.listener.port.to_string()),
        ),
        dimension(
            "protocol",
            Body::Text(fleet.listener.protocol.to_ascii_uppercase()),
        ),
    ]);
    let time = |secs: u64| {
        let mut time = migrate::cloud_time(secs).replacen(' ', "T", 1);
        time.push_str("+08:00");
        time
    };
    Body::object(vec![
        ("Namespace", Body::text("QCE/LB_PUBLIC")),
        ("MetricName", Body::text(metric)),
        ("Period", Body::Number(60)),
        (
            "StartTime",
            Body::Text(time(now.saturating_sub(secs.max(60)))),
        ),
        ("EndTime", Body::Text(time(now))),
        (
            "Instances",
            Body::List(vec![Body::object(vec![("Dimensions", dimensions)])]),
        ),
    ])
}

/// The metrics of the 5xx ratio: the 5xx the load balancer answered (its
/// own and the instances'), and its requests.
pub const METRICS: [&str; 2] = ["ClbHttp5xx", "TotalReq"];

/// The script that stops the service on an old instance: systemd sends it
/// SIGTERM and waits at most `STOP_SECS` for it to exit.
pub fn stop(service: &str) -> String {
    format!(
        "#!/bin/sh\n# `{BINARY} release` drains this instance.\nsystemctl stop {service}.service\n"
    )
}

/// The releases hoist's launch configuration of `region` names in what was
/// read of it: none before `apply` makes it or `release` names one.
pub fn running(service: &str, region: &Region, seen: &cloud::Seen) -> Releases {
    let name = config::resource_name(service, &region.name);
    let tag = cloud::tag_value(service, &region.name);
    match cloud::find(&seen.configurations, &name, &tag).ours() {
        Some(configuration) => releases(configuration.instance_tags()),
        None => Releases::default(),
    }
}
