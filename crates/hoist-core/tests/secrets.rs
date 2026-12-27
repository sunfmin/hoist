//! The service's secrets, at their seam: `[secrets.env]`'s rules, the
//! references, and the startup script `apply` writes.

use std::collections::BTreeMap;

use hoist_core::{
    Refusal,
    config::{self, Binary, Secrets},
    secrets::{self, Boot, Reference},
};

/// The template for `shop`, its `[secrets.env]` holding `env`.
fn with_env(env: &str) -> String {
    let text = config::template("shop");
    let example = "# DATABASE_URL = \"op://shop/postgres/url\"";
    assert!(text.contains(example), "the template shows an example");
    text.replacen(example, env, 1)
}

fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, reference)| (String::from(*name), String::from(*reference)))
        .collect()
}

#[test]
fn the_template_names_no_secret_and_parses() {
    let config = config::parse(&config::template("shop")).unwrap();
    assert!(config.secrets.env().is_empty());
}

#[test]
fn secrets_env_reads_each_variable_and_its_reference() {
    let text = with_env(
        "DATABASE_URL = \"op://shop/postgres/url\"\nAPNS_KEY = \"op://shop/apns/keys/p8\"",
    );
    let config = config::parse(&text).unwrap();
    let Secrets::Optokens { profile, env } = &config.secrets;
    assert_eq!(profile, "shop");
    assert_eq!(env["APNS_KEY"], "op://shop/apns/keys/p8");
    assert_eq!(secrets::vault(env).as_deref(), Some("shop"));
}

#[test]
fn a_reference_is_three_or_four_parts_after_op() {
    let parsed = Reference::parse("op://Shop Prod/apns/keys/p8").unwrap();
    assert_eq!(parsed.vault, "Shop Prod");
    assert_eq!(parsed.item, "apns");
    assert_eq!(parsed.section.as_deref(), Some("keys"));
    assert_eq!(parsed.field, "p8");
    assert_eq!(Reference::parse("op://v/i/f").unwrap().section, None);
    for bad in [
        "op://v/i",
        "op://v/i/s/f/x",
        "op://v//f",
        "https://v/i/f",
        "op://v/i/$HOME",
        "op://v/i/100%",
        "op://v/i/\"f\"",
    ] {
        assert_eq!(Reference::parse(bad), None, "{bad}");
    }
}

#[test]
fn each_broken_rule_of_secrets_env_is_one_invalid_fault() {
    let text = with_env(
        "A_FIRST = \"op://shop/a/b\"\nlower = \"op://shop/a/b\"\nNOT_A_REF = \"shop/a/b\"\nZ_OTHER_VAULT = \"op://other/a/b\"",
    );
    let faults = config::parse(&text).unwrap_err();
    let messages: Vec<&str> = faults.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(faults.len(), 3, "{messages:?}");
    assert!(faults.iter().all(|f| f.code == Refusal::Invalid));
    assert!(
        messages.iter().any(|m| m.contains("\"lower\"")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("NOT_A_REF")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("Z_OTHER_VAULT")),
        "{messages:?}"
    );
}

#[test]
fn a_binding_is_a_variable_then_a_reference() {
    let (name, reference) = secrets::binding("DATABASE_URL=op://shop/postgres/url").unwrap();
    assert_eq!(name, "DATABASE_URL");
    assert_eq!(reference.item, "postgres");
    assert_eq!(secrets::binding("DATABASE_URL"), None);
    assert_eq!(secrets::binding("db=op://shop/postgres/url"), None);
}

#[test]
fn the_startup_script_installs_hoist_and_starts_the_service_through_secrets_run() {
    let env = env(&[
        ("DATABASE_URL", "op://Shop Prod/postgres/url"),
        ("APNS_KEY", "op://Shop Prod/apns/keys/p8"),
    ]);
    let script = secrets::script(&Boot {
        service: "shop",
        version: "0.2.0",
        env: &env,
        token: Some("ops_standin-token"),
        user_data_url: "http://metadata.example/user-data",
        binary: &binary(),
        release: None,
    });
    assert!(script.starts_with("#!/bin/sh\n"), "{script}");
    assert!(
        script.contains("\n# hoist-token: ops_standin-token\n"),
        "{script}"
    );
    assert!(
        script.contains(
            "https://github.com/sunfmin/hoist/releases/download/v0.2.0/hoist-0.2.0-$platform.tar.gz"
        ),
        "{script}"
    );
    assert!(script.contains("!= \"hoist 0.2.0\""), "{script}");
    assert!(
        script.contains(
            "\nExecStart=/usr/local/bin/hoist secrets run --token-url http://metadata.example/user-data \"--env=APNS_KEY=op://Shop Prod/apns/keys/p8\" \"--env=DATABASE_URL=op://Shop Prod/postgres/url\" -- /opt/shop/shop serve --listen 0.0.0.0:8080\n"
        ),
        "{script}"
    );
    assert!(script.contains("cat >/etc/systemd/system/shop.service <<'UNIT'\n"));
    assert!(
        script.ends_with("systemctl restart shop.service\n"),
        "{script}"
    );
    assert_eq!(secrets::token_in(&script), Some("ops_standin-token"));
}

#[test]
fn with_no_secret_the_script_holds_no_token_and_reads_no_vault() {
    let none = BTreeMap::new();
    let script = secrets::script(&Boot {
        service: "shop",
        version: "0.2.0",
        env: &none,
        token: None,
        user_data_url: "http://metadata.example/user-data",
        binary: &binary(),
        release: None,
    });
    assert_eq!(secrets::token_in(&script), None);
    assert!(!script.contains("--token-url"), "{script}");
    assert!(
        script.contains(
            "\nExecStart=/usr/local/bin/hoist secrets run -- /opt/shop/shop serve --listen 0.0.0.0:8080\n"
        ),
        "{script}"
    );
}

