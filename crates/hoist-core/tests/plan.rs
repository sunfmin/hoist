//! `cloud` at its seam: what `plan` decides of what a region holds, and the
//! fault of a call the cloud refused.

use hoist_core::{
    Refusal,
    cloud::{
        self, Action, AutoScalingGroup, Bucket, Class, Database, Kind, LaunchConfiguration,
        Listener, LoadBalancer, Next, Planned, Seen, Subnet, Tag, Vpc,
    },
    config::{self, Config},
};

/// The template for `shop`, parsed.
fn shop() -> Config {
    config::parse(&config::template("shop")).unwrap()
}

/// hoist's tag of `shop`'s region `region`.
fn tag(region: &str) -> Tag {
    Tag {
        key: String::from("hoist"),
        value: cloud::tag_value("shop", region),
    }
}

/// The steps of `kind` the plan of `seen`, in `intl`, takes.
fn steps(seen: &Seen, kind: Kind) -> Vec<Planned> {
    let config = shop();
    cloud::plan("shop", &config.binary, &config.regions[0], seen, "")
        .into_iter()
        .filter(|planned| planned.step.resource == kind)
        .collect()
}

/// The actions of `steps`.
fn actions(seen: &Seen, kind: Kind) -> Vec<Action> {
    let steps = steps(seen, kind);
    steps.into_iter().map(|p| p.step.action).collect()
}

/// hoist's VPC of `intl`.
fn vpc() -> Vpc {
    Vpc {
        vpc_id: String::from("vpc-1"),
        vpc_name: String::from("shop-intl"),
        cidr_block: String::from("10.0.0.0/16"),
        tag_set: Some(vec![tag("intl")]),
    }
}

#[test]
fn a_listener_on_another_port_or_protocol_is_deleted_and_hoist_s_made() {
    let config = shop();
    let port = u64::from(config.regions[0].load_balancer.port);
    let balancer = LoadBalancer {
        load_balancer_id: String::from("lb-1"),
        load_balancer_name: String::from("shop-intl"),
        status: 1,
        vpc_id: String::new(),
        tags: Some(vec![tag("intl")]),
    };
    for (listened, protocol) in [(port + 1, "TCP"), (port, "UDP")] {
        let seen = Seen {
            balancers: vec![balancer.clone()],
            listeners: vec![Listener {
                listener_id: String::from("lbl-1"),
                port: listened,
                protocol: String::from(protocol),
                health_check: None,
            }],
            ..Seen::default()
        };
        assert_eq!(
            actions(&seen, Kind::Listener),
            [Action::Delete, Action::Create],
            "{protocol} {listened}"
        );
    }
}

#[test]
fn a_bucket_of_hoist_s_name_is_hoist_s_only_by_its_tag() {
    for (bucket, action) in [
        (Bucket::Found(vec![tag("intl")]), Action::Ok),
        (Bucket::Found(vec![]), Action::Foreign),
        (Bucket::Found(vec![tag("cn")]), Action::Foreign),
        (Bucket::Forbidden, Action::Foreign),
    ] {
        let seen = Seen {
            bucket: bucket.clone(),
            ..Seen::default()
        };
        assert_eq!(actions(&seen, Kind::Bucket), [action], "{bucket:?}");
    }
}

#[test]
fn a_launch_configuration_without_hoist_s_tag_is_never_used_and_hoist_s_own_is_found_past_it() {
    let configuration = |id: &str, tags| LaunchConfiguration {
        launch_configuration_id: String::from(id),
        launch_configuration_name: String::from("shop-intl"),
        image_id: String::new(),
        instance_type: String::new(),
        instance_types: None,
        security_group_ids: None,
        user_data: None,
        tags,
        instance_tags: None,
    };
    let mut seen = Seen {
        configurations: vec![configuration("asc-theirs", None)],
        ..Seen::default()
    };
    let planned = steps(&seen, Kind::LaunchConfiguration);
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].step.action, Action::Foreign);
    assert!(planned[0].call.is_none());

    let ours = configuration("asc-ours", Some(vec![tag("intl")]));
    seen.configurations.push(ours);
    let planned = steps(&seen, Kind::LaunchConfiguration);
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].step.id.as_deref(), Some("asc-ours"));
}

/// ADR 0007: a resource is made twice only when both are hoist's, by name
/// and by tag.
#[test]
fn one_that_shares_only_hoist_s_name_or_only_its_tag_is_not_hoist_s_made_twice() {
    let untagged = Vpc {
        vpc_id: String::from("vpc-2"),
        tag_set: None,
        ..vpc()
    };
    let renamed = Vpc {
        vpc_id: String::from("vpc-2"),
        vpc_name: String::from("shop-intl-old"),
        ..vpc()
    };
    for other in [untagged, renamed] {
        let seen = Seen {
            vpcs: vec![other, vpc()],
            ..Seen::default()
        };
        let steps = steps(&seen, Kind::Vpc);
        let found: Vec<_> = steps
            .iter()
            .map(|p| (p.step.action, p.step.id.as_deref()))
            .collect();
        assert_eq!(found, [(Action::Ok, Some("vpc-1"))], "{:?}", seen.vpcs);
    }
}

