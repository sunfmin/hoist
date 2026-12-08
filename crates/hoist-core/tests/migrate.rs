//! `hoist migrate`'s decisions, at their seam: `[migrate]`'s rules, the
//! cloud's time, the one-off instance's place and body, and what its
//! command answered.

use hoist_core::{
    Answer, Refusal,
    cloud::{self, Api, Body, SecurityGroup, Seen, Subnet, Tag, Vpc},
    config::{self},
    migrate::{self, Versions},
};

/// The template for `shop`, a secret in `[secrets.env]` and `migrate`
/// after it.
fn with_migrate(migrate: &str) -> String {
    let example = "# DATABASE_URL = \"op://shop/postgres/url\"";
    let text = config::template("shop");
    assert!(text.contains(example));
    text.replacen(
        example,
        &format!("DATABASE_URL = \"op://shop/postgres/url\"\n\n[migrate]\n{migrate}"),
        1,
    )
}

#[test]
fn migrate_reads_its_store_and_args() {
    let text = with_migrate("store = \"DATABASE_URL\"\nargs = [\"doctor\"]");
    let migrate = config::parse(&text).unwrap().migrate.unwrap();
    assert_eq!(
        (migrate.store.as_str(), migrate.args),
        ("DATABASE_URL", vec![String::from("doctor")])
    );
    assert_eq!(
        config::parse(&config::template("shop")).unwrap().migrate,
        None
    );
}

#[test]
fn a_store_not_in_secrets_env_and_an_arg_with_a_quote_are_invalid() {
    let text = with_migrate("store = \"SHOP_DB\"\nargs = [\"it's\"]");
    let faults = config::parse(&text).unwrap_err();
    let codes: Vec<_> = faults.iter().map(|fault| fault.code).collect();
    assert_eq!(codes, [Refusal::Invalid, Refusal::Invalid], "{faults:#?}");
    assert!(faults[0].message.contains("SHOP_DB"));
}

#[test]
fn the_cloud_s_time_is_china_s() {
    assert_eq!(migrate::cloud_time(0), "1970-01-01 08:00:00");
    assert_eq!(migrate::cloud_time(1_796_400_000), "2026-12-05 00:00:00");
    assert_eq!(migrate::cloud_time(951_782_400), "2000-02-29 08:00:00");
}

#[test]
fn a_version_is_a_tag_without_a_shell_s_characters() {
    assert!(migrate::is_version("v1.4.0-rc.1+build"));
    for bad in ["", "v1;rm", "v1 2", "$(x)", "a/b"] {
        assert!(!migrate::is_version(bad), "{bad}");
    }
}

#[test]
fn what_the_command_answered_is_its_versions_its_faults_or_a_tool_fault() {
    let versions = Versions {
        before: 3,
        after: 5,
    };
    assert_eq!(
        migrate::answered(
            Some(Answer::Versions(versions)),
            "",
            "ended SUCCESS, exit 0"
        ),
        Ok(versions)
    );
    let faults = migrate::answered(None, "a\nb: 404\n", "ended FAILED, exit 22").unwrap_err();
    assert_eq!(faults[0].code, Refusal::Tool);
    assert!(
        faults[0].message.contains("exit 22"),
        "{}",
        faults[0].message
    );
    assert!(
        faults[0].message.contains("b: 404"),
        "{}",
        faults[0].message
    );
    let refused = Answer::refused(vec![migrate::locked()]);
    let faults = migrate::answered(Some(refused), "", "ended FAILED, exit 14").unwrap_err();
    assert_eq!(faults[0].code, Refusal::Locked);
    // A refusal that names no fault is no answer: the caller still gets one.
    let refused = Answer::refused(Vec::new());
    let faults = migrate::answered(Some(refused), "", "ended FAILED, exit 1").unwrap_err();
    let codes: Vec<_> = faults.iter().map(|fault| fault.code).collect();
    assert_eq!(codes, [Refusal::Tool]);
}

