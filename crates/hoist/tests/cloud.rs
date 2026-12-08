//! `plan` and `apply`, the real binary against the stand-ins of `curl`
//! (examples/fake-curl.rs: Tencent Cloud's API and COS) and `optokens`
//! (examples/fake-optokens.rs), each the only program on its PATH.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::{Value, json};

/// The binary cargo built for these tests.
const BINARY: &str = env!("CARGO_BIN_EXE_hoist");

/// The fake account's AppId (examples/fake-curl.rs).
const APP_ID: &str = "1250000000";

/// A scratch service repository, holding the template's hoist.toml for
/// `shop`, and an account of the stand-in.
struct Account {
    dir: PathBuf,
}

impl Account {
    fn new(test: &str) -> Account {
        let dir = std::env::temp_dir().join(format!("hoist-cloud-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let examples = Path::new(BINARY).parent().unwrap().join("examples");
        for (name, example) in [("curl", "fake-curl"), ("optokens", "fake-optokens")] {
            let stand_in = examples.join(example);
            assert!(
                stand_in.exists(),
                "{stand_in:?}: build it with `cargo build --examples`"
            );
            std::os::unix::fs::symlink(stand_in, dir.join("bin").join(name)).unwrap();
        }
        let account = Account { dir };
        account.file(&hoist_core::config::template("shop"));
        account
    }

    /// Writes `text` as the service's hoist.toml.
    fn file(&self, text: &str) {
        std::fs::write(self.dir.join("hoist.toml"), text).unwrap();
    }

    /// The template, `from` replaced by `to` once.
    fn edit(&self, from: &str, to: &str) {
        let text = std::fs::read_to_string(self.dir.join("hoist.toml")).unwrap();
        assert!(text.contains(from), "the file holds {from:?}");
        self.file(&text.replacen(from, to, 1));
    }

    /// The binary run with `args` and `--dir`, `env` set beside the
    /// credentials, alone on a PATH of the stand-ins: its answer and exit.
    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> (Value, i32) {
        let mut command = Command::new(BINARY);
        command
            .args(args)
            .arg("--dir")
            .arg(&self.dir)
            .current_dir(&self.dir)
            .env_clear()
            .env("PATH", self.dir.join("bin"))
            .env("TENCENTCLOUD_SECRET_ID", "standin-id")
            .env("TENCENTCLOUD_SECRET_KEY", "standin-key")
            .env("FAKE_CURL_STATE", self.dir.join("state.json"))
            .env("FAKE_CURL_LOG", self.dir.join("curl.log"))
            .env("FAKE_OPTOKENS_LOG", self.dir.join("optokens.log"))
            .env("FAKE_OPTOKENS_STATE", self.dir.join("optokens.json"))
            .env("HOIST_POLL_MS", "1");
        // A coverage run (slimfit's) names where the binary writes what it
        // ran; without it the binary's coverage is lost to the test.
        if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
            command.env("LLVM_PROFILE_FILE", profile);
        }
        for (key, value) in env {
            command.env(key, value);
        }
        let output = command.output().expect("the binary runs");
        let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
        let answer =
            serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("one JSON object: {stdout}"));
        (answer, output.status.code().expect("the binary exits"))
    }

    /// Seeds the account's region `location` with `items` of `kind`.
    fn seed(&self, location: &str, kind: &str, items: Value) {
        let path = self.dir.join("state.json");
        let mut state: Value = std::fs::read_to_string(&path)
            .map(|text| serde_json::from_str(&text).unwrap())
            .unwrap_or_else(|_| json!({}));
        state["regions"][location][kind] = items;
        std::fs::write(path, state.to_string()).unwrap();
    }

    /// Every call the stand-in answered since `forget`, as it logged it.
    fn calls(&self) -> Vec<Value> {
        let log = std::fs::read_to_string(self.dir.join("curl.log")).unwrap_or_default();
        log.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// The calls that change the cloud: every API action but a Describe or a
    /// Get, and every COS request but a HEAD or a GET.
    fn writes(&self) -> Vec<Value> {
        self.calls()
            .into_iter()
            .filter(|call| match call["action"].as_str() {
                Some(action) => !action.starts_with("Describe") && !action.starts_with("Get"),
                None => !matches!(call["method"].as_str(), Some("HEAD" | "GET")),
            })
            .collect()
    }

    /// The names of `writes`: their action, or `PUT` of COS.
    fn written(&self) -> Vec<String> {
        self.writes()
            .iter()
            .map(|call| {
                call["action"]
                    .as_str()
                    .or(call["method"].as_str())
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }

    /// Forgets the calls logged so far.
    fn forget(&self) {
        let _ = std::fs::remove_file(self.dir.join("curl.log"));
    }
}

/// Each step of a region's answer, as `resource action`.
fn actions(region: &Value) -> Vec<String> {
    region["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            format!(
                "{} {}",
                step["resource"].as_str().unwrap(),
                step["action"].as_str().unwrap()
            )
        })
        .collect()
}

/// The step of `resource` named `name` in a region's answer.
fn step<'a>(region: &'a Value, resource: &str) -> &'a Value {
    region["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["resource"] == resource)
        .unwrap_or_else(|| panic!("a {resource} step in {region}"))
}

/// Every step of a whole region, `action` each, in the order apply takes them.
fn all(action: &str) -> Vec<String> {
    [
        "vpc",
        "subnet",
        "subnet",
        "security_group",
        "rule",
        "rule",
        "launch_configuration",
        "load_balancer",
        "listener",
        "scaling_group",
        "postgres",
        "bucket",
    ]
    .iter()
    .map(|resource| format!("{resource} {action}"))
    .collect()
}

