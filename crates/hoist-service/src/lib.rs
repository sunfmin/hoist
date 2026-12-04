//! `hoist`'s effect crate: `handle` answers every command. It reads the
//! world, asks `hoist_core` what to do, and does it; the binary calls it
//! in-process, and with `serve` a server calls it for a client.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use hoist_core::{
    Answer, Request, config,
    init::{self, Init, Step},
};

/// Answers `request`: the one function every command runs through.
pub fn handle(request: Request) -> Answer {
    match request {
        Request::Doctor => Answer::Doctor {
            findings: Vec::new(),
        },
        Request::Init {
            dir,
            service,
            remove,
            dry_run,
        } => run_init(&dir, &service, remove, dry_run),
        Request::Check { dir } => check(&dir),
    }
}

/// `hoist init`: decides from the file there, then writes, removes or
/// leaves it, unless `dry_run`.
fn run_init(dir: &str, service: &str, remove: bool, dry_run: bool) -> Answer {
    let path = init::path(dir);
    let existing = match read(&path) {
        Ok(existing) => existing,
        Err(answer) => return answer,
    };
    let asked = Init {
        dir,
        service,
        remove,
    };
    let (step, answer) = init::decide(&asked, existing.as_deref());
    if dry_run {
        return answer;
    }
    let done = match step {
        Step::Write(text) => write(Path::new(&path), &text),
        Step::Remove => fs::remove_file(&path),
        Step::Nothing => Ok(()),
    };
    match done {
        Ok(()) => answer,
        Err(error) => Answer::io(format!("{path}: {error}")),
    }
}

/// `hoist check`: reads the file and answers its service and regions.
fn check(dir: &str) -> Answer {
    let path = init::path(dir);
    let text = match read(&path) {
        Ok(Some(text)) => text,
        Ok(None) => return Answer::missing(path),
        Err(answer) => return answer,
    };
    match config::parse(&text) {
        Ok(config) => Answer::Checked {
            service: config.service,
            regions: config
                .regions
                .into_iter()
                .map(|region| region.name)
                .collect(),
        },
        Err(faults) => Answer::refused(faults),
    }
}

/// The text of `path`, none when it is not there.
fn read(path: &str) -> Result<Option<String>, Answer> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Answer::io(format!("{path}: {error}"))),
    }
}

/// Writes `text` to `path` whole: to a file beside it, flushed, renamed
/// over it, so a kill leaves no half-written file.
fn write(path: &Path, text: &str) -> io::Result<()> {
    let mut beside = path.as_os_str().to_owned();
    beside.push(format!(".{}.tmp", std::process::id()));
    let beside = Path::new(&beside);
    let mut file = fs::File::create(beside)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(beside, path).inspect_err(|_| {
        let _ = fs::remove_file(beside);
    })
}
