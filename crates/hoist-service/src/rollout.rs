//! `hoist release`, `rollback` and `status` in Tencent Cloud: the launch
//! configuration set to a release, then the scaling group's instances
//! replaced a batch at a time, each new one taking traffic only once the
//! load balancer's check of the service passes, each old one taken out of
//! the load balancer and stopped (SIGTERM, then at most
//! `release::STOP_SECS`) before it is removed. A batch that fails a check
//! puts the region back on the release before.

use std::{
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use hoist_core::{
    Fault, Refusal,
    cloud::{Api, Body, Tag},
    config::{Binary, Config, Region},
    migrate::Versions,
    release::{
        self, Batch, Errors, Failed, Fleet, Member, RegionReleased, RegionStatus, Releases, Rollout,
    },
};
use serde::Deserialize;
use serde_json::Value;

use crate::{
    secrets::Script,
    tencent::{self, Client, Credentials},
};

/// What a release rolls in one region.
pub struct Release<'a> {
    pub version: &'a str,
    pub rollout: Rollout,
    pub script: &'a Script,
    pub poll: Duration,
}

/// The seconds since the Unix epoch.
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// An instance of a scaling group, as `DescribeAutoScalingInstances`
/// answers it.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Scaled {
    instance_id: String,
    #[serde(default)]
    life_cycle_state: String,
}

/// An instance, as CVM's `DescribeInstances` answers its tags.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Tagged {
    instance_id: String,
    #[serde(default)]
    tags: Option<Vec<Tag>>,
}

/// The members of the fleet's scaling group: each instance's release (its
/// tag), lifecycle state, and the load balancer's check of it on the
/// fleet's listener.
fn members(client: &Client, fleet: &Fleet) -> Result<Vec<Member>, Fault> {
    let api = Api::DescribeAutoScalingInstances;
    let body = Body::filter(
        "auto-scaling-group-id",
        &fleet.group.auto_scaling_group_id,
        Body::Number(100),
    );
    let scaled: Vec<Scaled> = client.list(api, &body, "AutoScalingInstanceSet")?;
    if scaled.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<&str> = scaled.iter().map(|s| s.instance_id.as_str()).collect();
    let api = Api::DescribeInstances;
    let body = Body::object(vec![("InstanceIds", Body::texts(&ids))]);
    let tagged: Vec<Tagged> = client.list(api, &body, "InstanceSet")?;
    let healthy = healthy(client, fleet)?;
    Ok(scaled
        .into_iter()
        .map(|s| {
            let tags = tagged
                .iter()
                .find(|t| t.instance_id == s.instance_id)
                .and_then(|t| t.tags.as_deref())
                .unwrap_or(&[]);
            Member {
                release: release::release_of(tags),
                healthy: healthy.contains(&s.instance_id),
                id: s.instance_id,
                state: s.life_cycle_state,
            }
        })
        .collect())
}

/// The instances the load balancer's check passes on, on the fleet's
/// listener: `DescribeTargetHealth`.
fn healthy(client: &Client, fleet: &Fleet) -> Result<Vec<String>, Fault> {
    let api = Api::DescribeTargetHealth;
    let body = Body::object(vec![("LoadBalancerIds", Body::texts(&[fleet.balancer]))]);
    let response = client.call(api, &body)?;
    let mut healthy = Vec::new();
    let empty = Vec::new();
    let all = |value: Option<&Value>| value.and_then(Value::as_array).unwrap_or(&empty).clone();
    for balancer in all(response.get("LoadBalancers")) {
        for listener in all(balancer.get("Listeners")) {
            if listener.get("ListenerId").and_then(Value::as_str)
                != Some(fleet.listener.listener_id.as_str())
            {
                continue;
            }
            for rule in all(listener.get("Rules")) {
                for target in all(rule.get("Targets")) {
                    let up = target.get("HealthStatus").and_then(Value::as_bool) == Some(true);
                    if let (true, Some(id)) = (up, target.get("TargetId").and_then(Value::as_str)) {
                        healthy.push(String::from(id));
                    }
                }
            }
        }
    }
    Ok(healthy)
}

/// Sets the launch configuration to start `releases.current`, its instance
/// tags naming both releases; no write when it does already.
fn set(
    client: &Client,
    config: &Config,
    fleet: &Fleet,
    releases: &Releases,
    script: &Script,
) -> Result<(), Fault> {
    let user_data = script.of(releases.current.as_deref());
    let configuration = fleet.configuration;
    let same = release::releases(configuration.instance_tags()) == *releases
        && configuration.user_data.as_deref() == Some(user_data.as_str());
    if same {
        return Ok(());
    }
    let body = Body::object(vec![
        (
            "LaunchConfigurationId",
            Body::text(&configuration.launch_configuration_id),
        ),
        ("UserData", Body::Text(user_data)),
        (
            "InstanceTags",
            release::instance_tags(&config.service, &client.region.name, releases),
        ),
    ]);
    client
        .call(Api::ModifyLaunchConfigurationAttributes, &body)
        .map(drop)
}

