// SPDX-License-Identifier: AGPL-3.0-or-later
//! The parts of `alp-tunnel` that do not touch the network, kept apart so
//! they can be tested without iroh: the approved list, the record of open
//! connections per phone, and the status file (ADR 0033 §8, §11).

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// At most this many open connections per phone. An app opens one; a few
/// more cover a network change while the old one is still closing.
pub const MAX_CONNS_PER_PHONE: usize = 4;
/// At most this many open connections in all (a household's phones).
pub const MAX_CONNS: usize = 64;

/// One line per approved phone: its tunnel id as iroh prints it. Blank
/// lines and `#` comments are skipped; a line that does not parse is
/// skipped too (and counted), never taken as "everyone".
pub fn parse_allow<K: Eq + Hash>(
    text: &str,
    parse: impl Fn(&str) -> Option<K>,
) -> (HashSet<K>, usize) {
    let mut set = HashSet::new();
    let mut bad = 0;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        match parse(l) {
            Some(k) => {
                set.insert(k);
            }
            None => bad += 1,
        }
    }
    (set, bad)
}

/// Why a phone was turned away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NotApproved,
    TooMany,
}

/// The approved phones and the connections each one has open. One lock
/// guards both, so a phone removed by a reload can never slip in between
/// the check and the record.
pub struct Registry<K, C> {
    allowed: HashSet<K>,
    open: HashMap<K, Vec<(u64, C)>>,
    next: u64,
}

impl<K: Eq + Hash + Clone, C> Default for Registry<K, C> {
    fn default() -> Self {
        Self {
            allowed: HashSet::new(),
            open: HashMap::new(),
            next: 0,
        }
    }
}

impl<K: Eq + Hash + Clone, C> Registry<K, C> {
    /// Record a new connection of `who`; returns its number, used to
    /// forget it when it ends.
    pub fn admit(&mut self, who: &K, conn: C) -> Result<u64, Refusal> {
        if !self.allowed.contains(who) {
            return Err(Refusal::NotApproved);
        }
        let total: usize = self.open.values().map(Vec::len).sum();
        let mine = self.open.get(who).map_or(0, Vec::len);
        if total >= MAX_CONNS || mine >= MAX_CONNS_PER_PHONE {
            return Err(Refusal::TooMany);
        }
        self.next += 1;
        self.open
            .entry(who.clone())
            .or_default()
            .push((self.next, conn));
        Ok(self.next)
    }

    /// A connection ended by itself.
    pub fn forget(&mut self, who: &K, n: u64) {
        if let Some(v) = self.open.get_mut(who) {
            v.retain(|(m, _)| *m != n);
            if v.is_empty() {
                self.open.remove(who);
            }
        }
    }

    /// A new approved list. Returns the open connections of every phone no
    /// longer on it, for the caller to close at once (trial step 1 showed
    /// that checking only at connect leaves a removed phone connected).
    pub fn replace_allowed(&mut self, allowed: HashSet<K>) -> Vec<C> {
        self.allowed = allowed;
        let gone: Vec<K> = self
            .open
            .keys()
            .filter(|k| !self.allowed.contains(*k))
            .cloned()
            .collect();
        gone.iter()
            .filter_map(|k| self.open.remove(k))
            .flatten()
            .map(|(_, c)| c)
            .collect()
    }

    pub fn approved(&self) -> usize {
        self.allowed.len()
    }

    /// Phones with at least one open connection.
    pub fn phones(&self) -> usize {
        self.open.len()
    }
}

/// One line for the journal about a stream that ended: bytes from the phone
/// (`up`) and to it (`down`), how each direction ended, and the path.
/// Words and counts only.
pub fn stream_summary(
    up: &std::io::Result<u64>,
    down: &std::io::Result<u64>,
    path: &str,
) -> String {
    fn side(r: &std::io::Result<u64>) -> String {
        match r {
            Ok(n) => format!("{n} bytes, finished"),
            Err(e) => format!("stopped ({:?})", e.kind()),
        }
    }
    format!(
        "from phone {}; to phone {}; path {path}",
        side(up),
        side(down)
    )
}

