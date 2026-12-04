//! Stand-in for `curl` as hoist runs it (crates/hoist-service/src/curl.rs):
//!
//!   curl --silent --show-error --max-time N --config - --write-out '\n%{http_code}'
//!        [--aws-sigv4 P] [--head] [--request M] [--header H] <url>
//!
//! its headers, body and user on stdin as curl config. It answers Tencent
//! Cloud's API (`<service>[.intl].tencentcloudapi.com`, the action in
//! `X-TC-Action`) and COS (`<bucket>.cos.<location>.myqcloud.com`) as the
//! real ones do, for the calls hoist makes, from one JSON file of state:
//! an account holding what each test seeds, and what the writes made.
//! Like the real API it filters names by parts (`vpc-name`, a load
//! balancer's and a Postgres' name), so hoist's exact match is tested.
//!
//! - `FAKE_CURL_STATE`: the state file (default `fake-curl-state.json` in
//!   the directory it runs in); none there is an empty account.
//! - `FAKE_CURL_LOG`: a file each call appends one JSON line to: `host`,
//!   `action` (or COS's `method` and `url`), `region`, `body`.
//! - `FAKE_CURL_FAULT`: `unreachable` (exits 6, as curl does), `unauthorized`
//!   (every API call answers `UnauthorizedOperation`), `refused` (every write
//!   answers `InvalidParameterValue`), `signature` (every API call answers
//!   `AuthFailure.SignatureFailure`).
//! - A load balancer it makes is `Status` 0 for its first Describe, a
//!   Postgres `creating` for its first: what hoist waits for.

use std::{
    collections::BTreeMap,
    env, fs,
    io::{Read, Write},
    process::ExitCode,
};

use serde_json::{Map, Value, json};

/// The AppId of the fake account.
const APP_ID: u64 = 1_250_000_000;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut stdin = String::new();
    let _ = std::io::stdin().read_to_string(&mut stdin);
    let config = config(&stdin);
    let mut request = Request::default();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--head" => request.method = String::from("HEAD"),
            "--request" => request.method = words.next().cloned().unwrap_or_default(),
            "--header" => request
                .headers
                .push(words.next().cloned().unwrap_or_default()),
            "--write-out" => request.write_out = words.next().cloned().unwrap_or_default(),
            "--aws-sigv4" | "--max-time" | "--config" => {
                words.next();
            }
            "--silent" | "--show-error" => {}
            url => request.url = String::from(url),
        }
    }
    for (key, value) in &config {
        match key.as_str() {
            "header" => request.headers.push(value.clone()),
            "data-binary" => request.body = value.clone(),
            "user" => request.user = value.clone(),
            _ => {}
        }
    }
    let host = request
        .url
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or("")
        .to_owned();
    let fault = env::var("FAKE_CURL_FAULT").unwrap_or_default();
    if fault == "unreachable" {
        eprintln!("curl: (6) Could not resolve host: {host}");
        return ExitCode::from(6);
    }
    let path = env::var("FAKE_CURL_STATE").unwrap_or_else(|_| String::from("fake-curl-state.json"));
    let mut state: Value = fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({}));
    let (status, body, log) = if host.ends_with(".myqcloud.com") {
        cos(&mut state, &request, &host)
    } else {
        api(&mut state, &request, &host, &fault)
    };
    if let Ok(file) = env::var("FAKE_CURL_LOG")
        && let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(file)
    {
        let _ = writeln!(file, "{log}");
    }
    let _ = fs::write(
        &path,
        serde_json::to_string_pretty(&state).unwrap_or_default(),
    );
    let out = request
        .write_out
        .replace("\\n", "\n")
        .replace("%{http_code}", &status.to_string());
    print!("{body}{out}");
    ExitCode::SUCCESS
}