/// Why a roll stopped: a check it failed, with the instances it started
/// that never served (to remove before rolling back), or a fault of the
/// cloud's, after which the roll run again goes on.
enum Stopped {
    Check {
        failed: Failed,
        surplus: Vec<String>,
    },
    Fault(Fault),
}

impl From<Fault> for Stopped {
    fn from(fault: Fault) -> Stopped {
        Stopped::Fault(fault)
    }
}

/// Rolls `version` onto the fleet's group: a batch at a time, until no
/// instance runs another; checks the 5xx ratio after each batch when
/// `judge`.
fn roll(
    client: &Client,
    config: &Config,
    fleet: &Fleet,
    version: &str,
    release: &Release,
    judge: bool,
) -> Result<Vec<Batch>, Stopped> {
    let rollout = release.rollout;
    let mut batches = Vec::new();
    let group = &fleet.group.auto_scaling_group_id;
    loop {
        let before = members(client, fleet)?;
        let stale = release::stale(&before, version);
        if stale.is_empty() {
            return Ok(batches);
        }
        let n = stale
            .len()
            .min(usize::try_from(rollout.batch).unwrap_or(1).max(1));
        let ids: Vec<String> = before.iter().map(|m| m.id.clone()).collect();
        let body = Body::object(vec![
            ("AutoScalingGroupId", Body::text(group)),
            ("ScaleOutNumber", Body::Number(n as u64)),
        ]);
        client.call(Api::ScaleOutInstances, &body)?;
        let deadline = Instant::now() + Duration::from_secs(rollout.ready_secs);
        let added = loop {
            let now = members(client, fleet)?;
            let added = release::added(&now, &ids);
            if added.len() >= n && added.iter().all(|m| m.ready(version)) {
                break added.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
            }
            if Instant::now() >= deadline {
                let surplus: Vec<String> = added.iter().map(|m| m.id.clone()).collect();
                let failed = Failed::NotReady {
                    ids: surplus.clone(),
                    secs: rollout.ready_secs,
                };
                return Err(Stopped::Check { failed, surplus });
            }
            thread::sleep(release.poll);
        };
        let mut removed = Vec::new();
        for old in stale.iter().take(n) {
            drain(client, config, fleet, &old.id, release.poll)?;
            removed.push(old.id.clone());
        }
        thread::sleep(Duration::from_secs(rollout.bake_secs));
        let errors = measure(client, fleet, rollout.bake_secs)?;
        batches.push(Batch {
            added,
            removed,
            errors,
        });
        if judge && release::too_many(errors, rollout.max_5xx) {
            let failed = Failed::Errors {
                errors,
                max_percent: rollout.max_5xx,
            };
            return Err(Stopped::Check {
                failed,
                surplus: Vec::new(),
            });
        }
    }
}

/// Takes instance `id` out of the load balancer, stops the service on it
/// (SIGTERM, at most `release::STOP_SECS`), and removes it from the group,
/// which terminates it.
fn drain(
    client: &Client,
    config: &Config,
    fleet: &Fleet,
    id: &str,
    poll: Duration,
) -> Result<(), Fault> {
    let Binary::GithubRelease { port, .. } = &config.binary;
    let target = Body::object(vec![
        ("InstanceId", Body::text(id)),
        ("Port", Body::Number(u64::from(*port))),
    ]);
    let body = Body::object(vec![
        ("LoadBalancerId", Body::text(fleet.balancer)),
        ("ListenerId", Body::text(&fleet.listener.listener_id)),
        ("Targets", Body::List(vec![target])),
    ]);
    client.call(Api::DeregisterTargets, &body)?;
    let stop = release::stop(&config.service);
    match tencent::invoke(client, id, &stop, release::STOP_SECS + 30, poll)? {
        Some(ran) if ran.exit == 0 => {}
        ran => {
            let ended = ran.map_or_else(|| String::from("did not end"), |ran| ran.ended);
            return Err(Fault {
                code: Refusal::Tool,
                message: format!(
                    "region {}: stopping the service on {id} {ended}; it is out of the load balancer and still in the group",
                    client.region.name
                ),
                fix: String::from(
                    "see the instance's automation agent and journal, then run the command again: it goes on from here",
                ),
            });
        }
    }
    let body = Body::object(vec![
        (
            "AutoScalingGroupId",
            Body::text(&fleet.group.auto_scaling_group_id),
        ),
        ("InstanceIds", Body::texts(&[id])),
    ]);
    client.call(Api::RemoveInstances, &body).map(drop)
}