#[test]
fn with_a_token_the_migration_fetches_its_binary_through_the_api() {
    let text = with_migrate("store = \"DATABASE_URL\"\nargs = [\"migrate\"]")
        .replacen("port = 8080", "port = 8080\ntoken = \"GITHUB_TOKEN\"", 1)
        .replacen(
            "DATABASE_URL = ",
            "GITHUB_TOKEN = \"op://shop/github/token\"\nDATABASE_URL = ",
            1,
        );
    let config = config::parse(&text).unwrap();
    let command = migrate::command(&migrate::Run {
        service: "shop",
        binary: &config.binary,
        migrate: config.migrate.as_ref().unwrap(),
        env: config.secrets.env(),
        version: "v1.4.0",
        hoist: "0.2.0",
    });
    assert!(
        command.contains(&format!(
            "secrets run --token-url {} \"--env=GITHUB_TOKEN=op://shop/github/token\" -- sh -s -- \"$dir\" <<'FETCH'\n",
            cloud::USER_DATA_URL
        )),
        "{command}"
    );
    assert!(
        command.contains("printf 'Authorization: Bearer %s\\n' \"$GITHUB_TOKEN\""),
        "{command}"
    );
    assert!(
        command.contains("\"$api/assets/$id\" | tar -xz -C \"$1\" shop\nFETCH\nexec "),
        "{command}"
    );
    assert!(
        !command.contains("owner/shop/releases/download"),
        "{command}"
    );
}

/// A subnet `id` of VPC `vpc` in `zone`.
fn subnet(id: &str, vpc: &str, zone: &str) -> Subnet {
    Subnet {
        subnet_id: String::from(id),
        vpc_id: String::from(vpc),
        zone: String::from(zone),
        cidr_block: String::new(),
        tag_set: None,
    }
}

/// What `apply` made of `shop`'s region `intl`: its VPC and security group,
/// and `subnets`.
fn applied(subnets: Vec<Subnet>) -> Seen {
    let tags = Some(vec![Tag {
        key: String::from(cloud::TAG_KEY),
        value: cloud::tag_value("shop", "intl"),
    }]);
    Seen {
        vpcs: vec![Vpc {
            vpc_id: String::from("vpc-shop"),
            vpc_name: String::from("shop-intl"),
            cidr_block: String::new(),
            tag_set: tags.clone(),
        }],
        groups: vec![SecurityGroup {
            security_group_id: String::from("sg-shop"),
            security_group_name: String::from("shop-intl"),
            tag_set: tags,
        }],
        subnets,
        ..Seen::default()
    }
}

#[test]
fn the_one_off_instance_is_placed_in_a_subnet_of_hoist_s_vpc_in_a_zone_of_the_region() {
    let config = config::parse(&config::template("shop")).unwrap();
    let region = &config.regions[0];
    let zone = region.zones[0].as_str();
    let seen = applied(vec![
        subnet("subnet-other-vpc", "vpc-other", zone),
        subnet("subnet-other-zone", "vpc-shop", "ap-elsewhere-1"),
        subnet("subnet-shop", "vpc-shop", zone),
    ]);
    let place = migrate::place("shop", region, &seen).unwrap();
    assert_eq!(
        place,
        migrate::Place {
            vpc: "vpc-shop",
            subnet: "subnet-shop",
            zone,
            group: "sg-shop",
        }
    );

    let body = migrate::run_instances(&migrate::OneOff {
        service: "shop",
        region,
        place: &place,
        user_data: "",
        terminate_at: "2026-12-05 00:00:00",
    });
    let Body::Object(fields) = body else {
        panic!("{body:?}")
    };
    assert_eq!(fields["InstanceName"], Body::text("shop-intl-migrate"));

    let none = applied(vec![subnet(
        "subnet-other-zone",
        "vpc-shop",
        "ap-elsewhere-1",
    )]);
    assert_eq!(
        migrate::place("shop", region, &none).unwrap_err().code,
        Refusal::Cloud
    );
}

#[test]
fn each_api_is_called_at_its_service_s_version() {
    for (api, version) in [
        (Api::RunCommand, "2020-10-28"),
        (Api::DescribeInvocationTasks, "2020-10-28"),
        (Api::DescribeAutomationAgentStatus, "2020-10-28"),
        (Api::RunInstances, "2017-03-12"),
        (Api::GetUserAppId, "2019-01-16"),
    ] {
        assert_eq!(api.version(), version, "{api:?}");
    }
}
