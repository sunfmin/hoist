//! `hoist release`'s decisions, at their seam: which release runs and ran
//! before, which instances are still to replace, and the 5xx ratio.

use hoist_core::{
    Refusal,
    cloud::Tag,
    release::{self, Errors, Member, Releases},
};

fn tag(key: &str, value: &str) -> Tag {
    Tag {
        key: String::from(key),
        value: String::from(value),
    }
}

fn releases(current: Option<&str>, previous: Option<&str>) -> Releases {
    Releases {
        current: current.map(String::from),
        previous: previous.map(String::from),
    }
}

#[test]
fn the_release_before_is_what_ran_unless_it_is_released_again() {
    let tags = [
        tag("hoist", "shop/intl"),
        tag(release::RELEASE_TAG, "v1"),
        tag(release::PREVIOUS_TAG, "v0"),
    ];
    let now = release::releases(&tags);
    assert_eq!(now, releases(Some("v1"), Some("v0")));
    assert_eq!(release::over(&now, "v2"), releases(Some("v2"), Some("v1")));
    // Released again (a release run on after a fault): the one before stays.
    assert_eq!(release::over(&now, "v1"), now);
    assert_eq!(
        release::over(&Releases::default(), "v1"),
        releases(Some("v1"), None)
    );
}

fn member(id: &str, release: Option<&str>, state: &str, healthy: bool) -> Member {
    Member {
        id: String::from(id),
        release: release.map(String::from),
        state: String::from(state),
        healthy,
    }
}

#[test]
fn stale_instances_are_those_of_another_release_not_leaving_already() {
    let members = [
        member("a", Some("v1"), "IN_SERVICE", true),
        member("b", Some("v2"), "IN_SERVICE", true),
        member("c", None, "IN_SERVICE", false),
        member("d", Some("v1"), "REMOVING", true),
    ];
    let stale: Vec<&str> = release::stale(&members, "v2")
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(stale, ["a", "c"]);
    let before = [String::from("a"), String::from("c")];
    let added: Vec<&str> = release::added(&members, &before)
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(added, ["b", "d"]);
    assert!(members[1].ready("v2"));
    assert!(!members[1].ready("v1"));
    assert!(!member("e", Some("v2"), "IN_SERVICE", false).ready("v2"));
    assert!(!member("f", Some("v2"), "PENDING", true).ready("v2"));
}

#[test]
fn a_5xx_ratio_is_judged_only_when_measured_over_enough_requests() {
    assert_eq!(release::errors(None), Errors::Unmeasured);
    assert_eq!(
        release::errors(Some((50, 99))),
        Errors::Quiet { requests: 99 }
    );
    // Exactly MIN_REQUESTS is enough to judge.
    assert_eq!(
        release::errors(Some((0, release::MIN_REQUESTS))),
        Errors::Measured {
            errors: 0,
            requests: release::MIN_REQUESTS
        }
    );
    let measured = release::errors(Some((10, 1000)));
    assert_eq!(
        measured,
        Errors::Measured {
            errors: 10,
            requests: 1000
        }
    );
    // 1% of 1000 is 10: at the bound is not over it.
    assert!(!release::too_many(measured, 1));
    assert!(release::too_many(release::errors(Some((11, 1000))), 1));
    assert!(release::too_many(measured, 0));
    assert!(!release::too_many(Errors::Unmeasured, 0));
    assert!(!release::too_many(Errors::Quiet { requests: 99 }, 0));
}

#[test]
fn a_batch_must_fit_within_the_group_s_max() {
    assert_eq!(release::too_big("intl", 4, 2, 6), None);
    let fault = release::too_big("intl", 5, 2, 6).unwrap();
    assert_eq!(fault.code, Refusal::Invalid);
    assert!(fault.fix.contains("at most 4"), "{}", fault.fix);
    assert!(release::too_big("intl", 0, 2, 6).is_some());
    assert!(release::too_big("intl", 1, 6, 6).is_some());
}
