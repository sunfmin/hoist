//! A seeded simulation of `hoist apply` run twice at once, stopped and run
//! again: `truefit sim` runs it (tests/sim), and each line it prints is a
//! state of models/Apply.tla.
//!
//! It runs the real binary against the stand-ins of curl and optokens. The
//! region lacks one rule of its security group and its Postgres, which need
//! nothing of each other. Each call that reads or makes one of them, or the
//! password, waits on a socket until the simulation lets it through, and one
//! run moves at a time, so the seed alone orders them. The seed also stops a
//! run between any two such calls, loses the answer of a create the cloud
//! made (curl's time ran out), and chooses when the cloud shows a create.
//!
//! An apply begins beside another only once a password is kept: ADR 0007
//! promises nothing of the password of two that both find none. `--at-once`
//! after the seed lets them, to see it lost.
//!
//! The same program is the `curl` and `optokens` the runs find on their
//! PATH (`front`): it asks the simulation, then runs the stand-in.

use std::{
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::symlink,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode, Stdio},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

/// The events the seed chooses; after them every run goes on to its end.
const EVENTS: u64 = 70;
/// The applies one seed begins, at most: `Begins` of models/Apply.cfg.
const BEGINS: u64 = 5;
/// The location of the region applied.
const LOCATION: &str = "ap-singapore";
/// Set for a run's `front`: its number, the directory of the stand-ins.
const RUN: &str = "HOIST_SIM_RUN";
const STAND_INS: &str = "HOIST_SIM_STAND_INS";
const SOCKET: &str = "HOIST_SIM_SOCKET";

/// What a run waits to do.
#[derive(Clone, Copy, PartialEq)]
enum Ask {
    ReadRule,
    ReadPostgres,
    CreateRule,
    CreatePostgres,
    Get,
    Put,
}

/// Each call's name on the wire, and its `pc` in the model.
const ASKS: [(Ask, &str, &str); 6] = [
    (Ask::ReadRule, "DescribeSecurityGroupPolicies", "read_rule"),
    (Ask::ReadPostgres, "DescribeDBInstances", "read_postgres"),
    (
        Ask::CreateRule,
        "CreateSecurityGroupPolicies",
        "create_rule",
    ),
    (Ask::CreatePostgres, "CreateInstances", "create_postgres"),
    (Ask::Get, "get", "get"),
    (Ask::Put, "put", "put"),
];

/// The next call of `run` as the model names it, "" when none is under way.
fn pc(run: &Option<Run>) -> &'static str {
    let ask = run.as_ref().map(|run| run.ask);
    let found = ASKS.iter().find(|(known, ..)| Some(*known) == ask);
    found.map_or("", |(.., pc)| *pc)
}

fn main() -> ExitCode {
    let mut args = env::args();
    let program = args.next().unwrap_or_default();
    match Path::new(&program)
        .file_name()
        .and_then(|name| name.to_str())
    {
        Some("curl") => front("fake-curl"),
        Some("optokens") => front("fake-optokens"),
        _ => {
            let seed = args.next().expect("a seed");
            let at_once = args.next().is_some_and(|arg| arg == "--at-once");
            Sim::new(&seed, at_once).run();
            ExitCode::SUCCESS
        }
    }
}

/// Runs `stand_in` as it was called, once the simulation lets it: at once
/// for a call the simulation does not order.
fn front(stand_in: &str) -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let name = if stand_in == "fake-optokens" {
        args[0].as_str()
    } else {
        let action = input.split("X-TC-Action: ").nth(1).unwrap_or("");
        action.split('"').next().unwrap_or("")
    };
    let mut verb = String::from("go");
    let mut held = None;
    if ASKS.iter().any(|(_, ask, _)| *ask == name) {
        let mut stream = UnixStream::connect(env::var(SOCKET).unwrap()).unwrap();
        writeln!(stream, "{} {name}", env::var(RUN).unwrap()).unwrap();
        verb.clear();
        let _ = BufReader::new(&stream).read_line(&mut verb);
        // The run was stopped: its call was never made.
        if verb.is_empty() {
            return ExitCode::FAILURE;
        }
        held = Some(stream);
    }
    let mut child = Command::new(Path::new(&env::var(STAND_INS).unwrap()).join(stand_in))
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    // The call took effect: the simulation looks, then lets its answer go.
    if let Some(mut stream) = held {
        let _ = writeln!(stream, "done");
        let _ = BufReader::new(&stream).read_line(&mut String::new());
    }
    if verb.trim() == "lose" {
        eprintln!("curl: (28) Operation timed out");
        return ExitCode::from(28);
    }
    let _ = std::io::stdout().write_all(&output.stdout);
    ExitCode::from(u8::try_from(output.status.code().unwrap_or(1)).unwrap_or(1))
}