#[derive(Default)]
struct Request {
    method: String,
    url: String,
    headers: Vec<String>,
    body: String,
    user: String,
    write_out: String,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|header| {
            let (key, value) = header.split_once(':')?;
            key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

/// curl config: `key = "value"` lines, their quoted strings unescaped.
fn config(text: &str) -> Vec<(String, String)> {
    let mut lines = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(value);
        let mut unescaped = String::new();
        let mut chars = value.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => unescaped.push('\n'),
                    Some('t') => unescaped.push('\t'),
                    Some(other) => unescaped.push(other),
                    None => {}
                }
            } else {
                unescaped.push(c);
            }
        }
        lines.push((key.trim().to_owned(), unescaped));
    }
    lines
}

/// A new id of `prefix`, unique in the account.
fn id(state: &mut Value, prefix: &str) -> String {
    let next = state["next"].as_u64().unwrap_or(0) + 1;
    state["next"] = json!(next);
    // Out of order and unlike a counter, as the real ids are.
    format!(
        "{prefix}-{:08x}",
        next.wrapping_mul(0x9e37_79b9) & 0xffff_ffff
    )
}

/// The list `kind` of `region` in the state, made when missing.
fn items<'a>(state: &'a mut Value, region: &str, kind: &str) -> &'a mut Vec<Value> {
    let regions = state
        .as_object_mut()
        .expect("state is an object")
        .entry("regions")
        .or_insert_with(|| json!({}));
    let region = regions
        .as_object_mut()
        .expect("regions is an object")
        .entry(region)
        .or_insert_with(|| json!({}));
    region
        .as_object_mut()
        .expect("a region is an object")
        .entry(kind)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .expect("a kind is a list")
}

/// The value of the filter `name` of a Describe body.
fn filter<'a>(body: &'a Value, name: &str) -> Option<&'a str> {
    body["Filters"]
        .as_array()?
        .iter()
        .find(|filter| filter["Name"] == name)?["Values"][0]
        .as_str()
}

/// Whether `item[field]` holds `want` (as the real API matches names by parts).
fn holds(item: &Value, field: &str, want: Option<&str>) -> bool {
    match want {
        Some(want) => item[field].as_str().is_some_and(|have| have.contains(want)),
        None => true,
    }
}

/// Whether `item[field]` is `want`.
fn is(item: &Value, field: &str, want: Option<&str>) -> bool {
    match want {
        Some(want) => item[field].as_str() == Some(want),
        None => true,
    }
}

fn error(code: &str, message: &str) -> Value {
    json!({ "Error": { "Code": code, "Message": message } })
}

/// Answers a call of Tencent Cloud's API.
fn api(state: &mut Value, request: &Request, host: &str, fault: &str) -> (u16, String, Value) {
    let action = request.header("X-TC-Action").unwrap_or("").to_owned();
    let region = request.header("X-TC-Region").unwrap_or("").to_owned();
    let body: Value = serde_json::from_str(&request.body).unwrap_or(Value::Null);
    let log = json!({ "host": host, "action": action, "region": region, "body": body });
    let signed = request
        .header("Authorization")
        .is_some_and(|value| value.starts_with("TC3-HMAC-SHA256 Credential="));
    let writes = !action.starts_with("Describe") && !action.starts_with("Get");
    let mut response = if !signed || fault == "signature" {
        error(
            "AuthFailure.SignatureFailure",
            "The provided credentials could not be validated.",
        )
    } else if fault == "unauthorized" {
        let message = format!("you are not authorized to perform operation ({action})");
        error("UnauthorizedOperation", &message)
    } else if fault == "refused" && writes {
        error(
            "InvalidParameterValue",
            "the value of a parameter is not valid",
        )
    } else {
        answer(state, &action, &region, &body)
    };
    response["RequestId"] = json!("00000000-0000-0000-0000-000000000000");
    let text = serde_json::to_string(&json!({ "Response": response })).unwrap_or_default();
    (200, text, log)
}

/// The tags of a write's `Tags` (`Key`, `Value`), or `TagList`/CLB's `Tags`
/// (`TagKey`, `TagValue`), as the resource answers them.
fn tags(body: &Value, field: &str) -> Value {
    body[field].clone()
}

