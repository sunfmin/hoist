//! `hoist migrate run`, the real binary against a throwaway Postgres
//! cluster of its own (tests/postgres.sh): the store's migration lock, and
//! its version before and after.

use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use agent_cli_runtime::cluster::Cluster;
use postgres::{Client, NoTls};
use serde_json::{Value, json};

/// The binary cargo built for these tests.
const BINARY: &str = env!("CARGO_BIN_EXE_hoist");

/// The variable the tests hand the store's connection string in.
const STORE: &str = "SHOP_DB";

/// A cluster of its own for `name`, its store at `version` of the
/// runtime's `store_version`, and a scratch directory.
fn store(name: &str, version: i64) -> (Cluster, PathBuf) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/postgres.sh");
    let cluster = Cluster::start(&script, name);
    let mut client = Client::connect(&cluster.url(), NoTls).unwrap();
    client
        .batch_execute("CREATE TABLE store_version (version BIGINT NOT NULL)")
        .unwrap();
    client
        .execute("INSERT INTO store_version VALUES ($1)", &[&version])
        .unwrap();
    let dir = cluster.dir.join("work");
    std::fs::create_dir_all(&dir).unwrap();
    (cluster, dir)
}

/// `hoist migrate run` against `cluster`, its command `sh -c script`.
fn migrate(cluster: &Cluster, script: &str) -> Command {
    let mut command = Command::new(BINARY);
    command
        .args(["migrate", "run", "--store", STORE, "--", "sh", "-c", script])
        .env(STORE, cluster.url())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// What `output` printed, as JSON, and its exit code.
fn answer(output: Output) -> (Value, i32) {
    let stdout = String::from_utf8(output.stdout).unwrap();
    let answer =
        serde_json::from_str(&stdout).unwrap_or_else(|_| panic!("one JSON object: {stdout}"));
    (answer, output.status.code().unwrap())
}

/// Waits for `path` to be there, at most ten seconds.
fn wait_for(path: &Path, first: &mut Child) {
    let start = Instant::now();
    while !path.exists() {
        if let Ok(Some(status)) = first.try_wait() {
            panic!("the first migrate ended before its command started: {status}");
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{path:?} never came"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn of_two_migrates_at_once_only_one_runs_its_command() {
    let (cluster, dir) = store("two", 3);
    let ran = dir.join("ran");
    let go = dir.join("go");
    // The first holds the lock until the test lets it go; each run of the
    // command is one line of `ran`.
    let held = format!(
        "echo run >> {ran}; while [ ! -e {go} ]; do sleep 0.02; done",
        ran = ran.display(),
        go = go.display()
    );
    let mut first = migrate(&cluster, &held).spawn().unwrap();
    wait_for(&ran, &mut first);

    let once = format!("echo run >> {}", ran.display());
    let (second, code) = answer(migrate(&cluster, &once).output().unwrap());
    assert_eq!(second["faults"][0]["code"], "locked", "{second}");
    assert_eq!(code, 14, "{second}");

    // The first's command migrates the store to 5, then ends.
    let mut client = Client::connect(&cluster.url(), NoTls).unwrap();
    client
        .execute("UPDATE store_version SET version = 5", &[])
        .unwrap();
    std::fs::write(&go, "").unwrap();
    let (first, code) = answer(first.wait_with_output().unwrap());
    assert_eq!((first, code), (json!({"before": 3, "after": 5}), 0));
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), "run\n");

    // The lock is let go with the first: the next runs.
    let (third, code) = answer(migrate(&cluster, &once).output().unwrap());
    assert_eq!((third, code), (json!({"before": 5, "after": 5}), 0));
}

#[test]
fn a_store_not_yet_made_is_at_version_0_and_a_failed_command_is_refused() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/postgres.sh");
    let cluster = Cluster::start(&script, "fail");
    let (answer, code) = answer(
        migrate(&cluster, "echo '{\"error\": \"store_newer\"}'; exit 3")
            .output()
            .unwrap(),
    );
    assert_eq!(answer["faults"][0]["code"], "migration", "{answer}");
    assert_eq!(code, 15, "{answer}");
    let message = answer["error"].as_str().unwrap();
    assert!(message.contains("store_newer"), "{message}");
    assert!(message.contains("at version 0"), "{message}");

    // So is one that does not start.
    let mut absent = Command::new(BINARY);
    absent
        .args([
            "migrate",
            "run",
            "--store",
            STORE,
            "--",
            "/nonexistent/shop",
        ])
        .env(STORE, cluster.url());
    let (absent, code) = self::answer(absent.output().unwrap());
    assert_eq!(absent["faults"][0]["code"], "migration", "{absent}");
    assert_eq!(code, 15, "{absent}");
    let message = absent["error"].as_str().unwrap();
    assert!(
        message.contains("/nonexistent/shop did not run"),
        "{message}"
    );

    // A version table hoist cannot read is the store's fault, not version 0:
    // the command never runs.
    let mut client = Client::connect(&cluster.url(), NoTls).unwrap();
    client
        .batch_execute("CREATE TABLE store_version (release TEXT)")
        .unwrap();
    let (unread, code) = self::answer(migrate(&cluster, "echo ran; exit 3").output().unwrap());
    assert_eq!(unread["faults"][0]["code"], "store", "{unread}");
    assert_eq!(code, 16, "{unread}");
}

#[test]
fn a_store_it_cannot_reach_is_refused() {
    let mut command = Command::new(BINARY);
    command
        .args(["migrate", "run", "--store", STORE, "--", "true"])
        .env(STORE, "host=/nonexistent user=postgres dbname=postgres");
    let (answer, code) = answer(command.output().unwrap());
    assert_eq!(answer["faults"][0]["code"], "store", "{answer}");
    assert_eq!(code, 16, "{answer}");
}