#[test]
fn what_stands_in_another_vpc_is_left_to_a_person_to_move() {
    let seen = Seen {
        vpcs: vec![vpc()],
        balancers: vec![LoadBalancer {
            load_balancer_id: String::from("lb-1"),
            load_balancer_name: String::from("shop-intl"),
            status: 1,
            vpc_id: String::from("vpc-2"),
            tags: Some(vec![tag("intl")]),
        }],
        scaling_groups: vec![AutoScalingGroup {
            auto_scaling_group_id: String::from("asg-1"),
            auto_scaling_group_name: String::from("shop-intl"),
            launch_configuration_id: String::new(),
            min_size: 0,
            max_size: 0,
            desired_capacity: 0,
            vpc_id: String::from("vpc-2"),
            subnet_id_set: None,
            forward_load_balancer_set: None,
            tags: Some(vec![tag("intl")]),
        }],
        ..Seen::default()
    };
    for kind in [Kind::LoadBalancer, Kind::ScalingGroup] {
        let planned = steps(&seen, kind);
        assert_eq!(planned.len(), 1, "{kind:?}");
        let step = &planned[0].step;
        assert_eq!(step.action, Action::Manual, "{kind:?}");
        // The scaling group's sizes differ too, and are not written alone.
        assert!(planned[0].call.is_none(), "{kind:?}");
        let moved = step.changes.iter().find(|c| c.field == "vpc").unwrap();
        assert_eq!((&*moved.now, &*moved.want), ("vpc-2", "vpc-1"), "{kind:?}");
    }
}

#[test]
fn a_subnet_takes_the_first_free_24_of_the_vpc_and_none_once_every_one_is_taken() {
    let mut seen = Seen {
        vpcs: vec![vpc()],
        subnets: (0..=255)
            .map(|third| Subnet {
                subnet_id: format!("subnet-{third}"),
                vpc_id: String::from("vpc-1"),
                zone: String::from("another-zone"),
                cidr_block: format!("10.0.{third}.0/24"),
                tag_set: None,
            })
            .collect(),
        ..Seen::default()
    };
    let created = |seen: &Seen| {
        let mut planned = steps(seen, Kind::Subnet);
        planned.retain(|p| p.step.action == Action::Create);
        planned
    };
    let full = created(&seen);
    assert_eq!(full.len(), 2);
    for planned in &full {
        assert!(planned.call.is_none());
        let why = planned.step.why.as_deref().unwrap();
        assert!(why.contains("every /24 of 10.0.0.0/16 is taken"), "{why}");
    }

    // One freed: the first zone's subnet takes it, the second finds none.
    seen.subnets.remove(7);
    let freed = created(&seen);
    let call = format!("{:?}", freed[0].call.as_ref().unwrap());
    assert!(call.contains("10.0.7.0/24"), "{call}");
    assert!(freed[1].call.is_none());
}

#[test]
fn a_step_taken_that_the_cloud_does_not_show_is_waited_for_never_taken_twice() {
    let config = shop();
    // The cloud goes on showing nothing, whatever was made.
    let seen = Seen::default();
    let planned = cloud::plan("shop", &config.binary, &config.regions[0], &seen, "");
    let mut taken = Vec::new();
    while let Next::Take(item) = cloud::next(&planned, &taken) {
        let step = (item.step.resource, item.step.name);
        assert!(!taken.contains(&step), "{step:?} taken twice");
        taken.push(step);
    }
    assert!(taken.contains(&(Kind::Vpc, String::from("shop-intl"))));
    assert_eq!(cloud::next(&planned, &taken), Next::Wait);
}

#[test]
fn a_postgres_class_of_the_cores_or_the_memory_alone_is_not_sold() {
    // The template's spec is 2C4G: a class must match both.
    for (cores, memory) in [(2, 8192), (4, 4096)] {
        let seen = Seen {
            classes: vec![Class {
                code: String::from("pg-1"),
                cores,
                memory,
            }],
            ..Seen::default()
        };
        let planned = steps(&seen, Kind::Postgres);
        assert_eq!(planned.len(), 1);
        assert_eq!(planned[0].step.action, Action::Manual, "{cores}C{memory}");
        let why = planned[0].step.why.as_deref().unwrap();
        assert!(why.contains("sells no Postgres"), "{why}");
    }
}