/// The writes of a whole region made from nothing, in order: while the
/// load balancer is being made, the Postgres, which needs it not.
const MADE: [&str; 12] = [
    "CreateVpc",
    "CreateSubnet",
    "CreateSubnet",
    "CreateSecurityGroup",
    "CreateSecurityGroupPolicies",
    "CreateSecurityGroupPolicies",
    "CreateLaunchConfiguration",
    "CreateLoadBalancer",
    "CreateInstances",
    "CreateListener",
    "CreateAutoScalingGroup",
    "PUT",
];

#[test]
fn plan_answers_every_region_of_the_file_each_on_its_own_site() {
    let account = Account::new("plan-regions");
    let (answer, code) = account.run(&["plan"], &[]);
    assert_eq!(code, 0, "{answer}");
    let regions: Vec<_> = answer["plan"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["region"].clone())
        .collect();
    assert_eq!(regions, [json!("intl"), json!("cn")]);
    let regions_called: Vec<_> = account
        .calls()
        .iter()
        .filter(|call| call["action"] == "DescribeVpcs")
        .map(|call| (call["host"].clone(), call["region"].clone()))
        .collect();
    assert_eq!(
        regions_called,
        [
            (json!("vpc.intl.tencentcloudapi.com"), json!("ap-singapore")),
            (json!("vpc.tencentcloudapi.com"), json!("ap-shanghai")),
        ]
    );
}

