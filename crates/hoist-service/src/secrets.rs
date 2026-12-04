//! `hoist secrets`: the service's secrets read from 1Password through
//! opcore, as `[secrets.env]` names them. `check` sees each is there and
//! answers only names; `run`, on an instance, reads them and starts the
//! service with them in its environment alone. No value is printed, kept
//! in a file, or put in an answer or a fault.

use std::{collections::BTreeMap, env, process::Command};

use hoist_core::{
    Answer, Fault, Refusal, VERSION, cloud,
    config::Config,
    secrets::{self, Boot, Reference},
};

use crate::curl;

/// Where the secrets are read from: 1Password, or a test's stand-in.
pub trait Vault {
    /// The value of the field `reference` names: none when the vault lacks
    /// its item, section or field; the error when the vault cannot be read.
    fn read(&mut self, reference: &Reference) -> Result<Option<String>, String>;
}

/// 1Password, through opcore, signed in to one vault; each item read once.
pub struct OnePassword {
    client: opcore::Client,
    items: BTreeMap<String, Option<opcore::Item>>,
}

impl OnePassword {
    /// Signs in with the service account `token` to the vault `vault`.
    pub fn sign_in(token: &str, vault: &str) -> Result<OnePassword, Fault> {
        let client = opcore::Client::sign_in(token, vault).map_err(|error| Fault {
            code: Refusal::Credentials,
            message: format!("1Password: {error}"),
            fix: format!(
                "give `{}` the token of a service account that reads the vault {vault}",
                secrets::TOKEN
            ),
        })?;
        Ok(OnePassword {
            client,
            items: BTreeMap::new(),
        })
    }
}

impl Vault for OnePassword {
    fn read(&mut self, reference: &Reference) -> Result<Option<String>, String> {
        if !self.items.contains_key(&reference.item) {
            let item = match self.client.get(&reference.item) {
                Ok(item) => Some(item),
                Err(opcore::Error::NoItem(_)) => None,
                Err(error) => return Err(error.to_string()),
            };
            self.items.insert(reference.item.clone(), item);
        }
        let item = self.items.get(&reference.item).and_then(Option::as_ref);
        Ok(item.and_then(|item| field(item, reference)))
    }
}

/// The value of the field of `item` that `reference` names, by its label
/// or id, in its section (by title or id) when it names one.
fn field(item: &opcore::Item, reference: &Reference) -> Option<String> {
    let section = match &reference.section {
        None => None,
        Some(name) => Some(
            item.sections
                .iter()
                .find(|section| section.title == *name || section.id == *name)?
                .id
                .as_str(),
        ),
    };
    item.fields
        .iter()
        .find(|field| {
            (field.title == reference.field || field.id == reference.field)
                && (section.is_none() || field.section_id.as_deref() == section)
        })
        .map(|field| field.value.clone())
}

/// Reads each binding's reference: each variable and its value, or a
/// fault per reference the vault lacks (naming the variable and the
/// reference) or cannot read.
pub fn read_all(
    bindings: &[(String, String)],
    vault: &mut impl Vault,
) -> Result<Vec<(String, String)>, Vec<Fault>> {
    let mut read = Vec::new();
    let mut faults = Vec::new();
    for (name, text) in bindings {
        let Some(reference) = Reference::parse(text) else {
            faults.push(Fault {
                code: Refusal::Usage,
                message: format!("{name}: \"{text}\" is not a 1Password reference"),
                fix: String::from("write it as `op://<vault>/<item>/<field>`"),
            });
            continue;
        };
        match vault.read(&reference) {
            Ok(Some(value)) => read.push((name.clone(), value)),
            Ok(None) => faults.push(Fault {
                code: Refusal::Secret,
                message: format!("{name}: {text} is not in 1Password"),
                fix: format!(
                    "add the field in 1Password, or fix {name}'s reference in [secrets.env]; `{} secrets check` names each one missing",
                    hoist_core::BINARY
                ),
            }),
            Err(error) => faults.push(Fault {
                code: Refusal::Tool,
                message: format!("{name}: 1Password could not be read: {error}"),
                fix: String::from(
                    "see that this machine reaches 1Password, then run the command again",
                ),
            }),
        }
    }
    if faults.is_empty() {
        Ok(read)
    } else {
        Err(faults)
    }
}

/// `hoist secrets check`, on `vault`: the variables whose reference is
/// there, or a fault per one that is not; never a value.
pub fn check_in(config: &Config, vault: &mut impl Vault) -> Answer {
    let bindings: Vec<(String, String)> = config
        .secrets
        .env()
        .iter()
        .map(|(name, text)| (name.clone(), text.clone()))
        .collect();
    match read_all(&bindings, vault) {
        Ok(read) => Answer::SecretsChecked {
            vault: secrets::vault(config.secrets.env()).unwrap_or_default(),
            checked: read.into_iter().map(|(name, _)| name).collect(),
        },
        Err(faults) => Answer::refused(faults),
    }
}