/// The one random source: splitmix64.
struct Rng(u64);

impl Rng {
    /// A seed is a decimal number, or any other text, hashed (FNV-1a).
    fn new(seed: &str) -> Rng {
        Rng(seed.parse().unwrap_or_else(|_| {
            seed.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
            })
        }))
    }

    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }
}

/// An `apply` under way, waiting to do `ask`.
struct Run {
    child: Child,
    ask: Ask,
    stream: UnixStream,
}

/// The creates one apply made.
#[derive(Clone, Copy, Default)]
struct Calls {
    rule: u64,
    postgres: u64,
}

struct Sim {
    rng: Rng,
    at_once: bool,
    dir: PathBuf,
    stand_ins: PathBuf,
    listener: UnixListener,
    runs: [Option<Run>; 2],
    calls: [Calls; 2],
    begun: u64,
    step: u64,
    /// Every password seen, its number its place from 1: none is printed.
    passwords: Vec<String>,
    /// The password of each Postgres made.
    made: Vec<usize>,
    /// What the cloud made and does not show yet, and whether it shows one.
    late: [Vec<Value>; 2],
    shown: [bool; 2],
}

/// The state's lists of what is made late, and their names in a line.
const KINDS: [(&str, &str); 2] = [("rules", "rule"), ("databases", "postgres")];

