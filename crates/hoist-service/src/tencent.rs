//! One region on Tencent Cloud, as `apply`, `one_off` and `rollout` reach
//! it: a signed call and the field read of its answer (`Client`), all the
//! region holds (`see`), and a script run on one of its instances
//! (`invoke`). How a call is signed and sent, what each API answers, and
//! the waits between reads stay in here.

use std::{
    env, thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use hoist_core::{
    Fault, Refusal,
    cloud::{self, Api, Body, Bucket, Seen},
    config::{self, Config, Region},
};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::{curl, tc3};

/// The environment variable that sets how long `apply` waits, in
/// milliseconds, before it reads a region again while a resource is being
/// made.
const POLL: &str = "HOIST_POLL_MS";

/// How long `apply` waits by default, in milliseconds.
const POLL_DEFAULT: u64 = 5000;

/// The most reads of a region one `apply` makes before it gives up.
pub(crate) const ROUNDS: u64 = 120;

/// The cloud's credentials, from the environment.
pub struct Credentials {
    pub secret_id: String,
    pub secret_key: String,
}

/// One region of a service, as a command reaches it: all that a call to its
/// cloud, or a wait for it, needs.
pub(crate) struct Client<'a> {
    pub config: &'a Config,
    pub region: &'a Region,
    pub credentials: &'a Credentials,
    /// How long to wait before reading again what is not there yet.
    pub poll: Duration,
}

impl Client<'_> {
    /// Calls `api` with `body`: its `Response`, or the fault of the cloud's
    /// refusal or of curl's failure.
    pub(crate) fn call(&self, api: Api, body: &Body) -> Result<Value, Fault> {
        let payload = serde_json::to_string(body).map_err(|error| tool(error.to_string()))?;
        let host = cloud::api_host(self.region.cloud, api.service());
        let timestamp = now();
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

    /// Calls `api` with `body` and reads the `field` of its answer; one it
    /// does not answer is null.
    pub(crate) fn field<T: DeserializeOwned>(
        &self,
        api: Api,
        body: &Body,
        field: &str,
    ) -> Result<T, Fault> {
        read(api, &self.call(api, body)?, field)
    }

    /// `field`, a list of `T`: empty when the cloud answers null.
    pub(crate) fn list<T: DeserializeOwned>(
        &self,
        api: Api,
        body: &Body,
        field: &str,
    ) -> Result<Vec<T>, Fault> {
        self.field(api, body, field)
            .map(|list: Option<Vec<T>>| list.unwrap_or_default())
    }

    /// Asks `read` until it answers something, waiting `poll` after each
    /// time it does not: none after `rounds` of them.
    pub(crate) fn until<T>(
        &self,
        rounds: u64,
        read: impl Fn() -> Result<Option<T>, Fault>,
    ) -> Result<Option<T>, Fault> {
        for _ in 0..rounds {
            if let Some(found) = read()? {
                return Ok(Some(found));
            }
            thread::sleep(self.poll);
        }
        Ok(None)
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
        let status = self.cos(bucket, &["--head"], &[], "")?.status;
        match headed(bucket, status)? {
            Some(known) => Ok(known),
            None => tagged(bucket, &self.cos(bucket, &[], &[], "?tagging")?),
        }
    }

    /// Creates the bucket `bucket`, tagged `tag`.
    pub(crate) fn create_bucket(&self, bucket: &str, tag: &str) -> Result<(), Fault> {
        let header = format!(
            "x-cos-tagging: {}={}",
            cloud::TAG_KEY,
            tag.replace('/', "%2F")
        );
        let answered = self.cos(bucket, &["--request", "PUT"], &[&header], "")?;
        made(&self.region.name, &answered)
    }
}

/// The `field` of `response`, `api`'s answer; one it does not answer is
/// null.
fn read<T: DeserializeOwned>(api: Api, response: &Value, field: &str) -> Result<T, Fault> {
    let value = response.get(field).cloned().unwrap_or(Value::Null);
    serde_json::from_value(value).map_err(|error| {
        tool(format!(
            "{} answered what hoist cannot read: {error}",
            api.action()
        ))
    })
}

/// The bucket `bucket` as COS answered `HEAD` of it with `status`: missing
/// (404) or forbidden (403); none when it is there (200), its tags still
/// to read.
fn headed(bucket: &str, status: u16) -> Result<Option<Bucket>, Fault> {
    match status {
        404 => Ok(Some(Bucket::Missing)),
        403 => Ok(Some(Bucket::Forbidden)),
        200 => Ok(None),
        status => Err(tool(format!(
            "HEAD of the bucket {bucket} answered HTTP {status}"
        ))),
    }
}

/// The bucket `bucket`, there, as COS answered `GET ?tagging` of it: a
/// bucket with no tags answers 404.
fn tagged(bucket: &str, tagging: &curl::Answered) -> Result<Bucket, Fault> {
    match tagging.status {
        200 => Ok(Bucket::Found(cloud::bucket_tags(&tagging.body))),
        404 => Ok(Bucket::Found(Vec::new())),
        status => Err(tool(format!(
            "GET ?tagging of the bucket {bucket} answered HTTP {status}"
        ))),
    }
}