/// The load balancer's 5xx ratio over the last `secs` seconds (at least a
/// minute), from the cloud's monitor.
fn measure(client: &Client, fleet: &Fleet, secs: u64) -> Result<Errors, Fault> {
    let now = now();
    let mut sums = Vec::new();
    for metric in release::METRICS {
        let api = Api::GetMonitorData;
        let response = client.call(api, &release::monitor(fleet, metric, now, secs))?;
        let mut sum = None;
        for point in response
            .get("DataPoints")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            for value in point
                .get("Values")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(value) = value.as_f64() {
                    // Counts a minute: whole, never negative.
                    let count = value.max(0.0).round() as u64;
                    sum = Some(sum.unwrap_or(0u64).saturating_add(count));
                }
            }
        }
        sums.push(sum);
    }
    let pair = match sums.as_slice() {
        [Some(errors), Some(requests)] => Some((*errors, *requests)),
        [None, Some(requests)] => Some((0, *requests)),
        _ => None,
    };
    Ok(release::errors(pair))
}

/// Removes `ids` from the group: instances that never served.
fn remove(client: &Client, fleet: &Fleet, ids: &[String]) -> Result<(), Fault> {
    if ids.is_empty() {
        return Ok(());
    }
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let body = Body::object(vec![
        (
            "AutoScalingGroupId",
            Body::text(&fleet.group.auto_scaling_group_id),
        ),
        ("InstanceIds", Body::texts(&ids)),
    ]);
    client.call(Api::RemoveInstances, &body).map(drop)
}

/// `release` (or, with no `migrated`, `rollback`) of one region: the launch
/// configuration set to `release.version`, then rolled; a failed check
/// puts the region back on the release that ran before.
pub fn region(
    config: &Config,
    region: &Region,
    credentials: &Credentials,
    release: &Release,
    migrate: impl FnOnce() -> Result<Option<Versions>, Vec<Fault>>,
) -> Result<RegionReleased, Vec<Fault>> {
    let client = Client {
        region,
        credentials,
    };
    let one = |fault| vec![fault];
    let seen = tencent::see(&config.service, &client).map_err(one)?;
    let fleet = release::fleet(&config.service, region, &seen).map_err(one)?;
    let group = fleet.group;
    if let Some(fault) = release::too_big(
        &region.name,
        release.rollout.batch,
        group.desired_capacity,
        group.max_size,
    ) {
        return Err(vec![fault]);
    }
    let migrated = migrate()?;
    let now = release::releases(fleet.configuration.instance_tags());
    let version = release.version;
    let want = release::over(&now, version);
    let from = want.previous.clone();
    set(&client, config, &fleet, &want, release.script).map_err(one)?;
    let answer = |batches| RegionReleased {
        region: region.name.clone(),
        location: region.location.clone(),
        version: String::from(version),
        from: from.clone(),
        migrated,
        batches,
    };
    let (failed, surplus) = match roll(&client, config, &fleet, version, release, true) {
        Ok(batches) => return Ok(answer(batches)),
        Err(Stopped::Fault(fault)) => return Err(vec![fault]),
        Err(Stopped::Check { failed, surplus }) => (failed, surplus),
    };
    let stuck = |why: String| vec![release::stuck(&region.name, version, &failed, &why)];
    remove(&client, &fleet, &surplus).map_err(|fault| stuck(fault.message))?;
    let Some(back) = from.as_deref() else {
        return Err(stuck(String::from("there is no release before it")));
    };
    let back_to = Releases {
        current: Some(String::from(back)),
        previous: Some(String::from(version)),
    };
    set(&client, config, &fleet, &back_to, release.script).map_err(|f| stuck(f.message))?;
    match roll(&client, config, &fleet, back, release, false) {
        Ok(_) => Err(vec![release::rolled_back(
            &region.name,
            version,
            &failed,
            back,
        )]),
        Err(Stopped::Fault(fault)) => Err(stuck(fault.message)),
        Err(Stopped::Check { failed: again, .. }) => Err(stuck(format!(
            "rolling back to {back} stopped too: {}",
            again.said()
        ))),
    }
}

/// The release `rollback` puts back on `region`: the one before the
/// current, as its launch configuration names it.
pub fn previous(
    config: &Config,
    region: &Region,
    credentials: &Credentials,
) -> Result<String, Fault> {
    let client = Client {
        region,
        credentials,
    };
    let seen = tencent::see(&config.service, &client)?;
    let fleet = release::fleet(&config.service, region, &seen)?;
    release::releases(fleet.configuration.instance_tags())
        .previous
        .ok_or_else(|| release::no_previous(&region.name))
}

/// `status` of one region: its releases and its instances.
pub fn status(
    config: &Config,
    region: &Region,
    credentials: &Credentials,
) -> Result<RegionStatus, Fault> {
    let client = Client {
        region,
        credentials,
    };
    let seen = tencent::see(&config.service, &client)?;
    let fleet = release::fleet(&config.service, region, &seen)?;
    let releases = release::releases(fleet.configuration.instance_tags());
    Ok(RegionStatus {
        region: region.name.clone(),
        location: region.location.clone(),
        release: releases.current,
        previous: releases.previous,
        instances: members(&client, &fleet)?,
    })
}
