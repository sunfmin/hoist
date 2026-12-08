//! One region in Tencent Cloud: what hoist read of it (`Seen`), what the
//! file wants of it, and the plan between them: each resource's `Step`, and
//! the `Call` that takes it. Pure: the effect crate makes every call, and
//! asks `plan` again after each write, so what it does next is always
//! decided from what the cloud holds now.
//!
//! hoist changes only what carries its tag, `hoist` = `<service>/<region>`;
//! a resource of its name without the tag is `foreign` and never written.
//! It deletes nothing: a resource of its own the file no longer wants is a
//! `delete` step, reported and never taken.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{self, Binary, Cloud, Region};
use crate::{Fault, Refusal, secrets};

/// The key of the tag hoist puts on every resource it makes.
pub const TAG_KEY: &str = "hoist";

/// The address space of a VPC hoist makes; each subnet is a /24 in it.
pub const VPC_CIDR: &str = "10.0.0.0/16";

/// The Postgres administrator hoist creates.
pub const ADMIN: &str = "hoist";

/// The environment variables hoist reads the cloud's credentials from.
pub const SECRET_ID: &str = "TENCENTCLOUD_SECRET_ID";
pub const SECRET_KEY: &str = "TENCENTCLOUD_SECRET_KEY";

/// Where an instance reads its own user data, the startup script, from the
/// cloud's metadata: the same on both sites.
pub const USER_DATA_URL: &str = "http://metadata.tencentyun.com/latest/user-data";

/// The value of the hoist tag on every resource of `region` of `service`.
pub fn tag_value(service: &str, region: &str) -> String {
    format!("{service}/{region}")
}

/// The host that answers `service`'s API on `cloud`.
pub fn api_host(cloud: Cloud, service: &str) -> String {
    match cloud {
        Cloud::TencentcloudIntl => format!("{service}.intl.tencentcloudapi.com"),
        Cloud::TencentcloudCn => format!("{service}.tencentcloudapi.com"),
    }
}

/// The host of the COS bucket `bucket` (its full name) in `location`.
pub fn bucket_host(bucket: &str, location: &str) -> String {
    format!("{bucket}.cos.{location}.myqcloud.com")
}

/// A bucket's full name: its name in the file, then the account's AppId.
pub fn bucket_name(name: &str, app_id: u64) -> String {
    format!("{name}-{app_id}")
}

/// The optokens Field the Postgres administrator's password of `region` is
/// kept in, in the service's Profile.
pub fn password_field(region: &str) -> String {
    let mut field = String::from("POSTGRES_PASSWORD_");
    for c in region.chars() {
        field.push(if c == '-' {
            '_'
        } else {
            c.to_ascii_uppercase()
        });
    }
    field
}

/// A password the cloud takes for a Postgres administrator, made from
/// `random` (at least 20 bytes): a lowercase letter, an uppercase letter, a
/// digit and a sign first, then letters and digits.
pub fn password(random: &[u8]) -> String {
    const LOWER: &[u8] = b"abcdefghijkmnopqrstuvwxyz";
    const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
    const DIGIT: &[u8] = b"23456789";
    const SIGN: &[u8] = b"-_!@#";
    const ANY: &[u8] = b"abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut password = String::new();
    for byte in random {
        if password.len() >= 20 {
            break;
        }
        let alphabet = match password.len() {
            0 => LOWER,
            1 => UPPER,
            2 => DIGIT,
            3 => SIGN,
            _ => ANY,
        };
        let index = usize::from(*byte) % alphabet.len().max(1);
        if let Some(c) = alphabet.get(index) {
            password.push(char::from(*c));
        }
    }
    password
}

/// A tag as the cloud answers it: `Key` and `Value`, or `TagKey` and
/// `TagValue` (CLB, Postgres).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Tag {
    #[serde(rename = "Key", alias = "TagKey")]
    pub key: String,
    #[serde(rename = "Value", alias = "TagValue")]
    pub value: String,
}

/// A list the cloud may answer as `null`.
fn list<T>(items: &Option<Vec<T>>) -> &[T] {
    match items {
        Some(items) => items,
        None => &[],
    }
}

/// A VPC, as `DescribeVpcs` answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Vpc {
    pub vpc_id: String,
    pub vpc_name: String,
    #[serde(default)]
    pub cidr_block: String,
    #[serde(default)]
    pub tag_set: Option<Vec<Tag>>,
}

/// A subnet, as `DescribeSubnets` answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Subnet {
    pub subnet_id: String,
    pub vpc_id: String,
    pub zone: String,
    #[serde(default)]
    pub cidr_block: String,
    #[serde(default)]
    pub tag_set: Option<Vec<Tag>>,
}

/// A security group, as `DescribeSecurityGroups` answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SecurityGroup {
    pub security_group_id: String,
    pub security_group_name: String,
    #[serde(default)]
    pub tag_set: Option<Vec<Tag>>,
}

/// A security group's rules, as `DescribeSecurityGroupPolicies` answers
/// its `SecurityGroupPolicySet`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Rules {
    #[serde(default)]
    pub ingress: Option<Vec<Rule>>,
    #[serde(default)]
    pub egress: Option<Vec<Rule>>,
}

/// One rule of a security group.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Rule {
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub port: Option<String>,
    #[serde(default)]
    pub cidr_block: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
}

/// A launch configuration, as `DescribeLaunchConfigurations` answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LaunchConfiguration {
    pub launch_configuration_id: String,
    pub launch_configuration_name: String,
    #[serde(default)]
    pub image_id: String,
    #[serde(default)]
    pub instance_type: String,
    #[serde(default)]
    pub instance_types: Option<Vec<String>>,
    #[serde(default)]
    pub security_group_ids: Option<Vec<String>>,
    /// The startup script, in base64.
    #[serde(default)]
    pub user_data: Option<String>,
    #[serde(default)]
    pub tags: Option<Vec<Tag>>,
    /// The tags it puts on each instance it starts: the release's among
    /// them (`crate::release`).
    #[serde(default)]
    pub instance_tags: Option<Vec<Tag>>,
}

impl LaunchConfiguration {
    /// The tags it puts on each instance it starts.
    pub fn instance_tags(&self) -> &[Tag] {
        list(&self.instance_tags)
    }
}

/// A CLB instance, as `DescribeLoadBalancers` answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LoadBalancer {
    pub load_balancer_id: String,
    pub load_balancer_name: String,
    /// 0 while it is being made, 1 once it runs.
    #[serde(default)]
    pub status: u64,
    #[serde(default)]
    pub vpc_id: String,
    #[serde(default)]
    pub tags: Option<Vec<Tag>>,
}

/// A CLB listener, as `DescribeListeners` answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Listener {
    pub listener_id: String,
    pub port: u64,
    pub protocol: String,
    #[serde(default)]
    pub health_check: Option<HealthCheck>,
}