impl Drop for Sim {
    fn drop(&mut self) {
        for run in self.runs.iter_mut().flatten() {
            let _ = run.child.kill();
            let _ = run.child.wait();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl Sim {
    fn new(seed: &str, at_once: bool) -> Sim {
        let stand_ins = env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let dir = env::temp_dir().join(format!("hoist-sim-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (path, curl, optokens) in [
            ("plain", "fake-curl", "fake-optokens"),
            ("held", "sim", "sim"),
        ] {
            let path = dir.join(path);
            fs::create_dir_all(&path).unwrap();
            symlink(stand_ins.join(curl), path.join("curl")).unwrap();
            symlink(stand_ins.join(optokens), path.join("optokens")).unwrap();
        }
        fs::write(dir.join("hoist.toml"), hoist_core::config::template("shop")).unwrap();
        let listener = UnixListener::bind(dir.join("socket")).unwrap();
        listener.set_nonblocking(true).unwrap();
        let sim = Sim {
            rng: Rng::new(seed),
            at_once,
            dir,
            stand_ins,
            listener,
            runs: [None, None],
            calls: [Calls::default(); 2],
            begun: 0,
            step: 0,
            passwords: Vec::new(),
            made: Vec::new(),
            late: [Vec::new(), Vec::new()],
            shown: [false, false],
        };
        // The region whole, then without the two, as if never made.
        let made = sim.apply("plain", 0).wait().unwrap();
        assert!(made.success(), "the region is made");
        sim.state(|region| {
            region["rules"].as_array_mut().unwrap().remove(0);
            region["databases"] = json!([]);
        });
        fs::remove_file(sim.dir.join("optokens.json")).unwrap();
        fs::remove_file(sim.dir.join("curl.log")).unwrap();
        sim
    }

    /// The binary's `apply`, on the PATH `path`.
    fn apply(&self, path: &str, run: usize) -> Child {
        Command::new(self.stand_ins.parent().unwrap().join("hoist"))
            .args(["apply", "--region", "intl"])
            .current_dir(&self.dir)
            .env_clear()
            .env("PATH", self.dir.join(path))
            .env("TENCENTCLOUD_SECRET_ID", "standin-id")
            .env("TENCENTCLOUD_SECRET_KEY", "standin-key")
            .env("FAKE_CURL_STATE", self.dir.join("state.json"))
            .env("FAKE_CURL_LOG", self.dir.join("curl.log"))
            .env("FAKE_OPTOKENS_STATE", self.dir.join("optokens.json"))
            .env("HOIST_POLL_MS", "0")
            .env(RUN, run.to_string())
            .env(STAND_INS, &self.stand_ins)
            .env(SOCKET, self.dir.join("socket"))
            .stdout(Stdio::null())
            .spawn()
            .expect("the binary runs: cargo build -p hoist")
    }

    /// Changes what the cloud holds of the region.
    fn state(&self, change: impl FnOnce(&mut Value)) {
        let path = self.dir.join("state.json");
        let mut state: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        change(&mut state["regions"][LOCATION]);
        fs::write(path, state.to_string()).unwrap();
    }

    /// Waits until the run `index` asks for its next call, or ends: whether
    /// it ended well.
    fn settle(&mut self, index: usize, mut child: Child) -> bool {
        let since = Instant::now();
        loop {
            if let Ok((stream, _)) = self.listener.accept() {
                stream.set_nonblocking(false).unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let (run, name) = line.trim().split_once(' ').unwrap();
                assert_eq!(run, index.to_string(), "one run moves at a time");
                let (ask, ..) = ASKS.iter().find(|(_, ask, _)| *ask == name).unwrap();
                self.runs[index] = Some(Run {
                    child,
                    ask: *ask,
                    stream,
                });
                return true;
            }
            if let Some(status) = child.try_wait().unwrap() {
                return status.success();
            }
            assert!(since.elapsed() < Duration::from_secs(60), "a run hangs");
            thread::sleep(Duration::from_micros(200));
        }
    }

    /// The number of `password`.
    fn number(&mut self, password: &str) -> usize {
        if let Some(index) = self.passwords.iter().position(|known| known == password) {
            return index + 1;
        }
        self.passwords.push(String::from(password));
        self.passwords.len()
    }

    /// The password kept: 0 when none is.
    fn kept(&mut self) -> usize {
        let text = fs::read_to_string(self.dir.join("optokens.json")).unwrap_or_default();
        let state: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        match state["shop"]["POSTGRES_PASSWORD_INTL"].as_str() {
            Some(password) => self.number(password),
            None => 0,
        }
    }

    /// Lets the run `index` make its call, its answer lost when `lose`.
    fn go(&mut self, index: usize, lose: bool) {
        let Run {
            child,
            ask,
            mut stream,
        } = self.runs[index].take().unwrap();
        writeln!(stream, "{}", if lose { "lose" } else { "go" }).unwrap();
        BufReader::new(&stream)
            .read_line(&mut String::new())
            .unwrap();
        match ask {
            Ask::CreateRule => {
                self.calls[index].rule += 1;
                self.hide(0);
            }
            Ask::CreatePostgres => {
                self.calls[index].postgres += 1;
                let log = fs::read_to_string(self.dir.join("curl.log")).unwrap();
                let call: Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
                let password = self.number(call["body"]["AdminPassword"].as_str().unwrap());
                self.made.push(password);
                self.hide(1);
            }
            _ => {}
        }
        drop(stream);
        let well = self.settle(index, child);
        assert!(well || lose, "an apply that lost no answer ends well");
    }

    /// Takes back what the cloud just made of `kind`, until `show`.
    fn hide(&mut self, kind: usize) {
        if !self.shown[kind] {
            let mut item = None;
            self.state(|region| item = region[KINDS[kind].0].as_array_mut().unwrap().pop());
            self.late[kind].extend(item);
        }
    }

    /// The cloud shows what it made of `kind`.
    fn show(&mut self, kind: usize) {
        let late = std::mem::take(&mut self.late[kind]);
        self.state(|region| region[KINDS[kind].0].as_array_mut().unwrap().extend(late));
        self.shown[kind] = true;
    }

    /// Takes one event, and says which; `calm`: no run begins, stops or
    /// loses an answer any more.
    fn event(&mut self, calm: bool) -> Option<String> {
        let mut events: Vec<(u64, &str, usize)> = Vec::new();
        let alone = self.runs.iter().all(Option::is_none);
        let may_begin = self.at_once || alone || self.kept() != 0;
        for (index, run) in self.runs.iter().enumerate() {
            match run {
                Some(run) => {
                    events.push((12, "go", index));
                    if !calm {
                        events.push((1, "stop", index));
                        if matches!(run.ask, Ask::CreateRule | Ask::CreatePostgres) {
                            events.push((6, "lose", index));
                        }
                    }
                }
                None if !calm && may_begin && self.begun < BEGINS => {
                    events.push((6, "begin", index));
                }
                None => {}
            }
        }
        for (kind, late) in self.late.iter().enumerate() {
            if !late.is_empty() {
                events.push((2, "show", kind));
            }
        }
        let weights: u64 = events.iter().map(|(weight, ..)| weight).sum();
        if weights == 0 {
            return None;
        }
        let mut at = self.rng.below(weights);
        let (_, event, index) = *events
            .iter()
            .find(|(weight, ..)| {
                let found = at < *weight;
                at = at.saturating_sub(*weight);
                found
            })
            .unwrap();
        if event == "show" {
            self.show(index);
            return Some(format!("show {}", KINDS[index].1));
        }
        let said = format!("{event} {} {}", index + 1, pc(&self.runs[index]));
        match event {
            "begin" => {
                self.begun += 1;
                self.calls[index] = Calls::default();
                let child = self.apply("held", index);
                assert!(self.settle(index, child), "an apply begins");
            }
            "stop" => {
                let mut run = self.runs[index].take().unwrap();
                run.child.kill().unwrap();
                run.child.wait().unwrap();
            }
            _ => self.go(index, event == "lose"),
        }
        Some(String::from(said.trim_end()))
    }

    /// ADR 0002: within one apply, no step is taken twice.
    fn step_never_taken_twice(&self) -> bool {
        self.calls
            .iter()
            .all(|calls| calls.rule <= 1 && calls.postgres <= 1)
    }

    /// ADR 0007: the password kept is the one every Postgres was made with.
    fn postgres_password_never_lost(&self, kept: usize) -> bool {
        self.made.iter().all(|password| *password == kept)
    }

    fn run(&mut self) {
        while let Some(event) = self.event(self.step >= EVENTS) {
            self.step += 1;
            let kept = self.kept();
            let mut checked = Vec::new();
            if self
                .calls
                .iter()
                .any(|calls| calls.rule + calls.postgres > 0)
            {
                checked.push(("step-never-taken-twice", self.step_never_taken_twice()));
            }
            if !self.made.is_empty() {
                let holds = self.postgres_password_never_lost(kept);
                checked.push(("postgres-password-never-lost", holds));
            }
            let calls = self
                .calls
                .map(|calls| json!({ "rule": calls.rule, "postgres": calls.postgres }));
            let names: Vec<&str> = checked.iter().map(|(name, _)| *name).collect();
            println!(
                "{}",
                json!({ "step": self.step, "event": event, "checked": names, "state": {
                    "pc": self.runs.each_ref().map(pc),
                    "calls": calls,
                    "kept": kept,
                    "made": self.made,
                    "shown": { "rule": self.shown[0], "postgres": self.shown[1] },
                }})
            );
            if let Some((name, _)) = checked.iter().find(|(_, holds)| !holds) {
                println!(
                    "{}",
                    json!({ "verdict": "fail", "invariant": name, "step": self.step })
                );
                return;
            }
        }
        println!("{}", json!({ "verdict": "pass" }));
    }
}
