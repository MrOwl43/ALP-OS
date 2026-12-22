// SPDX-License-Identifier: AGPL-3.0-or-later
//! Files chosen one by one for Import and Export (demo 0.28 `picker24`).
//!
//! Made for hundreds of thousands of files: the screen never gets every name.
//! What it chose is a few single files, and *groups*: everything a filter
//! finds ("Select all shown"), without the files taken out of it again. Each
//! file goes by a short number made of its place, so a choice stays small
//! and can never name a file that is not on the list.

use std::collections::{HashMap, HashSet};

use bitcoin_hashes::{Hash, HashEngine, sha256};

/// Single files (chosen or taken out) in one choice.
pub const MOST: usize = 3000;
/// Groups in one choice.
pub const MOST_GROUPS: usize = 40;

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
    pub files: HashSet<u64>,
    pub groups: Vec<G>,
    /// Taken out of the first so many groups. A group added later has the
    /// file again.
    pub except: HashMap<u64, usize>,
}

impl<G> Default for Picked<G> {
    fn default() -> Self {
        Self {
            files: HashSet::new(),
            groups: Vec::new(),
            except: HashMap::new(),
        }
    }
}

impl<G> Picked<G> {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.groups.is_empty()
    }

    /// Is the file `id` chosen? `is_in`: does a group find it.
    pub fn has(&self, id: u64, is_in: impl Fn(&G) -> bool) -> bool {
        if self.files.contains(&id) {
            return true;
        }
        let from = self.except.get(&id).copied().unwrap_or(0);
        self.groups.iter().skip(from).any(is_in)
    }
}

/// The last of the groups that finds a file, so the screen can show it
/// ticked.
pub fn last_group<G>(groups: &[G], is_in: impl Fn(&G) -> bool) -> Option<usize> {
    groups.iter().rposition(is_in)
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
    fn a_file_taken_out_comes_back_with_a_later_group() {
        // Groups find numbers they divide.
        let mut p = Picked {
            files: HashSet::from([7]),
            groups: vec![2u64, 3],
            except: HashMap::new(),
        };
        let has = |p: &Picked<u64>, id: u64| p.has(id, |g| id.is_multiple_of(*g));
        assert!(has(&p, 7) && has(&p, 4) && has(&p, 9) && !has(&p, 5));
        p.except.insert(6, 2);
        assert!(!has(&p, 6));
        p.groups.push(6);
        assert!(has(&p, 6));
        assert_eq!(last_group(&p.groups, |g| 9u64.is_multiple_of(*g)), Some(1));
        assert!(!p.is_empty() && Picked::<u64>::default().is_empty());
    }
}
