// SPDX-License-Identifier: AGPL-3.0-or-later
//! The check of the recovery words kept inside the encrypted index (ADR
//! 0054, owner option A): it lets the console ask for three of the 12
//! words before the ALP-OS Password is changed without the old one.
//!
//! One HMAC-SHA256 tag per word position, keyed with a random salt made for
//! every new code (`bitcoin_hashes`, already in the tree; no own
//! cryptography). Honest limit: each tag covers one word (2048
//! possibilities), so whoever can read the open index can find the words
//! from this file. It is protected only by the index encryption, like the
//! pool key next to it, which opens the archive by itself anyway.

use bitcoin_hashes::{Hash, HashEngine, hmac, sha256};
use zeroize::Zeroizing;

/// First line of the file.
const MAGIC: &str = "alp-words-check 1";
/// Domain of every tag.
const DOMAIN: &[u8] = b"alp-words-check-v1";
pub const SALT_BYTES: usize = 32;

/// A parsed check: the archive it belongs to, the salt and one tag per
/// position (1-based in the API).
pub struct Check {
    /// The archive whose words these are (pool or folder id): a check
    /// left from a forgotten or replaced archive never counts.
    archive: String,
    salt: Zeroizing<[u8; SALT_BYTES]>,
    tags: Zeroizing<Vec<[u8; 32]>>,
}

impl std::fmt::Debug for Check {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "wordcheck::Check({} words, <redacted>)", self.tags.len())
    }
}

fn norm(word: &str) -> Zeroizing<String> {
    Zeroizing::new(word.trim().to_lowercase())
}

fn tag(salt: &[u8], pos: usize, word: &str) -> [u8; 32] {
    let mut e = hmac::HmacEngine::<sha256::Hash>::new(salt);
    e.input(DOMAIN);
    e.input(&[0]);
    e.input(pos.to_string().as_bytes());
    e.input(&[0]);
    e.input(norm(word).as_bytes());
    hmac::Hmac::<sha256::Hash>::from_engine(e).to_byte_array()
}

impl Check {
    /// The check of `words` (in order) of `archive` with `salt`.
    pub fn make(archive: &str, words: &[String], salt: [u8; SALT_BYTES]) -> Self {
        let tags = words
            .iter()
            .enumerate()
            .map(|(i, w)| tag(&salt, i + 1, w))
            .collect();
        Check {
            archive: archive.to_string(),
            salt: Zeroizing::new(salt),
            tags: Zeroizing::new(tags),
        }
    }

    /// The archive these words belong to.
    pub fn archive(&self) -> &str {
        &self.archive
    }

    /// How many words the code has.
    pub fn words(&self) -> usize {
        self.tags.len()
    }

    /// Do the typed words (position from 1, word) match? Every one is
    /// compared, byte by byte, with no early exit. No words, a position
    /// outside the code or one asked twice: false.
    pub fn verify(&self, typed: &[(usize, &str)]) -> bool {
        if typed.is_empty() {
            return false;
        }
        let mut ok = true;
        for (k, (pos, word)) in typed.iter().enumerate() {
            let in_range = (1..=self.tags.len()).contains(pos);
            let twice = typed[..k].iter().any(|(p, _)| p == pos);
            let want = if in_range {
                self.tags[pos - 1]
            } else {
                [0u8; 32]
            };
            let got = tag(&self.salt[..], *pos, word);
            let mut diff = 0u8;
            for (a, b) in want.iter().zip(got.iter()) {
                diff |= a ^ b;
            }
            ok &= in_range & !twice & (diff == 0);
        }
        ok
    }

    /// The file's text.
    pub fn render(&self) -> Zeroizing<String> {
        let mut s = Zeroizing::new(String::with_capacity(
            MAGIC.len() + self.archive.len() + 82 + self.tags.len() * 65,
        ));
        s.push_str(MAGIC);
        s.push_str("\narchive ");
        s.push_str(&self.archive);
        s.push_str("\nsalt ");
        push_hex(&mut s, &self.salt[..]);
        s.push('\n');
        for t in self.tags.iter() {
            push_hex(&mut s, t);
            s.push('\n');
        }
        s
    }