fn answer(state: &mut Value, action: &str, region: &str, body: &Value) -> Value {
    match action {
        "GetUserAppId" => {
            json!({ "Uin": "100000000001", "OwnerUin": "100000000001", "AppId": APP_ID })
        }
        "DescribeVpcs" => listed(state, region, "vpcs", "VpcSet", None, |vpc| {
            holds(vpc, "VpcName", filter(body, "vpc-name"))
                && is(vpc, "VpcId", filter(body, "vpc-id"))
        }),
        "DescribeSubnets" => listed(state, region, "subnets", "SubnetSet", None, |subnet| {
            is(subnet, "VpcId", filter(body, "vpc-id"))
        }),
        "DescribeSecurityGroups" => {
            listed(state, region, "groups", "SecurityGroupSet", None, |group| {
                holds(
                    group,
                    "SecurityGroupName",
                    filter(body, "security-group-name"),
                )
            })
        }
        "DescribeSecurityGroupPolicies" => {
            let group = body["SecurityGroupId"].as_str().unwrap_or("");
            let rules = select(items(state, region, "rules"), |rule| {
                is(rule, "SecurityGroupId", Some(group))
            });
            let direction = |way: &str| -> Vec<Value> {
                rules
                    .iter()
                    .filter(|rule| rule["Direction"] == way)
                    .cloned()
                    .collect()
            };
            json!({ "SecurityGroupPolicySet": {
                "Version": rules.len().to_string(),
                "Ingress": direction("Ingress"),
                "Egress": direction("Egress"),
            }})
        }
        "DescribeLaunchConfigurations" => {
            let name = filter(body, "launch-configuration-name");
            listed(
                state,
                region,
                "configurations",
                "LaunchConfigurationSet",
                None,
                |config| is(config, "LaunchConfigurationName", name),
            )
        }
        // Each one made runs once it has been described once.
        "DescribeLoadBalancers" => {
            let name = body["LoadBalancerName"].as_str();
            let ready = Some(("Status", json!(1)));
            listed(
                state,
                region,
                "balancers",
                "LoadBalancerSet",
                ready,
                |balancer| holds(balancer, "LoadBalancerName", name),
            )
        }
        "DescribeListeners" => {
            let balancer = body["LoadBalancerId"].as_str();
            listed(state, region, "listeners", "Listeners", None, |listener| {
                is(listener, "LoadBalancerId", balancer)
            })
        }
        "DescribeAutoScalingGroups" => {
            let name = filter(body, "auto-scaling-group-name");
            listed(
                state,
                region,
                "scaling_groups",
                "AutoScalingGroupSet",
                None,
                |group| is(group, "AutoScalingGroupName", name),
            )
        }
        "DescribeDBInstances" => {
            let name = filter(body, "db-instance-name");
            let ready = Some(("DBInstanceStatus", json!("running")));
            listed(
                state,
                region,
                "databases",
                "DBInstanceSet",
                ready,
                |database| holds(database, "DBInstanceName", name),
            )
        }
        "DescribeClasses" => json!({ "ClassInfoSet": [
            { "SpecCode": "pg.it.medium4", "CPU": 2, "Memory": 4096, "MaxStorage": 2000, "MinStorage": 10, "QPS": 4000 },
            { "SpecCode": "pg.it.large8", "CPU": 4, "Memory": 8192, "MaxStorage": 4000, "MinStorage": 10, "QPS": 8000 },
        ]}),
        _ => write(state, action, region, body),
    }
}

/// A Describe answer: the items of `kind` `keep` keeps, as `set`, with
/// their `TotalCount`; then, each one there `ready` (its field, its value).
fn listed(
    state: &mut Value,
    region: &str,
    kind: &str,
    set: &str,
    ready: Option<(&str, Value)>,
    keep: impl Fn(&Value) -> bool,
) -> Value {
    let items = items(state, region, kind);
    let found = select(items, keep);
    if let Some((field, value)) = ready {
        for item in items.iter_mut() {
            item[field] = value.clone();
        }
    }
    json!({ "TotalCount": found.len(), set: found })
}