/// ADR 0001: what is there is read from the cloud on every run, so a region
/// applied again is written nothing, an account emptied behind hoist's back
/// is planned from nothing again, and hoist leaves nothing of its own beside
/// the file.
#[test]
fn apply_makes_the_region_once_and_hoist_keeps_no_state_of_its_own() {
    let account = Account::new("apply-no-state");
    let (answer, code) = account.run(&["apply", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(account.written(), MADE);
    let region = &answer["applied"][0];
    let calls: Vec<_> = region["writes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["call"].as_str().unwrap())
        .collect();
    assert_eq!(calls[..11], MADE[..11]);
    assert_eq!(calls[11], "PutBucket");
    assert_eq!(actions(region), all("ok"));
    // The tag on what it made, the scaling group behind the listener on the binary's port.
    let groups = account
        .writes()
        .into_iter()
        .find(|w| w["action"] == "CreateAutoScalingGroup")
        .unwrap();
    assert_eq!(groups["body"]["Tags"][0]["Value"], "shop/intl");
    assert_eq!(
        groups["body"]["ForwardLoadBalancers"][0]["TargetAttributes"][0]["Port"],
        8080
    );
    assert!(!answer.to_string().contains("AdminPassword"), "{answer}");
    let kept = std::fs::read_to_string(account.dir.join("optokens.log")).unwrap();
    assert_eq!(
        kept,
        "get shop --field POSTGRES_PASSWORD_INTL --fresh\n0\n\
         put shop --field-from-stdin POSTGRES_PASSWORD_INTL --now\n20\n"
    );
    // curl's command line holds only how to call: every header, body and
    // the key are on its stdin.
    let how = [
        "--silent",
        "--show-error",
        "--max-time",
        "30",
        "--config",
        "-",
        "--write-out",
        "\n%{http_code}",
        "--aws-sigv4",
        "aws:amz:ap-singapore:s3",
        "--head",
        "--request",
        "PUT",
    ];
    for call in account.calls() {
        let (url, options) = call["args"].as_array().unwrap().split_last().unwrap();
        assert!(url.as_str().unwrap().starts_with("https://"), "{call}");
        for option in options {
            assert!(
                how.contains(&option.as_str().unwrap()),
                "{option} on curl's command line"
            );
        }
    }

    account.forget();
    let (answer, code) = account.run(&["apply", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    assert!(account.writes().is_empty(), "{:?}", account.writes());
    assert_eq!(answer["applied"][0]["writes"], json!([]));
    account.forget();
    let (answer, _) = account.run(&["plan", "--region", "intl"], &[]);
    assert_eq!(actions(&answer["plan"][0]), all("ok"));
    // About a dozen calls, none of one action twice.
    let mut called: Vec<_> = account
        .calls()
        .iter()
        .map(|call| format!("{} {}", call["action"], call["method"]))
        .collect();
    let calls = called.len();
    assert!(calls <= 13, "{called:?}");
    called.sort();
    called.dedup();
    assert_eq!(called.len(), calls, "{called:?}");

    let mut left: Vec<_> = std::fs::read_dir(&account.dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        // A build instrumented for coverage (slimfit's) writes its profile
        // into the working directory, the account's: the build's, not hoist's.
        .filter(|name| !name.ends_with(".profraw"))
        .collect();
    left.sort();
    // The file, the stand-ins and what they keep: nothing of hoist's.
    assert_eq!(
        left,
        [
            "bin",
            "curl.log",
            "hoist.toml",
            "optokens.json",
            "optokens.log",
            "state.json"
        ]
    );

    // The account emptied: every resource is planned, and none written.
    std::fs::remove_file(account.dir.join("state.json")).unwrap();
    account.forget();
    let (answer, code) = account.run(&["plan", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    let region = &answer["plan"][0];
    assert_eq!(
        (region["region"].as_str(), region["location"].as_str()),
        (Some("intl"), Some("ap-singapore"))
    );
    assert_eq!(actions(region), all("create"));
    assert_eq!(step(region, "vpc")["name"], "shop-intl");
    assert_eq!(
        step(region, "bucket")["name"],
        format!("shop-intl-{APP_ID}")
    );
    assert_eq!(region["steps"][4]["name"], "ingress tcp 22 from 10.0.0.0/8");
    assert!(account.writes().is_empty(), "{:?}", account.writes());
    let hosts: Vec<_> = account
        .calls()
        .iter()
        .map(|call| call["host"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        hosts.contains(&String::from("vpc.intl.tencentcloudapi.com")),
        "{hosts:?}"
    );
    assert!(
        hosts.contains(&format!("shop-intl-{APP_ID}.cos.ap-singapore.myqcloud.com")),
        "{hosts:?}"
    );
}

#[test]
fn apply_dry_run_answers_the_plan_and_writes_nothing() {
    let account = Account::new("apply-dry-run");
    let (answer, code) = account.run(&["apply", "--region", "intl", "--dry-run"], &[]);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(actions(&answer["applied"][0]), all("create"));
    assert_eq!(answer["applied"][0]["writes"], json!([]));
    assert!(account.writes().is_empty());
}

#[test]
fn a_resource_of_hoist_s_name_without_its_tag_is_never_changed() {
    let account = Account::new("foreign");
    account.seed(
        "ap-singapore",
        "groups",
        json!([{ "SecurityGroupId": "sg-theirs01", "SecurityGroupName": "shop-intl", "TagSet": [] }]),
    );
    account.seed(
        "ap-singapore",
        "balancers",
        json!([{ "LoadBalancerId": "lb-theirs01", "LoadBalancerName": "shop-intl", "Status": 1, "VpcId": "vpc-x",
                 "Tags": [{ "TagKey": "hoist", "TagValue": "shop/cn" }] }]),
    );
    account.seed(
        "ap-singapore",
        "scaling_groups",
        json!([{ "AutoScalingGroupId": "asg-theirs01", "AutoScalingGroupName": "shop-intl", "LaunchConfigurationId": "asc-x",
                 "MinSize": 1, "MaxSize": 1, "DesiredCapacity": 1, "VpcId": "vpc-x", "Tags": null }]),
    );
    let (answer, code) = account.run(&["apply", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    let region = &answer["applied"][0];
    for resource in ["security_group", "load_balancer", "scaling_group"] {
        let step = step(region, resource);
        assert_eq!(step["action"], "foreign", "{step}");
        assert!(
            step["why"].as_str().unwrap().contains("hoist=shop/intl"),
            "{step}"
        );
    }
    let written = account.written();
    for write in [
        "CreateSecurityGroup",
        "CreateLoadBalancer",
        "CreateAutoScalingGroup",
        "ModifyAutoScalingGroup",
    ] {
        assert!(!written.contains(&String::from(write)), "{written:?}");
    }
    for write in account.writes() {
        let body = write["body"].to_string();
        assert!(
            !body.contains("theirs01"),
            "a write names a foreign resource: {write}"
        );
    }
    // What needs them waits, and says so.
    assert_eq!(step(region, "launch_configuration")["action"], "create");
    assert!(
        step(region, "launch_configuration")["why"].is_string(),
        "{region}"
    );
    assert!(written.contains(&String::from("CreateVpc")), "{written:?}");
}

#[test]
fn a_vpc_of_hoist_s_name_without_its_tag_is_used_and_nothing_added_to_it() {
    let account = Account::new("foreign-vpc");
    account.seed(
        "ap-singapore",
        "vpcs",
        json!([{ "VpcId": "vpc-theirs01", "VpcName": "shop-intl", "CidrBlock": "172.16.0.0/16", "TagSet": [] }]),
    );
    account.seed(
        "ap-singapore",
        "subnets",
        json!([{ "SubnetId": "subnet-theirs01", "VpcId": "vpc-theirs01", "Zone": "ap-singapore-1", "CidrBlock": "172.16.1.0/24" }]),
    );
    let (answer, code) = account.run(&["plan", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    let region = &answer["plan"][0];
    assert_eq!(step(region, "vpc")["action"], "ok");
    assert_eq!(step(region, "vpc")["id"], "vpc-theirs01");
    assert_eq!(actions(region)[1..3], ["subnet ok", "subnet manual"]);
    account.run(&["apply", "--region", "intl"], &[]);
    let written = account.written();
    assert!(!written.contains(&String::from("CreateVpc")), "{written:?}");
    assert!(
        !written.contains(&String::from("CreateSubnet")),
        "{written:?}"
    );
}

#[test]
fn drift_of_hoist_s_own_resources_is_updated_and_nothing_else_written() {
    let account = Account::new("drift");
    account.run(&["apply", "--region", "intl"], &[]);
    account.edit("max = 6", "max = 8");
    account.edit("health_check = \"/readyz\"", "health_check = \"/healthz\"");
    let (answer, _) = account.run(&["plan", "--region", "intl"], &[]);
    let region = &answer["plan"][0];
    assert_eq!(step(region, "scaling_group")["action"], "update");
    assert_eq!(
        step(region, "scaling_group")["changes"],
        json!([{ "field": "max", "now": "6", "want": "8" }])
    );
    assert_eq!(step(region, "listener")["action"], "update");
    account.forget();
    let (answer, code) = account.run(&["apply", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(
        account.written(),
        ["ModifyListener", "ModifyAutoScalingGroup"]
    );
    let modify = &account.writes()[1];
    assert_eq!(
        modify["body"],
        json!({ "AutoScalingGroupId": step(region, "scaling_group")["id"], "MaxSize": 8 })
    );
    assert_eq!(actions(&answer["applied"][0]), all("ok"));
}

#[test]
fn what_the_file_no_longer_wants_is_reported_and_never_deleted() {
    let account = Account::new("unwanted");
    account.run(&["apply", "--region", "intl"], &[]);
    account.edit(
        "[[region.ingress]]\nport = 22\nfrom = \"10.0.0.0/8\"\n\n[[region]]",
        "[[region]]",
    );
    account.edit(
        "zones = [\"ap-singapore-1\", \"ap-singapore-2\"]",
        "zones = [\"ap-singapore-1\"]",
    );
    account.forget();
    let (answer, code) = account.run(&["apply", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    let region = &answer["applied"][0];
    let deletes: Vec<_> = region["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|step| step["action"] == "delete")
        .map(|step| {
            format!(
                "{} {}",
                step["resource"].as_str().unwrap(),
                step["name"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        deletes,
        [
            "subnet ap-singapore-2",
            "rule ingress tcp 22 10.0.0.0/8 accept"
        ],
        "{region}"
    );
    // The scaling group's subnets follow the file; nothing is deleted.
    assert_eq!(account.written(), ["ModifyAutoScalingGroup"]);
}

/// ADR 0007: two applies at once can make a resource twice. Which of the two
/// is in use is a person's to say, so neither is written, nor anything in it.
#[test]
fn a_resource_made_twice_is_reported_by_each_id_and_neither_is_written() {
    let account = applied("twice");
    let mut made = Value::Null;
    account.state(|state| made = state.clone());
    // Each kind, the id it is known by, and what `apply` would make again in
    // the first of the two, were it taken for the one in use.
    for (resource, kind, id, within) in [
        ("postgres", "databases", "DBInstanceId", None),
        (
            "load_balancer",
            "balancers",
            "LoadBalancerId",
            Some("listeners"),
        ),
        ("vpc", "vpcs", "VpcId", Some("subnets")),
        ("security_group", "groups", "SecurityGroupId", Some("rules")),
    ] {
        let mut ids = Vec::new();
        account.state(|state| {
            *state = made.clone();
            let region = &mut state["regions"]["ap-singapore"];
            let mut second = region[kind][0].clone();
            second[id] = json!("made-twice");
            ids = vec![region[kind][0][id].clone(), second[id].clone()];
            region[kind].as_array_mut().unwrap().push(second);
            if let Some(within) = within {
                region[within] = json!([]);
            }
        });
        account.forget();
        let (planned, code) = account.run(&["plan", "--region", "intl"], &[]);
        assert_eq!(code, 0, "{planned}");
        let (applied, code) = account.run(&["apply", "--region", "intl"], &[]);
        assert_eq!(code, 0, "{applied}");
        assert!(account.writes().is_empty(), "{:?}", account.writes());
        for region in [&planned["plan"][0], &applied["applied"][0]] {
            let steps = region["steps"].as_array().unwrap().iter();
            let twice: Vec<_> = steps.filter(|step| step["resource"] == resource).collect();
            let reported: Vec<_> = twice.iter().map(|step| step["id"].clone()).collect();
            assert_eq!(reported, ids, "{region}");
            for step in twice {
                assert_eq!(step["action"], "manual", "{step}");
                let why = step["why"].as_str().unwrap();
                assert!(why.contains("hoist=shop/intl"), "{why}");
            }
        }
    }
}

#[test]
fn without_credentials_plan_is_refused_naming_them_and_exits_9() {
    let account = Account::new("credentials");
    let (answer, code) = account.run(&["plan"], &[("TENCENTCLOUD_SECRET_KEY", "")]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("credentials"), 9),
        "{answer}"
    );
    let fix = answer["faults"][0]["fix"].as_str().unwrap();
    assert!(fix.contains("optokens env"), "{fix}");
    assert!(account.calls().is_empty());
}

#[test]
fn a_call_the_cloud_refuses_is_named_with_its_fix_and_exits_10() {
    let account = Account::new("unauthorized");
    let (answer, code) = account.run(&["plan"], &[("FAKE_CURL_FAULT", "unauthorized")]);
    assert_eq!(code, 10, "{answer}");
    let faults = answer["faults"].as_array().unwrap();
    assert_eq!(faults.len(), 2, "one per region: {answer}");
    let message = faults[0]["message"].as_str().unwrap();
    assert!(
        message.starts_with("region intl: DescribeVpcs: UnauthorizedOperation"),
        "{message}"
    );
    assert!(
        faults[0]["fix"].as_str().unwrap().contains("CAM"),
        "{answer}"
    );
}

#[test]
fn a_write_the_cloud_refuses_stops_apply_and_exits_10() {
    let account = Account::new("refused");
    let (answer, code) = account.run(
        &["apply", "--region", "intl"],
        &[("FAKE_CURL_FAULT", "refused")],
    );
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("cloud"), 10),
        "{answer}"
    );
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("CreateVpc: InvalidParameterValue"),
        "{answer}"
    );
    assert_eq!(account.written(), ["CreateVpc"]);
}

#[test]
fn a_bucket_the_cloud_refuses_is_named_with_what_cos_said() {
    let account = applied("bucket-refused");
    account.state(|state| state["buckets"] = json!({}));
    let (answer, code) = account.run(
        &["apply", "--region", "intl"],
        &[("FAKE_CURL_FAULT", "refused")],
    );
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("cloud"), 10),
        "{answer}"
    );
    let message = answer["error"].as_str().unwrap();
    assert!(
        message.contains("PutBucket: InvalidBucketName")
            && message.contains("The bucket name is not valid."),
        "{message}"
    );
}

#[test]
fn a_cloud_out_of_reach_is_a_tool_fault_and_exits_11() {
    let account = Account::new("unreachable");
    let (answer, code) = account.run(
        &["plan", "--region", "intl"],
        &[("FAKE_CURL_FAULT", "unreachable")],
    );
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("tool"), 11),
        "{answer}"
    );
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("Could not resolve host"),
        "{answer}"
    );
}

#[test]
fn no_postgres_is_made_while_its_password_cannot_be_kept() {
    let account = Account::new("password");
    let kept = || std::fs::read_to_string(account.dir.join("optokens.json")).ok();
    // 1Password out of reach at the read, then only at the write.
    for (fault, said, writes) in [
        ("offline", "vault_failed", "CreateVpc shop-intl"),
        ("staged", "not pushed to 1Password", "CreateListener"),
    ] {
        let (answer, code) = account.run(
            &["apply", "--region", "intl"],
            &[("FAKE_OPTOKENS_FAULT", fault)],
        );
        assert_eq!(
            (answer["faults"][0]["code"].as_str(), code),
            (Some("tool"), 11),
            "{answer}"
        );
        let message = answer["error"].as_str().unwrap();
        assert!(message.contains(said), "{message}");
        assert!(
            message.contains(&format!("written before it: {writes}")),
            "{message}"
        );
        assert!(!account.written().contains(&String::from("CreateInstances")));
        // Not read is not missing: none is made while one may be kept.
        assert_eq!(kept().is_some(), fault == "staged");
    }
    let staged = kept();
    // Applied again once optokens reaches 1Password, it goes on from there:
    // the Postgres is made, and the cloud's answer lost.
    account.forget();
    let lost = [("FAKE_CURL_FAULT", "lost")];
    let (answer, code) = account.run(&["apply", "--region", "intl"], &lost);
    assert_eq!(code, 11, "{answer}");
    let fix = answer["faults"][0]["fix"].as_str().unwrap();
    assert!(fix.contains("run `hoist plan` until it shows"), "{fix}");
    assert_eq!(account.written(), ["CreateInstances"]);
    let password = |account: &Account| {
        let made = account.writes().into_iter();
        let mut made = made.filter(|write| write["action"] == "CreateInstances");
        made.next().unwrap()["body"]["AdminPassword"].clone()
    };
    let first = password(&account);
    // Run again while the cloud does not show the Postgres it made: the
    // second takes the password kept, which is never written over.
    account.seed("ap-singapore", "databases", json!([]));
    account.forget();
    let (answer, code) = account.run(&["apply", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(account.written(), ["CreateInstances", "PUT"]);
    assert_eq!(password(&account), first);
    assert_eq!(kept(), staged);
    assert!(staged.unwrap().contains(first.as_str().unwrap()));
}

#[test]
fn a_region_not_in_the_file_is_refused_naming_those_that_are() {
    let account = Account::new("region");
    let (answer, code) = account.run(&["plan", "--region", "eu"], &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("usage"), 2),
        "{answer}"
    );
    assert!(
        answer["faults"][0]["fix"]
            .as_str()
            .unwrap()
            .contains("intl, cn"),
        "{answer}"
    );
}

/// The token the tests give hoist: what no answer may show.
const TOKEN: &str = "ops_standin-token-never-shown";

/// The startup script `CreateLaunchConfiguration` or
/// `ModifyLaunchConfigurationAttributes` sent, decoded from base64.
fn sent_script(write: &Value) -> String {
    use base64::Engine;
    let text = write["body"]["UserData"].as_str().unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text)
        .unwrap();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn apply_puts_the_startup_script_in_the_launch_configuration_and_never_shows_the_token() {
    let account = Account::new("secrets");
    account.edit(
        "# DATABASE_URL = \"op://shop/postgres/url\"",
        "DATABASE_URL = \"op://shop/postgres/url\"",
    );
    let env = [("HOIST_OP_TOKEN", TOKEN)];
    let (answer, code) = account.run(&["apply", "--region", "intl"], &env);
    assert_eq!(code, 0, "{answer}");
    assert!(!answer.to_string().contains(TOKEN), "{answer}");
    let created = account
        .writes()
        .into_iter()
        .find(|w| w["action"] == "CreateLaunchConfiguration")
        .unwrap();
    let script = sent_script(&created);
    assert!(
        script.contains(&format!("# hoist-token: {TOKEN}\n")),
        "{script}"
    );
    assert!(
        script.contains("\"--env=DATABASE_URL=op://shop/postgres/url\" -- /opt/shop/shop"),
        "{script}"
    );

    // Planned again, it is as the file says; a new token is an update, shown
    // only as fingerprints.
    let (answer, _) = account.run(&["plan", "--region", "intl"], &env);
    assert_eq!(actions(&answer["plan"][0]), all("ok"));
    let rotated = [("HOIST_OP_TOKEN", "ops_rotated-token-never-shown")];
    let (answer, _) = account.run(&["plan", "--region", "intl"], &rotated);
    let configuration = step(&answer["plan"][0], "launch_configuration");
    assert_eq!(configuration["action"], "update", "{answer}");
    let change = &configuration["changes"][0];
    assert_eq!(change["field"], "user_data");
    assert!(
        change["now"].as_str().unwrap().starts_with("fnv1a:"),
        "{change}"
    );
    assert!(
        change["want"].as_str().unwrap().starts_with("fnv1a:"),
        "{change}"
    );
    assert!(!answer.to_string().contains("never-shown"), "{answer}");
    account.forget();
    let (answer, code) = account.run(&["apply", "--region", "intl"], &rotated);
    assert_eq!(code, 0, "{answer}");
    assert!(!answer.to_string().contains("never-shown"), "{answer}");
    let modified = &account.writes()[0];
    assert_eq!(modified["action"], "ModifyLaunchConfigurationAttributes");
    assert!(sent_script(modified).contains("# hoist-token: ops_rotated-token-never-shown\n"));
}

#[test]
fn a_file_that_names_secrets_is_not_planned_without_the_token() {
    let account = Account::new("secrets-token");
    account.edit(
        "# DATABASE_URL = \"op://shop/postgres/url\"",
        "DATABASE_URL = \"op://shop/postgres/url\"",
    );
    let (answer, code) = account.run(&["plan"], &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("credentials"), 9),
        "{answer}"
    );
    assert!(
        answer["faults"][0]["message"]
            .as_str()
            .unwrap()
            .contains("HOIST_OP_TOKEN")
    );
    assert!(account.calls().is_empty());
}

#[test]
fn secrets_check_needs_the_token_and_reads_nothing_without_it() {
    let account = Account::new("secrets-check");
    let (answer, code) = account.run(&["secrets", "check"], &[]);
    assert_eq!((answer, code), (json!({ "vault": "", "checked": [] }), 0));
    account.edit(
        "# DATABASE_URL = \"op://shop/postgres/url\"",
        "DATABASE_URL = \"op://shop/postgres/url\"",
    );
    let (answer, code) = account.run(&["secrets", "check"], &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("credentials"), 9),
        "{answer}"
    );
}

/// The account's file with a secret and `[migrate]`, its region `intl`
/// made by `apply`; the calls logged so far forgotten.
fn migratable(test: &str) -> Account {
    let account = Account::new(test);
    account.edit(
        "# DATABASE_URL = \"op://shop/postgres/url\"",
        "DATABASE_URL = \"op://shop/postgres/url\"\n\n[migrate]\nstore = \"DATABASE_URL\"\nargs = [\"doctor\", \"--quiet\"]",
    );
    let (answer, code) = account.run(&["apply", "--region", "intl"], &[("HOIST_OP_TOKEN", TOKEN)]);
    assert_eq!(code, 0, "{answer}");
    account.forget();
    account
}

impl Account {
    /// What the stand-in's TAT task prints, and its exit code.
    fn tat(&self, output: &str, exit: i64) {
        let path = self.dir.join("state.json");
        let mut state: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        state["tat_output"] = json!(output);
        state["tat_exit"] = json!(exit);
        std::fs::write(path, state.to_string()).unwrap();
    }

    /// The state of each instance the stand-in made outside a scaling group.
    fn instances(&self, location: &str) -> Vec<String> {
        let text = std::fs::read_to_string(self.dir.join("state.json")).unwrap();
        let state: Value = serde_json::from_str(&text).unwrap();
        state["regions"][location]["instances"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter(|instance| instance["AutoScalingGroupId"].is_null())
            .map(|instance| instance["InstanceState"].as_str().unwrap().to_owned())
            .collect()
    }
}

/// `text`, base64, decoded.
fn decoded(text: &Value) -> String {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text.as_str().unwrap())
        .unwrap();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn migrate_runs_on_a_one_off_instance_terminated_whether_it_passes_or_is_refused() {
    let account = migratable("migrate");
    account.tat("installed\n{\"before\": 3, \"after\": 5}\n", 0);
    let env = [("HOIST_OP_TOKEN", TOKEN)];
    let args = ["migrate", "--version", "v1.4.0", "--region", "intl"];
    let (answer, code) = account.run(&args, &env);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(
        answer,
        json!({"migrated": [{"region": "intl", "location": "ap-singapore",
            "version": "v1.4.0", "before": 3, "after": 5}]})
    );
    assert!(!answer.to_string().contains(TOKEN));
    assert_eq!(
        account.written(),
        ["RunInstances", "RunCommand", "TerminateInstances"]
    );
    assert_eq!(account.instances("ap-singapore"), ["TERMINATED"]);

    let writes = account.writes();
    let made = &writes[0]["body"];
    assert_eq!(made["InstanceName"], "shop-intl-migrate");
    assert_eq!(made["TagSpecification"][0]["Tags"][0]["Value"], "shop/intl");
    assert_eq!(made["ActionTimer"]["TimerAction"], "TerminateInstances");
    assert!(
        made["SecurityGroupIds"][0]
            .as_str()
            .unwrap()
            .starts_with("sg-")
    );
    assert!(
        made["VirtualPrivateCloud"]["SubnetId"]
            .as_str()
            .unwrap()
            .starts_with("subnet-")
    );
    let user_data = decoded(&made["UserData"]);
    assert!(
        user_data.contains(&format!("# hoist-token: {TOKEN}\n")),
        "{user_data}"
    );

    let command = decoded(&writes[1]["body"]["Content"]);
    assert!(
        command.contains("https://github.com/owner/shop/releases/download/v1.4.0/shop-x86_64-unknown-linux-gnu.tar.gz"),
        "{command}"
    );
    assert!(
        command.contains("\"--env=DATABASE_URL=op://shop/postgres/url\" -- /usr/local/bin/hoist migrate run --store DATABASE_URL -- \"$dir/shop\" 'doctor' '--quiet'"),
        "{command}"
    );
    assert!(!command.contains(TOKEN), "{command}");

    // A migration refused on the instance is passed on as hoist answered it there.
    let locked = r#"{"error": "another", "faults": [{"code": "locked", "message": "another hoist migrate holds the store's migration lock: this one ran nothing", "fix": "wait"}]}"#;
    account.tat(locked, 14);
    let (answer, code) = account.run(&args, &env);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("locked"), 14),
        "{answer}"
    );
    assert_eq!(account.instances("ap-singapore"), ["TERMINATED"; 2]);

    // A command that ends without hoist's answer is a tool fault naming what it printed.
    account.tat("curl: (22) The requested URL returned error: 404\n", 22);
    let (answer, code) = account.run(&args, &env);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("tool"), 11),
        "{answer}"
    );
    assert!(
        answer["error"].as_str().unwrap().contains("404"),
        "{answer}"
    );
    assert_eq!(account.instances("ap-singapore"), ["TERMINATED"; 3]);

    // A migration that ran, its instance not terminated, is no success:
    // the instance left running is named.
    account.tat("{\"before\": 3, \"after\": 5}\n", 0);
    let env = [("HOIST_OP_TOKEN", TOKEN), ("FAKE_CURL_FAULT", "terminate")];
    let (answer, code) = account.run(&args, &env);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("cloud"), 10),
        "{answer}"
    );
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("is not terminated"),
        "{answer}"
    );
    assert_eq!(
        account.instances("ap-singapore"),
        ["TERMINATED", "TERMINATED", "TERMINATED", "RUNNING"]
    );
}

#[test]
fn migrate_before_apply_or_without_migrate_makes_nothing() {
    let account = Account::new("migrate-early");
    let args = ["migrate", "--version", "v1.4.0", "--region", "intl"];
    let (answer, code) = account.run(&args, &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("invalid"), 5),
        "{answer}"
    );
    assert!(
        answer["error"].as_str().unwrap().contains("[migrate]"),
        "{answer}"
    );
    account.edit(
        "# DATABASE_URL = \"op://shop/postgres/url\"",
        "DATABASE_URL = \"op://shop/postgres/url\"\n\n[migrate]\nstore = \"DATABASE_URL\"\nargs = [\"doctor\"]",
    );
    let (answer, code) = account.run(&args, &[("HOIST_OP_TOKEN", TOKEN)]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("cloud"), 10),
        "{answer}"
    );
    assert!(
        answer["faults"][0]["fix"]
            .as_str()
            .unwrap()
            .contains("hoist apply"),
        "{answer}"
    );
    assert!(account.writes().is_empty(), "{:?}", account.writes());
    let (answer, code) = account.run(&["migrate", "--version", "v1;rm", "--region", "intl"], &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("usage"), 2),
        "{answer}"
    );
}

impl Account {
    /// Edits the stand-in's state.
    fn state(&self, edit: impl FnOnce(&mut Value)) {
        let path = self.dir.join("state.json");
        let mut state: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        edit(&mut state);
        std::fs::write(path, state.to_string()).unwrap();
    }

    /// `hoist status` of region `intl`.
    fn status(&self) -> Value {
        let (answer, code) = self.run(&["status", "--region", "intl"], &[]);
        assert_eq!(code, 0, "{answer}");
        answer["status"][0].clone()
    }

    /// `hoist release <version>` of region `intl`, no bake, and `more`.
    fn release(&self, version: &str, more: &[&str]) -> (Value, i32) {
        let mut args = vec!["release", version, "--region", "intl", "--bake", "0"];
        args.extend_from_slice(more);
        self.run(&args, &[])
    }
}

/// The template's account, its region `intl` made by `apply`; the calls
/// logged so far forgotten.
fn applied(test: &str) -> Account {
    let account = Account::new(test);
    let (answer, code) = account.run(&["apply", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    account.forget();
    account
}

/// Each instance of a status, as `release state healthy`.
fn fleet(status: &Value) -> Vec<String> {
    status["instances"]
        .as_array()
        .unwrap()
        .iter()
        .map(|instance| {
            format!(
                "{} {} {}",
                instance["release"].as_str().unwrap_or("none"),
                instance["state"].as_str().unwrap(),
                instance["healthy"]
            )
        })
        .collect()
}

#[test]
fn release_replaces_each_instance_a_batch_at_a_time_and_rollback_the_same_way_back() {
    let account = applied("release");
    let (answer, code) = account.release("v1.4.0", &[]);
    assert_eq!(code, 0, "{answer}");
    let region = &answer["released"][0];
    assert_eq!(
        (&region["version"], &region["from"]),
        (&json!("v1.4.0"), &Value::Null)
    );
    let batches = region["batches"].as_array().unwrap();
    assert_eq!(batches.len(), 2, "{region}");
    for batch in batches {
        assert_eq!(batch["added"].as_array().unwrap().len(), 1, "{batch}");
        assert_eq!(batch["removed"].as_array().unwrap().len(), 1, "{batch}");
        // The TCP listener counts no HTTP answers: unmeasured, never passed.
        assert_eq!(batch["errors"], json!({"check": "unmeasured"}));
    }
    let batch = [
        "ScaleOutInstances",
        "DeregisterTargets",
        "RunCommand",
        "RemoveInstances",
    ];
    let mut writes = vec!["ModifyLaunchConfigurationAttributes"];
    writes.extend(batch);
    writes.extend(batch);
    assert_eq!(account.written(), writes);
    let set = &account.writes()[0]["body"];
    assert_eq!(
        set["InstanceTags"],
        json!([{"Key": "hoist", "Value": "shop/intl"}, {"Key": "hoist-release", "Value": "v1.4.0"}])
    );
    assert!(
        decoded(&set["UserData"]).contains("/releases/download/v1.4.0/shop-x86_64"),
        "the startup script fetches the release"
    );
    // Each old instance is out of the load balancer before its service is
    // stopped, and stopped before it is removed.
    let stop = &account.writes()[3]["body"];
    assert!(decoded(&stop["Content"]).contains("systemctl stop shop.service"));
    let status = account.status();
    assert_eq!(
        (&status["release"], &status["previous"]),
        (&json!("v1.4.0"), &Value::Null)
    );
    assert_eq!(fleet(&status), ["v1.4.0 IN_SERVICE true"; 2]);

    account.forget();
    let (answer, code) = account.release("v1.4.0", &[]);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(answer["released"][0]["batches"], json!([]));
    // apply keeps the release the launch configuration names.
    let (answer, code) = account.run(&["apply", "--region", "intl"], &[]);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(account.written(), Vec::<String>::new());

    // rollback rolls the release before back on.
    let (answer, code) = account.release("v1.5.0", &[]);
    assert_eq!(code, 0, "{answer}");
    let args = ["rollback", "--region", "intl", "--bake", "0"];
    let (answer, code) = account.run(&args, &[]);
    assert_eq!(code, 0, "{answer}");
    let region = &answer["released"][0];
    assert_eq!(
        (&region["version"], &region["from"]),
        (&json!("v1.4.0"), &json!("v1.5.0"))
    );
    assert_eq!(region["batches"].as_array().unwrap().len(), 2, "{region}");
    let status = account.status();
    assert_eq!(fleet(&status), ["v1.4.0 IN_SERVICE true"; 2]);
    assert_eq!(status["previous"], "v1.5.0");
}

#[test]
fn release_runs_the_migration_first() {
    let account = migratable("release-migrate");
    account.tat("{\"before\": 3, \"after\": 5}\n", 0);
    let args = ["release", "v1.4.0", "--region", "intl", "--bake", "0"];
    let (answer, code) = account.run(&args, &[("HOIST_OP_TOKEN", TOKEN)]);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(
        answer["released"][0]["migrated"],
        json!({"before": 3, "after": 5})
    );
    let written = account.written();
    assert_eq!(
        written[..4],
        [
            "RunInstances",
            "RunCommand",
            "TerminateInstances",
            "ModifyLaunchConfigurationAttributes"
        ]
    );
}

#[test]
fn an_instance_whose_service_does_not_stop_is_kept_and_the_release_run_again_goes_on() {
    let account = applied("release-undrained");
    account.tat("", 1);
    let (answer, code) = account.release("v1", &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("tool"), 11),
        "{answer}"
    );
    let message = answer["error"].as_str().unwrap();
    assert!(message.contains("exit 1"), "{message}");
    assert!(message.contains("still in the group"), "{message}");
    let written = account.written();
    assert_eq!(written.last().unwrap(), "RunCommand", "{written:?}");
    assert!(!written.contains(&String::from("RemoveInstances")));

    account.tat("", 0);
    let (answer, code) = account.release("v1", &[]);
    assert_eq!(code, 0, "{answer}");
    let running = fleet(&account.status());
    assert!(
        running.iter().all(|one| one == "v1 IN_SERVICE true"),
        "{running:?}"
    );
}

#[test]
fn a_release_not_ready_in_time_or_over_its_5xx_bound_is_rolled_back() {
    let account = applied("release-fails");
    let (answer, code) = account.release("v1", &["--batch", "2"]);
    assert_eq!(code, 0, "{answer}");
    account.state(|state| state["unready"] = json!(["v2"]));
    account.forget();
    let (answer, code) = account.release("v2", &["--ready-timeout", "0"]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("rolled_back"), 17),
        "{answer}"
    );
    let message = answer["error"].as_str().unwrap();
    assert!(
        message.contains("did not pass the load balancer's check"),
        "{message}"
    );
    assert!(message.contains("back on v1"), "{message}");
    let status = account.status();
    assert_eq!(
        (&status["release"], &status["previous"]),
        (&json!("v1"), &json!("v2"))
    );
    // The instance that never served is gone, and no old one was touched.
    assert_eq!(fleet(&status), ["v1 IN_SERVICE true"; 2]);
    assert_eq!(
        account.written(),
        [
            "ModifyLaunchConfigurationAttributes",
            "ScaleOutInstances",
            "RemoveInstances",
            "ModifyLaunchConfigurationAttributes"
        ]
    );

    // A layer-7 listener, whose 5xx the load balancer counts: 2.5%.
    account.state(|state| {
        state["regions"]["ap-singapore"]["listeners"][0]["Protocol"] = json!("HTTP");
        state["monitor"] = json!({"ClbHttp5xx": [30, 20], "TotalReq": [1000, 1000]});
    });
    let (answer, code) = account.release("v3", &["--max-5xx", "5", "--batch", "2"]);
    assert_eq!(code, 0, "{answer}");
    assert_eq!(
        answer["released"][0]["batches"][0]["errors"],
        json!({"check": "measured", "errors": 50, "requests": 2000})
    );

    let (answer, code) = account.release("v4", &["--max-5xx", "1"]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("rolled_back"), 17),
        "{answer}"
    );
    let message = answer["error"].as_str().unwrap();
    assert!(
        message.contains("50 5xx of 2000 requests, over 1%"),
        "{message}"
    );
    let status = account.status();
    assert_eq!(
        (&status["release"], &status["previous"]),
        (&json!("v3"), &json!("v4"))
    );
    assert_eq!(fleet(&status), ["v3 IN_SERVICE true"; 2]);
}

#[test]
fn an_instance_whose_service_does_not_stop_stays_in_the_group_until_the_release_runs_again() {
    let account = applied("release-stop");
    account.tat("", 1);
    let (answer, code) = account.release("v1", &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("tool"), 11),
        "{answer}"
    );
    let message = answer["error"].as_str().unwrap();
    assert!(message.contains("exit 1"), "{message}");
    assert!(message.contains("still in the group"), "{message}");
    assert_eq!(
        account.written(),
        [
            "ModifyLaunchConfigurationAttributes",
            "ScaleOutInstances",
            "DeregisterTargets",
            "RunCommand"
        ]
    );

    // Run again, it goes on from there.
    account.tat("", 0);
    let (answer, code) = account.release("v1", &[]);
    assert_eq!(code, 0, "{answer}");
    let status = account.status();
    for instance in fleet(&status) {
        assert_eq!(instance, "v1 IN_SERVICE true");
    }
}