/// What alpd reads from `status.json`: counts only, never ids or addresses.
pub fn status_json(state: &str, relay_connected: bool, phones: usize) -> String {
    format!(
        "{{\"state\": \"{state}\", \"relay_connected\": {relay_connected}, \"phones\": {phones}}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Option<String> {
        (s.len() == 4 && s.chars().all(|c| c.is_ascii_lowercase())).then(|| s.to_string())
    }

    #[test]
    fn the_list_skips_comments_and_bad_lines() {
        let (set, bad) = parse_allow("# phones\n\naaaa\n  bbbb  \nNOPE\nzz\n", p);
        assert_eq!(set.len(), 2);
        assert!(set.contains("aaaa") && set.contains("bbbb"));
        assert_eq!(bad, 2);
    }

    #[test]
    fn an_empty_list_lets_nobody_in() {
        let mut r: Registry<String, u8> = Registry::default();
        assert_eq!(r.admit(&"aaaa".into(), 1), Err(Refusal::NotApproved));
        r.replace_allowed(parse_allow("", p).0);
        assert_eq!(r.admit(&"aaaa".into(), 1), Err(Refusal::NotApproved));
    }

    #[test]
    fn a_removed_phone_loses_its_open_connections() {
        let mut r: Registry<String, u8> = Registry::default();
        r.replace_allowed(parse_allow("aaaa\nbbbb\n", p).0);
        r.admit(&"aaaa".into(), 1).unwrap();
        r.admit(&"aaaa".into(), 2).unwrap();
        r.admit(&"bbbb".into(), 3).unwrap();
        let mut closed = r.replace_allowed(parse_allow("bbbb\n", p).0);
        closed.sort_unstable();
        assert_eq!(closed, vec![1, 2]);
        assert_eq!(r.phones(), 1);
        assert_eq!(r.admit(&"aaaa".into(), 4), Err(Refusal::NotApproved));
        assert!(r.admit(&"bbbb".into(), 5).is_ok());
    }

    #[test]
    fn connections_are_limited_per_phone() {
        let mut r: Registry<String, u8> = Registry::default();
        r.replace_allowed(parse_allow("aaaa\n", p).0);
        let mut ns = vec![];
        for i in 0..MAX_CONNS_PER_PHONE {
            ns.push(r.admit(&"aaaa".into(), u8::try_from(i).unwrap()).unwrap());
        }
        assert_eq!(r.admit(&"aaaa".into(), 9), Err(Refusal::TooMany));
        r.forget(&"aaaa".into(), ns[0]);
        assert!(r.admit(&"aaaa".into(), 9).is_ok());
    }

    #[test]
    fn forgetting_the_last_connection_clears_the_phone() {
        let mut r: Registry<String, u8> = Registry::default();
        r.replace_allowed(parse_allow("aaaa\n", p).0);
        let n = r.admit(&"aaaa".into(), 1).unwrap();
        assert_eq!(r.phones(), 1);
        r.forget(&"aaaa".into(), n);
        assert_eq!(r.phones(), 0);
    }

    #[test]
    fn a_stream_line_has_counts_and_words_only() {
        let up: std::io::Result<u64> = Ok(1234);
        let down: std::io::Result<u64> = Err(std::io::ErrorKind::ConnectionReset.into());
        assert_eq!(
            stream_summary(&up, &down, "relay"),
            "from phone 1234 bytes, finished; to phone stopped (ConnectionReset); path relay"
        );
    }

    #[test]
    fn status_has_counts_only() {
        assert_eq!(
            status_json("online", true, 2),
            "{\"state\": \"online\", \"relay_connected\": true, \"phones\": 2}\n"
        );
    }
}