/// What a listener asks of each instance.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct HealthCheck {
    #[serde(default)]
    pub check_type: Option<String>,
    #[serde(default)]
    pub http_check_path: Option<String>,
}

/// A scaling group, as `DescribeAutoScalingGroups` answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct AutoScalingGroup {
    pub auto_scaling_group_id: String,
    pub auto_scaling_group_name: String,
    #[serde(default)]
    pub launch_configuration_id: String,
    pub min_size: u64,
    pub max_size: u64,
    pub desired_capacity: u64,
    #[serde(default)]
    pub vpc_id: String,
    #[serde(default)]
    pub subnet_id_set: Option<Vec<String>>,
    #[serde(default)]
    pub forward_load_balancer_set: Option<Vec<Forward>>,
    #[serde(default)]
    pub tags: Option<Vec<Tag>>,
}

/// A listener a scaling group puts its instances behind.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Forward {
    pub load_balancer_id: String,
    pub listener_id: String,
    #[serde(default)]
    pub target_attributes: Option<Vec<Target>>,
}

/// The port of an instance a listener sends to.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Target {
    pub port: u64,
}

/// A TencentDB for PostgreSQL instance, as `DescribeDBInstances` answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Database {
    #[serde(rename = "DBInstanceId")]
    pub id: String,
    #[serde(rename = "DBInstanceName")]
    pub name: String,
    #[serde(rename = "DBInstanceStatus", default)]
    pub status: String,
    #[serde(rename = "DBMajorVersion", default)]
    pub version: String,
    #[serde(rename = "DBInstanceCpu", default)]
    pub cores: u64,
    /// In GB.
    #[serde(rename = "DBInstanceMemory", default)]
    pub memory: u64,
    /// In GB.
    #[serde(rename = "DBInstanceStorage", default)]
    pub storage: u64,
    #[serde(rename = "TagList", default)]
    pub tags: Option<Vec<Tag>>,
}

/// A size of Postgres the cloud sells in a zone, as `DescribeClasses`
/// answers it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Class {
    #[serde(rename = "SpecCode")]
    pub code: String,
    #[serde(rename = "CPU")]
    pub cores: u64,
    /// In MB.
    #[serde(rename = "Memory")]
    pub memory: u64,
}

/// What COS answered of the bucket.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Bucket {
    /// There is no bucket of its name (404).
    #[default]
    Missing,
    /// It is there and these credentials may not read it (403): another
    /// account's, or a policy that shuts them out.
    Forbidden,
    /// It is there, with these tags.
    Found(Vec<Tag>),
}

/// The tags of a COS `GET ?tagging` answer, an XML `Tagging`.
pub fn bucket_tags(xml: &str) -> Vec<Tag> {
    let mut tags = Vec::new();
    for part in xml.split("<Tag>").skip(1) {
        if let (Some(key), Some(value)) = (xml_text(part, "Key"), xml_text(part, "Value")) {
            tags.push(Tag {
                key: String::from(key),
                value: String::from(value),
            });
        }
    }
    tags
}

/// The text of the first `<element>…</element>` in `xml`.
pub fn xml_text<'a>(xml: &'a str, element: &str) -> Option<&'a str> {
    let (_, rest) = xml.split_once(&format!("<{element}>"))?;
    let (text, _) = rest.split_once(&format!("</{element}>"))?;
    Some(text)
}

/// Everything hoist read of one region. The effect crate reads it in the
/// order `find` needs: a child (a subnet, a listener, a rule) only of the
/// parent `find` calls hoist's.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    pub vpcs: Vec<Vpc>,
    pub subnets: Vec<Subnet>,
    pub groups: Vec<SecurityGroup>,
    pub rules: Rules,
    pub configurations: Vec<LaunchConfiguration>,
    pub balancers: Vec<LoadBalancer>,
    pub listeners: Vec<Listener>,
    pub scaling_groups: Vec<AutoScalingGroup>,
    pub databases: Vec<Database>,
    pub classes: Vec<Class>,
    pub app_id: u64,
    pub bucket: Bucket,
}

/// A resource hoist finds by its name and tells its own by its tag.
pub trait Named {
    fn name(&self) -> &str;
    fn id(&self) -> &str;
    fn tags(&self) -> &[Tag];
}

macro_rules! named {
    ($type:ty, $name:ident, $id:ident, $tags:ident) => {
        impl Named for $type {
            fn name(&self) -> &str {
                &self.$name
            }
            fn id(&self) -> &str {
                &self.$id
            }
            fn tags(&self) -> &[Tag] {
                list(&self.$tags)
            }
        }
    };
}

named!(Vpc, vpc_name, vpc_id, tag_set);
named!(
    SecurityGroup,
    security_group_name,
    security_group_id,
    tag_set
);
named!(
    LaunchConfiguration,
    launch_configuration_name,
    launch_configuration_id,
    tags
);
named!(LoadBalancer, load_balancer_name, load_balancer_id, tags);
named!(
    AutoScalingGroup,
    auto_scaling_group_name,
    auto_scaling_group_id,
    tags
);
named!(Database, name, id, tags);

/// What `find` found of a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found<'a, T> {
    /// One of that name, with hoist's tag for the region.
    Ours(&'a T),
    /// One of that name, none with the tag: never changed.
    Foreign(&'a T),
    /// None of that name.
    None,
}

impl<'a, T> Found<'a, T> {
    /// The one found, hoist's or not.
    pub fn any(self) -> Option<&'a T> {
        match self {
            Found::Ours(item) | Found::Foreign(item) => Some(item),
            Found::None => None,
        }
    }

    /// The one found, only when it is hoist's.
    pub fn ours(self) -> Option<&'a T> {
        match self {
            Found::Ours(item) => Some(item),
            _ => None,
        }
    }
}

/// Whether `tags` hold hoist's tag `tag`.
fn tagged(tags: &[Tag], tag: &str) -> bool {
    for t in tags {
        if t.key == TAG_KEY && t.value == tag {
            return true;
        }
    }
    false
}

/// The resource of `items` named exactly `name` (the cloud's name filters
/// match parts of names too): hoist's when it carries `tag`.
pub fn find<'a, T: Named>(items: &'a [T], name: &str, tag: &str) -> Found<'a, T> {
    let mut foreign = None;
    for item in items {
        if item.name() == name {
            if tagged(item.tags(), tag) {
                return Found::Ours(item);
            }
            if foreign.is_none() {
                foreign = Some(item);
            }
        }
    }
    match foreign {
        Some(item) => Found::Foreign(item),
        None => Found::None,
    }
}

/// A body of a call to the cloud's API: JSON, built here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Body {
    Text(String),
    Number(u64),
    Flag(bool),
    List(Vec<Body>),
    Object(BTreeMap<String, Body>),
}

impl Body {
    /// An object of `fields`.
    pub fn object(fields: Vec<(&str, Body)>) -> Body {
        let mut map = BTreeMap::new();
        for (key, value) in fields {
            map.insert(String::from(key), value);
        }
        Body::Object(map)
    }

