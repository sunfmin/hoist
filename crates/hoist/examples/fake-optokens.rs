//! Stand-in for `optokens` as hoist runs it (crates/hoist-service/src/apply.rs):
//!
//!   optokens get <profile> --field <Field> --fresh
//!   optokens put <profile> --field-from-stdin <Field> --now
//!
//! `get` prints the value alone, or refuses on stderr, exit 2, naming the
//! fault's `kind`: `not_found` (no such Secret), `no_such_field`. `put` takes
//! the value on stdin and answers `{"secret", "changed", "pending", "kind"}`.
//!
//! - `FAKE_OPTOKENS_STATE`: the file the Fields are kept in, one JSON object
//!   of Profiles (default `fake-optokens-state.json` where it runs).
//! - `FAKE_OPTOKENS_LOG`: a file each call appends its arguments to, one
//!   line, then the length of its stdin.
//! - `FAKE_OPTOKENS_FAULT`: `offline` (1Password cannot be reached: a `get
//!   --fresh` refuses `vault_failed`, a `put` stays staged on this host,
//!   `"pending": true`), `staged` (it is lost between the two: only the
//!   `put` finds it so).

use std::{env, fs, io::Read, io::Write, process::ExitCode};

use serde_json::{Value, json};

/// Refuses as optokens does: the fault on stderr, stdout empty.
fn refuse(kind: &str) -> ExitCode {
    let error = json!({ "error": [{ "fault": kind, "fix": "", "kind": kind }] });
    eprintln!("{error}");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut value = String::new();
    let _ = std::io::stdin().read_to_string(&mut value);
    if let Ok(log) = env::var("FAKE_OPTOKENS_LOG")
        && let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(log)
    {
        let _ = writeln!(file, "{}\n{}", args.join(" "), value.len());
    }
    let fault = env::var("FAKE_OPTOKENS_FAULT").unwrap_or_default();
    let path = env::var("FAKE_OPTOKENS_STATE")
        .unwrap_or_else(|_| String::from("fake-optokens-state.json"));
    let mut state: Value = fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({}));
    let word = |index: usize| args.get(index).map_or("", String::as_str);
    let (profile, field) = (word(1), word(3));
    if word(0) == "get" {
        if fault == "offline" {
            return refuse("vault_failed");
        }
        return match (state.get(profile), state[profile][field].as_str()) {
            (None, _) => refuse("not_found"),
            (_, None) => refuse("no_such_field"),
            (_, Some(value)) => {
                print!("{value}");
                ExitCode::SUCCESS
            }
        };
    }
    state[profile][field] = json!(value);
    let _ = fs::write(&path, state.to_string());
    println!(
        "{}",
        json!({
            "secret": format!("{profile}/default"),
            "changed": true,
            "pending": !fault.is_empty(),
            "kind": "profile",
        })
    );
    ExitCode::SUCCESS
}