/// The items `keep` keeps, cloned.
fn select(items: &[Value], keep: impl Fn(&Value) -> bool) -> Vec<Value> {
    items.iter().filter(|item| keep(item)).cloned().collect()
}

/// The item of `kind` whose `field` is `id`.
fn by_id<'a>(
    state: &'a mut Value,
    region: &str,
    kind: &str,
    field: &str,
    id: &Value,
) -> Option<&'a mut Value> {
    items(state, region, kind)
        .iter_mut()
        .find(|item| item[field] == *id)
}

fn not_found(what: &str, id: &Value) -> Value {
    error(
        "ResourceNotFound",
        &format!("the {what} {id} does not exist"),
    )
}

fn write(state: &mut Value, action: &str, region: &str, body: &Value) -> Value {
    match action {
        "CreateVpc" => {
            let vpc = json!({
                "VpcId": id(state, "vpc"),
                "VpcName": body["VpcName"],
                "CidrBlock": body["CidrBlock"],
                "TagSet": tags(body, "Tags"),
            });
            items(state, region, "vpcs").push(vpc.clone());
            json!({ "Vpc": vpc })
        }
        "CreateSubnet" => {
            let subnet = json!({
                "SubnetId": id(state, "subnet"),
                "SubnetName": body["SubnetName"],
                "VpcId": body["VpcId"],
                "Zone": body["Zone"],
                "CidrBlock": body["CidrBlock"],
                "TagSet": tags(body, "Tags"),
            });
            items(state, region, "subnets").push(subnet.clone());
            json!({ "Subnet": subnet })
        }
        "CreateSecurityGroup" => {
            let group = json!({
                "SecurityGroupId": id(state, "sg"),
                "SecurityGroupName": body["GroupName"],
                "SecurityGroupDesc": body["GroupDescription"],
                "TagSet": tags(body, "Tags"),
            });
            items(state, region, "groups").push(group.clone());
            json!({ "SecurityGroup": group })
        }
        "CreateSecurityGroupPolicies" => {
            let group = body["SecurityGroupId"].clone();
            if by_id(state, region, "groups", "SecurityGroupId", &group).is_none() {
                return not_found("security group", &group);
            }
            for direction in ["Ingress", "Egress"] {
                for policy in body["SecurityGroupPolicySet"][direction]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                {
                    let mut rule = policy;
                    rule["Direction"] = json!(direction);
                    rule["SecurityGroupId"] = group.clone();
                    // The real API answers protocols lowercase.
                    if let Some(protocol) = rule["Protocol"].as_str() {
                        rule["Protocol"] = json!(protocol.to_ascii_lowercase());
                    }
                    items(state, region, "rules").push(rule);
                }
            }
            json!({})
        }
        "CreateLaunchConfiguration" => {
            let types = body["InstanceTypes"].clone();
            let config = json!({
                "LaunchConfigurationId": id(state, "asc"),
                "LaunchConfigurationName": body["LaunchConfigurationName"],
                "ImageId": body["ImageId"],
                "InstanceType": types[0],
                "InstanceTypes": types,
                "SecurityGroupIds": body["SecurityGroupIds"],
                "UserData": body["UserData"],
                "Tags": tags(body, "Tags"),
            });
            let id = config["LaunchConfigurationId"].clone();
            items(state, region, "configurations").push(config);
            json!({ "LaunchConfigurationId": id })
        }
        "ModifyLaunchConfigurationAttributes" => {
            let id = body["LaunchConfigurationId"].clone();
            let Some(config) = by_id(
                state,
                region,
                "configurations",
                "LaunchConfigurationId",
                &id,
            ) else {
                return not_found("launch configuration", &id);
            };
            for field in ["ImageId", "InstanceTypes", "SecurityGroupIds", "UserData"] {
                if !body[field].is_null() {
                    config[field] = body[field].clone();
                }
            }
            config["InstanceType"] = config["InstanceTypes"][0].clone();
            json!({})
        }
        "CreateLoadBalancer" => {
            let balancer = json!({
                "LoadBalancerId": id(state, "lb"),
                "LoadBalancerName": body["LoadBalancerName"],
                "LoadBalancerType": body["LoadBalancerType"],
                "VpcId": body["VpcId"],
                "Status": 0,
                "Tags": tags(body, "Tags"),
            });
            let id = balancer["LoadBalancerId"].clone();
            items(state, region, "balancers").push(balancer);
            json!({ "LoadBalancerIds": [id], "DealName": "" })
        }
        "CreateListener" => {
            let balancer = body["LoadBalancerId"].clone();
            match by_id(state, region, "balancers", "LoadBalancerId", &balancer) {
                None => return not_found("load balancer", &balancer),
                Some(found) if found["Status"] != 1 => {
                    return error(
                        "FailedOperation.ResourceInOperation",
                        "the load balancer is being made",
                    );
                }
                Some(_) => {}
            }
            let listener = json!({
                "ListenerId": id(state, "lbl"),
                "LoadBalancerId": balancer,
                "ListenerName": body["ListenerNames"][0],
                "Port": body["Ports"][0],
                "Protocol": body["Protocol"],
                "HealthCheck": body["HealthCheck"],
            });
            let id = listener["ListenerId"].clone();
            items(state, region, "listeners").push(listener);
            json!({ "ListenerIds": [id] })
        }
        "ModifyListener" => {
            let id = body["ListenerId"].clone();
            let Some(listener) = by_id(state, region, "listeners", "ListenerId", &id) else {
                return not_found("listener", &id);
            };
            listener["HealthCheck"] = body["HealthCheck"].clone();
            json!({})
        }
        "CreateAutoScalingGroup" => {
            let group = json!({
                "AutoScalingGroupId": id(state, "asg"),
                "AutoScalingGroupName": body["AutoScalingGroupName"],
                "AutoScalingGroupStatus": "NORMAL",
                "LaunchConfigurationId": body["LaunchConfigurationId"],
                "MinSize": body["MinSize"],
                "MaxSize": body["MaxSize"],
                "DesiredCapacity": body["DesiredCapacity"],
                "VpcId": body["VpcId"],
                "SubnetIdSet": body["SubnetIds"],
                "ForwardLoadBalancerSet": body["ForwardLoadBalancers"],
                "Tags": tags(body, "Tags"),
            });
            let id = group["AutoScalingGroupId"].clone();
            items(state, region, "scaling_groups").push(group);
            json!({ "AutoScalingGroupId": id })
        }
        "ModifyAutoScalingGroup" => {
            let id = body["AutoScalingGroupId"].clone();
            let Some(group) = by_id(state, region, "scaling_groups", "AutoScalingGroupId", &id)
            else {
                return not_found("scaling group", &id);
            };
            let fields = [
                ("MinSize", "MinSize"),
                ("MaxSize", "MaxSize"),
                ("DesiredCapacity", "DesiredCapacity"),
                ("LaunchConfigurationId", "LaunchConfigurationId"),
                ("SubnetIds", "SubnetIdSet"),
            ];
            for (given, kept) in fields {
                if !body[given].is_null() {
                    group[kept] = body[given].clone();
                }
            }
            json!({})
        }
        "CreateInstances" => {
            if body["AdminPassword"]
                .as_str()
                .is_none_or(|password| password.len() < 8)
            {
                return error(
                    "InvalidParameterValue.PasswordRuleFailed",
                    "AdminPassword is required",
                );
            }
            let database = json!({
                "DBInstanceId": id(state, "postgres"),
                "DBInstanceName": body["Name"],
                "DBInstanceStatus": "creating",
                "DBMajorVersion": body["DBMajorVersion"],
                "DBInstanceCpu": cores(&body["SpecCode"]),
                "DBInstanceMemory": cores(&body["SpecCode"]) * 2,
                "DBInstanceStorage": body["Storage"],
                "Zone": body["Zone"],
                "VpcId": body["VpcId"],
                "SubnetId": body["SubnetId"],
                "TagList": tags(body, "TagList"),
            });
            let id = database["DBInstanceId"].clone();
            items(state, region, "databases").push(database);
            json!({ "DealNames": ["20261204000001"], "BillId": "", "DBInstanceIdSet": [id] })
        }
        _ => error(
            "InvalidAction",
            &format!("the stand-in does not answer {action}"),
        ),
    }
}