    pub fn text(text: &str) -> Body {
        Body::Text(String::from(text))
    }

    /// A list of `texts`.
    pub fn texts(texts: &[&str]) -> Body {
        let mut list = Vec::new();
        for text in texts {
            list.push(Body::text(text));
        }
        Body::List(list)
    }

    /// A Describe call's body: one filter, `name` is `value`, and at most
    /// `limit` answered (a string in VPC's API, a number elsewhere).
    pub fn filter(name: &str, value: &str, limit: Body) -> Body {
        let filter = Body::object(vec![
            ("Name", Body::text(name)),
            ("Values", Body::texts(&[value])),
        ]);
        Body::object(vec![
            ("Filters", Body::List(vec![filter])),
            ("Limit", limit),
        ])
    }
}

/// Declares `Api`, each variant's action its own name.
macro_rules! apis {
    ($($api:ident),* $(,)?) => {
        /// A call of the cloud's API hoist makes: each names its service,
        /// the API's version and its action.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Api {
            $($api),*
        }

        impl Api {
            /// Its action, as `X-TC-Action` names it.
            pub fn action(self) -> &'static str {
                match self {
                    $(Api::$api => stringify!($api)),*
                }
            }
        }
    };
}

apis!(
    DescribeVpcs,
    DescribeSubnets,
    DescribeSecurityGroups,
    DescribeSecurityGroupPolicies,
    DescribeLaunchConfigurations,
    DescribeLoadBalancers,
    DescribeListeners,
    DescribeAutoScalingGroups,
    DescribeDBInstances,
    DescribeClasses,
    GetUserAppId,
    CreateVpc,
    CreateSubnet,
    CreateSecurityGroup,
    CreateSecurityGroupPolicies,
    CreateLaunchConfiguration,
    ModifyLaunchConfigurationAttributes,
    CreateLoadBalancer,
    CreateListener,
    ModifyListener,
    CreateAutoScalingGroup,
    ModifyAutoScalingGroup,
    CreateInstances,
    RunInstances,
    DescribeInstances,
    TerminateInstances,
    DescribeAutomationAgentStatus,
    RunCommand,
    DescribeInvocationTasks,
    DescribeAutoScalingInstances,
    ScaleOutInstances,
    RemoveInstances,
    DescribeTargetHealth,
    DeregisterTargets,
    GetMonitorData,
);

impl Api {
    /// The service that answers it: its host's first label, and the
    /// service its signature names.
    pub fn service(self) -> &'static str {
        match self {
            Api::DescribeVpcs
            | Api::DescribeSubnets
            | Api::DescribeSecurityGroups
            | Api::DescribeSecurityGroupPolicies
            | Api::CreateVpc
            | Api::CreateSubnet
            | Api::CreateSecurityGroup
            | Api::CreateSecurityGroupPolicies => "vpc",
            Api::DescribeLaunchConfigurations
            | Api::DescribeAutoScalingGroups
            | Api::CreateLaunchConfiguration
            | Api::ModifyLaunchConfigurationAttributes
            | Api::CreateAutoScalingGroup
            | Api::ModifyAutoScalingGroup
            | Api::DescribeAutoScalingInstances
            | Api::ScaleOutInstances
            | Api::RemoveInstances => "as",
            Api::DescribeLoadBalancers
            | Api::DescribeListeners
            | Api::CreateLoadBalancer
            | Api::CreateListener
            | Api::ModifyListener
            | Api::DescribeTargetHealth
            | Api::DeregisterTargets => "clb",
            Api::DescribeDBInstances | Api::DescribeClasses | Api::CreateInstances => "postgres",
            Api::GetUserAppId => "cam",
            Api::RunInstances | Api::DescribeInstances | Api::TerminateInstances => "cvm",
            Api::DescribeAutomationAgentStatus | Api::RunCommand | Api::DescribeInvocationTasks => {
                "tat"
            }
            Api::GetMonitorData => "monitor",
        }
    }

    /// The version of its service's API.
    pub fn version(self) -> &'static str {
        match self.service() {
            "as" => "2018-04-19",
            "clb" => "2018-03-17",
            "cam" => "2019-01-16",
            "tat" => "2020-10-28",
            "monitor" => "2018-07-24",
            _ => "2017-03-12",
        }
    }

    /// Whether it is answered per region: all but CAM's.
    pub fn regional(self) -> bool {
        self.service() != "cam"
    }
}

/// A write hoist makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// A call of the cloud's API. `Api::CreateInstances` lacks its
    /// `AdminPassword`: the effect crate makes one with `password`, keeps it
    /// in the service's optokens Profile, then adds it.
    Api { api: Api, body: Body },
    /// Creates the COS bucket `bucket` (its full name), tagged `tag`.
    CreateBucket { bucket: String, tag: String },
}

impl Call {
    /// Its name, as `apply` answers it.
    pub fn name(&self) -> &'static str {
        match self {
            Call::Api { api, .. } => api.action(),
            Call::CreateBucket { .. } => "PutBucket",
        }
    }
}

/// The kinds of resource hoist makes in a region.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Vpc,
    Subnet,
    SecurityGroup,
    Rule,
    LaunchConfiguration,
    LoadBalancer,
    Listener,
    ScalingGroup,
    Postgres,
    Bucket,
}

/// What a step does to its resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// It is not there: `apply` makes it.
    Create,
    /// It is hoist's and differs: `apply` changes what `changes` lists.
    Update,
    /// It is as the file says.
    Ok,
    /// It is being made: `apply` waits for what needs it.
    Pending,
    /// It is hoist's and the file no longer wants it: never deleted, only
    /// reported.
    Delete,
    /// Its name is taken by one without hoist's tag: never changed.
    Foreign,
    /// It differs in a way `apply` does not change, or was made more than
    /// once: `why` says what to do.
    Manual,
}

/// One field of a resource that differs from the file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub field: String,
    pub now: String,
    pub want: String,
}

/// One resource's step in a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub resource: Kind,
    pub name: String,
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// A step, and the call that takes it: none when it needs no call, or
/// needs one whose ids are not there yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub step: Step,
    pub call: Option<Call>,
}

/// What `apply` does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// Makes this step's call, then reads the region again.
    Take(Planned),
    /// Reads the region again after a while: something is being made that
    /// a step waits for.
    Wait,
    /// Nothing more it can do: every step left is `ok`, `delete`,
    /// `foreign`, `manual`, or waits on one of them.
    Done,
}