/// Whether COS made the bucket of region `region`, as it answered its `PUT`:
/// a refusal says what COS said, or the HTTP status when it said nothing.
fn made(region: &str, put: &curl::Answered) -> Result<(), Fault> {
    if put.status == 200 {
        return Ok(());
    }
    let code = cloud::xml_text(&put.body, "Code").unwrap_or("");
    let message = cloud::xml_text(&put.body, "Message").unwrap_or("");
    let said = format!("HTTP {}", put.status);
    Err(cloud::refused(
        region,
        "PutBucket",
        code,
        if message.is_empty() { &said } else { message },
    ))
}

/// The seconds since the Unix epoch.
pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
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

/// Reads what the cloud holds of the client's region.
pub(crate) fn see(client: &Client) -> Result<Seen, Fault> {
    let region = client.region;
    let service = &client.config.service;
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
        let rules: Option<cloud::Rules> = client.field(api, &body, "SecurityGroupPolicySet")?;
        seen.rules = rules.unwrap_or_default();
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
    seen.app_id = client.field(Api::GetUserAppId, &Body::object(Vec::new()), "AppId")?;
    let bucket = cloud::bucket_name(&region.bucket.name, seen.app_id);
    seen.bucket = client.bucket(&bucket)?;
    Ok(seen)
}

/// How long a command waits between reads while something is being made.
pub fn poll() -> Duration {
    let millis = env::var(POLL)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(POLL_DEFAULT);
    Duration::from_millis(millis)
}

/// The credentials, or the fault naming what is missing.
pub fn credentials() -> Result<Credentials, Fault> {
    let set = |name| env::var(name).ok().filter(|value| !value.is_empty());
    match (set(cloud::SECRET_ID), set(cloud::SECRET_KEY)) {
        (Some(secret_id), Some(secret_key)) => Ok(Credentials {
            secret_id,
            secret_key,
        }),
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
) -> Result<Option<Ran>, Fault> {
    let body = Body::object(vec![
        ("Content", Body::Text(STANDARD.encode(script))),
        ("InstanceIds", Body::texts(&[id])),
        ("CommandType", Body::text("SHELL")),
        ("Timeout", Body::Number(timeout)),
        ("Username", Body::text("root")),
        ("WorkingDirectory", Body::text("/root")),
    ]);
    let invocation: String = client.field(Api::RunCommand, &body, "InvocationId")?;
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
    let most = timeout * 1000 / u64::try_from(client.poll.as_millis()).unwrap_or(1).max(1);
    let task = client.until(most + ROUNDS, || {
        let api = Api::DescribeInvocationTasks;
        let tasks: Vec<Task> = client.list(api, &tasks, "InvocationTaskSet")?;
        let ended = |task: &Task| !RUNNING.contains(&task.task_status.as_str());
        Ok(tasks.into_iter().next().filter(ended))
    })?;
    Ok(task.map(|task| {
        let TaskResult { exit_code, output } = task.task_result;
        Ran {
            printed: STANDARD
                .decode(output.as_bytes())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default(),
            ended: format!("ended {}, exit {exit_code}", task.task_status),
            exit: exit_code,
        }
    }))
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

    #[test]
    fn a_field_answered_as_another_type_is_a_tool_fault_naming_the_action() {
        let response = serde_json::json!({"AppId": "not a number"});
        let fault = read::<u64>(Api::GetUserAppId, &response, "AppId").unwrap_err();
        assert_eq!(fault.code, Refusal::Tool);
        assert!(
            fault
                .message
                .starts_with("GetUserAppId answered what hoist cannot read: "),
            "{}",
            fault.message
        );
        let read: Option<u64> = read(Api::GetUserAppId, &response, "Missing").unwrap();
        assert_eq!(read, None, "a field not answered is null");
    }

    #[test]
    fn a_bucket_head_reads_missing_forbidden_or_there_and_another_status_is_a_tool_fault() {
        let bucket = "shop-1250000000";
        assert_eq!(headed(bucket, 404), Ok(Some(Bucket::Missing)));
        assert_eq!(headed(bucket, 403), Ok(Some(Bucket::Forbidden)));
        assert_eq!(headed(bucket, 200), Ok(None));
        let fault = headed(bucket, 500).unwrap_err();
        assert_eq!(fault.code, Refusal::Tool);
        assert_eq!(
            fault.message,
            "HEAD of the bucket shop-1250000000 answered HTTP 500"
        );
    }

    #[test]
    fn a_bucket_without_tags_is_found_and_another_status_is_a_tool_fault() {
        let answered = |status| curl::Answered {
            body: String::from("<Error><Code>NoSuchTagSet</Code></Error>"),
            status,
        };
        assert_eq!(
            tagged("shop-1250000000", &answered(404)),
            Ok(Bucket::Found(Vec::new()))
        );
        let fault = tagged("shop-1250000000", &answered(500)).unwrap_err();
        assert_eq!(fault.code, Refusal::Tool);
        assert_eq!(
            fault.message,
            "GET ?tagging of the bucket shop-1250000000 answered HTTP 500"
        );
    }

    #[test]
    fn a_bucket_the_cloud_refuses_is_named_with_what_cos_said() {
        let refused = |body| {
            let body = String::from(body);
            made("intl", &curl::Answered { body, status: 400 }).unwrap_err()
        };
        let fault = refused(
            "<Error><Code>InvalidBucketName</Code>\
             <Message>The bucket name is not valid.</Message></Error>",
        );
        assert_eq!(fault.code, Refusal::Cloud);
        assert_eq!(
            fault.message,
            "region intl: PutBucket: InvalidBucketName: The bucket name is not valid."
        );
        let fault = refused("");
        assert!(fault.message.ends_with("HTTP 400"), "{}", fault.message);
    }
}
