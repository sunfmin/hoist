//! `hoist.toml`'s reader, at its seam: `config::parse` and the template.

use hoist_core::{
    Refusal,
    config::{self, Cloud},
};

/// The codes of `text`'s faults, in order; empty when it parses.
fn codes(text: &str) -> Vec<Refusal> {
    match config::parse(text) {
        Ok(_) => Vec::new(),
        Err(faults) => faults.into_iter().map(|fault| fault.code).collect(),
    }
}

/// The template for `shop`, with `from` replaced by `to` once.
fn edited(from: &str, to: &str) -> String {
    let text = config::template("shop");
    assert!(text.contains(from), "the template holds {from:?}");
    text.replacen(from, to, 1)
}

#[test]
fn the_template_parses_as_written() {
    let config = config::parse(&config::template("shop")).unwrap();
    assert_eq!(config.service, "shop");
    let names: Vec<_> = config.regions.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["intl", "cn"]);
    assert_eq!(config.regions[0].cloud, Cloud::TencentcloudIntl);
    assert_eq!(config.regions[1].cloud, Cloud::TencentcloudCn);
    assert_eq!(config.regions[0].load_balancer.health_check, "/readyz");
    let scaling = config.regions[0].scaling;
    assert_eq!((scaling.min(), scaling.desired(), scaling.max()), (2, 2, 6));
    assert_eq!(config.regions[1].bucket.name, "shop-cn");
}

#[test]
fn a_binary_token_must_be_a_variable_of_secrets_env() {
    let token = "# token = \"GITHUB_TOKEN\"";
    let faults = config::parse(&edited(token, "token = \"GITHUB_TOKEN\"")).unwrap_err();
    assert_eq!(faults.len(), 1);
    assert_eq!(faults[0].code, Refusal::Invalid);
    assert!(
        faults[0].message.contains("binary.token"),
        "{}",
        faults[0].message
    );
    let text = edited(token, "token = \"GITHUB_TOKEN\"").replacen(
        "# DATABASE_URL = \"op://shop/postgres/url\"",
        "GITHUB_TOKEN = \"op://shop/github/token\"",
        1,
    );
    let config = config::parse(&text).unwrap();
    let config::Binary::GithubRelease { token, .. } = config.binary;
    assert_eq!(token.as_deref(), Some("GITHUB_TOKEN"));
}

#[test]
fn text_that_is_not_toml_or_not_the_format_s_is_one_malformed_fault() {
    // Each case, and the key its fault names, if it names one.
    let cases = [
        ("not TOML", String::from("version = = 1"), None),
        (
            "a missing key",
            edited("image = \"img-ubuntu-22.04\"\n", ""),
            None,
        ),
        (
            "a value of the wrong type",
            edited("min = 2", "min = \"two\""),
            None,
        ),
        ("a negative count", edited("min = 2", "min = -1"), None),
        (
            "an unknown cloud",
            edited("cloud = \"tencentcloud-cn\"", "cloud = \"aws\""),
            None,
        ),
        (
            "an unknown key",
            edited("port = 8080", "port = 8080\nportt = 1"),
            Some("portt"),
        ),
    ];
    for (case, text, named) in cases {
        let faults = config::parse(&text).unwrap_err();
        let codes: Vec<_> = faults.iter().map(|fault| fault.code).collect();
        assert_eq!(codes, [Refusal::Malformed], "{case}");
        if let Some(key) = named {
            assert!(
                faults[0].message.contains(key),
                "{case}: {}",
                faults[0].message
            );
            assert!(faults[0].fix.contains("hoist help formats"), "{case}");
        }
    }
}

#[test]
fn ingress_may_be_left_out() {
    let text = edited("[[region.ingress]]\nport = 22\nfrom = \"10.0.0.0/8\"\n", "");
    assert_eq!(codes(&text), []);
}

#[test]
fn an_unknown_version_is_invalid() {
    assert_eq!(
        codes(&edited("version = 1", "version = 2")),
        [Refusal::Invalid]
    );
}

#[test]
fn a_service_name_that_is_not_a_name_is_invalid() {
    for name in ["Shop", "1shop", "shop_x", ""] {
        let text = edited("name = \"shop\"", &format!("name = \"{name}\""));
        assert_eq!(codes(&text), [Refusal::Invalid], "{name:?}");
    }
    let long = "a".repeat(config::NAME_MAX + 1);
    let text = edited("name = \"shop\"", &format!("name = \"{long}\""));
    assert_eq!(codes(&text), [Refusal::Invalid]);
    let longest = "a".repeat(config::NAME_MAX);
    let text = edited("name = \"shop\"", &format!("name = \"{longest}\""));
    assert_eq!(codes(&text), []);
}

#[test]
fn scaling_out_of_order_is_invalid() {
    // desired under min
    assert_eq!(
        codes(&edited("desired = 2", "desired = 1")),
        [Refusal::Invalid]
    );
    // desired over max
    assert_eq!(
        codes(&edited("desired = 2", "desired = 7")),
        [Refusal::Invalid]
    );
    // all zero: max under 1
    let text = edited(
        "min = 2\ndesired = 2\nmax = 6",
        "min = 0\ndesired = 0\nmax = 0",
    );
    assert_eq!(codes(&text), [Refusal::Invalid]);
    // all equal is in order
    let text = edited(
        "min = 2\ndesired = 2\nmax = 6",
        "min = 3\ndesired = 3\nmax = 3",
    );
    assert_eq!(codes(&text), []);
}

#[test]
fn a_region_named_twice_is_invalid() {
    let text = edited("name = \"cn\"", "name = \"intl\"");
    let faults = config::parse(&text).unwrap_err();
    assert_eq!(faults.len(), 1);
    assert!(
        faults[0].message.contains("named twice"),
        "{}",
        faults[0].message
    );
}