/// What `apply` does next, given the plan and the steps it took a call for
/// already in this run (kind and name): a step taken that the cloud does
/// not show done yet is waited for, never taken twice.
pub fn next(planned: &[Planned], taken: &[(Kind, String)]) -> Next {
    let mut waiting = false;
    let mut blocked = false;
    for item in planned {
        let step = &item.step;
        let changing = matches!(step.action, Action::Create | Action::Update);
        let done = taken
            .iter()
            .any(|(kind, name)| *kind == step.resource && *name == step.name);
        if changing && done {
            waiting = true;
            blocked = true;
            continue;
        }
        if item.call.is_some() {
            return Next::Take(item.clone());
        }
        if step.action == Action::Pending {
            waiting = true;
        }
        if changing {
            blocked = true;
        }
    }
    if waiting && blocked {
        Next::Wait
    } else {
        Next::Done
    }
}

/// What the file wants of one region, with the names and tag derived from it.
struct Want<'a> {
    service: &'a str,
    /// The launch configuration's user data, the startup script in base64.
    user_data: &'a str,
    port: u16,
    region: &'a Region,
    name: String,
    tag: String,
}

/// The steps of `region` of `service`, given what the cloud holds of it,
/// in the order `apply` takes them: each needs only those before it.
/// `user_data` is the startup script (`secrets::script`) in base64, which
/// `plan` shows only as a fingerprint, since it holds the token.
pub fn plan(
    service: &str,
    binary: &Binary,
    region: &Region,
    seen: &Seen,
    user_data: &str,
) -> Vec<Planned> {
    let Binary::GithubRelease { port, .. } = binary;
    let want = Want {
        service,
        user_data,
        port: *port,
        region,
        name: config::resource_name(service, &region.name),
        tag: tag_value(service, &region.name),
    };
    let mut steps = Vec::new();
    let vpc = plan_vpc(&want, seen, &mut steps);
    let subnets = plan_subnets(&want, seen, vpc, &mut steps);
    let group = plan_group(&want, seen, &mut steps);
    let configuration = plan_configuration(&want, seen, group, &mut steps);
    let balancer = plan_balancer(&want, seen, vpc.map(|v| v.id), &mut steps);
    let listener = plan_listener(&want, seen, balancer, &mut steps);
    let parts = Parts {
        vpc: vpc.map(|v| v.id),
        subnets: &subnets,
        configuration,
        balancer: balancer.map(|b| b.id),
        listener,
    };
    plan_scaling(&want, seen, &parts, &mut steps);
    plan_postgres(&want, seen, &parts, &mut steps);
    plan_bucket(&want, seen, &mut steps);
    let stuck = steps
        .iter()
        .any(|item| matches!(item.step.action, Action::Foreign | Action::Manual));
    for item in &mut steps {
        let waits = item.step.action == Action::Create && item.call.is_none();
        if stuck && waits && item.step.why.is_none() {
            let why = "may wait for a step `apply` does not take (foreign or manual): see the steps before it";
            item.step.why = Some(String::from(why));
        }
    }
    steps
}

/// A step with no call, changes or why.
fn step(resource: Kind, name: &str, action: Action, id: Option<&str>) -> Step {
    Step {
        resource,
        name: String::from(name),
        action,
        id: id.map(String::from),
        changes: Vec::new(),
        why: None,
    }
}

/// `step` with `why`.
fn said(mut step: Step, why: String) -> Step {
    step.why = Some(why);
    step
}

fn push(steps: &mut Vec<Planned>, step: Step, call: Option<Call>) {
    steps.push(Planned { step, call });
}

/// A call of `api` with `body`.
fn api(api: Api, body: Body) -> Option<Call> {
    Some(Call::Api { api, body })
}

/// The tag, as VPC and AS calls take it (`Key`, `Value`), with the
/// resource type AS needs.
fn tags(tag: &str, resource_type: Option<&str>) -> Body {
    let mut fields = vec![("Key", Body::text(TAG_KEY)), ("Value", Body::text(tag))];
    if let Some(resource_type) = resource_type {
        fields.push(("ResourceType", Body::text(resource_type)));
    }
    Body::List(vec![Body::object(fields)])
}

/// The tag, as CLB and Postgres calls take it (`TagKey`, `TagValue`).
fn tag_info(tag: &str) -> Body {
    Body::List(vec![Body::object(vec![
        ("TagKey", Body::text(TAG_KEY)),
        ("TagValue", Body::text(tag)),
    ])])
}

/// The `foreign` step of `item`, a `kind` (`label` in words) of hoist's name.
fn foreign<T: Named>(want: &Want, kind: Kind, label: &str, item: &T, steps: &mut Vec<Planned>) {
    let why = foreign_why(label, &want.name, &want.tag);
    let foreign = step(kind, &want.name, Action::Foreign, Some(item.id()));
    push(steps, said(foreign, why), None);
}

/// Why a resource of hoist's name is left alone.
fn foreign_why(kind: &str, name: &str, tag: &str) -> String {
    format!(
        "a {kind} named {name} is there without the tag {TAG_KEY}={tag}: hoist never changes it; rename it, or tag it if it is this region's"
    )
}

/// Whether more than one of `items` is hoist's, by name and tag (ADR 0007):
/// each is then a `manual` step, and the caller uses none of them, since
/// which one is in use is a person's to say.
fn made_twice<T: Named>(want: &Want, kind: Kind, items: &[T], steps: &mut Vec<Planned>) -> bool {
    let mut ids = Vec::new();
    for item in items {
        if item.name() == want.name && tagged(item.tags(), &want.tag) {
            ids.push(item.id());
        }
    }
    if ids.len() < 2 {
        return false;
    }
    let why = format!(
        "made more than once: {} are each named {} with the tag {TAG_KEY}={}; hoist changes none of them: find the one in use, and delete the others by hand or take the tag off them",
        ids.join(", "),
        want.name,
        want.tag
    );
    for id in ids {
        let manual = step(kind, &want.name, Action::Manual, Some(id));
        push(steps, said(manual, why.clone()), None);
    }
    true
}

/// The VPC the region uses: its id, and whether hoist may add to it.
#[derive(Clone, Copy)]
struct VpcUse<'a> {
    id: &'a str,
    ours: bool,
}

fn plan_vpc<'a>(want: &Want, seen: &'a Seen, steps: &mut Vec<Planned>) -> Option<VpcUse<'a>> {
    if made_twice(want, Kind::Vpc, &seen.vpcs, steps) {
        return None;
    }
    match find(&seen.vpcs, &want.name, &want.tag) {
        Found::Ours(vpc) => {
            push(
                steps,
                step(Kind::Vpc, &want.name, Action::Ok, Some(&vpc.vpc_id)),
                None,
            );
            Some(VpcUse {
                id: &vpc.vpc_id,
                ours: true,
            })
        }
        Found::Foreign(vpc) => {
            let why = format!(
                "used as it is: a VPC of this name without the tag {TAG_KEY}={}; hoist adds nothing to it",
                want.tag
            );
            let used = step(Kind::Vpc, &want.name, Action::Ok, Some(&vpc.vpc_id));
            push(steps, said(used, why), None);
            Some(VpcUse {
                id: &vpc.vpc_id,
                ours: false,
            })
        }
        Found::None => {
            let body = Body::object(vec![
                ("VpcName", Body::text(&want.name)),
                ("CidrBlock", Body::text(VPC_CIDR)),
                ("Tags", tags(&want.tag, None)),
            ]);
            let created = step(Kind::Vpc, &want.name, Action::Create, None);
            push(steps, created, api(Api::CreateVpc, body));
            None
        }
    }
}

