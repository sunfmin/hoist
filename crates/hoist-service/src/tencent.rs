//! Tencent Cloud, for `plan` and `apply`: each region read into a `Seen`,
//! planned by `hoist_core::cloud`, and, for `apply`, converged one write
//! at a time, reading the region again after each.

use std::{
    io::Read,
    process::Command,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use hoist_core::{
    Fault, Refusal, RegionApplied, RegionMigrated, RegionPlan, Write,
    cloud::{self, Api, Body, Bucket, Call, Next, Seen, Step},
    config::{self, Config, Region, Secrets},
    migrate::{self, OneOff, Versions},
    release,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{curl, secrets::Script, tc3};

/// The environment variable that sets how long `apply` waits, in
/// milliseconds, before it reads a region again while a resource is being
/// made.
pub const POLL: &str = "HOIST_POLL_MS";

/// How long `apply` waits by default, in milliseconds.
const POLL_DEFAULT: u64 = 5000;

/// The most reads of a region one `apply` makes before it gives up.
pub(crate) const ROUNDS: usize = 120;

/// The cloud's credentials, from the environment.
pub struct Credentials {
    pub secret_id: String,
    pub secret_key: String,
}

/// One region's calls: its cloud, its location, and the credentials.
pub(crate) struct Client<'a> {
    pub region: &'a Region,
    pub credentials: &'a Credentials,
}

impl Client<'_> {
    /// Calls `api` with `body`: its `Response`, or the fault of the cloud's
    /// refusal or of curl's failure.
    pub(crate) fn call(&self, api: Api, body: &Body) -> Result<Value, Fault> {
        let payload = serde_json::to_string(body).map_err(|error| tool(error.to_string()))?;
        let host = cloud::api_host(self.region.cloud, api.service());
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let authorization = tc3::authorization(&tc3::Signed {
            secret_id: &self.credentials.secret_id,
            secret_key: &self.credentials.secret_key,
            service: api.service(),
            host: &host,
            action: api.action(),
            payload: &payload,
            timestamp,
        });
        let mut headers = vec![
            format!("Authorization: {authorization}"),
            format!("Content-Type: {}", tc3::CONTENT_TYPE),
            format!("X-TC-Action: {}", api.action()),
            format!("X-TC-Timestamp: {timestamp}"),
            format!("X-TC-Version: {}", api.version()),
        ];
        if api.regional() {
            headers.push(format!("X-TC-Region: {}", self.region.location));
        }
        let mut config = String::new();
        for header in &headers {
            config.push_str(&format!("header = {}\n", curl::quoted(header)));
        }
        config.push_str(&format!("data-binary = {}\n", curl::quoted(&payload)));
        let answered = curl::run(&[], &format!("https://{host}/"), &config).map_err(tool)?;
        let value: Value = serde_json::from_str(&answered.body).map_err(|error| {
            tool(format!(
                "{} answered HTTP {} that is not JSON: {error}",
                api.action(),
                answered.status
            ))
        })?;
        let Some(response) = value.get("Response") else {
            return Err(tool(format!("{} answered no `Response`", api.action())));
        };
        if let Some(error) = response.get("Error") {
            let field = |key| error.get(key).and_then(Value::as_str).unwrap_or("");
            let fault = cloud::refused(
                &self.region.name,
                api.action(),
                field("Code"),
                field("Message"),
            );
            return Err(fault);
        }
        Ok(response.clone())
    }

    /// Calls `api` with `body` and reads its `field`, a list of `T`.
    pub(crate) fn list<T: DeserializeOwned>(
        &self,
        api: Api,
        body: &Body,
        field: &str,
    ) -> Result<Vec<T>, Fault> {
        let response = self.call(api, body)?;
        read(api, response.get(field).cloned().unwrap_or(Value::Null))
            .map(|list: Option<Vec<T>>| list.unwrap_or_default())
    }

    /// Runs curl against COS for `bucket`: `args` choose the request,
    /// `headers` go with it.
    fn cos(
        &self,
        bucket: &str,
        args: &[&str],
        headers: &[&str],
        query: &str,
    ) -> Result<curl::Answered, Fault> {
        let host = cloud::bucket_host(bucket, &self.region.location);
        let provider = format!("aws:amz:{}:s3", self.region.location);
        let mut all = vec!["--aws-sigv4", provider.as_str()];
        all.extend_from_slice(args);
        let user = format!(
            "{}:{}",
            self.credentials.secret_id, self.credentials.secret_key
        );
        let mut config = format!("user = {}\n", curl::quoted(&user));
        for header in headers {
            config.push_str(&format!("header = {}\n", curl::quoted(header)));
        }
        curl::run(&all, &format!("https://{host}/{query}"), &config).map_err(tool)
    }

    /// What COS holds of the bucket `bucket`.
    fn bucket(&self, bucket: &str) -> Result<Bucket, Fault> {
        match self.cos(bucket, &["--head"], &[], "")?.status {
            404 => return Ok(Bucket::Missing),
            403 => return Ok(Bucket::Forbidden),
            200 => {}
            status => {
                return Err(tool(format!(
                    "HEAD of the bucket {bucket} answered HTTP {status}"
                )));
            }
        }
        let tagging = self.cos(bucket, &[], &[], "?tagging")?;
        match tagging.status {
            200 => Ok(Bucket::Found(cloud::bucket_tags(&tagging.body))),
            404 => Ok(Bucket::Found(Vec::new())),
            status => Err(tool(format!(
                "GET ?tagging of the bucket {bucket} answered HTTP {status}"
            ))),
        }
    }

    /// Creates the bucket `bucket`, tagged `tag`.
    fn create_bucket(&self, bucket: &str, tag: &str) -> Result<(), Fault> {
        let header = format!(
            "x-cos-tagging: {}={}",
            cloud::TAG_KEY,
            tag.replace('/', "%2F")
        );
        let answered = self.cos(bucket, &["--request", "PUT"], &[&header], "")?;
        if answered.status == 200 {
            return Ok(());
        }
        let code = cloud::xml_text(&answered.body, "Code").unwrap_or("");
        let message = cloud::xml_text(&answered.body, "Message").unwrap_or("");
        let said = format!("HTTP {}", answered.status);
        Err(cloud::refused(
            &self.region.name,
            "PutBucket",
            code,
            if message.is_empty() { &said } else { message },
        ))
    }
}

