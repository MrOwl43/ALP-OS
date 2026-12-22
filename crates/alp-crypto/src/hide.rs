// SPDX-License-Identifier: AGPL-3.0-or-later
//! No secret in a log (ADR 0062), for the two ways in which text that this
//! project did not write can hold one: what another program said
//! ([`hide`]), and a panic's message ([`quiet_panics`]).

use std::collections::HashSet;
use zeroize::Zeroizing;

/// So many bytes of a secret in a row are no coincidence. Every password
/// ALP-OS accepts has at least eight characters.
const RUN: usize = 8;
/// A shorter part of it (a recovery word, a short line) goes only when it
/// stands alone; below this it says nothing.
const SHORT: usize = 3;
/// What stands in its place.
pub const HIDDEN: &str = "<hidden>";

/// `text` (the output of a program) without any part of `secret` (what the
/// program got on its input: a password, a key, or several, one a line).
/// The programs ALP-OS runs do not repeat their input in what is logged;
/// this is for the one that does after an update. It also knows the secret
/// in hex, in a web address and with its quotes escaped. It does not know a
/// word cut off after a few letters, nor other encodings.
pub fn hide(text: &str, secret: &[u8]) -> String {
    hide_bytes(text.as_bytes(), secret)
}

/// The same for output as it came: a key is no text, and would no longer be
/// recognised once its bytes were replaced.
pub fn hide_bytes(t: &[u8], secret: &[u8]) -> String {
    let mut gone = vec![false; t.len()];
    for form in forms(secret) {
        let runs: HashSet<&[u8]> = form.windows(RUN).collect();
        for (at, w) in t.windows(RUN).enumerate() {
            if runs.contains(w) {
                gone[at..at + RUN].fill(true);
            }
        }
    }
    let lines = secret.split(|b| matches!(b, b'\n' | b'\r'));
    let words = secret.split(|b| b.is_ascii_whitespace() || *b == b'-');
    let edge = |b: Option<&u8>| !b.is_some_and(|b| b.is_ascii_alphanumeric() || *b >= 0x80);
    for part in lines.chain(words).filter(|p| p.len() >= SHORT) {
        for (at, w) in t.windows(part.len()).enumerate() {
            let end = at + part.len();
            let before = at.checked_sub(1).and_then(|i| t.get(i));
            if w.eq_ignore_ascii_case(part) && edge(before) && edge(t.get(end)) {
                gone[at..end].fill(true);
            }
        }
    }
    let mut out = String::with_capacity(t.len());
    let mut hiding = false;
    let mut at = 0;
    for chunk in t.utf8_chunks() {
        let bad = chunk.invalid().len();
        let chars = chunk.valid().chars().map(|c| (c, c.len_utf8()));
        let bad = (bad > 0).then_some((char::REPLACEMENT_CHARACTER, bad));
        for (c, len) in chars.chain(bad) {
            // A character goes when any of its bytes does.
            let now = gone[at..at + len].contains(&true);
            if now && !hiding {
                out.push_str(HIDDEN);
            } else if !now {
                out.push(c);
            }
            hiding = now;
            at += len;
        }
    }
    out
}

/// The secret as it is, and as a program may write it.
fn forms(secret: &[u8]) -> Vec<Zeroizing<Vec<u8>>> {
    let each = |f: &dyn Fn(u8) -> String| {
        Zeroizing::new(
            secret
                .iter()
                .flat_map(|b| f(*b).into_bytes())
                .collect::<Vec<u8>>(),
        )
    };
    let web = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    let char_or = |b: u8, plain: bool, other: String| {
        if plain {
            char::from(b).to_string()
        } else {
            other
        }
    };
    let escaped = |quotes: &'static [u8]| {
        Zeroizing::new(
            secret
                .iter()
                .flat_map(|b| {
                    let esc = quotes.contains(b).then_some(b'\\');
                    esc.into_iter().chain([*b])
                })
                .collect::<Vec<u8>>(),
        )
    };
    vec![
        Zeroizing::new(secret.to_vec()),
        each(&|b| format!("{b:02x}")),
        each(&|b| format!("{b:02X}")),
        each(&|b| char_or(b, web(b), format!("%{b:02X}"))),
        each(&|b| char_or(b, web(b), format!("%{b:02x}"))),
        each(&|b| {
            char_or(
                if b == b' ' { b'+' } else { b },
                web(b) || b == b' ',
                format!("%{b:02X}"),
            )
        }),
        escaped(b"\"'\\"),
        escaped(b"\"\\"),
    ]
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
        // Inside another word a short one stays.
        assert_eq!(hide("table able", b"able\n"), "table <hidden>");
    }

    #[test]
    fn a_key_that_is_no_text_goes_too() {
        let key: Vec<u8> = (0..64u8).map(|i| i.wrapping_mul(151) ^ 0x5a).collect();
        assert!(std::str::from_utf8(&key).is_err());
        let said = [b"bad key: ", &key[..], b" (64)"].concat();
        assert_eq!(hide_bytes(&said, &key), "bad key: <hidden> (64)");
        // Bytes that are neither text nor the key stay visible as such.
        assert_eq!(hide_bytes(b"a\xff\xfeb", &key), "a\u{fffd}\u{fffd}b");
    }

    #[test]
    fn recovery_words_and_other_forms_go_too() {
        let words = b"abandon-ability-able";
        assert_eq!(
            hide(
                "word 3 'able' after 'Ability' of abandon ability able",
                words
            ),
            "word 3 '<hidden>' after '<hidden>' of <hidden> <hidden> <hidden>"
        );
        let pw = b"it\"s a \\ secret";
        for said in [
            "69742273206120",
            "it%22s%20a%20%5C%20secret",
            "it%22s%20a%20%5c%20secret",
            "it%22s+a+%5C+secret",
            "it\\\"s a \\\\ secret",
        ] {
            let got = hide(&format!("<{said}>"), pw);
            assert_eq!(got, format!("<{HIDDEN}>"), "{said}");
        }
        let pw = b"a'b\"c'd\"e'f\"g";
        let json = "<a'b\\\"c'd\\\"e'f\\\"g>";
        assert_eq!(hide(json, pw), "<<hidden>>");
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
