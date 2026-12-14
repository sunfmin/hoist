//! The real binary: what it prints on stdout and how it exits.

use std::process::Command;

/// The binary cargo built for these tests.
const BINARY: &str = env!("CARGO_BIN_EXE_hoist");

/// The binary, to run with `args`.
fn binary(args: &[&str]) -> Command {
    let mut command = Command::new(BINARY);
    command.args(args);
    command
}

/// Runs `command`: its stdout, as JSON, and its exit code.
fn run(mut command: Command) -> (serde_json::Value, i32) {
    let output = command.output().expect("the binary runs");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    let answer = serde_json::from_str(&stdout).expect("one JSON object");
    (answer, output.status.code().expect("the binary exits"))
}

#[test]
fn doctor_answers_its_findings_and_exits_0() {
    let mut command = binary(&["doctor"]);
    command
        .env("TENCENTCLOUD_SECRET_ID", "standin-id")
        .env("TENCENTCLOUD_SECRET_KEY", "standin-key");
    let answer = run(command);
    assert_eq!(answer, (serde_json::json!({ "findings": [] }), 0));
}

#[test]
fn doctor_names_missing_credentials_with_their_fix() {
    let mut command = binary(&["doctor"]);
    command
        .env_remove("TENCENTCLOUD_SECRET_ID")
        .env_remove("TENCENTCLOUD_SECRET_KEY");
    let (answer, code) = run(command);
    assert_eq!(code, 0);
    let findings = answer["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{answer}");
    assert!(
        findings[0]["finding"]
            .as_str()
            .unwrap()
            .contains("TENCENTCLOUD_SECRET_ID")
    );
    assert!(
        findings[0]["fix"]
            .as_str()
            .unwrap()
            .contains("optokens env")
    );
}

#[test]
fn doctor_names_a_missing_curl_with_its_fix() {
    let path = scratch("doctor-no-curl");
    let mut command = binary(&["doctor"]);
    command
        .env("PATH", &*path)
        .env("TENCENTCLOUD_SECRET_ID", "standin-id")
        .env("TENCENTCLOUD_SECRET_KEY", "standin-key");
    let (answer, code) = run(command);
    assert_eq!(code, 0);
    let findings = answer["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{answer}");
    let finding = findings[0]["finding"].as_str().unwrap();
    assert!(finding.contains("`curl` does not run"), "{finding}");
    let fix = findings[0]["fix"].as_str().unwrap();
    assert!(fix.contains("install curl"), "{fix}");
}

#[test]
fn version_answers_the_release_it_was_built_as() {
    let output = Command::new(BINARY).arg("--version").output().unwrap();
    let version = option_env!("HOIST_RELEASE");
    let version = version.unwrap_or(env!("CARGO_PKG_VERSION"));
    let said = String::from_utf8(output.stdout).unwrap();
    let expected = format!("hoist {version}\n");
    assert_eq!((said, output.status.code()), (expected, Some(0)));
}

#[test]
fn an_unknown_argument_is_refused_with_its_fix_and_exits_2() {
    let (answer, code) = run(binary(&["doctor", "--nope"]));
    assert_eq!(code, 2);
    assert_eq!(answer["faults"][0]["code"], "usage");
    assert!(
        answer["error"].as_str().unwrap().contains("--nope"),
        "{answer}"
    );
    assert!(
        answer["faults"][0]["fix"]
            .as_str()
            .unwrap()
            .contains("--help"),
        "{answer}"
    );
}

/// A new empty directory of its own for `test`, under the system's temp,
/// removed when the test ends, passed or failed.
struct Scratch(std::path::PathBuf);