#[test]
fn with_no_release_before_there_is_nothing_to_roll_back_to() {
    let account = applied("rollback-none");
    let (answer, code) = account.run(&["rollback", "--region", "intl"], &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("no_release"), 19),
        "{answer}"
    );
    // The first release that fails has nothing to go back to.
    account.state(|state| state["unready"] = json!(["v1"]));
    let (answer, code) = account.release("v1", &["--ready-timeout", "0"]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("stuck"), 18),
        "{answer}"
    );
    assert!(
        answer["error"]
            .as_str()
            .unwrap()
            .contains("no release before it"),
        "{answer}"
    );
    // The instance that never served is removed; the old ones run on.
    assert_eq!(fleet(&account.status()), ["none IN_SERVICE false"; 2]);
}

#[test]
fn release_before_apply_a_bad_version_or_a_batch_too_big_rolls_nothing() {
    let account = Account::new("release-early");
    let (answer, code) = account.release("v1", &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("cloud"), 10),
        "{answer}"
    );
    assert!(
        answer["faults"][0]["fix"]
            .as_str()
            .unwrap()
            .contains("apply")
    );
    let account = applied("release-refused");
    let (answer, code) = account.release("v1;rm", &[]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("usage"), 2)
    );
    // desired 2, max 6: room for a batch of 4, not 5.
    let (answer, code) = account.release("v1", &["--batch", "5"]);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("invalid"), 5),
        "{answer}"
    );
    assert_eq!(account.written(), Vec::<String>::new());
}
