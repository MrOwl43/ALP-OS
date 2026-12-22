// SPDX-License-Identifier: AGPL-3.0-or-later
//! No secret in a log (ADR 0062), for the two ways in which text that this
//! project did not write can hold one: what another program said
//! ([`hide`]), and a panic's message ([`quiet_panics`]).

use std::collections::HashSet;

/// So many bytes of a secret in a row are no coincidence. Every password
/// ALP-OS accepts has at least eight characters.
const RUN: usize = 8;
/// A line of the input that is shorter goes only as a whole.
const SHORT: usize = 4;
const HIDDEN: &str = "<hidden>";

/// `text` (the output of a program) without any part of `secret` (what the
/// program got on its input: a password, a key, or several, one a line).
/// The programs ALP-OS runs do not repeat their input; this is for the one
/// that does after an update.
pub fn hide(text: &str, secret: &[u8]) -> String {
    let t = text.as_bytes();
    let mut gone = vec![false; t.len()];
    let runs: HashSet<&[u8]> = secret.windows(RUN).collect();
    for (at, w) in t.windows(RUN).enumerate() {
        if runs.contains(w) {
            gone[at..at + RUN].fill(true);
        }
    }
    for line in secret.split(|b| matches!(b, b'\n' | b'\r')) {
        if (SHORT..RUN).contains(&line.len()) {
            for (at, w) in t.windows(line.len()).enumerate() {
                if w == line {
                    gone[at..at + line.len()].fill(true);
                }
            }
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut hiding = false;
    for (at, c) in text.char_indices() {
        // A character goes when any of its bytes does.
        if gone[at..at + c.len_utf8()].contains(&true) {
            if !hiding {
                out.push_str(HIDDEN);
            }
            hiding = true;
        } else {
            out.push(c);
            hiding = false;
        }
    }
    out
}

/// What a panic writes to standard error: the place, and its message only
/// when that is a fixed text of the program. A made-up message can hold
/// what was being worked on (cutting a text in the middle of a letter
/// prints the text).
fn panic_line(payload: &dyn std::any::Any, place: Option<String>) -> String {
    let place = place.unwrap_or_else(|| "an unknown place".into());
    match payload.downcast_ref::<&'static str>() {
        Some(fixed) => format!("panicked at {place}: {fixed}"),
        None => format!("panicked at {place} (its message is not logged)"),
    }
}

/// From now on a panic of this program logs only [`panic_line`]. Call it
/// first in `main` of every program that handles a secret.
pub fn quiet_panics() {
    std::panic::set_hook(Box::new(|p| {
        eprintln!(
            "{}",
            panic_line(p.payload(), p.location().map(ToString::to_string))
        );
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_repeats_its_input_is_cut() {
        let s = b"correct horse 9\nab12cd34ef56\n";
        assert_eq!(
            hide("tool: 'correct horse 9' is not right (ab12cd34ef56)", s),
            "tool: '<hidden>' is not right (<hidden>)"
        );
        // A part of it, and two in a row.
        assert_eq!(hide("bad (horse 9\nab12)", s), "bad (<hidden>)");
        assert_eq!(hide("No key available.", s), "No key available.");
        assert_eq!(hide("", s), "");
        assert_eq!(hide("anything", b""), "anything");
    }

    #[test]
    fn other_alphabets_and_short_ones() {
        let s = "סיסמה ארוכה".as_bytes();
        assert_eq!(hide("x סיסמה ארוכה y", s), "x <hidden> y");
        // Bytes that end inside a letter take the letter with them.
        assert_eq!(hide("aééééé", &"ééééé".as_bytes()[1..]), "a<hidden>");
        assert_eq!(hide("pin 1234 no", b"1234\n"), "pin <hidden> no");
        assert_eq!(hide("yes y", b"y\n"), "yes y");
    }

    #[test]
    fn a_panic_tells_its_place_and_no_made_up_text() {
        let secret = String::from("hunter2-hunter2");
        let l = panic_line(&secret, Some("a.rs:1:2".into()));
        assert_eq!(l, "panicked at a.rs:1:2 (its message is not logged)");
        assert_eq!(
            panic_line(&"fixed", Some("a.rs:1:2".into())),
            "panicked at a.rs:1:2: fixed"
        );
        assert!(panic_line(&7, None).starts_with("panicked at an unknown place"));
    }

    /// `Zeroizing` holds nearly every secret of ALP-OS. It must print
    /// nothing of what it holds, also after an update of its crate.
    #[test]
    fn the_wiped_type_prints_nothing() {
        let z = zeroize::Zeroizing::new(String::from("hunter2"));
        assert!(!format!("{z:?} {z:#?}").contains("hunter2"));
        assert!(!format!("{:?}", Some(vec![z])).contains("hunter2"));
    }
}
