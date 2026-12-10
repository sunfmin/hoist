//! `hoist secrets`: the service's secrets read from 1Password through
//! opcore, as `[secrets.env]` names them. `check` sees each is there and
//! answers only names; `run`, on an instance, reads them and starts the
//! service with them in its environment alone. No value is printed, kept
//! in a file, or put in an answer or a fault.

use std::{collections::BTreeMap, env, process::Command};

use base64::{Engine, engine::general_purpose::STANDARD};

use hoist_core::{
    Answer, Fault, Refusal, VERSION, cloud,
    config::Config,
    secrets::{self, Boot, Reference},
};
use opcore::core::{Core, Wasm};

use crate::curl;

/// Where the secrets are read from: 1Password, or a test's stand-in.
pub trait Vault {
    /// The value of the field `reference` names: none when the vault lacks
    /// its item, section or field; the error when the vault cannot be read.
    fn read(&mut self, reference: &Reference) -> Result<Option<String>, String>;
}

/// 1Password, through opcore, signed in to one vault; each item read once.
pub struct OnePassword<C: Core = Wasm> {
    client: opcore::Client<C>,
    items: BTreeMap<String, Option<opcore::Item>>,
}

impl OnePassword {
    /// Signs in with the service account `token` to the vault `vault`.
    pub fn sign_in(token: &str, vault: &str) -> Result<OnePassword, Fault> {
        OnePassword::signed_in(opcore::Client::sign_in(token, vault), vault)
    }
}