/// `value`, as the `T` `api` answers.
pub(crate) fn read<T: DeserializeOwned>(api: Api, value: Value) -> Result<T, Fault> {
    serde_json::from_value(value).map_err(|error| {
        tool(format!(
            "{} answered what hoist cannot read: {error}",
            api.action()
        ))
    })
}

/// The fault of a program hoist runs.
pub(crate) fn tool(message: String) -> Fault {
    Fault {
        code: Refusal::Tool,
        message,
        fix: format!(
            "see that `{}` runs on this machine and reaches the network, then run the command again",
            curl::PROGRAM
        ),
    }
}

/// A Describe call's body: `filter` is `value`, at most 100, the limit
/// typed as `api` takes it (a string in VPC's API, a number elsewhere).
fn describe(api: Api, filter: &str, value: &str) -> Body {
    let limit = if api.service() == "vpc" {
        Body::text("100")
    } else {
        Body::Number(100)
    };
    Body::filter(filter, value, limit)
}

/// Reads what the cloud holds of `region` of `service`.
pub(crate) fn see(service: &str, client: &Client) -> Result<Seen, Fault> {
    let region = client.region;
    let name = config::resource_name(service, &region.name);
    let tag = cloud::tag_value(service, &region.name);
    let mut seen = Seen::default();
    let api = Api::DescribeVpcs;
    seen.vpcs = client.list(api, &describe(api, "vpc-name", &name), "VpcSet")?;
    if let Some(vpc) = cloud::find(&seen.vpcs, &name, &tag).any() {
        let api = Api::DescribeSubnets;
        seen.subnets = client.list(api, &describe(api, "vpc-id", &vpc.vpc_id), "SubnetSet")?;
    }
    let api = Api::DescribeSecurityGroups;
    let body = describe(api, "security-group-name", &name);
    seen.groups = client.list(api, &body, "SecurityGroupSet")?;
    if let Some(group) = cloud::find(&seen.groups, &name, &tag).ours() {
        let api = Api::DescribeSecurityGroupPolicies;
        let body = Body::object(vec![(
            "SecurityGroupId",
            Body::text(&group.security_group_id),
        )]);
        let response = client.call(api, &body)?;
        let set = response
            .get("SecurityGroupPolicySet")
            .cloned()
            .unwrap_or(Value::Null);
        seen.rules = read::<Option<cloud::Rules>>(api, set)?.unwrap_or_default();
    }
    let api = Api::DescribeLaunchConfigurations;
    let body = describe(api, "launch-configuration-name", &name);
    seen.configurations = client.list(api, &body, "LaunchConfigurationSet")?;
    let api = Api::DescribeLoadBalancers;
    let body = Body::object(vec![
        ("LoadBalancerName", Body::text(&name)),
        ("Limit", Body::Number(100)),
    ]);
    seen.balancers = client.list(api, &body, "LoadBalancerSet")?;
    if let Some(balancer) = cloud::find(&seen.balancers, &name, &tag).ours() {
        let api = Api::DescribeListeners;
        let body = Body::object(vec![(
            "LoadBalancerId",
            Body::text(&balancer.load_balancer_id),
        )]);
        seen.listeners = client.list(api, &body, "Listeners")?;
    }
    let api = Api::DescribeAutoScalingGroups;
    let body = describe(api, "auto-scaling-group-name", &name);
    seen.scaling_groups = client.list(api, &body, "AutoScalingGroupSet")?;
    let api = Api::DescribeDBInstances;
    let body = describe(api, "db-instance-name", &name);
    seen.databases = client.list(api, &body, "DBInstanceSet")?;
    let zone = region.zones.first();
    if let (None, Some(zone)) = (cloud::find(&seen.databases, &name, &tag).any(), zone) {
        let api = Api::DescribeClasses;
        let body = Body::object(vec![
            ("Zone", Body::text(zone)),
            ("DBEngine", Body::text("postgresql")),
            ("DBMajorVersion", Body::text(&region.postgres.version)),
        ]);
        seen.classes = client.list(api, &body, "ClassInfoSet")?;
    }
    let api = Api::GetUserAppId;
    let response = client.call(api, &Body::object(Vec::new()))?;
    seen.app_id = read(api, response.get("AppId").cloned().unwrap_or(Value::Null))?;
    let bucket = cloud::bucket_name(&region.bucket.name, seen.app_id);
    seen.bucket = client.bucket(&bucket)?;
    Ok(seen)
}