/// `hoist secrets check`, against 1Password with the token in
/// `HOIST_OP_TOKEN`.
pub fn check(config: &Config) -> Answer {
    let Some(vault) = secrets::vault(config.secrets.env()) else {
        return Answer::SecretsChecked {
            vault: String::new(),
            checked: Vec::new(),
        };
    };
    let signed = token().and_then(|token| OnePassword::sign_in(&token, &vault));
    match signed {
        Ok(mut onepassword) => check_in(config, &mut onepassword),
        Err(fault) => Answer::refused(vec![fault]),
    }
}

/// The service account's token, from `HOIST_OP_TOKEN`.
pub fn token() -> Result<String, Fault> {
    match env::var(secrets::TOKEN) {
        Ok(token) if secrets::is_token(&token) => Ok(token),
        _ => Err(Fault {
            code: Refusal::Credentials,
            message: format!(
                "{} is not set to a service account's token, and [secrets.env] names secrets",
                secrets::TOKEN
            ),
            fix: format!(
                "keep the token of a service account that reads the secrets' vault alone in the service's optokens Profile as {}, and run hoist as `(eval \"$(optokens env <profile>)\"; hoist <command>)`",
                secrets::TOKEN
            ),
        }),
    }
}

/// The launch configuration's user data: the startup script of `config`'s
/// service, holding the token when `[secrets.env]` names any secret, in
/// base64.
pub fn user_data(config: &Config) -> Result<String, Fault> {
    let env = config.secrets.env();
    let token = if env.is_empty() { None } else { Some(token()?) };
    let script = secrets::script(&Boot {
        service: &config.service,
        version: VERSION,
        env,
        token: token.as_deref(),
        user_data_url: cloud::USER_DATA_URL,
    });
    Ok(base64(script.as_bytes()))
}

/// `bytes` in base64, padded: as the cloud takes user data.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                text.push(char::from(ALPHABET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// `hoist secrets run`: reads each binding (`NAME=op://…`) and runs
/// `command` with them in its environment, in place of hoist; answers
/// only when it cannot.
pub fn run(token_url: Option<&str>, env: &[String], command: &[String]) -> Answer {
    let read = match prepare(token_url, env) {
        Ok(read) => read,
        Err(faults) => return Answer::refused(faults),
    };
    let Some((program, args)) = command.split_first() else {
        return Answer::usage(String::from(
            "no command to run: give it after `--`, as `hoist secrets run --env NAME=op://… -- /opt/shop/shop`",
        ));
    };
    let mut process = Command::new(program);
    process.args(args).env_remove(secrets::TOKEN).envs(read);
    exec(process, program)
}

/// Each binding read, with the token from `token_url` or `HOIST_OP_TOKEN`.
fn prepare(token_url: Option<&str>, env: &[String]) -> Result<Vec<(String, String)>, Vec<Fault>> {
    let mut bindings = Vec::new();
    for text in env {
        match secrets::binding(text) {
            Some((name, reference)) => bindings.push((name, reference)),
            None => {
                return Err(vec![Fault {
                    code: Refusal::Usage,
                    message: format!("--env \"{text}\" is not `NAME=op://<vault>/<item>/<field>`"),
                    fix: String::from(
                        "give each --env as a variable's name, `=`, and a 1Password reference",
                    ),
                }]);
            }
        }
    }
    let Some((_, first)) = bindings.first() else {
        return Ok(Vec::new());
    };
    let vault = first.vault.clone();
    if let Some((name, _)) = bindings.iter().find(|(_, r)| r.vault != vault) {
        return Err(vec![Fault {
            code: Refusal::Usage,
            message: format!("--env {name} names a vault other than {vault}"),
            fix: String::from("read every secret from one vault"),
        }]);
    }
    let token = match token_url {
        Some(url) => token_at(url),
        None => token(),
    }
    .map_err(|fault| vec![fault])?;
    let mut onepassword = OnePassword::sign_in(&token, &vault).map_err(|fault| vec![fault])?;
    let texts: Vec<(String, String)> = env
        .iter()
        .filter_map(|text| text.split_once('='))
        .map(|(name, text)| (String::from(name), String::from(text)))
        .collect();
    read_all(&texts, &mut onepassword)
}

/// The token in the startup script at `url`, the instance's user data.
fn token_at(url: &str) -> Result<String, Fault> {
    let failed = |message: String| Fault {
        code: Refusal::Credentials,
        message,
        fix: format!(
            "run `{} apply` with {} set, so the startup script holds the token",
            hoist_core::BINARY,
            secrets::TOKEN
        ),
    };
    let answered = curl::run(&[], url, "").map_err(failed)?;
    if answered.status != 200 {
        return Err(failed(format!("{url} answered HTTP {}", answered.status)));
    }
    secrets::token_in(&answered.body)
        .map(String::from)
        .ok_or_else(|| failed(format!("the startup script at {url} holds no token")))
}

