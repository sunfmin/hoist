//! The service's secrets: what its process gets in its environment, each
//! a reference to a field in 1Password (`op://<vault>/<item>/<field>`),
//! read at each instance's start through a service account that reads one
//! vault (docs/adr/0003). Here are the references, the startup script
//! hoist writes into each instance's user data, and where that script
//! keeps the service account's token. No value of a secret passes through
//! this module: only names and references.

use std::collections::BTreeMap;

use crate::config::{Binary, invalid};
use crate::{BINARY, Fault, release};

/// The environment variable `plan`, `apply` and `secrets check` read the
/// service account's token from: the account that reads the one vault the
/// references name. Not optokens' own `OP_SERVICE_ACCOUNT_TOKEN`, which
/// reads the vault optokens keeps the Profile in.
pub const TOKEN: &str = "HOIST_OP_TOKEN";

/// What starts the line of the startup script that holds the token.
pub const TOKEN_LINE: &str = "# hoist-token: ";

/// Where hoist is installed on each instance.
pub const INSTALLED: &str = "/usr/local/bin/hoist";

/// The tap whose releases carry hoist's Linux archives
/// (packaging/release.sh).
const TAP: &str = "https://github.com/sunfmin/homebrew-tap/releases/download";

/// A reference to one field in 1Password: `op://<vault>/<item>/<field>`,
/// or `op://<vault>/<item>/<section>/<field>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub vault: String,
    pub item: String,
    pub section: Option<String>,
    pub field: String,
}

/// What starts every reference.
const SCHEME: &str = "op://";

impl Reference {
    /// `text` as a reference: none when it is not `op://` and three or
    /// four parts, each not empty, or holds a character the startup
    /// script cannot carry (`"`, `\`, `%`, `$`, a control character).
    pub fn parse(text: &str) -> Option<Reference> {
        let path = text.strip_prefix(SCHEME)?;
        for c in path.chars() {
            if matches!(c, '"' | '\\' | '%' | '$') || c.is_control() {
                return None;
            }
        }
        let parts: Vec<&str> = path.split('/').collect();
        if parts.iter().any(|part| part.is_empty()) {
            return None;
        }
        let (vault, item, section, field) = match parts.as_slice() {
            [vault, item, field] => (vault, item, None, field),
            [vault, item, section, field] => (vault, item, Some(String::from(*section)), field),
            _ => return None,
        };
        Some(Reference {
            vault: String::from(*vault),
            item: String::from(*item),
            section,
            field: String::from(*field),
        })
    }
}

/// Whether `name` is an environment variable's name hoist takes:
/// uppercase letters, digits and `_`, not a digit first.
pub fn is_variable(name: &str) -> bool {
    let Some(first) = name.bytes().next() else {
        return false;
    };
    if first.is_ascii_digit() {
        return false;
    }
    name.bytes()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

/// Checks `env`, `[secrets.env]`: each name a variable, each value a
/// reference, all in one vault; each fault pushed.
pub fn check(env: &BTreeMap<String, String>, faults: &mut Vec<Fault>) {
    let mut vault: Option<String> = None;
    for (name, text) in env {
        if !is_variable(name) {
            faults.push(invalid(
                format!("secrets.env: \"{name}\" is not an environment variable's name"),
                String::from("name it with uppercase letters, digits and `_`, not a digit first"),
            ));
        }
        let Some(reference) = Reference::parse(text) else {
            faults.push(invalid(
                format!("secrets.env.{name}: \"{text}\" is not a 1Password reference"),
                String::from(
                    "write it as `op://<vault>/<item>/<field>` or `op://<vault>/<item>/<section>/<field>`, without `\"`, `\\`, `%` or `$`",
                ),
            ));
            continue;
        };
        match &vault {
            None => vault = Some(reference.vault),
            Some(first) if *first != reference.vault => {
                faults.push(invalid(
                    format!(
                        "secrets.env.{name}: vault \"{}\" is not \"{first}\", the vault of the others",
                        reference.vault
                    ),
                    String::from(
                        "keep every secret of the service in one vault: its service account reads that vault alone",
                    ),
                ));
            }
            Some(_) => {}
        }
    }
}

/// The one vault `env`'s references name: none when there are none (or
/// the first does not read, which `check` refuses).
pub fn vault(env: &BTreeMap<String, String>) -> Option<String> {
    let text = env.values().next()?;
    Reference::parse(text).map(|reference| reference.vault)
}

/// `NAME=<reference>`, as `hoist secrets run --env` takes it: the name and
/// the reference, none when it is not so.
pub fn binding(text: &str) -> Option<(String, Reference)> {
    let (name, reference) = text.split_once('=')?;
    if !is_variable(name) {
        return None;
    }
    Some((String::from(name), Reference::parse(reference)?))
}

/// What the startup script of a service is made from.
pub struct Boot<'a> {
    /// The service's name: its systemd unit, and its directory in `/opt`.
    pub service: &'a str,
    /// The hoist release the script installs, the one that wrote it.
    pub version: &'a str,
    /// `[secrets.env]`.
    pub env: &'a BTreeMap<String, String>,
    /// The service account's token, when `env` names any secret.
    pub token: Option<&'a str>,
    /// Where the instance reads its own user data, this script.
    pub user_data_url: &'a str,
    /// Where each release's binary comes from.
    pub binary: &'a Binary,
    /// The release of the service the script fetches and starts: the one
    /// the launch configuration names (`crate::release`), none before the
    /// first `hoist release`.
    pub release: Option<&'a str>,
}