/// The steps of a plan, without their calls.
fn steps(planned: &[cloud::Planned]) -> Vec<Step> {
    planned.iter().map(|item| item.step.clone()).collect()
}

/// The plan of `region` from what was read of it: its startup script
/// starts the release its launch configuration names, so `apply` keeps
/// what `release` rolled out.
fn planned(config: &Config, region: &Region, seen: &Seen, script: &Script) -> Vec<cloud::Planned> {
    let running = release::running(&config.service, region, seen);
    let user_data = script.of(running.current.as_deref());
    cloud::plan(&config.service, &config.binary, region, seen, &user_data)
}

/// `plan` of one region.
pub fn plan(
    config: &Config,
    region: &Region,
    credentials: &Credentials,
    script: &Script,
) -> Result<RegionPlan, Fault> {
    let client = Client {
        region,
        credentials,
    };
    let seen = see(&config.service, &client)?;
    let planned = planned(config, region, &seen, script);
    Ok(RegionPlan {
        region: region.name.clone(),
        location: region.location.clone(),
        steps: steps(&planned),
    })
}

/// `apply` of one region: each round reads it, plans it, and takes the
/// next step's call, until nothing is left to take.
pub fn apply(
    config: &Config,
    region: &Region,
    credentials: &Credentials,
    script: &Script,
    poll: Duration,
) -> Result<RegionApplied, Fault> {
    let client = Client {
        region,
        credentials,
    };
    let mut taken = Vec::new();
    let mut writes: Vec<Write> = Vec::new();
    for _ in 0..ROUNDS {
        let seen = see(&config.service, &client).map_err(|fault| after(fault, &writes))?;
        let planned = planned(config, region, &seen, script);
        match cloud::next(&planned, &taken) {
            Next::Done => {
                return Ok(RegionApplied {
                    region: region.name.clone(),
                    location: region.location.clone(),
                    writes,
                    steps: steps(&planned),
                });
            }
            Next::Wait => thread::sleep(poll),
            Next::Take(item) => {
                let Some(call) = item.call else { continue };
                take(config, &client, call.clone()).map_err(|fault| after(fault, &writes))?;
                taken.push((item.step.resource, item.step.name.clone()));
                writes.push(Write {
                    call: String::from(call.name()),
                    resource: item.step.resource,
                    name: item.step.name,
                });
            }
        }
    }
    let message = format!(
        "region {}: the cloud did not settle within {ROUNDS} reads",
        region.name
    );
    Err(after(
        Fault {
            code: Refusal::Unsettled,
            message,
            fix: String::from("run `hoist plan` to see what is pending, then `hoist apply` again"),
        },
        &writes,
    ))
}