/// The first /24 of `VPC_CIDR` no subnet of `used` holds.
fn free_cidr(used: &[String]) -> Option<String> {
    for third in 0..=255u8 {
        let cidr = format!("10.0.{third}.0/24");
        if !used.contains(&cidr) {
            return Some(cidr);
        }
    }
    None
}

/// One subnet per zone, in the zones' order: the id of each there is.
fn plan_subnets(
    want: &Want,
    seen: &Seen,
    vpc: Option<VpcUse>,
    steps: &mut Vec<Planned>,
) -> Vec<Option<String>> {
    let mut used = Vec::new();
    for subnet in &seen.subnets {
        used.push(subnet.cidr_block.clone());
    }
    let mut ids = Vec::new();
    for zone in &want.region.zones {
        let mut found: Option<&Subnet> = None;
        for subnet in &seen.subnets {
            let here = Some(subnet.vpc_id.as_str()) == vpc.map(|v| v.id) && subnet.zone == *zone;
            if here && (found.is_none() || tagged(list(&subnet.tag_set), &want.tag)) {
                found = Some(subnet);
            }
        }
        if let Some(subnet) = found {
            let ok = step(Kind::Subnet, zone, Action::Ok, Some(&subnet.subnet_id));
            push(steps, ok, None);
            ids.push(Some(subnet.subnet_id.clone()));
            continue;
        }
        ids.push(None);
        let created = step(Kind::Subnet, zone, Action::Create, None);
        match vpc {
            None => push(steps, created, None),
            Some(VpcUse { ours: false, .. }) => {
                let why = format!(
                    "the VPC {} is not hoist's and has no subnet in {zone}: add one to it by hand",
                    want.name
                );
                push(
                    steps,
                    said(step(Kind::Subnet, zone, Action::Manual, None), why),
                    None,
                );
            }
            Some(VpcUse { id, ours: true }) => match free_cidr(&used) {
                Some(cidr) => {
                    let body = Body::object(vec![
                        ("VpcId", Body::text(id)),
                        ("SubnetName", Body::text(&want.name)),
                        ("Zone", Body::text(zone)),
                        ("CidrBlock", Body::text(&cidr)),
                        ("Tags", tags(&want.tag, None)),
                    ]);
                    used.push(cidr);
                    push(steps, created, api(Api::CreateSubnet, body));
                }
                None => {
                    let why = format!("every /24 of {VPC_CIDR} is taken: free one in the VPC");
                    push(steps, said(created, why), None);
                }
            },
        }
    }
    for subnet in &seen.subnets {
        let unwanted = !want.region.zones.contains(&subnet.zone);
        if unwanted && tagged(list(&subnet.tag_set), &want.tag) {
            let why = format!("its zone {} is not in the file's zones", subnet.zone);
            let delete = step(
                Kind::Subnet,
                &subnet.zone,
                Action::Delete,
                Some(&subnet.subnet_id),
            );
            push(steps, said(delete, why), None);
        }
    }
    ids
}

/// One rule the security group is to hold.
struct WantRule {
    direction: &'static str,
    protocol: &'static str,
    port: String,
    cidr: String,
}

impl WantRule {
    /// Its name in a plan: `ingress tcp 22 from 10.0.0.0/8`.
    fn name(&self) -> String {
        let way = if self.direction == "Ingress" {
            "from"
        } else {
            "to"
        };
        let direction = self.direction.to_ascii_lowercase();
        let protocol = self.protocol.to_ascii_lowercase();
        format!("{direction} {protocol} {} {way} {}", self.port, self.cidr)
    }

    /// Whether `rule` is this one.
    fn is(&self, rule: &Rule) -> bool {
        let same = |seen: &Option<String>, want: &str| match seen {
            Some(seen) => seen.eq_ignore_ascii_case(want),
            None => false,
        };
        same(&rule.protocol, self.protocol)
            && same(&rule.port, &self.port)
            && same(&rule.cidr_block, &self.cidr)
            && same(&rule.action, "ACCEPT")
    }
}

/// The security group: its id when it is hoist's. Then its rules: the
/// file's ingress, and all egress.
fn plan_group<'a>(want: &Want, seen: &'a Seen, steps: &mut Vec<Planned>) -> Option<&'a str> {
    if made_twice(want, Kind::SecurityGroup, &seen.groups, steps) {
        return None;
    }
    let found = find(&seen.groups, &want.name, &want.tag);
    let id = match found {
        Found::Ours(group) => {
            let id = group.security_group_id.as_str();
            push(
                steps,
                step(Kind::SecurityGroup, &want.name, Action::Ok, Some(id)),
                None,
            );
            Some(id)
        }
        Found::Foreign(group) => {
            foreign(want, Kind::SecurityGroup, "security group", group, steps);
            return None;
        }
        Found::None => {
            let body = Body::object(vec![
                ("GroupName", Body::text(&want.name)),
                (
                    "GroupDescription",
                    Body::text(&format!("hoist: {}", want.tag)),
                ),
                ("Tags", tags(&want.tag, None)),
            ]);
            let created = step(Kind::SecurityGroup, &want.name, Action::Create, None);
            push(steps, created, api(Api::CreateSecurityGroup, body));
            None
        }
    };
    let mut rules = Vec::new();
    for ingress in &want.region.ingress {
        rules.push(WantRule {
            direction: "Ingress",
            protocol: "TCP",
            port: ingress.port.to_string(),
            cidr: ingress.from.clone(),
        });
    }
    rules.push(WantRule {
        direction: "Egress",
        protocol: "ALL",
        port: String::from("ALL"),
        cidr: String::from("0.0.0.0/0"),
    });
    for rule in &rules {
        let seen_rules = match rule.direction {
            "Ingress" => list(&seen.rules.ingress),
            _ => list(&seen.rules.egress),
        };
        let there = seen_rules.iter().any(|r| rule.is(r));
        if there {
            push(
                steps,
                step(Kind::Rule, &rule.name(), Action::Ok, None),
                None,
            );
            continue;
        }
        let call = id.and_then(|id| {
            let policy = Body::object(vec![
                ("Protocol", Body::text(rule.protocol)),
                ("Port", Body::text(&rule.port)),
                ("CidrBlock", Body::text(&rule.cidr)),
                ("Action", Body::text("ACCEPT")),
                ("PolicyDescription", Body::text("hoist")),
            ]);
            let set = Body::object(vec![(rule.direction, Body::List(vec![policy]))]);
            let body = Body::object(vec![
                ("SecurityGroupId", Body::text(id)),
                ("SecurityGroupPolicySet", set),
            ]);
            api(Api::CreateSecurityGroupPolicies, body)
        });
        push(
            steps,
            step(Kind::Rule, &rule.name(), Action::Create, None),
            call,
        );
    }
    for (direction, seen_rules) in [
        ("ingress", list(&seen.rules.ingress)),
        ("egress", list(&seen.rules.egress)),
    ] {
        for seen_rule in seen_rules {
            if !rules.iter().any(|rule| rule.is(seen_rule)) {
                let text = |field: &Option<String>| field.clone().unwrap_or_default();
                let name = format!(
                    "{direction} {} {} {} {}",
                    text(&seen_rule.protocol).to_ascii_lowercase(),
                    text(&seen_rule.port),
                    text(&seen_rule.cidr_block),
                    text(&seen_rule.action).to_ascii_lowercase()
                );
                let why = String::from("the file's ingress does not hold it");
                push(
                    steps,
                    said(step(Kind::Rule, &name, Action::Delete, None), why),
                    None,
                );
            }
        }
    }
    id
}

