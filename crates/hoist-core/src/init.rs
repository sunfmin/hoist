//! What `hoist init` decides, from the service's name and the `hoist.toml`
//! already there: what to write, and what it answers.

use crate::config::{self, FILE};
use crate::{Answer, BINARY, Fault, Refusal};

/// What `hoist init` does to the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Writes the file, whole.
    Write(String),
    /// Removes the file.
    Remove,
    /// Leaves the world as it is.
    Nothing,
}

/// What `hoist init` asked: the directory, the service, and whether to
/// remove the file it writes instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Init<'a> {
    pub dir: &'a str,
    pub service: &'a str,
    pub remove: bool,
}

/// Decides `init`, given `existing`, the file's text if there is one: the
/// step, and the answer it gives once the step is done.
pub fn decide(init: &Init, existing: Option<&str>) -> (Step, Answer) {
    if !config::is_name(init.service) {
        let fault = Fault {
            code: Refusal::Invalid,
            message: format!("--service \"{}\" is not a name", init.service),
            fix: format!(
                "give --service lowercase letters, digits and `-`, a letter first, at most {} characters",
                config::NAME_MAX
            ),
        };
        return (Step::Nothing, Answer::refused(vec![fault]));
    }
    let written = config::template(init.service);
    let path = path(init.dir);
    let same = existing.map(|text| text == written);
    let step = match (init.remove, same) {
        (false, None) => Step::Write(written),
        (true, Some(true)) => Step::Remove,
        (false, Some(true)) | (true, None) => Step::Nothing,
        (false, Some(false)) => {
            let fault = Fault {
                code: Refusal::Exists,
                message: format!("{path} is there already, and is not what init writes"),
                fix: format!("edit {path} by hand; `{BINARY} check` reads it"),
            };
            return (Step::Nothing, Answer::refused(vec![fault]));
        }
        (true, Some(false)) => {
            let fault = Fault {
                code: Refusal::Edited,
                message: format!("{path} is not what init writes for this service"),
                fix: format!("remove {path} by hand, if its edits are not to be kept"),
            };
            return (Step::Nothing, Answer::refused(vec![fault]));
        }
    };
    // The undo of a write removes, of a remove writes again.
    let undo = match step {
        Step::Write(_) => Some(vec![line(init, true)]),
        Step::Remove => Some(vec![line(init, false)]),
        Step::Nothing => None,
    };
    let changed = undo.is_some();
    (
        step,
        Answer::Init {
            path,
            changed,
            undo,
        },
    )
}

/// The file's path in `dir`.
pub fn path(dir: &str) -> String {
    format!("{dir}/{FILE}")
}

/// The `init` command line for `init`'s directory and service, with
/// `--remove` when `remove`.
fn line(init: &Init, remove: bool) -> String {
    let dir = quoted(init.dir);
    // A name hoist takes needs no quotes.
    let mut line = format!("{BINARY} init --dir {dir} --service {}", init.service);
    if remove {
        line.push_str(" --remove");
    }
    line
}

/// `word` as one shell word: as it is when it needs no quotes, else in
/// single quotes.
fn quoted(word: &str) -> String {
    let mut plain = !word.is_empty();
    for c in word.chars() {
        if !c.is_ascii_alphanumeric() && !matches!(c, '/' | '.' | '_' | '-') {
            plain = false;
        }
    }
    if plain {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', r"'\''"))
}