/// `fault`, naming the writes made before it: `apply` again goes on from them.
fn after(mut fault: Fault, writes: &[Write]) -> Fault {
    if !writes.is_empty() {
        let made: Vec<String> = writes
            .iter()
            .map(|write| format!("{} {}", write.call, write.name))
            .collect();
        fault.message = format!("{}; written before it: {}", fault.message, made.join(", "));
    }
    fault
}

/// Makes `call`.
fn take(config: &Config, client: &Client, call: Call) -> Result<(), Fault> {
    match call {
        Call::CreateBucket { bucket, tag } => client.create_bucket(&bucket, &tag),
        Call::Api {
            api: Api::CreateInstances,
            mut body,
        } => {
            let password = cloud::password(&random()?);
            let Secrets::Optokens { profile, .. } = &config.secrets;
            keep(
                profile,
                &cloud::password_field(&client.region.name),
                &password,
            )?;
            if let Body::Object(fields) = &mut body {
                fields.insert(String::from("AdminPassword"), Body::Text(password));
            }
            client.call(Api::CreateInstances, &body).map(drop)
        }
        Call::Api { api, body } => client.call(api, &body).map(drop),
    }
}

/// 32 random bytes, from the system.
fn random() -> Result<Vec<u8>, Fault> {
    let mut bytes = vec![0; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|error| Fault {
            code: Refusal::Io,
            message: format!("/dev/urandom: {error}"),
            fix: String::from("run hoist where /dev/urandom can be read"),
        })?;
    Ok(bytes)
}

/// The program the Postgres password is kept with.
const OPTOKENS: &str = "optokens";

/// Keeps `value` in the optokens Profile `profile`, as its Field `field`,
/// pushed to 1Password before it answers: before the Postgres that takes
/// it is made, so the password is never lost.
fn keep(profile: &str, field: &str, value: &str) -> Result<(), Fault> {
    let failed = |said: String| Fault {
        code: Refusal::Tool,
        message: format!("{OPTOKENS} put {profile} --field-from-stdin {field}: {said}"),
        fix: format!(
            "see that `{OPTOKENS} list` runs here and can write the Profile {profile}, then run apply again"
        ),
    };
    let mut command = Command::new(OPTOKENS);
    command.args(["put", profile, "--field-from-stdin", field, "--now"]);
    let output = curl::piped(&mut command, value).map_err(|error| failed(error.to_string()))?;
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    let pending = answer
        .get("pending")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !output.status.success() || pending {
        let said = String::from_utf8_lossy(&output.stdout);
        return Err(failed(format!(
            "{} (not pushed to 1Password: {})",
            said.trim(),
            output.status
        )));
    }
    Ok(())
}