/// Where the service's binary is on each instance.
pub fn binary_path(service: &str) -> String {
    format!("/opt/{service}/{service}")
}

/// The startup script, the instance's user data: run at each boot, it
/// installs hoist `version` when another is there, fetches the service's
/// release when another is there, and writes and starts
/// the service's systemd unit, whose process `hoist secrets run` starts
/// with each secret in its environment, read from 1Password then. Neither
/// the script nor the unit holds a secret's value; the token is a comment
/// of the script, which `hoist secrets run` reads back from the instance's
/// metadata, never from a file.
pub fn script(boot: &Boot) -> String {
    let service = boot.service;
    let version = boot.version;
    let mut run = secrets_run(boot.env, boot.user_data_url);
    run.push_str(&binary_path(service));
    for arg in boot.binary.args() {
        // `config::parse` refuses an argument the unit cannot carry.
        if let Some(word) = unit_arg(&arg) {
            run.push(' ');
            run.push_str(&word);
        }
    }
    let install = install(version);
    let fetch = match boot.release {
        Some(release) => fetch(boot, release),
        None => String::new(),
    };
    let stop = release::STOP_SECS;
    let token = match boot.token {
        Some(token) => format!("{TOKEN_LINE}{token}\n"),
        None => String::new(),
    };
    format!(
        r#"#!/bin/sh
# The startup script `{BINARY} apply` writes for {service}: at each boot it
# installs {BINARY} {version} and starts {service} through `{BINARY} secrets run`,
# which reads its secrets from 1Password and gives them to its process alone.
{token}set -eu
{install}{fetch}cat >/etc/systemd/system/{service}.service <<'UNIT'
[Unit]
Description={service}, started by {BINARY}
After=network-online.target
Wants=network-online.target

[Service]
ExecStart={run}
Restart=always
RestartSec=5
KillSignal=SIGTERM
TimeoutStopSec={stop}

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable {service}.service
systemctl restart {service}.service
"#
    )
}

/// `arg` as one word of the unit's `ExecStart`: itself, or in `"` when
/// it is empty or holds a space or a `'`, which would split or quote it.
/// None when the unit cannot carry it: it holds `"`, `\`, `%` (a
/// specifier), `$` (a variable) or a control character, or is `;`, which
/// ends a command line.
pub fn unit_arg(arg: &str) -> Option<String> {
    let cannot = |c: char| matches!(c, '"' | '\\' | '%' | '$') || c.is_control();
    if arg == ";" || arg.chars().any(cannot) {
        return None;
    }
    if arg.is_empty() || arg.contains([' ', '\'']) {
        return Some(format!("\"{arg}\""));
    }
    Some(String::from(arg))
}