impl std::ops::Deref for Scratch {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(test: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("hoist-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

/// The binary, to run with `args` then `--dir <dir>`.
fn in_dir(dir: &std::path::Path, args: &[&str]) -> Command {
    let mut command = binary(args);
    command.arg("--dir").arg(dir);
    command
}

#[test]
fn init_writes_a_file_check_reads() {
    let dir = scratch("init-check");
    let (answer, code) = run(in_dir(&dir, &["init", "--service", "shop"]));
    assert_eq!(
        (answer["changed"].as_bool(), code),
        (Some(true), 0),
        "{answer}"
    );
    let written = std::fs::read_to_string(dir.join("hoist.toml")).unwrap();
    assert!(hoist_core::config::parse(&written).is_ok());
    let answer = run(in_dir(&dir, &["check"]));
    let expected = serde_json::json!({ "service": "shop", "regions": ["intl", "cn"] });
    assert_eq!(answer, (expected, 0));
}

#[test]
fn init_run_twice_changes_nothing_never_removes_an_edited_file_and_its_undo_restores_the_directory()
{
    let dir = scratch("init-twice-undo");
    let (answer, _) = run(in_dir(&dir, &["init", "--service", "shop"]));
    let undo = answer["undo"][0].as_str().unwrap();
    let (again, code) = run(in_dir(&dir, &["init", "--service", "shop"]));
    assert_eq!(code, 0, "second init: {again}");
    assert_eq!(again["changed"], false, "second init: {again}");
    assert!(again.get("undo").is_none(), "second init: {again}");
    // The file is not the one init writes for `other`: edited, kept.
    let (edited, code) = run(in_dir(&dir, &["init", "--service", "other", "--remove"]));
    assert_eq!(
        (edited["faults"][0]["code"].as_str(), code),
        (Some("edited"), 7),
        "remove of an edited file: {edited}"
    );
    assert!(dir.join("hoist.toml").exists(), "an edited file is kept");
    let words = undo.split(' ').skip(1).collect::<Vec<_>>();
    assert_eq!(
        words,
        [
            "init",
            "--dir",
            dir.to_str().unwrap(),
            "--service",
            "shop",
            "--remove"
        ]
    );
    let (answer, code) = run(binary(&words));
    assert_eq!(
        (answer["changed"].as_bool(), code),
        (Some(true), 0),
        "{answer}"
    );
    assert!(!dir.join("hoist.toml").exists());
}

#[test]
fn init_dry_run_writes_nothing() {
    let dir = scratch("init-dry-run");
    let (answer, code) = run(in_dir(&dir, &["init", "--service", "shop", "--dry-run"]));
    assert_eq!(
        (answer["changed"].as_bool(), code),
        (Some(true), 0),
        "{answer}"
    );
    assert!(!dir.join("hoist.toml").exists());
}

#[test]
fn init_never_writes_over_another_file_and_exits_6() {
    let dir = scratch("init-exists");
    std::fs::write(dir.join("hoist.toml"), "version = 1\n").unwrap();
    let (answer, code) = run(in_dir(&dir, &["init", "--service", "shop"]));
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("exists"), 6)
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("hoist.toml")).unwrap(),
        "version = 1\n"
    );
}

#[test]
fn init_refuses_a_service_that_is_not_a_name_and_exits_5() {
    let dir = scratch("init-name");
    let (answer, code) = run(in_dir(&dir, &["init", "--service", "Shop"]));
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("invalid"), 5)
    );
    assert!(
        answer["faults"][0]["fix"]
            .as_str()
            .unwrap()
            .contains("--service")
    );
}

#[test]
fn check_without_a_file_is_missing_and_exits_3() {
    let dir = scratch("check-missing");
    let (answer, code) = run(in_dir(&dir, &["check"]));
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("missing"), 3)
    );
    assert!(
        answer["faults"][0]["fix"]
            .as_str()
            .unwrap()
            .contains("hoist init")
    );
}

#[test]
fn check_of_a_file_that_does_not_read_is_malformed_and_exits_4() {
    let dir = scratch("check-malformed");
    std::fs::write(dir.join("hoist.toml"), "version = 1\nbogus = true\n").unwrap();
    let (answer, code) = run(in_dir(&dir, &["check"]));
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("malformed"), 4)
    );
}

