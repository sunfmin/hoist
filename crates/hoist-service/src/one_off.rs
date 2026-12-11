//! `hoist migrate`: a release's migration run on a one-off instance made
//! for it, outside the scaling group, and terminated after.

use hoist_core::{
    Fault, Refusal, RegionMigrated,
    cloud::{Api, Body},
    migrate::{self, OneOff, Versions},
};
use serde_json::Value;

use crate::tencent::{Client, ROUNDS, invoke, now, see, tool};

/// What `migrate` runs in each region.
pub struct Migration<'a> {
    pub version: &'a str,
    /// The one-off instance's user data, in base64.
    pub user_data: &'a str,
    /// The script its automation agent runs.
    pub command: &'a str,
}

/// `migrate` of one region: makes the one-off instance, runs the migration
/// on it, and terminates it, whatever the migration did.
pub(crate) fn migrate(
    client: &Client,
    migration: &Migration,
) -> Result<RegionMigrated, Vec<Fault>> {
    let Client { config, region, .. } = client;
    let seen = see(client).map_err(|fault| vec![fault])?;
    let place = migrate::place(&config.service, region, &seen).map_err(|fault| vec![fault])?;
    let terminate_at = migrate::cloud_time(now() + migrate::LIFETIME_SECS);
    let body = migrate::run_instances(&OneOff {
        service: &config.service,
        region,
        place: &place,
        user_data: migration.user_data,
        terminate_at: &terminate_at,
    });
    let ids: Vec<String> = client
        .list(Api::RunInstances, &body, "InstanceIdSet")
        .map_err(|fault| vec![fault])?;
    let id = made(&ids).map_err(|fault| vec![fault])?;
    let ran = on_instance(client, id, migration);
    let ids = Body::object(vec![("InstanceIds", Body::texts(&[id]))]);
    let terminated = client.call(Api::TerminateInstances, &ids);
    let mut faults = match ran {
        Ok(versions) if terminated.is_ok() => {
            return Ok(RegionMigrated {
                region: region.name.clone(),
                location: region.location.clone(),
                version: String::from(migration.version),
                versions,
            });
        }
        Ok(_) => Vec::new(),
        Err(faults) => faults,
    };
    if let Err(mut fault) = terminated {
        fault.message = format!(
            "the one-off instance {id} is not terminated, and terminates itself at {terminate_at}: {}",
            fault.message
        );
        faults.push(fault);
    }
    Err(faults)
}

/// The one-off instance `RunInstances` answered it made, of `ids`, or the
/// tool fault when it answered none.
fn made(ids: &[String]) -> Result<&str, Fault> {
    ids.first()
        .map(String::as_str)
        .ok_or_else(|| tool(String::from("RunInstances answered no instance")))
}

/// Waits for instance `id` to run and its automation agent to be online,
/// runs the migration's command there, and reads its answer.
fn on_instance(client: &Client, id: &str, migration: &Migration) -> Result<Versions, Vec<Fault>> {
    let ids = Body::object(vec![("InstanceIds", Body::texts(&[id]))]);
    let rounds = |what: &str| unsettled(&client.region.name, what);
    let waits = [
        (
            Api::DescribeInstances,
            "InstanceSet",
            "InstanceState",
            "RUNNING",
            "the one-off instance did not run",
        ),
        (
            Api::DescribeAutomationAgentStatus,
            "AutomationAgentSet",
            "AgentStatus",
            "Online",
            "the one-off instance's automation agent was not online",
        ),
    ];
    for (api, set, field, want, what) in waits {
        let reached = client.until(ROUNDS, || {
            let items: Vec<Value> = client.list(api, &ids, set)?;
            let state = items.first().and_then(|item| item.get(field));
            Ok(state.filter(|state| *state == want).map(drop))
        });
        if reached.map_err(|f| vec![f])?.is_none() {
            return Err(vec![rounds(what)]);
        }
    }
    let ran = invoke(client, id, migration.command, migrate::TIMEOUT_SECS).map_err(|f| vec![f])?;
    let Some(ran) = ran else {
        return Err(vec![rounds("the migration did not end")]);
    };
    let last = ran
        .printed
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .and_then(|line| serde_json::from_str(line).ok());
    migrate::answered(last, &ran.printed, &ran.ended)
}

/// The fault when `what` did not happen within the reads hoist makes.
fn unsettled(region: &str, what: &str) -> Fault {
    Fault {
        code: Refusal::Unsettled,
        message: format!("region {region}: {what} in time; the instance is terminated"),
        fix: String::from("run `hoist migrate` again"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_instances_answering_no_instance_is_a_tool_fault() {
        let fault = made(&[]).unwrap_err();
        assert_eq!(fault.code, Refusal::Tool);
        assert_eq!(fault.message, "RunInstances answered no instance");
        let ids = [String::from("ins-1"), String::from("ins-2")];
        assert_eq!(made(&ids), Ok("ins-1"));
    }
}
