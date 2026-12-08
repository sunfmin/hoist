//! `cloud::plan` at its seam: what it decides of what a region holds.

use hoist_core::{
    cloud::{self, Action, Bucket, Kind, Listener, LoadBalancer, Next, Seen, Tag},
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

/// The actions of the steps of `kind` the plan of `seen`, in `intl`, takes.
fn actions(seen: &Seen, kind: Kind) -> Vec<Action> {
    let config = shop();
    cloud::plan("shop", &config.binary, &config.regions[0], seen, "")
        .into_iter()
        .filter(|planned| planned.step.resource == kind)
        .map(|planned| planned.step.action)
        .collect()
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
    for (tags, action) in [
        (vec![tag("intl")], Action::Ok),
        (vec![], Action::Foreign),
        (vec![tag("cn")], Action::Foreign),
    ] {
        let seen = Seen {
            bucket: Bucket::Found(tags.clone()),
            ..Seen::default()
        };
        assert_eq!(actions(&seen, Kind::Bucket), [action], "{tags:?}");
    }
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