/// A change of `field` when `now` is not `want`.
fn differs(changes: &mut Vec<Change>, field: &str, now: &str, want: &str) {
    if now != want {
        changes.push(Change {
            field: String::from(field),
            now: String::from(now),
            want: String::from(want),
        });
    }
}

/// The launch configuration: its id when it is hoist's.
fn plan_configuration<'a>(
    want: &Want,
    seen: &'a Seen,
    group: Option<&str>,
    steps: &mut Vec<Planned>,
) -> Option<&'a str> {
    let instance = &want.region.instance;
    match find(&seen.configurations, &want.name, &want.tag) {
        Found::Ours(config) => {
            let id = config.launch_configuration_id.as_str();
            let kind = match list(&config.instance_types).first() {
                Some(kind) => kind.as_str(),
                None => config.instance_type.as_str(),
            };
            let mut changes = Vec::new();
            differs(&mut changes, "image", &config.image_id, &instance.image);
            differs(&mut changes, "type", kind, &instance.kind);
            let groups = list(&config.security_group_ids).join(",");
            if let Some(group) = group {
                differs(&mut changes, "security_group", &groups, group);
            }
            let user_data = config.user_data.as_deref().unwrap_or("");
            if user_data != want.user_data {
                let now = if user_data.is_empty() {
                    String::from("none")
                } else {
                    secrets::fingerprint(user_data)
                };
                let wanted = secrets::fingerprint(want.user_data);
                differs(&mut changes, "user_data", &now, &wanted);
            }
            let mut fields = vec![("LaunchConfigurationId", Body::text(id))];
            for change in &changes {
                match change.field.as_str() {
                    "image" => fields.push(("ImageId", Body::text(&instance.image))),
                    "type" => fields.push(("InstanceTypes", Body::texts(&[&instance.kind]))),
                    "user_data" => fields.push(("UserData", Body::text(want.user_data))),
                    _ => fields.push(("SecurityGroupIds", Body::texts(&[&change.want]))),
                }
            }
            let call = if changes.is_empty() {
                None
            } else {
                api(
                    Api::ModifyLaunchConfigurationAttributes,
                    Body::object(fields),
                )
            };
            let action = if changes.is_empty() {
                Action::Ok
            } else {
                Action::Update
            };
            let mut step = step(Kind::LaunchConfiguration, &want.name, action, Some(id));
            step.changes = changes;
            push(steps, step, call);
            Some(id)
        }
        Found::Foreign(config) => {
            foreign(
                want,
                Kind::LaunchConfiguration,
                "launch configuration",
                config,
                steps,
            );
            None
        }
        Found::None => {
            let call = group.and_then(|group| {
                let body = Body::object(vec![
                    ("LaunchConfigurationName", Body::text(&want.name)),
                    ("ImageId", Body::text(&instance.image)),
                    ("InstanceTypes", Body::texts(&[&instance.kind])),
                    ("SecurityGroupIds", Body::texts(&[group])),
                    ("UserData", Body::text(want.user_data)),
                    ("InstanceChargeType", Body::text("POSTPAID_BY_HOUR")),
                    ("Tags", tags(&want.tag, Some("launch-configuration"))),
                ]);
                api(Api::CreateLaunchConfiguration, body)
            });
            let created = step(Kind::LaunchConfiguration, &want.name, Action::Create, None);
            push(steps, created, call);
            None
        }
    }
}

/// The load balancer: its id, and whether it runs yet, when it is hoist's.
#[derive(Clone, Copy)]
struct BalancerUse<'a> {
    id: &'a str,
    running: bool,
}

fn plan_balancer<'a>(
    want: &Want,
    seen: &'a Seen,
    vpc: Option<&str>,
    steps: &mut Vec<Planned>,
) -> Option<BalancerUse<'a>> {
    if made_twice(want, Kind::LoadBalancer, &seen.balancers, steps) {
        return None;
    }
    match find(&seen.balancers, &want.name, &want.tag) {
        Found::Ours(balancer) => {
            let id = balancer.load_balancer_id.as_str();
            let running = balancer.status == 1;
            let mut changes = Vec::new();
            if let Some(vpc) = vpc {
                differs(&mut changes, "vpc", &balancer.vpc_id, vpc);
            }
            let (action, why) = if !changes.is_empty() {
                let why = "hoist does not move a load balancer to another VPC: delete it by hand, and apply makes it again";
                (Action::Manual, Some(String::from(why)))
            } else if running {
                (Action::Ok, None)
            } else {
                (Action::Pending, Some(String::from("it is being made")))
            };
            let mut step = step(Kind::LoadBalancer, &want.name, action, Some(id));
            step.changes = changes;
            step.why = why;
            push(steps, step, None);
            Some(BalancerUse { id, running })
        }
        Found::Foreign(balancer) => {
            foreign(want, Kind::LoadBalancer, "load balancer", balancer, steps);
            None
        }
        Found::None => {
            let call = vpc.and_then(|vpc| {
                let body = Body::object(vec![
                    ("LoadBalancerType", Body::text("OPEN")),
                    ("LoadBalancerName", Body::text(&want.name)),
                    ("VpcId", Body::text(vpc)),
                    ("LoadBalancerPassToTarget", Body::Flag(true)),
                    ("Tags", tag_info(&want.tag)),
                ]);
                api(Api::CreateLoadBalancer, body)
            });
            let created = step(Kind::LoadBalancer, &want.name, Action::Create, None);
            push(steps, created, call);
            None
        }
    }
}

/// What a listener asks of each instance: the file's path over HTTP.
fn health_check(want: &Want) -> Body {
    Body::object(vec![
        ("HealthSwitch", Body::Number(1)),
        ("CheckType", Body::text("HTTP")),
        (
            "HttpCheckPath",
            Body::text(&want.region.load_balancer.health_check),
        ),
        ("HttpCheckDomain", Body::text(want.service)),
        ("HttpCheckMethod", Body::text("GET")),
        ("HttpVersion", Body::text("HTTP/1.1")),
        // 2xx alone is healthy.
        ("HttpCode", Body::Number(2)),
    ])
}