/// The binary of `shop`, from its GitHub releases.
fn binary() -> Binary {
    Binary::GithubRelease {
        repo: String::from("owner/shop"),
        asset: String::from("shop-x86_64-unknown-linux-gnu.tar.gz"),
        port: 8080,
        token: None,
        args: vec![
            String::from("serve"),
            String::from("--listen"),
            String::from("0.0.0.0:{port}"),
        ],
    }
}

#[test]
fn the_startup_script_fetches_its_release_once_and_stops_the_service_within_a_bound() {
    let none = BTreeMap::new();
    let boot = |release| {
        secrets::script(&Boot {
            service: "shop",
            version: "0.2.0",
            env: &none,
            token: None,
            user_data_url: "http://metadata.example/user-data",
            binary: &binary(),
            release,
        })
    };
    let script = boot(Some("v1.4.0"));
    assert!(
        script.contains("if [ \"$(cat /opt/shop/release 2>/dev/null)\" != \"v1.4.0\" ]; then\n"),
        "{script}"
    );
    assert!(
        script.contains(
            "curl -fsSL --retry 5 \"https://github.com/owner/shop/releases/download/v1.4.0/shop-x86_64-unknown-linux-gnu.tar.gz\" | tar -xz -C /opt/shop shop\n"
        ),
        "{script}"
    );
    assert!(
        script.contains("echo v1.4.0 >/opt/shop/release\n"),
        "{script}"
    );
    assert!(
        script.contains(&format!(
            "\nKillSignal=SIGTERM\nTimeoutStopSec={}\n",
            hoist_core::release::STOP_SECS
        )),
        "{script}"
    );
    // Before any release it fetches nothing of the service's.
    assert!(
        !boot(None).contains("owner/shop/releases/download"),
        "{}",
        boot(None)
    );
}

#[test]
fn with_a_token_the_startup_script_fetches_through_the_api_the_token_in_the_environment_alone() {
    let env = env(&[
        ("DATABASE_URL", "op://Shop Prod/postgres/url"),
        ("GITHUB_TOKEN", "op://Shop Prod/github/token"),
    ]);
    let binary = Binary::GithubRelease {
        repo: String::from("owner/shop"),
        asset: String::from("shop.tar.gz"),
        port: 8080,
        token: Some(String::from("GITHUB_TOKEN")),
        args: Vec::new(),
    };
    let script = secrets::script(&Boot {
        service: "shop",
        version: "0.2.0",
        env: &env,
        token: Some("ops_standin-token"),
        user_data_url: "http://metadata.example/user-data",
        binary: &binary,
        release: Some("v1.4.0"),
    });
    // The fetch runs under `hoist secrets run` with the token's reference
    // alone, never its value.
    assert!(
        script.contains(
            "/usr/local/bin/hoist secrets run --token-url http://metadata.example/user-data \"--env=GITHUB_TOKEN=op://Shop Prod/github/token\" -- sh -s -- /opt/shop <<'FETCH'\n"
        ),
        "{script}"
    );
    assert!(
        script.contains("api=https://api.github.com/repos/owner/shop/releases\n"),
        "{script}"
    );
    assert!(
        script.contains("printf 'Authorization: Bearer %s\\n' \"$GITHUB_TOKEN\""),
        "{script}"
    );
    assert!(script.contains("\"$api/tags/v1.4.0\""), "{script}");
    assert!(
        script.contains(
            "-H 'Accept: application/octet-stream' \"$api/assets/$id\" | tar -xz -C \"$1\" shop\n"
        ),
        "{script}"
    );
    assert!(
        script.contains("\nFETCH\n    echo v1.4.0 >/opt/shop/release\n"),
        "{script}"
    );
    assert!(!script.contains("releases/download/v1.4.0"), "{script}");
}

#[test]
fn a_fingerprint_is_short_and_tells_scripts_apart() {
    let one = secrets::fingerprint("# hoist-token: a");
    assert_eq!(one.len(), "fnv1a:".len() + 16);
    assert_ne!(one, secrets::fingerprint("# hoist-token: b"));
    assert_eq!(one, secrets::fingerprint("# hoist-token: a"));
}

#[test]
fn a_token_is_one_word_of_printable_ascii() {
    assert!(secrets::is_token("ops_eyJhbGciOi.x-y"));
    assert!(!secrets::is_token(""));
    assert!(!secrets::is_token("two words"));
    assert!(!secrets::is_token("line\nbreak"));
}

#[test]
fn an_argument_the_unit_would_split_is_quoted_for_exec_start() {
    let none = BTreeMap::new();
    let binary = Binary::GithubRelease {
        repo: String::from("owner/shop"),
        asset: String::from("shop.tar.gz"),
        port: 9000,
        token: None,
        args: vec![
            String::from("serve"),
            String::from("--name"),
            String::from("the shop's"),
            String::new(),
            String::from("--port={port}"),
        ],
    };
    let script = secrets::script(&Boot {
        service: "shop",
        version: "0.2.0",
        env: &none,
        token: None,
        user_data_url: "http://metadata.example/user-data",
        binary: &binary,
        release: None,
    });
    assert!(
        script.contains(
            "\nExecStart=/usr/local/bin/hoist secrets run -- /opt/shop/shop serve --name \"the shop's\" \"\" --port=9000\n"
        ),
        "{script}"
    );
}