#[test]
fn check_of_a_file_that_is_not_utf8_is_an_io_fault_and_exits_8() {
    let dir = scratch("check-not-utf8");
    std::fs::write(dir.join("hoist.toml"), [0xff, 0xfe, b'\n']).unwrap();
    let (answer, code) = run(in_dir(&dir, &["check"]));
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("io"), 8)
    );
}

#[test]
fn check_names_every_broken_rule_and_exits_5() {
    let dir = scratch("check-invalid");
    let text = hoist_core::config::template("shop")
        .replacen("desired = 2", "desired = 9", 1)
        .replacen("health_check = \"/readyz\"", "health_check = \"readyz\"", 1);
    std::fs::write(dir.join("hoist.toml"), text).unwrap();
    let (answer, code) = run(in_dir(&dir, &["check"]));
    assert_eq!(code, 5);
    let faults = answer["faults"].as_array().unwrap();
    assert_eq!(faults.len(), 2, "{answer}");
    assert!(faults.iter().all(|fault| fault["code"] == "invalid"));
}

#[test]
fn no_help_text_holds_an_unfilled_constant() {
    let output = Command::new(BINARY).args(["help", "all"]).output().unwrap();
    let manual = String::from_utf8(output.stdout).unwrap();
    assert!(manual.contains("hoist.toml"));
    assert!(!manual.contains("{const:"), "{manual}");
}

#[test]
fn secrets_run_with_no_secret_runs_the_command_in_its_place_without_the_token() {
    let output = binary(&[
        "secrets",
        "run",
        "--",
        "/bin/sh",
        "-c",
        "echo \"token: ${HOIST_OP_TOKEN:-none}\"; exit 3",
    ])
    .env("HOIST_OP_TOKEN", "ops_standin")
    .output()
    .unwrap();
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "token: none\n");
    assert_eq!(output.status.code(), Some(3));
}

#[test]
fn secrets_run_refuses_an_env_that_is_not_a_binding() {
    let command = binary(&["secrets", "run", "--env", "db=postgres", "--", "/bin/true"]);
    let (answer, code) = run(command);
    assert_eq!(
        (answer["faults"][0]["code"].as_str(), code),
        (Some("usage"), 2),
        "{answer}"
    );
}

#[test]
fn secrets_run_refuses_two_vaults_and_no_command() {
    let two = [
        "secrets",
        "run",
        "--env",
        "A=op://shop/a/b",
        "--env",
        "B=op://other/a/b",
        "--",
        "/bin/true",
    ];
    for (args, said) in [
        (&two[..], "B names a vault other than shop"),
        (&["secrets", "run"], "no command to run"),
    ] {
        let (answer, code) = run(binary(args));
        assert_eq!(
            (answer["faults"][0]["code"].as_str(), code),
            (Some("usage"), 2),
            "{answer}"
        );
        assert!(answer["error"].as_str().unwrap().contains(said), "{answer}");
    }
}

/// The token is the startup script's alone: with none there, the command is
/// not run, whatever `HOIST_OP_TOKEN` holds.
#[test]
fn secrets_run_without_a_token_at_its_url_runs_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("token-url");
    let curl = dir.join("curl");
    let ran = dir.join("ran");
    for (printed, said) in [
        ("missing\\n404", "answered HTTP 404"),
        ("#!/bin/sh\\n200", "holds no token"),
    ] {
        let script = format!("#!/bin/sh\nwhile read -r _; do :; done\nprintf '{printed}'\n");
        std::fs::write(&curl, script).unwrap();
        std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = binary(&[
            "secrets",
            "run",
            "--token-url",
            "http://metadata.standin/user-data",
            "--env",
            "A=op://shop/a/b",
            "--",
            "/usr/bin/touch",
        ]);
        command
            .arg(&ran)
            .env("PATH", &*dir)
            .env("HOIST_OP_TOKEN", "ops_standin");
        let (answer, code) = run(command);
        assert_eq!(
            (answer["faults"][0]["code"].as_str(), code),
            (Some("credentials"), 9),
            "{answer}"
        );
        assert!(answer["error"].as_str().unwrap().contains(said), "{answer}");
        assert!(!ran.exists());
    }
}