/// How long `apply` waits between reads while something is being made.
pub fn poll(environment: Option<String>) -> Duration {
    let millis = environment
        .and_then(|text| text.parse().ok())
        .unwrap_or(POLL_DEFAULT);
    Duration::from_millis(millis)
}

/// The credentials, or the fault naming what is missing.
pub fn credentials(id: Option<String>, key: Option<String>) -> Result<Credentials, Fault> {
    match (id, key) {
        (Some(secret_id), Some(secret_key)) if !secret_id.is_empty() && !secret_key.is_empty() => {
            Ok(Credentials {
                secret_id,
                secret_key,
            })
        }
        _ => Err(Fault {
            code: Refusal::Credentials,
            message: format!(
                "{} and {} are not both set",
                cloud::SECRET_ID,
                cloud::SECRET_KEY
            ),
            fix: format!(
                "run it with the cloud account's key in its environment: `(eval \"$(optokens env <profile>)\"; hoist <command>)`, the Profile holding {} and {}",
                cloud::SECRET_ID,
                cloud::SECRET_KEY
            ),
        }),
    }
}

/// The regions a command runs on: `only`, or every one in the file.
pub fn regions<'a>(config: &'a Config, only: Option<&str>) -> Result<Vec<&'a Region>, Fault> {
    let Some(only) = only else {
        return Ok(config.regions.iter().collect());
    };
    match config.regions.iter().find(|region| region.name == only) {
        Some(region) => Ok(vec![region]),
        None => {
            let names: Vec<&str> = config
                .regions
                .iter()
                .map(|region| region.name.as_str())
                .collect();
            Err(Fault {
                code: Refusal::Usage,
                message: format!("--region {only} is not a region of {}", config::FILE),
                fix: format!("give --region one of: {}", names.join(", ")),
            })
        }
    }
}

/// What `migrate` runs in each region.
pub struct Migration<'a> {
    pub version: &'a str,
    /// The one-off instance's user data, in base64.
    pub user_data: &'a str,
    /// The script its automation agent runs.
    pub command: &'a str,
    pub poll: Duration,
}