/// The cores of a spec code the stand-in sells.
fn cores(code: &Value) -> u64 {
    match code.as_str() {
        Some("pg.it.large8") => 4,
        _ => 2,
    }
}

/// Answers a request of COS: a bucket's HEAD, its `?tagging`, its PUT.
fn cos(state: &mut Value, request: &Request, host: &str) -> (u16, String, Value) {
    let bucket = host.split(".cos.").next().unwrap_or("").to_owned();
    let method = if request.method.is_empty() {
        "GET"
    } else {
        request.method.as_str()
    };
    let log = json!({ "host": host, "method": method, "url": request.url });
    let buckets = state
        .as_object_mut()
        .expect("state is an object")
        .entry("buckets")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .expect("buckets is an object");
    let fault = env::var("FAKE_CURL_FAULT").unwrap_or_default();
    if request.user.split_once(':').is_none() || fault == "signature" {
        return (
            403,
            xml_error(
                "SignatureDoesNotMatch",
                "The Signature you specified is invalid.",
            ),
            log,
        );
    }
    let found = buckets.get(&bucket).cloned();
    let tagging = request.url.ends_with("?tagging");
    match (method, found) {
        ("HEAD", Some(_)) => (200, String::from("HTTP/1.1 200 OK\r\n\r\n"), log),
        ("HEAD", None) => (404, String::from("HTTP/1.1 404 Not Found\r\n\r\n"), log),
        ("GET", Some(found)) if tagging => match found["tags"].as_object() {
            Some(tags) if !tags.is_empty() => {
                let tags: String = tags
                    .iter()
                    .map(|(key, value)| {
                        format!(
                            "<Tag><Key>{key}</Key><Value>{}</Value></Tag>",
                            value.as_str().unwrap_or("")
                        )
                    })
                    .collect();
                (
                    200,
                    format!("<Tagging><TagSet>{tags}</TagSet></Tagging>"),
                    log,
                )
            }
            _ => (404, xml_error("NoSuchTagSet", "There is no tag set."), log),
        },
        ("PUT", Some(_)) => (
            409,
            xml_error("BucketAlreadyOwnedByYou", "The bucket is yours already."),
            log,
        ),
        ("PUT", None) if fault == "refused" => (
            400,
            xml_error("InvalidBucketName", "The bucket name is not valid."),
            log,
        ),
        ("PUT", None) => {
            let mut tags = Map::new();
            if let Some(tagging) = request.header("x-cos-tagging") {
                for pair in tagging.split('&') {
                    if let Some((key, value)) = pair.split_once('=') {
                        tags.insert(key.to_owned(), json!(value.replace("%2F", "/")));
                    }
                }
            }
            buckets.insert(bucket, json!({ "tags": tags }));
            (200, String::new(), log)
        }
        (_, _) => (
            404,
            xml_error("NoSuchBucket", "The specified bucket does not exist."),
            log,
        ),
    }
}

fn xml_error(code: &str, message: &str) -> String {
    let fields: BTreeMap<&str, &str> = [("Code", code), ("Message", message)].into();
    let inner: String = fields
        .iter()
        .map(|(k, v)| format!("<{k}>{v}</{k}>"))
        .collect();
    format!("<?xml version='1.0' encoding='utf-8' ?>\n<Error>{inner}</Error>")
}
