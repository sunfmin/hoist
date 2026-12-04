//! `hoist migrate`'s decisions, at their seam: `[migrate]`'s rules, the
//! cloud's time, and what the one-off instance's command answered.

use hoist_core::{
    Answer, Refusal,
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
}