#[test]
fn a_scaling_group_on_another_launch_configuration_is_moved_to_hoist_s() {
    let config = shop();
    let scaling = config.regions[0].scaling;
    let seen = Seen {
        configurations: vec![LaunchConfiguration {
            launch_configuration_id: String::from("asc-ours"),
            launch_configuration_name: String::from("shop-intl"),
            image_id: String::new(),
            instance_type: String::new(),
            instance_types: None,
            security_group_ids: None,
            user_data: None,
            tags: Some(vec![tag("intl")]),
            instance_tags: None,
        }],
        scaling_groups: vec![AutoScalingGroup {
            auto_scaling_group_id: String::from("asg-1"),
            auto_scaling_group_name: String::from("shop-intl"),
            launch_configuration_id: String::from("asc-old"),
            min_size: u64::from(scaling.min()),
            max_size: u64::from(scaling.max()),
            desired_capacity: u64::from(scaling.desired()),
            vpc_id: String::new(),
            subnet_id_set: None,
            forward_load_balancer_set: None,
            tags: Some(vec![tag("intl")]),
        }],
        ..Seen::default()
    };
    let planned = steps(&seen, Kind::ScalingGroup);
    assert_eq!(planned.len(), 1);
    let step = &planned[0].step;
    assert_eq!(step.action, Action::Update);
    let changed: Vec<_> = step
        .changes
        .iter()
        .map(|c| (c.field.as_str(), c.now.as_str(), c.want.as_str()))
        .collect();
    assert_eq!(changed, [("launch_configuration", "asc-old", "asc-ours")]);
    let call = format!("{:?}", planned[0].call.as_ref().unwrap());
    assert!(call.contains("LaunchConfigurationId"), "{call}");
    assert!(call.contains("asc-ours"), "{call}");
}

#[test]
fn hoist_s_postgres_as_the_file_wants_it_but_not_running_is_waited_for() {
    let config = shop();
    let postgres = &config.regions[0].postgres;
    let database = |status: &str| Database {
        id: String::from("postgres-1"),
        name: String::from("shop-intl"),
        status: String::from(status),
        version: postgres.version.clone(),
        cores: u64::from(postgres.cores),
        memory: u64::from(postgres.memory),
        storage: u64::from(postgres.storage_gb),
        tags: Some(vec![tag("intl")]),
    };
    for (status, action, why) in [
        ("running", Action::Ok, None),
        ("initing", Action::Pending, Some("its status is initing")),
    ] {
        let seen = Seen {
            databases: vec![database(status)],
            ..Seen::default()
        };
        let planned = steps(&seen, Kind::Postgres);
        assert_eq!(planned.len(), 1, "{status}");
        let step = &planned[0].step;
        assert_eq!(step.action, action, "{status}");
        assert_eq!(step.why.as_deref(), why, "{status}");
        assert!(step.changes.is_empty(), "{status}");
        assert!(planned[0].call.is_none(), "{status}");
    }
}

#[test]
fn hoist_s_postgres_unlike_the_file_is_left_to_a_person_and_never_resized() {
    let config = shop();
    let postgres = &config.regions[0].postgres;
    let seen = Seen {
        databases: vec![Database {
            id: String::from("postgres-1"),
            name: String::from("shop-intl"),
            status: String::from("running"),
            version: postgres.version.clone(),
            cores: u64::from(postgres.cores),
            memory: u64::from(postgres.memory),
            storage: u64::from(postgres.storage_gb) + 10,
            tags: Some(vec![tag("intl")]),
        }],
        ..Seen::default()
    };
    let planned = steps(&seen, Kind::Postgres);
    assert_eq!(planned.len(), 1);
    let step = &planned[0].step;
    assert_eq!(step.action, Action::Manual);
    let why = step.why.as_deref().unwrap();
    assert!(why.contains("does not resize or upgrade"), "{why}");
    let changed: Vec<_> = step.changes.iter().map(|c| c.field.as_str()).collect();
    assert_eq!(changed, ["storage_gb"]);
    assert!(planned[0].call.is_none());
}

#[test]
fn a_postgres_of_a_region_without_zones_is_to_be_made_and_no_call_is_planned() {
    let config = shop();
    let mut region = config.regions[0].clone();
    region.zones.clear();
    let planned: Vec<Planned> = cloud::plan("shop", &config.binary, &region, &Seen::default(), "")
        .into_iter()
        .filter(|planned| planned.step.resource == Kind::Postgres)
        .collect();
    assert_eq!(planned.len(), 1);
    // No zone to find a class in: never a class the cloud does not sell.
    assert_eq!(planned[0].step.action, Action::Create);
    assert!(planned[0].call.is_none());
}

#[test]
fn a_call_refused_for_its_signature_names_the_credentials_to_set() {
    let fault = cloud::refused(
        "intl",
        "DescribeVpcs",
        "AuthFailure.SecretIdNotFound",
        " no such key ",
    );
    assert_eq!(fault.code, Refusal::Cloud);
    assert_eq!(
        fault.message,
        "region intl: DescribeVpcs: AuthFailure.SecretIdNotFound: no such key"
    );
    assert!(fault.fix.contains(cloud::SECRET_ID), "{}", fault.fix);
    assert!(fault.fix.contains(cloud::SECRET_KEY), "{}", fault.fix);
}
