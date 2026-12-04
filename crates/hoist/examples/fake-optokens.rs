//! Stand-in for `optokens` as hoist runs it (crates/hoist-service/src/tencent.rs):
//! `optokens put <profile> --field-from-stdin <Field> --now`, the value on
//! stdin. It answers as optokens does: `{"secret", "changed", "pending",
//! "kind"}`. `FAKE_OPTOKENS_LOG`: a file each call appends its arguments to,
//! one line, then the value's length. `FAKE_OPTOKENS_FAULT=offline`: 1Password
//! cannot be reached, so the change stays staged (`"pending": true`).

use std::{env, fs, io::Read, io::Write};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut value = String::new();
    let _ = std::io::stdin().read_to_string(&mut value);
    if let Ok(log) = env::var("FAKE_OPTOKENS_LOG")
        && let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(log)
    {
        let _ = writeln!(file, "{}\n{}", args.join(" "), value.len());
    }
    let pending = env::var("FAKE_OPTOKENS_FAULT").is_ok_and(|fault| fault == "offline");
    let profile = args.get(1).cloned().unwrap_or_default();
    println!(
        "{}",
        serde_json::json!({
            "secret": format!("{profile}/default"),
            "changed": true,
            "pending": pending,
            "kind": "profile",
        })
    );
}
