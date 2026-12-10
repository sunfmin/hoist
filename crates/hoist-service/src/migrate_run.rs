//! `hoist migrate run`, on the one-off instance: holds the store's
//! migration lock while the release's command migrates it.

use std::{
    env,
    process::{Command, Stdio},
};

use hoist_core::{
    Answer, Fault,
    migrate::{self, Versions},
};
use postgres::{Client, NoTls, error::SqlState};

/// Runs `program` holding the migration lock on the store whose connection
/// string is in the environment variable `store`: the store's version
/// before and after, or why it ran nothing or failed.
pub fn run(store: &str, program: &[String]) -> Answer {
    let Some((command, args)) = program.split_first() else {
        return Answer::usage(String::from(
            "no command to run: give it after `--`, as `hoist migrate run --store SHOP_DB -- /opt/shop/shop doctor`",
        ));
    };
    match locked(store, command, args) {
        Ok(versions) => Answer::Versions(versions),
        Err(fault) => Answer::refused(vec![fault]),
    }
}

/// Connects, takes the lock, and runs `command` under it.
fn locked(store: &str, command: &str, args: &[String]) -> Result<Versions, Fault> {
    let url = env::var(store)
        .map_err(|_| migrate::store(format!("the environment variable {store} is not set")))?;
    let mut client = Client::connect(&url, NoTls).map_err(said)?;
    let held: bool = client
        .query_one(migrate::TRY_LOCK, &[&migrate::LOCK])
        .map_err(said)?
        .get(0);
    if !held {
        return Err(migrate::locked());
    }
    let before = version(&mut client)?;
    let output = Command::new(command)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            migrate::failed(
                before,
                &format!("{command} did not run"),
                &error.to_string(),
            )
        })?;
    if !output.status.success() {
        let mut printed = String::from_utf8_lossy(&output.stdout).into_owned();
        printed.push_str(&String::from_utf8_lossy(&output.stderr));
        return Err(migrate::failed(
            before,
            &format!("exited {}", output.status),
            &printed,
        ));
    }
    let after = version(&mut client)?;
    Ok(Versions { before, after })
}

/// The store's version, 0 while its table is not made.
fn version(client: &mut Client) -> Result<i64, Fault> {
    match client.query_one(migrate::VERSION, &[]) {
        Ok(row) => Ok(row.get(0)),
        Err(error) if error.code() == Some(&SqlState::UNDEFINED_TABLE) => Ok(0),
        Err(error) => Err(said(error)),
    }
}

/// The fault of what Postgres answered.
fn said(error: postgres::Error) -> Fault {
    migrate::store(error.to_string())
}

#[cfg(test)]
mod tests {
    use hoist_core::Refusal;

    use super::*;

    #[test]
    fn no_command_to_run_is_a_usage_fault_before_the_store_is_read() {
        // The store's variable is not set: a run that read it would answer
        // a store fault, not this one.
        let answer = run("HOIST_TEST_NO_SUCH_STORE", &[]);
        let Answer::Refused { faults, .. } = &answer else {
            panic!("{answer:?}");
        };
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!(faults[0].code, Refusal::Usage);
        assert!(
            faults[0].message.starts_with("no command to run: "),
            "{}",
            faults[0].message
        );
    }
}