/// The lines of a script that install hoist `version` at [`INSTALLED`]
/// when another is there.
pub fn install(version: &str) -> String {
    format!(
        r#"if [ "$({INSTALLED} --version 2>/dev/null)" != "{BINARY} {version}" ]; then
    case "$(uname -m)" in
    aarch64 | arm64) platform=linux-arm64 ;;
    *) platform=linux-x86_64 ;;
    esac
    curl -fsSL --retry 5 "{TAP}/{BINARY}-v{version}/{BINARY}-{version}-$platform.tar.gz" | tar -xz -C /usr/local/bin {BINARY}
fi
"#
    )
}

/// The lines of a script that fetch release `release` of `service`'s
/// binary into `/opt/<service>` when another is there, and note it in
/// `/opt/<service>/release`.
fn fetch(boot: &Boot, release: &str) -> String {
    let (service, url) = (boot.service, boot.user_data_url);
    let into = format!("/opt/{service}");
    let download = download(service, boot.binary, boot.env, url, release, &into);
    format!(
        r#"if [ "$(cat /opt/{service}/release 2>/dev/null)" != "{release}" ]; then
    mkdir -p /opt/{service}
{download}    echo {release} >/opt/{service}/release
fi
"#
    )
}

/// The lines of a script that fetch release `release`'s asset and unpack
/// `service`'s binary into `into`, the directory as the script writes it.
/// Without a token, from the release's download URL. With one, a variable
/// of `env`, through GitHub's API, which serves a private release: the
/// asset's id from the release, then the asset; the token is read by
/// `hoist secrets run` (its own token from `user_data_url`) into the
/// environment of that fetch alone, and reaches curl on its standard
/// input, so neither the script, its log nor a process's arguments hold it.
pub fn download(
    service: &str,
    binary: &Binary,
    env: &BTreeMap<String, String>,
    user_data_url: &str,
    release: &str,
    into: &str,
) -> String {
    let Binary::GithubRelease {
        repo, asset, token, ..
    } = binary;
    let Some((token, reference)) = token.as_ref().and_then(|token| env.get_key_value(token)) else {
        return format!(
            "curl -fsSL --retry 5 \"https://github.com/{repo}/releases/download/{release}/{asset}\" | tar -xz -C {into} {service}\n"
        );
    };
    let only = BTreeMap::from([(token.clone(), reference.clone())]);
    let run = secrets_run(&only, user_data_url);
    format!(
        r#"{run}sh -s -- {into} <<'FETCH'
set -eu
api=https://api.github.com/repos/{repo}/releases
auth() {{ printf 'Authorization: Bearer %s\n' "${token}"; }}
id=$(auth | curl -fsSL --retry 5 -H @- -H 'Accept: application/vnd.github+json' "$api/tags/{release}" |
    awk -v RS='{{' -v want='"name":"{asset}"' '{{ r = $0; gsub(/[ \t\r\n]/, "", r) }} index(r, want) && match(r, /"id":[0-9]+/) {{ print substr(r, RSTART + 5, RLENGTH - 5); exit }}')
[ -n "$id" ] || {{ echo "release {release} of {repo} has no asset {asset}" >&2; exit 1; }}
auth | curl -fsSL --retry 5 -H @- -H 'Accept: application/octet-stream' "$api/assets/$id" | tar -xz -C "$1" {service}
FETCH
"#
    )
}

/// The start of a command line that runs what follows it with each
/// secret of `env` in its environment: `hoist secrets run`, its token read
/// from `user_data_url` when `env` names any, then `-- `.
pub fn secrets_run(env: &BTreeMap<String, String>, user_data_url: &str) -> String {
    let mut run = format!("{INSTALLED} secrets run");
    if !env.is_empty() {
        run.push_str(&format!(" --token-url {user_data_url}"));
    }
    for (name, reference) in env {
        run.push_str(&format!(" \"--env={name}={reference}\""));
    }
    run.push_str(" -- ");
    run
}

/// The token a startup script holds: none when it holds none.
pub fn token_in(script: &str) -> Option<&str> {
    script
        .lines()
        .find_map(|line| line.strip_prefix(TOKEN_LINE))
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

/// Whether `token` may stand in the startup script: printable ASCII, no
/// space, not empty.
pub fn is_token(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|c| c.is_ascii_graphic())
}

/// A short fingerprint of `text`, FNV-1a's 64 bits in hex: what `plan`
/// shows of a startup script, which holds the token.
pub fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("fnv1a:{hash:016x}")
}