#[test]
fn a_file_without_regions_is_invalid() {
    let text = config::template("shop");
    let cut = text.find("# One table per region").unwrap();
    let text = text[..cut].replacen("version = 1", "version = 1\nregion = []", 1);
    assert_eq!(codes(&text), [Refusal::Invalid]);
}

#[test]
fn a_health_check_that_is_not_a_path_is_invalid() {
    let text = edited("health_check = \"/readyz\"", "health_check = \"readyz\"");
    assert_eq!(codes(&text), [Refusal::Invalid]);
}

#[test]
fn storage_under_the_least_is_invalid() {
    let under = format!("storage_gb = {}", config::STORAGE_MIN - 1);
    assert_eq!(
        codes(&edited("storage_gb = 50", &under)),
        [Refusal::Invalid]
    );
    let least = format!("storage_gb = {}", config::STORAGE_MIN);
    assert_eq!(codes(&edited("storage_gb = 50", &least)), []);
}

#[test]
fn a_port_of_0_and_a_bad_cidr_and_no_zones_are_invalid() {
    assert_eq!(
        codes(&edited("port = 8080", "port = 0")),
        [Refusal::Invalid]
    );
    for from in [
        "10.0.0.0",
        "10.0.0/8",
        "10.0.0.0/33",
        "10.0.0.256/8",
        "a.b.c.d/8",
        "1.2.3.4.5/8",
    ] {
        let text = edited("from = \"10.0.0.0/8\"", &format!("from = \"{from}\""));
        assert_eq!(codes(&text), [Refusal::Invalid], "{from}");
    }
    let text = edited(
        "zones = [\"ap-shanghai-2\", \"ap-shanghai-4\"]",
        "zones = []",
    );
    assert_eq!(codes(&text), [Refusal::Invalid]);
}

#[test]
fn a_cidr_of_prefix_0_to_32_is_valid() {
    for from in ["0.0.0.0/0", "10.0.0.1/32"] {
        let text = edited("from = \"10.0.0.0/8\"", &format!("from = \"{from}\""));
        assert_eq!(codes(&text), [], "{from}");
    }
}

#[test]
fn a_postgres_spec_whose_counts_are_not_digits_alone_is_invalid() {
    for spec in ["+2C4G", "2C+4G", "C4G", "0C4G"] {
        let text = edited("spec = \"2C4G\"", &format!("spec = \"{spec}\""));
        assert_eq!(codes(&text), [Refusal::Invalid], "{spec}");
    }
}

#[test]
fn a_repo_that_is_not_owner_slash_name_is_invalid() {
    for repo in ["shop", "/shop", "owner/", "a/b/c"] {
        let text = edited("repo = \"owner/shop\"", &format!("repo = \"{repo}\""));
        assert_eq!(codes(&text), [Refusal::Invalid], "{repo}");
    }
}

#[test]
fn every_rule_broken_is_named_at_once() {
    let text = edited("version = 1", "version = 9");
    let text = text.replacen("desired = 2", "desired = 9", 1);
    let text = text.replacen("health_check = \"/readyz\"", "health_check = \"x\"", 1);
    let text = text.replacen("storage_gb = 50", "storage_gb = 1", 2);
    let faults = config::parse(&text).unwrap_err();
    assert_eq!(faults.len(), 5, "{faults:#?}");
    assert!(faults.iter().all(|fault| fault.code == Refusal::Invalid));
    assert!(faults.iter().all(|fault| !fault.fix.is_empty()));
}

#[test]
fn a_region_s_resource_name_may_be_as_long_as_the_cloud_takes() {
    let service = "a".repeat(15);
    let region = |length: usize| {
        let text = edited("name = \"shop\"", &format!("name = \"{service}\""));
        let name = "b".repeat(length);
        text.replacen("name = \"intl\"", &format!("name = \"{name}\""), 1)
    };
    let longest = config::RESOURCE_NAME_MAX - service.len() - 1;
    assert_eq!(codes(&region(longest)), []);
    assert_eq!(codes(&region(longest + 1)), [Refusal::Invalid]);
}

#[test]
fn binary_args_are_a_list_of_strings_the_unit_can_carry() {
    let args = "args = [\"serve\", \"--listen\", \"0.0.0.0:{port}\"]";
    let config = config::parse(&config::template("shop")).unwrap();
    assert_eq!(
        config.binary.args(),
        ["serve", "--listen", "0.0.0.0:8080"],
        "the template's args, `{{port}}` as binary.port"
    );
    for wrong in ["args = \"serve\"", "args = [1, 2]"] {
        let faults = config::parse(&edited(args, wrong)).unwrap_err();
        assert_eq!(faults.len(), 1, "{wrong}");
        assert_eq!(faults[0].code, Refusal::Malformed, "{wrong}");
        assert!(
            faults[0].message.contains("[binary]"),
            "{}",
            faults[0].message
        );
    }
    let faults = config::parse(&edited(args, "")).unwrap_err();
    assert_eq!(faults[0].code, Refusal::Malformed, "args is required");
    assert_eq!(codes(&edited(args, "args = []")), []);
    for arg in ["a\\\"b", "a\\\\b", "50%", "$HOME", "a\\nb", ";"] {
        let text = edited(args, &format!("args = [\"{arg}\"]"));
        let faults = config::parse(&text).unwrap_err();
        assert_eq!(faults.len(), 1, "{arg}");
        assert_eq!(faults[0].code, Refusal::Invalid, "{arg}");
        assert!(
            faults[0].message.contains("binary.args"),
            "{}",
            faults[0].message
        );
    }
}
