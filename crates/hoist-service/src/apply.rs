//! `hoist plan` and `hoist apply`: a region read, planned by
//! `hoist_core::cloud`, and, for `apply`, converged one write at a time,
//! reading the region again after each.

use std::{io::Read, process::Command, thread};

use hoist_core::{
    Fault, Refusal, RegionApplied, RegionPlan, Write,
    cloud::{self, Api, Body, Call, Next, Seen, Step},
    config::Secrets,
    release,
};
use serde_json::Value;

use crate::{
    curl,
    secrets::Script,
    tencent::{Client, ROUNDS, see},
};

/// The steps of a plan, without their calls.
fn steps(planned: &[cloud::Planned]) -> Vec<Step> {
    planned.iter().map(|item| item.step.clone()).collect()
}

/// The plan of the client's region from what was read of it: its startup script
/// starts the release its launch configuration names, so `apply` keeps
/// what `release` rolled out.
fn planned(client: &Client, seen: &Seen, script: &Script) -> Vec<cloud::Planned> {
    let Client { config, region, .. } = client;
    let running = release::running(&config.service, region, seen);
    let user_data = script.of(running.current.as_deref());
    cloud::plan(&config.service, &config.binary, region, seen, &user_data)
}

/// `plan` of one region.
pub(crate) fn plan(client: &Client, script: &Script) -> Result<RegionPlan, Fault> {
    let seen = see(client)?;
    let planned = planned(client, &seen, script);
    Ok(RegionPlan {
        region: client.region.name.clone(),
        location: client.region.location.clone(),
        steps: steps(&planned),
    })
}

/// `apply` of one region: each round reads it, plans it, and takes the
/// next step's call, until nothing is left to take.
pub(crate) fn apply(client: &Client, script: &Script) -> Result<RegionApplied, Fault> {
    let region = client.region;
    let mut taken = Vec::new();
    let mut writes: Vec<Write> = Vec::new();
    for _ in 0..ROUNDS {
        let seen = see(client).map_err(|fault| after(fault, &writes))?;
        let planned = planned(client, &seen, script);
        match cloud::next(&planned, &taken) {
            Next::Done => {
                return Ok(RegionApplied {
                    region: region.name.clone(),
                    location: region.location.clone(),
                    writes,
                    steps: steps(&planned),
                });
            }
            Next::Wait => thread::sleep(client.poll),
            Next::Take(item) => {
                let Some(call) = item.call else { continue };
                take(client, call.clone()).map_err(|fault| after(fault, &writes))?;
                taken.push((item.step.resource, item.step.name.clone()));
                writes.push(Write {
                    call: String::from(call.name()),
                    resource: item.step.resource,
                    name: item.step.name,
                });
            }
        }
    }
    let message = format!(
        "region {}: the cloud did not settle within {ROUNDS} reads",
        region.name
    );
    Err(after(
        Fault {
            code: Refusal::Unsettled,
            message,
            fix: String::from("run `hoist plan` to see what is pending, then `hoist apply` again"),
        },
        &writes,
    ))
}

/// `fault`, naming the writes made before it: `apply` again goes on from them.
fn after(mut fault: Fault, writes: &[Write]) -> Fault {
    if !writes.is_empty() {
        let made: Vec<String> = writes
            .iter()
            .map(|write| format!("{} {}", write.call, write.name))
            .collect();
        fault.message = format!("{}; written before it: {}", fault.message, made.join(", "));
    }
    fault
}

/// Makes `call`.
fn take(client: &Client, call: Call) -> Result<(), Fault> {
    match call {
        Call::CreateBucket { bucket, tag } => client.create_bucket(&bucket, &tag),
        Call::Api {
            api: Api::CreateInstances,
            mut body,
        } => {
            let Secrets::Optokens { profile, .. } = &client.config.secrets;
            let field = cloud::password_field(&client.region.name);
            let password = match kept(profile, &field)? {
                Some(password) => password,
                None => {
                    let password = cloud::password(&random()?);
                    keep(profile, &field, &password)?;
                    password
                }
            };
            if let Body::Object(fields) = &mut body {
                fields.insert(String::from("AdminPassword"), Body::Text(password));
            }
            write(client, Api::CreateInstances, &body)
        }
        Call::Api { api, body } => write(client, api, &body),
    }
}

/// Makes the write `api`. One that got no answer may have been made: its
/// fix is to look before `apply` makes it again.
fn write(client: &Client, api: Api, body: &Body) -> Result<(), Fault> {
    client.call(api, body).map(drop).map_err(|mut fault| {
        if fault.code == Refusal::Tool {
            fault.fix = format!(
                "the cloud may have made it: run `hoist plan` until it shows what {} makes, or for a few minutes, then `hoist apply` again",
                api.action()
            );
        }
        fault
    })
}

/// 32 random bytes, from the system.
fn random() -> Result<Vec<u8>, Fault> {
    let mut bytes = vec![0; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|error| Fault {
            code: Refusal::Io,
            message: format!("/dev/urandom: {error}"),
            fix: String::from("run hoist where /dev/urandom can be read"),
        })?;
    Ok(bytes)
}

/// The program the Postgres password is kept with.
const OPTOKENS: &str = "optokens";

/// The fault of `optokens <said>`, which could not read or write `profile`.
fn refused(profile: &str, said: String) -> Fault {
    Fault {
        code: Refusal::Tool,
        message: format!("{OPTOKENS} {said}"),
        fix: format!(
            "see that `{OPTOKENS} list --fresh` runs here and can write the Profile {profile}, then run apply again"
        ),
    }
}

/// The value 1Password holds now in the Field `field` of the optokens
/// Profile `profile`: none only when optokens says there is none, so a
/// password kept, by this run or one before it, is never written over.
fn kept(profile: &str, field: &str) -> Result<Option<String>, Fault> {
    let failed = |said: &str| refused(profile, format!("get {profile} --field {field}: {said}"));
    let mut command = Command::new(OPTOKENS);
    command.args(["get", profile, "--field", field, "--fresh"]);
    let output = curl::piped(&mut command, "").map_err(|error| failed(&error.to_string()))?;
    if output.status.success() {
        return match String::from_utf8(output.stdout) {
            Ok(value) if !value.is_empty() => Ok(Some(value)),
            _ => Err(failed("it answered no text")),
        };
    }
    // A `warning:` line may come before the error object.
    let said = String::from_utf8_lossy(&output.stderr);
    let error = said.find('{').and_then(|at| said.get(at..)).unwrap_or("");
    let error: Value = serde_json::from_str(error).unwrap_or(Value::Null);
    match error.pointer("/error/0/kind").and_then(Value::as_str) {
        Some("not_found" | "no_such_field") => Ok(None),
        _ => Err(failed(said.trim())),
    }
}

/// Keeps `value` in the optokens Profile `profile`, as its Field `field`,
/// pushed to 1Password before it answers: before the Postgres that takes
/// it is made, so the password is never lost.
fn keep(profile: &str, field: &str, value: &str) -> Result<(), Fault> {
    let failed = |said: String| {
        let said = format!("put {profile} --field-from-stdin {field}: {said}");
        refused(profile, said)
    };
    let mut command = Command::new(OPTOKENS);
    command.args(["put", profile, "--field-from-stdin", field, "--now"]);
    let output = curl::piped(&mut command, value).map_err(|error| failed(error.to_string()))?;
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    let pending = answer
        .get("pending")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !output.status.success() || pending {
        let said = String::from_utf8_lossy(&output.stdout);
        return Err(failed(format!(
            "{} (not pushed to 1Password: {})",
            said.trim(),
            output.status
        )));
    }
    Ok(())
}