/// The listener on the load balancer's port, TCP: its id when it is there.
fn plan_listener<'a>(
    want: &Want,
    seen: &'a Seen,
    balancer: Option<BalancerUse>,
    steps: &mut Vec<Planned>,
) -> Option<&'a str> {
    let port = u64::from(want.region.load_balancer.port);
    let name = format!("tcp {port}");
    let path = &want.region.load_balancer.health_check;
    let mut found = None;
    if balancer.is_some() {
        for listener in &seen.listeners {
            let ours = listener.port == port && listener.protocol.eq_ignore_ascii_case("TCP");
            if ours && found.is_none() {
                found = Some(listener);
            } else {
                let why = format!("the file's load balancer listens on {port} alone");
                let unwanted = format!(
                    "{} {}",
                    listener.protocol.to_ascii_lowercase(),
                    listener.port
                );
                let delete = step(
                    Kind::Listener,
                    &unwanted,
                    Action::Delete,
                    Some(&listener.listener_id),
                );
                push(steps, said(delete, why), None);
            }
        }
    }
    let Some(listener) = found else {
        let created = step(Kind::Listener, &name, Action::Create, None);
        let call = balancer.filter(|b| b.running).map(|b| {
            let body = Body::object(vec![
                ("LoadBalancerId", Body::text(b.id)),
                ("Ports", Body::List(vec![Body::Number(port)])),
                ("Protocol", Body::text("TCP")),
                ("ListenerNames", Body::texts(&[&want.name])),
                ("HealthCheck", health_check(want)),
            ]);
            Call::Api {
                api: Api::CreateListener,
                body,
            }
        });
        push(steps, created, call);
        return None;
    };
    let id = listener.listener_id.as_str();
    let (check, now_path) = match &listener.health_check {
        Some(check) => (
            check.check_type.clone().unwrap_or_default(),
            check.http_check_path.clone().unwrap_or_default(),
        ),
        None => (String::new(), String::new()),
    };
    let mut changes = Vec::new();
    differs(
        &mut changes,
        "health_check",
        &format!("{check} {now_path}"),
        &format!("HTTP {path}"),
    );
    let call = match (changes.is_empty(), balancer) {
        (false, Some(b)) => api(
            Api::ModifyListener,
            Body::object(vec![
                ("LoadBalancerId", Body::text(b.id)),
                ("ListenerId", Body::text(id)),
                ("HealthCheck", health_check(want)),
            ]),
        ),
        _ => None,
    };
    let action = if changes.is_empty() {
        Action::Ok
    } else {
        Action::Update
    };
    let mut step = step(Kind::Listener, &name, action, Some(id));
    step.changes = changes;
    push(steps, step, call);
    Some(id)
}

/// The ids the scaling group and the Postgres need, each when it is there.
struct Parts<'a> {
    vpc: Option<&'a str>,
    subnets: &'a [Option<String>],
    configuration: Option<&'a str>,
    balancer: Option<&'a str>,
    listener: Option<&'a str>,
}

impl Parts<'_> {
    /// Every subnet's id, when each zone has one.
    fn subnet_ids(&self) -> Option<Vec<&str>> {
        let mut ids = Vec::new();
        for id in self.subnets {
            ids.push(id.as_deref()?);
        }
        Some(ids)
    }
}

fn plan_scaling(want: &Want, seen: &Seen, parts: &Parts, steps: &mut Vec<Planned>) {
    let scaling = want.region.scaling;
    let (min, desired, max) = (
        u64::from(scaling.min()),
        u64::from(scaling.desired()),
        u64::from(scaling.max()),
    );
    let port = u64::from(want.port);
    match find(&seen.scaling_groups, &want.name, &want.tag) {
        Found::Ours(group) => {
            let id = group.auto_scaling_group_id.as_str();
            let mut changes = Vec::new();
            let mut fields = vec![("AutoScalingGroupId", Body::text(id))];
            let sizes = [
                ("min", "MinSize", group.min_size, min),
                (
                    "desired",
                    "DesiredCapacity",
                    group.desired_capacity,
                    desired,
                ),
                ("max", "MaxSize", group.max_size, max),
            ];
            for (field, key, now, wanted) in sizes {
                if now != wanted {
                    differs(&mut changes, field, &now.to_string(), &wanted.to_string());
                    fields.push((key, Body::Number(wanted)));
                }
            }
            if let Some(configuration) = parts.configuration {
                let now = &group.launch_configuration_id;
                if now != configuration {
                    differs(&mut changes, "launch_configuration", now, configuration);
                    fields.push(("LaunchConfigurationId", Body::text(configuration)));
                }
            }
            if let Some(subnets) = parts.subnet_ids() {
                let mut now: Vec<&str> = list(&group.subnet_id_set)
                    .iter()
                    .map(String::as_str)
                    .collect();
                let mut wanted = subnets.clone();
                now.sort_unstable();
                wanted.sort_unstable();
                if now != wanted {
                    differs(&mut changes, "subnets", &now.join(","), &wanted.join(","));
                    fields.push(("SubnetIds", Body::texts(&subnets)));
                }
            }
            let mut manual = Vec::new();
            if let Some(vpc) = parts.vpc {
                differs(&mut manual, "vpc", &group.vpc_id, vpc);
            }
            if let (Some(balancer), Some(listener)) = (parts.balancer, parts.listener) {
                let mut now = Vec::new();
                for forward in list(&group.forward_load_balancer_set) {
                    for target in list(&forward.target_attributes) {
                        now.push(format!(
                            "{} {} {}",
                            forward.load_balancer_id, forward.listener_id, target.port
                        ));
                    }
                }
                differs(
                    &mut manual,
                    "forward",
                    &now.join(","),
                    &format!("{balancer} {listener} {port}"),
                );
            }
            let (action, call, why) = if !manual.is_empty() {
                changes.extend(manual);
                let why = "hoist does not move a scaling group to another VPC or load balancer: change it by hand";
                (Action::Manual, None, Some(String::from(why)))
            } else if changes.is_empty() {
                (Action::Ok, None, None)
            } else {
                (
                    Action::Update,
                    api(Api::ModifyAutoScalingGroup, Body::object(fields)),
                    None,
                )
            };
            let mut step = step(Kind::ScalingGroup, &want.name, action, Some(id));
            step.changes = changes;
            step.why = why;
            push(steps, step, call);
        }
        Found::Foreign(group) => {
            foreign(want, Kind::ScalingGroup, "scaling group", group, steps);
        }
        Found::None => {
            let ready = (
                parts.vpc,
                parts.subnet_ids(),
                parts.configuration,
                parts.balancer,
                parts.listener,
            );
            let call = match ready {
                (Some(vpc), Some(subnets), Some(configuration), Some(balancer), Some(listener)) => {
                    let target = Body::object(vec![
                        ("Port", Body::Number(port)),
                        ("Weight", Body::Number(10)),
                    ]);
                    let forward = Body::object(vec![
                        ("LoadBalancerId", Body::text(balancer)),
                        ("ListenerId", Body::text(listener)),
                        ("TargetAttributes", Body::List(vec![target])),
                    ]);
                    let body = Body::object(vec![
                        ("AutoScalingGroupName", Body::text(&want.name)),
                        ("LaunchConfigurationId", Body::text(configuration)),
                        ("MinSize", Body::Number(min)),
                        ("MaxSize", Body::Number(max)),
                        ("DesiredCapacity", Body::Number(desired)),
                        ("VpcId", Body::text(vpc)),
                        ("SubnetIds", Body::texts(&subnets)),
                        ("ForwardLoadBalancers", Body::List(vec![forward])),
                        ("HealthCheckType", Body::text("CLB")),
                        ("Tags", tags(&want.tag, Some("auto-scaling-group"))),
                    ]);
                    api(Api::CreateAutoScalingGroup, body)
                }
                _ => None,
            };
            let created = step(Kind::ScalingGroup, &want.name, Action::Create, None);
            push(steps, created, call);
        }
    }
}