/// Runs `process` in place of hoist: answers only when it cannot start.
#[cfg(unix)]
fn exec(mut process: Command, program: &str) -> Answer {
    use std::os::unix::process::CommandExt;
    let error = process.exec();
    Answer::usage(format!("{program} does not run: {error}"))
}

/// Off Unix there is no exec: `secrets run` is for the instances.
#[cfg(not(unix))]
fn exec(_process: Command, program: &str) -> Answer {
    Answer::usage(format!(
        "{program}: `secrets run` runs only on the Linux instances hoist starts"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A vault of `(reference, value)` pairs.
    struct Standin(Vec<(&'static str, &'static str)>);

    impl Vault for Standin {
        fn read(&mut self, reference: &Reference) -> Result<Option<String>, String> {
            Ok(self
                .0
                .iter()
                .find(|(text, _)| Reference::parse(text).as_ref() == Some(reference))
                .map(|(_, value)| String::from(*value)))
        }
    }

    const VALUE: &str = "s3cr3t-value-never-shown";

    fn config(env: &str) -> Config {
        let text = hoist_core::config::template("shop")
            .replace("# DATABASE_URL = \"op://{service}/postgres/url\"", env);
        let text = text.replace("# DATABASE_URL = \"op://shop/postgres/url\"", env);
        hoist_core::config::parse(&text).unwrap()
    }

    #[test]
    fn check_answers_each_variable_and_never_a_value() {
        let config = config(
            "DATABASE_URL = \"op://shop/postgres/url\"\nAPNS_KEY = \"op://shop/apns/keys/p8\"",
        );
        let mut vault = Standin(vec![
            ("op://shop/postgres/url", VALUE),
            ("op://shop/apns/keys/p8", VALUE),
        ]);
        let answer = check_in(&config, &mut vault);
        assert_eq!(
            answer,
            Answer::SecretsChecked {
                vault: String::from("shop"),
                checked: vec![String::from("APNS_KEY"), String::from("DATABASE_URL")],
            }
        );
        assert!(!serde_json::to_string(&answer).unwrap().contains(VALUE));
    }

    #[test]
    fn a_missing_reference_fails_check_naming_it_and_no_value() {
        let config = config(
            "DATABASE_URL = \"op://shop/postgres/url\"\nMODEL_KEY = \"op://shop/model/key\"",
        );
        let mut vault = Standin(vec![("op://shop/postgres/url", VALUE)]);
        let answer = check_in(&config, &mut vault);
        let Answer::Refused { faults, .. } = &answer else {
            panic!("{answer:?}");
        };
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!(faults[0].code, Refusal::Secret);
        assert!(
            faults[0].message.contains("MODEL_KEY"),
            "{}",
            faults[0].message
        );
        assert!(faults[0].message.contains("op://shop/model/key"));
        assert_eq!(answer.exit_code().get(), 13);
        assert!(!serde_json::to_string(&answer).unwrap().contains(VALUE));
    }

    #[test]
    fn a_vault_that_cannot_be_read_is_a_tool_fault() {
        struct Down;
        impl Vault for Down {
            fn read(&mut self, _: &Reference) -> Result<Option<String>, String> {
                Err(String::from("network unreachable"))
            }
        }
        let bindings = vec![(String::from("A"), String::from("op://shop/a/b"))];
        let faults = read_all(&bindings, &mut Down).unwrap_err();
        assert_eq!(faults[0].code, Refusal::Tool);
    }

    #[test]
    fn a_field_is_found_by_its_label_within_its_section() {
        let item = opcore::Item {
            sections: vec![opcore::ItemSection {
                id: String::from("s1"),
                title: String::from("keys"),
            }],
            fields: vec![
                opcore::ItemField {
                    id: String::from("f1"),
                    title: String::from("p8"),
                    value: String::from("outside"),
                    ..Default::default()
                },
                opcore::ItemField {
                    id: String::from("f2"),
                    title: String::from("p8"),
                    section_id: Some(String::from("s1")),
                    value: String::from("inside"),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let read = |text| field(&item, &Reference::parse(text).unwrap());
        assert_eq!(read("op://v/apns/keys/p8").as_deref(), Some("inside"));
        assert_eq!(read("op://v/apns/p8").as_deref(), Some("outside"));
        assert_eq!(read("op://v/apns/other/p8"), None);
        assert_eq!(read("op://v/apns/nothing"), None);
    }

    #[test]
    fn base64_is_padded_as_the_cloud_takes_it() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