impl<C: Core> OnePassword<C> {
    /// The vault `vault` read through `client`, or why it did not sign in.
    fn signed_in(
        client: Result<opcore::Client<C>, opcore::Error>,
        vault: &str,
    ) -> Result<OnePassword<C>, Fault> {
        let client = client.map_err(|error| Fault {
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

impl<C: Core> Vault for OnePassword<C> {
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

/// A variable, its reference as written, and the reference.
type Binding<'a> = (&'a str, &'a str, Reference);

/// `NAME=<reference>` pairs as bindings: none that does not read.
fn bindings<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<Binding<'a>> {
    pairs
        .filter_map(|(name, text)| Some((name, text, Reference::parse(text)?)))
        .collect()
}

/// Reads each binding's reference: each variable and its value, or a
/// fault per reference the vault lacks (naming the variable and the
/// reference) or cannot read.
fn read_all(
    bindings: &[Binding],
    vault: &mut impl Vault,
) -> Result<Vec<(String, String)>, Vec<Fault>> {
    let mut read = Vec::new();
    let mut faults = Vec::new();
    for (name, text, reference) in bindings {
        match vault.read(reference) {
            Ok(Some(value)) => read.push((String::from(*name), value)),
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
    let env = config.secrets.env();
    let bindings = bindings(
        env.iter()
            .map(|(name, text)| (name.as_str(), text.as_str())),
    );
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

/// What the launch configuration's user data is written from: the
/// startup script of `config`'s service, holding the token when
/// `[secrets.env]` names any secret.
pub fn user_data(config: &Config) -> Result<Script, Fault> {
    let env = config.secrets.env();
    let token = if env.is_empty() { None } else { Some(token()?) };
    Ok(Script {
        config: config.clone(),
        token,
    })
}

/// What the startup script of a service is written from, but its release.
pub struct Script {
    config: Config,
    token: Option<String>,
}

impl Script {
    /// The launch configuration's user data, in base64, starting `release`.
    pub fn of(&self, release: Option<&str>) -> String {
        let script = secrets::script(&Boot {
            service: &self.config.service,
            version: VERSION,
            env: self.config.secrets.env(),
            token: self.token.as_deref(),
            user_data_url: cloud::USER_DATA_URL,
            binary: &self.config.binary,
            release,
        });
        STANDARD.encode(script)
    }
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
    let pairs: Vec<(&str, &str)> = env.iter().filter_map(|text| text.split_once('=')).collect();
    let parsed = bindings(pairs.iter().copied());
    let bad = env.iter().find(|text| secrets::binding(text).is_none());
    if let Some(text) = bad {
        return Err(vec![Fault {
            code: Refusal::Usage,
            message: format!("--env \"{text}\" is not `NAME=op://<vault>/<item>/<field>`"),
            fix: String::from(
                "give each --env as a variable's name, `=`, and a 1Password reference",
            ),
        }]);
    }
    let Some((_, _, first)) = parsed.first() else {
        return Ok(Vec::new());
    };
    let vault = first.vault.clone();
    if let Some((name, _, _)) = parsed.iter().find(|(_, _, r)| r.vault != vault) {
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
    read_all(&parsed, &mut onepassword)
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
    use std::{cell::Cell, rc::Rc};

    use opcore::core::Failure;
    use serde_json::{Value, json};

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
        let bindings = bindings([("A", "op://shop/a/b")].into_iter());
        let faults = read_all(&bindings, &mut Down).unwrap_err();
        assert_eq!(faults[0].code, Refusal::Tool);
    }

    /// A 1Password Core whose one vault, `shop`, holds one item, `postgres`,
    /// with the field `url`; it counts the items read, and fails every item
    /// call once `down`.
    #[derive(Clone, Default)]
    struct StandinCore {
        reads: Rc<Cell<usize>>,
        down: Rc<Cell<bool>>,
    }

    impl Core for StandinCore {
        fn init_client(&mut self, _: &str) -> Result<String, Failure> {
            Ok(String::from("1"))
        }

        fn invoke(&mut self, invocation: &str) -> Result<String, Failure> {
            let call: Value = serde_json::from_str(invocation).unwrap();
            let item = opcore::Item {
                id: String::from("i1"),
                title: String::from("postgres"),
                fields: vec![opcore::ItemField {
                    title: String::from("url"),
                    value: String::from(VALUE),
                    ..Default::default()
                }],
                ..Default::default()
            };
            let answer = match call["invocation"]["parameters"]["name"].as_str().unwrap() {
                "VaultsList" => json!([{ "id": "v1", "title": "shop" }]),
                _ if self.down.get() => {
                    return Err(Failure::Trap(String::from("network unreachable")));
                }
                "ItemsList" => json!([item]),
                "ItemsGetAll" => {
                    self.reads.set(self.reads.get() + 1);
                    json!({ "individualResponses": [{ "content": item }] })
                }
                other => panic!("{other} is not a call hoist makes"),
            };
            Ok(answer.to_string())
        }

        fn release_client(&mut self, _: &str) {}
    }

    fn sign_in(core: &StandinCore, vault: &str) -> Result<OnePassword<StandinCore>, Fault> {
        let client = opcore::Client::with_core(core.clone(), "ops_standin", vault);
        OnePassword::signed_in(client, vault)
    }

    #[cfg(unix)]
    #[test]
    fn a_command_that_cannot_start_is_a_usage_fault_naming_it() {
        // A program that is not there: exec fails and hoist answers, in
        // place of the program it would have become.
        let program = "/nonexistent/hoist-test/shop";
        let answer = run(None, &[], &[String::from(program)]);
        let Answer::Refused { faults, .. } = &answer else {
            panic!("{answer:?}");
        };
        assert_eq!(faults[0].code, Refusal::Usage);
        assert!(
            faults[0]
                .message
                .starts_with(&format!("{program} does not run: ")),
            "{}",
            faults[0].message
        );
    }

    #[test]
    fn a_sign_in_that_fails_is_a_credentials_fault_naming_the_vault() {
        let Err(fault) = sign_in(&StandinCore::default(), "other") else {
            panic!("signed in to a vault the account does not see");
        };
        assert_eq!(fault.code, Refusal::Credentials);
        assert!(fault.message.contains("`other`"), "{}", fault.message);
        assert!(fault.fix.contains(secrets::TOKEN), "{}", fault.fix);
        assert!(fault.fix.contains("the vault other"), "{}", fault.fix);
    }

    #[test]
    fn onepassword_reads_an_item_once_and_tells_missing_from_unreadable() {
        let core = StandinCore::default();
        let mut vault = sign_in(&core, "shop").ok().unwrap();
        let mut read = |text| vault.read(&Reference::parse(text).unwrap());
        assert_eq!(read("op://shop/postgres/url"), Ok(Some(VALUE.into())));
        assert_eq!(read("op://shop/postgres/password"), Ok(None));
        assert_eq!(core.reads.get(), 1);
        assert_eq!(read("op://shop/absent/url"), Ok(None));
        core.down.set(true);
        assert_eq!(
            read("op://shop/unread/url"),
            Err(String::from("network unreachable"))
        );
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
}
