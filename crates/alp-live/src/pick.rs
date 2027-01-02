// SPDX-License-Identifier: AGPL-3.0-or-later
//! Files chosen in the finder (demo 0.70: Files, Import and Export).
//!
//! Made for hundreds of thousands of files: the screen never gets every name.
//! A choice is what the person did, step by step: a tick on a file, or on a
//! *group* (a folder, a day, everything a search finds), on or off. The last
//! step that is about a file decides. Each file goes by a short number made
//! of its place, so a choice stays small and can never name a file that is
//! not on the list.

use std::collections::HashMap;

use bitcoin_hashes::{Hash, HashEngine, sha256};

/// Single files in one choice.
pub const MOST: usize = 3000;
/// Groups in one choice.
pub const MOST_GROUPS: usize = 200;

/// The short number of a text.
pub fn short(text: &str) -> u64 {
    let mut e = sha256::HashEngine::default();
    e.input(text.as_bytes());
    let b = sha256::Hash::from_engine(e).to_byte_array();
    b[..8].iter().fold(0, |n, x| n << 8 | u64::from(*x))
}

/// A number as the screen gets it (JSON numbers stop at 53 bits).
pub fn hex(id: u64) -> String {
    format!("{id:016x}")
}

pub fn from_hex(s: &str) -> Option<u64> {
    (s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u64::from_str_radix(s, 16).ok())
        .flatten()
}

/// What was chosen. `G`: what a group's filter asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked<G> {
    /// By number: which step it was, and was it on.
    files: HashMap<u64, (usize, bool)>,
    groups: Vec<(usize, bool, G)>,
    steps: usize,
}

impl<G> Default for Picked<G> {
    fn default() -> Self {
        Self {
            files: HashMap::new(),
            groups: Vec::new(),
            steps: 0,
        }
    }
}

impl<G> Picked<G> {
    /// Ticked nothing: then nothing can be chosen.
    pub fn is_empty(&self) -> bool {
        !self.files.values().any(|(_, on)| *on) && !self.groups.iter().any(|(_, on, _)| *on)
    }

    /// The next step: a tick on (or off) a file. `false`: too many.
    pub fn file(&mut self, id: u64, on: bool) -> bool {
        self.files.insert(id, (self.steps, on));
        self.steps += 1;
        self.files.len() <= MOST
    }

    /// The next step: a tick on (or off) a group. `false`: too many.
    pub fn group(&mut self, g: G, on: bool) -> bool {
        self.groups.push((self.steps, on, g));
        self.steps += 1;
        self.groups.len() <= MOST_GROUPS
    }

    /// The groups that are chosen as they are: nothing was taken out again
    /// after them.
    pub fn whole(&self) -> impl Iterator<Item = &G> {
        let off = (self.files.values().filter(|(_, on)| !on).map(|(n, _)| *n))
            .chain(
                self.groups
                    .iter()
                    .filter(|(_, on, _)| !on)
                    .map(|(n, ..)| *n),
            )
            .max();
        (self.groups.iter())
            .filter(move |(n, on, _)| *on && off.is_none_or(|o| o < *n))
            .map(|(.., g)| g)
    }

    /// Is the file `id` chosen? `is_in`: does a group find it.
    pub fn has(&self, id: u64, is_in: impl Fn(&G) -> bool) -> bool {
        let own = self.files.get(&id);
        let group = (self.groups.iter().rev())
            .take_while(|(n, ..)| own.is_none_or(|(o, _)| n > o))
            .find(|(.., g)| is_in(g));
        match group {
            Some((_, on, _)) => *on,
            None => own.is_some_and(|(_, on)| *on),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_survive_the_way_to_the_screen_and_back() {
        for t in ["", "a", "DCIM/IMG_1.JPG"] {
            assert_eq!(from_hex(&hex(short(t))), Some(short(t)));
        }
        assert_ne!(short("a"), short("b"));
        for bad in [
            "",
            "1",
            "../../etc/passwd",
            "+00000000000000f",
            "zz00000000000000",
        ] {
            assert_eq!(from_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_last_step_about_a_file_decides() {
        // Groups find numbers they divide.
        let mut p: Picked<u64> = Picked::default();
        let has = |p: &Picked<u64>, id: u64| p.has(id, |g| id.is_multiple_of(*g));
        assert!(p.is_empty() && !has(&p, 4));
        p.file(7, true);
        p.group(2, true);
        p.group(3, true);
        assert!(has(&p, 7) && has(&p, 4) && has(&p, 9) && !has(&p, 5));
        // One taken out of its group.
        p.file(6, false);
        assert!(!has(&p, 6) && has(&p, 12));
        // A folder in it taken out, and one file of that put back.
        p.group(4, false);
        assert!(!has(&p, 12) && has(&p, 10));
        p.file(12, true);
        assert!(has(&p, 12) && !has(&p, 8));
        // A later group has them all again.
        p.group(6, true);
        assert!(has(&p, 6) && !p.is_empty());
        let mut off: Picked<u64> = Picked::default();
        off.file(1, false);
        assert!(off.is_empty());
    }

    #[test]
    fn a_group_is_whole_until_something_is_taken_out() {
        let mut p: Picked<u64> = Picked::default();
        let whole = |p: &Picked<u64>| p.whole().copied().collect::<Vec<_>>();
        p.group(2, true);
        p.file(7, true);
        p.group(3, true);
        assert_eq!(whole(&p), [2, 3]);
        p.file(6, false);
        assert!(whole(&p).is_empty());
        p.group(5, true);
        assert_eq!(whole(&p), [5]);
        p.group(10, false);
        assert!(whole(&p).is_empty());
    }

    #[test]
    fn a_choice_has_an_end() {
        let mut p: Picked<u64> = Picked::default();
        assert!((0..MOST as u64).all(|n| p.file(n, true)));
        assert!(p.file(1, false), "the same one again");
        assert!(!p.file(MOST as u64, true));
        assert!((0..MOST_GROUPS).all(|_| p.group(2, true)));
        assert!(!p.group(2, true));
    }
}