fn plan_postgres(want: &Want, seen: &Seen, parts: &Parts, steps: &mut Vec<Planned>) {
    let postgres = &want.region.postgres;
    let Some((cores, memory)) = postgres.size() else {
        let why = format!(
            "postgres.spec \"{}\" is not `<cores>C<memory>G`",
            postgres.spec
        );
        push(
            steps,
            said(step(Kind::Postgres, &want.name, Action::Manual, None), why),
            None,
        );
        return;
    };
    if made_twice(want, Kind::Postgres, &seen.databases, steps) {
        return;
    }
    match find(&seen.databases, &want.name, &want.tag) {
        Found::Ours(database) => {
            let id = Some(database.id.as_str());
            let mut changes = Vec::new();
            differs(
                &mut changes,
                "version",
                &database.version,
                &postgres.version,
            );
            let spec = format!("{}C{}G", database.cores, database.memory);
            differs(&mut changes, "spec", &spec, &format!("{cores}C{memory}G"));
            let storage = u64::from(postgres.storage_gb);
            differs(
                &mut changes,
                "storage_gb",
                &database.storage.to_string(),
                &storage.to_string(),
            );
            let (action, why) = if !changes.is_empty() {
                let why = "hoist does not resize or upgrade a Postgres: change it in the console, or set the file to what it is";
                (Action::Manual, Some(String::from(why)))
            } else if database.status == "running" {
                (Action::Ok, None)
            } else {
                (
                    Action::Pending,
                    Some(format!("its status is {}", database.status)),
                )
            };
            let mut step = step(Kind::Postgres, &want.name, action, id);
            step.changes = changes;
            step.why = why;
            push(steps, step, None);
        }
        Found::Foreign(database) => {
            foreign(want, Kind::Postgres, "Postgres", database, steps);
        }
        Found::None => {
            let created = step(Kind::Postgres, &want.name, Action::Create, None);
            let Some(zone) = want.region.zones.first() else {
                push(steps, created, None);
                return;
            };
            let megabytes = u64::from(memory).saturating_mul(1024);
            let class = seen
                .classes
                .iter()
                .find(|class| class.cores == u64::from(cores) && class.memory == megabytes);
            let Some(class) = class else {
                let why = format!(
                    "{zone} sells no Postgres {} of {cores} cores and {memory} GB: set postgres.spec to one it sells",
                    postgres.version
                );
                push(
                    steps,
                    said(step(Kind::Postgres, &want.name, Action::Manual, None), why),
                    None,
                );
                return;
            };
            let subnet = parts.subnets.first().and_then(|id| id.as_deref());
            let call = match (parts.vpc, subnet) {
                (Some(vpc), Some(subnet)) => {
                    let body = Body::object(vec![
                        ("Name", Body::text(&want.name)),
                        ("SpecCode", Body::text(&class.code)),
                        ("DBMajorVersion", Body::text(&postgres.version)),
                        ("Storage", Body::Number(u64::from(postgres.storage_gb))),
                        ("InstanceCount", Body::Number(1)),
                        ("Period", Body::Number(1)),
                        ("InstanceChargeType", Body::text("POSTPAID_BY_HOUR")),
                        ("Charset", Body::text("UTF8")),
                        ("DBEngine", Body::text("postgresql")),
                        ("AdminName", Body::text(ADMIN)),
                        ("Zone", Body::text(zone)),
                        ("VpcId", Body::text(vpc)),
                        ("SubnetId", Body::text(subnet)),
                        ("TagList", tag_info(&want.tag)),
                    ]);
                    api(Api::CreateInstances, body)
                }
                _ => None,
            };
            push(steps, created, call);
        }
    }
}

fn plan_bucket(want: &Want, seen: &Seen, steps: &mut Vec<Planned>) {
    let name = bucket_name(&want.region.bucket.name, seen.app_id);
    match &seen.bucket {
        Bucket::Found(tags) if tagged(tags, &want.tag) => {
            push(steps, step(Kind::Bucket, &name, Action::Ok, None), None);
        }
        Bucket::Found(_) => {
            let why = foreign_why("bucket", &name, &want.tag);
            push(
                steps,
                said(step(Kind::Bucket, &name, Action::Foreign, None), why),
                None,
            );
        }
        Bucket::Forbidden => {
            let why = format!(
                "a bucket named {name} is there and these credentials may not read it: name another in region.bucket.name"
            );
            push(
                steps,
                said(step(Kind::Bucket, &name, Action::Foreign, None), why),
                None,
            );
        }
        Bucket::Missing => {
            let call = Call::CreateBucket {
                bucket: name.clone(),
                tag: want.tag.clone(),
            };
            push(
                steps,
                step(Kind::Bucket, &name, Action::Create, None),
                Some(call),
            );
        }
    }
}

/// The fault of a call the cloud refused: `code` and `message` are its
/// `Response.Error`. A refusal for want of permission names the fix.
pub fn refused(region: &str, api: &str, code: &str, message: &str) -> Fault {
    let message = format!("region {region}: {api}: {code}: {}", message.trim());
    let fix = if code.contains("Unauthorized")
        || code.contains("CamDenied")
        || code.contains("NoPermission")
    {
        String::from(
            "give the CAM user of these credentials read access to VPC, AS, CLB, PostgreSQL and COS for `plan`, and write access for `apply`, then run it again",
        )
    } else if code.starts_with("AuthFailure") {
        format!(
            "set {SECRET_ID} and {SECRET_KEY} to a key of this cloud's account, then run it again"
        )
    } else {
        String::from(
            "fix what the cloud's message names, in hoist.toml or the account, then run it again",
        )
    };
    Fault {
        code: Refusal::Cloud,
        message,
        fix,
    }
}