    /// Read the file's text; None when it is not a whole, valid check.
    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != MAGIC {
            return None;
        }
        let archive = lines.next()?.strip_prefix("archive ")?.trim().to_string();
        if archive.is_empty() {
            return None;
        }
        let salt: [u8; SALT_BYTES] = unhex(lines.next()?.strip_prefix("salt ")?)?;
        let mut tags = Zeroizing::new(Vec::new());
        for l in lines.filter(|l| !l.is_empty()) {
            tags.push(unhex::<32>(l)?);
        }
        if tags.len() != crate::recovery::WORDS && tags.len() != crate::recovery::LEGACY_WORDS {
            return None;
        }
        Some(Check {
            archive,
            salt: Zeroizing::new(salt),
            tags,
        })
    }
}

fn push_hex(s: &mut String, bytes: &[u8]) {
    const H: &[u8; 16] = b"0123456789abcdef";
    for b in bytes {
        s.push(H[usize::from(b >> 4)] as char);
        s.push(H[usize::from(b & 15)] as char);
    }
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let b = s.trim().as_bytes();
    if b.len() != 2 * N {
        return None;
    }
    let val = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = (val(b[2 * i])? << 4) | val(b[2 * i + 1])?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Vec<String> {
        "legal winner thank year wave sausage worth useful legal winner thank yellow"
            .split(' ')
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn hmac_sha256_is_the_rfc_4231_one() {
        // RFC 4231 test case 2: key "Jefe", data "what do ya want for nothing?".
        let mut e = hmac::HmacEngine::<sha256::Hash>::new(b"Jefe");
        e.input(b"what do ya want for nothing?");
        let h = hmac::Hmac::<sha256::Hash>::from_engine(e).to_byte_array();
        let mut s = String::new();
        push_hex(&mut s, &h);
        assert_eq!(
            s,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn right_wrong_and_wrong_position() {
        let c = Check::make("pool:f1", &words(), [7; 32]);
        assert!(c.verify(&[(3, "thank"), (7, "worth"), (12, "yellow")]));
        // Typed with spaces and capitals, as people do.
        assert!(c.verify(&[(3, " Thank "), (7, "WORTH"), (12, "yellow")]));
        // One wrong word.
        assert!(!c.verify(&[(3, "thank"), (7, "worth"), (12, "wave")]));
        // The right word at another position ("legal" is word 1 and 9).
        assert!(!c.verify(&[(2, "legal"), (7, "worth"), (12, "yellow")]));
        assert!(c.verify(&[(9, "legal")]));
        // Outside the code, a position twice, nothing.
        assert!(!c.verify(&[(0, "legal")]));
        assert!(!c.verify(&[(13, "legal")]));
        assert!(!c.verify(&[(3, "thank"), (3, "thank"), (7, "worth")]));
        assert!(!c.verify(&[]));
    }

    #[test]
    fn the_file_round_trips_and_holds_no_word() {
        let c = Check::make("pool:f1", &words(), [0xab; 32]);
        let text = c.render();
        for w in words() {
            assert!(!text.contains(&w), "a word in the file: {w}");
        }
        let back = Check::parse(&text).unwrap();
        assert_eq!(back.words(), 12);
        assert_eq!(back.archive(), "pool:f1");
        assert!(back.verify(&[(1, "legal"), (5, "wave"), (12, "yellow")]));
        assert_eq!(
            format!("{back:?}"),
            "wordcheck::Check(12 words, <redacted>)"
        );
    }

    #[test]
    fn the_salt_changes_every_tag() {
        let a = Check::make("pool:f1", &words(), [1; 32]).render();
        let b = Check::make("pool:f1", &words(), [2; 32]).render();
        let shared = a
            .lines()
            .skip(2)
            .filter(|l| b.lines().any(|m| m == *l))
            .count();
        assert_eq!(shared, 0);
    }

    #[test]
    fn a_damaged_file_is_no_check() {
        let text = Check::make("pool:f1", &words(), [3; 32]).render();
        assert!(Check::parse("").is_none());
        assert!(Check::parse(&text.replace("archive pool:f1", "archive ")).is_none());
        assert!(Check::parse(&text.replace("alp-words-check 1", "alp-words-check 2")).is_none());
        // Cut short (a torn write cannot happen with the atomic rename, but
        // a damaged file must never count).
        let short: String = text.lines().take(8).map(|l| format!("{l}\n")).collect();
        assert!(Check::parse(&short).is_none());
        let bad = text.replacen("salt ", "salt zz", 1);
        assert!(Check::parse(&bad).is_none());
    }
}
