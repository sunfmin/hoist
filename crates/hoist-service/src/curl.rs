//! `curl`, the one program hoist reaches the cloud through: the only place
//! that builds its command line. Every secret goes on its stdin, as curl
//! config, never on the command line.

use std::{
    io::{self, Write},
    process::{Command, Output, Stdio},
};

/// The program, found on `PATH`.
pub const PROGRAM: &str = "curl";

/// The longest a call may take, in seconds.
const MAX_TIME: &str = "30";

/// What curl answered: the body, and the HTTP status.
pub struct Answered {
    pub body: String,
    pub status: u16,
}

/// `value` as a quoted string of curl config.
pub fn quoted(value: &str) -> String {
    let mut quoted = String::from("\"");
    for c in value.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// Runs `command` with `input` on its stdin, a secret kept off its command
/// line: its output, stdout and stderr captured.
pub fn piped(command: &mut Command, input: &str) -> io::Result<Output> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    child.wait_with_output()
}

/// Runs curl with `args` before the URL `url`, `config` on its stdin: what
/// it answered, or why it could not (curl's own message).
pub fn run(args: &[&str], url: &str, config: &str) -> Result<Answered, String> {
    let mut command = Command::new(PROGRAM);
    command
        .args(["--silent", "--show-error", "--max-time", MAX_TIME])
        .args(["--config", "-", "--write-out", "\n%{http_code}"])
        .args(args)
        .arg(url);
    let output = piped(&mut command, config).map_err(|error| format!("{PROGRAM}: {error}"))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{PROGRAM} {url}: {} ({})",
            said.trim(),
            output.status
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (body, status) = stdout.rsplit_once('\n').unwrap_or(("", &stdout));
    let status = status
        .trim()
        .parse()
        .map_err(|_| format!("{PROGRAM} {url}: no HTTP status in what it printed"))?;
    Ok(Answered {
        body: String::from(body),
        status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quote_a_backslash_and_a_newline_are_escaped_so_the_value_stays_one_string() {
        assert_eq!(quoted("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
    }
}
