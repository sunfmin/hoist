//! What `hoist init` decides, at its seam: `init::decide`.

use hoist_core::{
    Answer, Refusal, config,
    init::{self, Init, Step},
};

const WRITE: Init = Init {
    dir: ".",
    service: "shop",
    remove: false,
};

const REMOVE: Init = Init {
    dir: ".",
    service: "shop",
    remove: true,
};

/// The code of `answer`'s first fault, none when it is no refusal.
fn refusal(answer: &Answer) -> Option<Refusal> {
    match answer {
        Answer::Refused { faults, .. } => Some(faults[0].code),
        _ => None,
    }
}

#[test]
fn no_file_is_written_whole_with_its_undo() {
    let (step, answer) = init::decide(&WRITE, None);
    assert_eq!(step, Step::Write(config::template("shop")));
    let undo = vec![String::from("hoist init --dir . --service shop --remove")];
    let expected = Answer::Init {
        path: String::from("./hoist.toml"),
        changed: true,
        undo: Some(undo),
    };
    assert_eq!(answer, expected);
}

#[test]
fn the_file_it_writes_is_left_as_it_is() {
    let written = config::template("shop");
    let (step, answer) = init::decide(&WRITE, Some(&written));
    assert_eq!(step, Step::Nothing);
    let expected = Answer::Init {
        path: String::from("./hoist.toml"),
        changed: false,
        undo: None,
    };
    assert_eq!(answer, expected);
}

#[test]
fn another_file_is_never_written_over() {
    let (step, answer) = init::decide(&WRITE, Some("version = 1\n"));
    assert_eq!(
        (step, refusal(&answer)),
        (Step::Nothing, Some(Refusal::Exists))
    );
}

#[test]
fn remove_removes_the_file_it_wrote_and_its_undo_writes_it_again() {
    let written = config::template("shop");
    let (step, answer) = init::decide(&REMOVE, Some(&written));
    assert_eq!(step, Step::Remove);
    let undo = vec![String::from("hoist init --dir . --service shop")];
    let expected = Answer::Init {
        path: String::from("./hoist.toml"),
        changed: true,
        undo: Some(undo),
    };
    assert_eq!(answer, expected);
}

#[test]
fn remove_never_removes_an_edited_file() {
    let edited = config::template("shop").replace("min = 2", "min = 1");
    let (step, answer) = init::decide(&REMOVE, Some(&edited));
    assert_eq!(
        (step, refusal(&answer)),
        (Step::Nothing, Some(Refusal::Edited))
    );
}

#[test]
fn remove_with_no_file_changes_nothing() {
    let (step, answer) = init::decide(&REMOVE, None);
    assert_eq!(step, Step::Nothing);
    assert!(matches!(
        answer,
        Answer::Init {
            changed: false,
            undo: None,
            ..
        }
    ));
}

#[test]
fn a_service_that_is_not_a_name_is_invalid_and_its_fix_names_the_flag() {
    let init = Init {
        service: "Shop\"",
        ..WRITE
    };
    let (step, answer) = init::decide(&init, None);
    assert_eq!(
        (step, refusal(&answer)),
        (Step::Nothing, Some(Refusal::Invalid))
    );
    let Answer::Refused { faults, .. } = answer else {
        unreachable!()
    };
    assert!(faults[0].fix.contains("--service"), "{}", faults[0].fix);
}

#[test]
fn a_directory_with_a_space_is_quoted_in_the_undo() {
    let init = Init {
        dir: "my repo/it's",
        ..WRITE
    };
    let (_, answer) = init::decide(&init, None);
    let Answer::Init {
        undo: Some(undo), ..
    } = answer
    else {
        unreachable!()
    };
    assert_eq!(
        undo,
        ["hoist init --dir 'my repo/it'\\''s' --service shop --remove"]
    );
}

#[test]
fn every_name_init_takes_writes_a_file_that_parses() {
    for name in ["a", "shop", "shop-2", &"a".repeat(config::NAME_MAX)] {
        let config = config::parse(&config::template(name)).unwrap();
        assert_eq!(config.service, name);
    }
}