/// `migrate` of one region: makes the one-off instance, runs the migration
/// on it, and terminates it, whatever the migration did.
pub fn migrate(
    config: &Config,
    region: &Region,
    credentials: &Credentials,
    migration: &Migration,
) -> Result<RegionMigrated, Vec<Fault>> {
    let client = Client {
        region,
        credentials,
    };
    let seen = see(&config.service, &client).map_err(|fault| vec![fault])?;
    let place = migrate::place(&config.service, region, &seen).map_err(|fault| vec![fault])?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let terminate_at = migrate::cloud_time(now + migrate::LIFETIME_SECS);
    let body = migrate::run_instances(&OneOff {
        service: &config.service,
        region,
        place: &place,
        user_data: migration.user_data,
        terminate_at: &terminate_at,
    });
    let api = Api::RunInstances;
    let made = client.call(api, &body).map_err(|fault| vec![fault])?;
    let ids: Vec<String> = read(
        api,
        made.get("InstanceIdSet").cloned().unwrap_or(Value::Null),
    )
    .map_err(|f| vec![f])?;
    let Some(id) = ids.first() else {
        return Err(vec![tool(String::from(
            "RunInstances answered no instance",
        ))]);
    };
    let ran = on_instance(&client, id, migration);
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

/// Waits for instance `id` to run and its automation agent to be online,
/// runs the migration's command there, and reads its answer.
fn on_instance(client: &Client, id: &str, migration: &Migration) -> Result<Versions, Vec<Fault>> {
    let poll = migration.poll;
    let ids = Body::object(vec![("InstanceIds", Body::texts(&[id]))]);
    let state = |api, set: &str, field: &str| -> Result<String, Fault> {
        let response = client.call(api, &ids)?;
        let first = response.get(set).and_then(|set| set.get(0));
        Ok(first
            .and_then(|item| item.get(field))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
    };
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
        let mut reached = false;
        for _ in 0..ROUNDS {
            if state(api, set, field).map_err(|f| vec![f])? == want {
                reached = true;
                break;
            }
            thread::sleep(poll);
        }
        if !reached {
            return Err(vec![rounds(what)]);
        }
    }
    let ran =
        invoke(client, id, migration.command, migrate::TIMEOUT_SECS, poll).map_err(|f| vec![f])?;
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

/// What a command run through the automation agent did: what it printed,
/// how it ended, and its exit code.
pub(crate) struct Ran {
    pub printed: String,
    pub ended: String,
    pub exit: i64,
}

/// Runs `script` as root on instance `id` through its automation agent,
/// stopped after `timeout` seconds, and waits for its end: none when it
/// did not end within the reads hoist makes.
pub(crate) fn invoke(
    client: &Client,
    id: &str,
    script: &str,
    timeout: u64,
    poll: Duration,
) -> Result<Option<Ran>, Fault> {
    let body = Body::object(vec![
        ("Content", Body::Text(STANDARD.encode(script))),
        ("InstanceIds", Body::texts(&[id])),
        ("CommandType", Body::text("SHELL")),
        ("Timeout", Body::Number(timeout)),
        ("Username", Body::text("root")),
        ("WorkingDirectory", Body::text("/root")),
    ]);
    let invoked = client.call(Api::RunCommand, &body)?;
    let invocation = invoked
        .get("InvocationId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let tasks = Body::object(vec![
        (
            "Filters",
            Body::List(vec![Body::object(vec![
                ("Name", Body::text("invocation-id")),
                ("Values", Body::texts(&[&invocation])),
            ])]),
        ),
        ("HideOutput", Body::Flag(false)),
    ]);
    let most = timeout * 1000 / u64::try_from(poll.as_millis()).unwrap_or(1).max(1);
    for _ in 0..(most + ROUNDS as u64) {
        let api = Api::DescribeInvocationTasks;
        let response = client.call(api, &tasks)?;
        let task: Option<Task> = read(
            api,
            response
                .get("InvocationTaskSet")
                .and_then(|set| set.get(0))
                .cloned()
                .unwrap_or(Value::Null),
        )?;
        let Some(task) = task.filter(|task| !RUNNING.contains(&task.task_status.as_str())) else {
            thread::sleep(poll);
            continue;
        };
        let printed = STANDARD
            .decode(task.task_result.output.as_bytes())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        let ended = format!(
            "ended {}, exit {}",
            task.task_status, task.task_result.exit_code
        );
        return Ok(Some(Ran {
            printed,
            ended,
            exit: task.task_result.exit_code,
        }));
    }
    Ok(None)
}

/// The statuses of an invocation's task that are not its end.
const RUNNING: [&str; 4] = ["PENDING", "DELIVERING", "DELIVER_DELAYED", "RUNNING"];

/// An invocation's task, as `DescribeInvocationTasks` answers it.
#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Task {
    task_status: String,
    #[serde(default)]
    task_result: TaskResult,
}

/// What the task printed, in base64, and its exit code.
#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TaskResult {
    #[serde(default)]
    exit_code: i64,
    #[serde(default)]
    output: String,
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
    fn a_describe_s_limit_is_a_string_in_vpc_s_api_and_a_number_elsewhere() {
        let limit = Body::text("100");
        assert_eq!(
            describe(Api::DescribeVpcs, "vpc-name", "shop-intl"),
            Body::filter("vpc-name", "shop-intl", limit)
        );
        assert_eq!(
            describe(
                Api::DescribeAutoScalingGroups,
                "auto-scaling-group-name",
                "shop-intl"
            ),
            Body::filter("auto-scaling-group-name", "shop-intl", Body::Number(100))
        );
    }
}
