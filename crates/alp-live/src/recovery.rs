// SPDX-License-Identifier: AGPL-3.0-or-later
//! The recovery code (ADR 0013; owner decision 2026-12-21 for 0.3): 12
//! BIP-39 English words (128 random bits + 4-bit checksum) that reopen the
//! archive when the stick is lost. Shown once, never stored on the stick.
//! Archives made before 0.3 have 15 words (160 bits): those still open
//! with their own words ([`LEGACY_WORDS`]); new codes always have 12.
//!
//! No own cryptography: word list, checksum and the BIP-39 seed (PBKDF2-
//! HMAC-SHA512 over the words, salt "mnemonic" + passphrase) come from the
//! `bip39` crate; the entropy comes from the kernel. With serious encryption
//! the extra passphrase is the BIP-39 passphrase, so the same words with
//! another passphrase give an unrelated secret.
//!
//! Storage seam: this module does not lock anything itself. The storage
//! layer (storage v2) receives [`Code::unlock_secret`] and hands it to its
//! own mature tool as a passphrase (gocryptfs' scrypt password of
//! `ALPArchive/recovery.conf`, ADR 0014), which applies its own slow key
//! derivation; that slow step is what protects a weak passphrase. [`bind`]
//! and [`open`] are the two calls storage v2 implements (in `archive`).

use std::fs;
use std::io::Read;

use bip39::{Language, Mnemonic};
use zeroize::Zeroizing;

use crate::fail::Fail;

/// Words in a new recovery code. BIP-39 allows 12, 15, 18, 21 or 24
/// words; the owner asked for fewer than 15 and 12 is the shortest.
pub const WORDS: usize = 12;
/// Words in a recovery code made before 0.3; still accepted.
pub const LEGACY_WORDS: usize = 15;
const ENTROPY_BYTES: usize = 16;
const QR_PREFIX: &str = "alparchive-recovery:1:";
pub const MIN_PASSPHRASE: usize = 8;
pub const MAX_PASSPHRASE: usize = 128;

/// A valid recovery code (checked words).
pub struct Code {
    words: Zeroizing<Vec<String>>,
}

impl std::fmt::Debug for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("recovery::Code(<redacted>)")
    }
}

impl Code {
    pub fn words(&self) -> &[String] {
        &self.words
    }

    /// The words with single spaces, for showing.
    pub fn phrase(&self) -> Zeroizing<String> {
        Zeroizing::new(self.words.join(" "))
    }

    /// What the QR code holds.
    pub fn qr_text(&self) -> Zeroizing<String> {
        Zeroizing::new(format!("{QR_PREFIX}{}", self.words.join("-")))
    }

    /// The secret the storage layer gives its own tool as a passphrase:
    /// the BIP-39 seed (64 bytes) of these words with `passphrase` (empty
    /// unless serious encryption), as 128 lowercase hex characters.
    pub fn unlock_secret(&self, passphrase: &str) -> Zeroizing<String> {
        let m = mnemonic(&self.words);
        let seed = Zeroizing::new(m.to_seed(passphrase));
        Zeroizing::new(seed.iter().map(|b| format!("{b:02x}")).collect())
    }
}

fn mnemonic(words: &[String]) -> Mnemonic {
    let phrase = Zeroizing::new(words.join(" "));
    // Only built from checked words (generate/parse).
    Mnemonic::parse_in(Language::English, phrase.as_str()).unwrap_or_else(|_| unreachable!())
}

/// A new code from 128 bits of kernel randomness.
pub fn generate() -> Result<Code, Fail> {
    let mut entropy = Zeroizing::new([0u8; ENTROPY_BYTES]);
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut entropy[..]))
        .map_err(|e| Fail::new("internal", format!("No random numbers: {e}")))?;
    from_entropy(&entropy[..])
}

fn from_entropy(entropy: &[u8]) -> Result<Code, Fail> {
    let m = Mnemonic::from_entropy_in(Language::English, entropy)
        .map_err(|e| Fail::new("internal", e.to_string()))?;
    Ok(Code {
        words: Zeroizing::new(m.words().map(str::to_string).collect()),
    })
}

/// Split typed or scanned text into lowercase words: spaces, commas and
/// dashes separate; the QR prefix is dropped. Numbers written in front of
/// the words ("1. abandon 2) ability", as on a numbered paper sheet) are
/// dropped too: no list word has a digit (local-model test, 0.2.88).
pub fn split_words(text: &str) -> Vec<String> {
    let t = text.trim();
    let t = t.strip_prefix(QR_PREFIX).unwrap_or(t);
    t.split(|c: char| c.is_whitespace() || c == '-' || c == ',')
        .map(|w| w.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')'))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Check a typed recovery code: count (an 8-word chain code gets its own
/// hint), each word in the list, then the checksum.
pub fn parse(words: &[String]) -> Result<Code, Fail> {
    let words: Vec<String> = words.iter().flat_map(|w| split_words(w)).collect();
    match words.len() {
        WORDS | LEGACY_WORDS => {}
        crate::chain::WORDS => {
            return Err(Fail::new(
                "recovery.chain_code",
                "This is a chain code (8 words). The recovery code has 12 words (15 on papers from versions before 0.3); it is on the paper from the recovery page.",
            ));
        }
        n => {
            return Err(Fail::new(
                "recovery.word_count",
                format!(
                    "A recovery code has {WORDS} words (or {LEGACY_WORDS} on papers from versions before 0.3); this has {n}."
                ),
            ));
        }
    }
    if let Some(i) = words
        .iter()
        .position(|w| Language::English.find_word(w).is_none())
    {
        let mut f = Fail::new(
            "recovery.word_unknown",
            format!(
                "Word {} is not one of the recovery words. Please check its spelling.",
                i + 1
            ),
        );
        f.index = Some(i + 1);
        return Err(f);
    }
    let phrase = Zeroizing::new(words.join(" "));
    Mnemonic::parse_in(Language::English, phrase.as_str()).map_err(|_| {
        Fail::new(
            "recovery.checksum",
            "These words do not fit together. One of them is probably wrong; please check them against your paper.",
        )
    })?;
    Ok(Code {
        words: Zeroizing::new(words),
    })
}

/// The passphrase rules (serious encryption): 8 to 128 characters, no
/// control characters.
pub fn check_passphrase(p: &str) -> Result<(), Fail> {
    let n = p.chars().count();
    if !(MIN_PASSPHRASE..=MAX_PASSPHRASE).contains(&n) || p.chars().any(char::is_control) {
        return Err(Fail::new(
            "recovery.passphrase",
            format!(
                "The extra passphrase needs {MIN_PASSPHRASE} to {MAX_PASSPHRASE} letters, digits, spaces or punctuation."
            ),
        ));
    }
    Ok(())
}

/// Answer of the storage seam before storage v2 implemented it (kept for
/// clients that still map it; no longer returned).
pub const NOT_READY: &str = "recovery codes arrive with the next storage update";
/// [`bind`] without an open archive.
pub const NOT_OPEN: &str = "the archive is not open";
/// [`bind`] on an archive made before storage v2 (API `recovery.old_archive`).
pub const OLD_ARCHIVE: &str = "This archive was made with an earlier test version: its 64-letter recovery key still works. Recovery words need a new archive.";

/// [`bind`] or a check on an unencrypted archive (ADR 0016 levels 1 and 2):
/// nothing is locked, so no code could reopen it (API `recovery.not_encrypted`).
pub const NOT_ENCRYPTED: &str =
    "This backup disk is not encrypted, so a recovery code has nothing to reopen.";
/// [`commit`] without a pending code.
pub const NO_PENDING: &str = "no new recovery code is waiting";
/// [`bind`] or [`commit`] with a disk of the archive not connected (its
/// name follows): nothing was changed.
pub const DISK_MISSING: &str = "a disk of the archive is not connected: ";
/// [`commit`] made the new code the valid one, but the old code's key slot
/// is still there (removed by the next [`commit`] or full open).
pub const OLD_LEFT: &str = "Your new recovery words are confirmed: keep the new ones. The old words could not be removed yet; ALPArchive removes them the next time the archive opens with every disk connected.";

/// First step of a new code (T42): make `secret` (from
/// [`Code::unlock_secret`]) open the open archive through a pending config
/// (storage v2, ADR 0014: `ALPArchive/recovery.conf.pending`). The current
/// code keeps working until [`commit`]. Errors: [`NOT_OPEN`],
/// [`OLD_ARCHIVE`], [`NOT_ENCRYPTED`], or what failed.
pub fn bind(secret: &str) -> Result<(), String> {
    if crate::pool::record().is_some() {
        return crate::pool::recovery_bind(secret);
    }
    crate::archive::bind_recovery(secret)
}

/// Second step: the pending code replaces the current one ([`NO_PENDING`]
/// when there is none; [`OLD_LEFT`]: it does, the old one goes later).
pub fn commit() -> Result<(), String> {
    if crate::pool::record().is_some() {
        return crate::pool::recovery_commit();
    }
    crate::archive::commit_recovery()
}

/// Forget the pending code; the current one stays valid.
pub fn cancel() {
    if crate::pool::record().is_some() {
        return crate::pool::recovery_cancel();
    }
    crate::archive::drop_pending_recovery()
}

/// Open the archive on `partuuid` (made with another stick) with `secret`
/// and give it a new password in this stick's index (storage v2). A wrong
/// code answers [`crate::archive::RECOVERY_WRONG`].
pub fn open(partuuid: &str, secret: &str, say: crate::job::Progress) -> Result<(), String> {
    crate::archive::recover_with_secret(partuuid, secret, say)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        vec![s.to_string()]
    }

    // 15-word (160-bit) BIP-39 vectors. The published vector file has no
    // 160-bit cases, so these were computed independently of the crate
    // with Python's hashlib from the BIP-39 algorithm (checksum = first 5
    // bits of SHA-256; seed = PBKDF2-HMAC-SHA512, 2048 rounds, salt
    // "mnemonic" + passphrase), passphrase "TREZOR" as in the vector file.
    const V0: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon address";
    const V0_SEED_TREZOR: &str = "fa08713f46bf5cb48728ceb70e3aae1bc53c5cb7b4e29c5610261d1cbb7be3bed4d805256fec515754d2be35974fc5da678168e9d9bb0cb70948026923b0def3";
    const V1: &str = "legal winner thank year wave sausage worth useful legal winner thank year wave sausage wise";

    #[test]
    fn bip39_15_word_vectors() {
        // Entropy 00…00 (20 bytes) -> "abandon ×14 address".
        assert_eq!(from_entropy(&[0u8; 20]).unwrap().phrase().as_str(), V0);
        // Entropy 7f7f…7f -> "legal winner … wise".
        assert_eq!(from_entropy(&[0x7f; 20]).unwrap().phrase().as_str(), V1);
        assert_eq!(
            from_entropy(&[0x80; 20]).unwrap().phrase().as_str(),
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage absurd amount doctor accident"
        );
        assert_eq!(
            from_entropy(&[0xff; 20]).unwrap().phrase().as_str(),
            "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrist"
        );
    }

    // 12-word (128-bit) vectors from the published BIP-39 test vector
    // file (trezor/python-mnemonic vectors.json, passphrase "TREZOR").
    const T0: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const T0_SEED_TREZOR: &str = "c55257c360c07c72029aebc1b53c05ed0362ada38ead3e3e9efa3708e53495531f09a6987599d18264c1e1c92f2cf141630c7a3c4ab7c81b2f001698e7463b04";

    #[test]
    fn bip39_12_word_vectors() {
        assert_eq!(from_entropy(&[0u8; 16]).unwrap().phrase().as_str(), T0);
        assert_eq!(
            from_entropy(&[0x7f; 16]).unwrap().phrase().as_str(),
            "legal winner thank year wave sausage worth useful legal winner thank yellow"
        );
        assert_eq!(
            from_entropy(&[0xff; 16]).unwrap().phrase().as_str(),
            "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong"
        );
        let c = parse(&w(T0)).unwrap();
        assert_eq!(c.unlock_secret("TREZOR").as_str(), T0_SEED_TREZOR);
    }

    #[test]
    fn old_15_word_codes_still_open() {
        // Archives made before 0.3 keep their 15 words and the same secret.
        let c = parse(&w(V0)).unwrap();
        assert_eq!(c.words().len(), LEGACY_WORDS);
        assert_eq!(c.unlock_secret("TREZOR").as_str(), V0_SEED_TREZOR);
    }

    #[test]
    fn unlock_secret_follows_bip39_and_the_passphrase() {
        let c = parse(&w(V0)).unwrap();
        let plain = c.unlock_secret("");
        let serious = c.unlock_secret("TREZOR");
        assert_eq!(plain.len(), 128);
        assert_ne!(plain, serious);
        assert_eq!(serious.as_str(), V0_SEED_TREZOR);
        assert_eq!(c.unlock_secret("TREZOR"), serious, "stable");
    }

    #[test]
    fn generated_codes_have_12_words_and_parse() {
        let c = generate().unwrap();
        assert_eq!(c.words().len(), WORDS);
        let again = parse(&split_words(&c.qr_text())).unwrap();
        assert_eq!(again.words(), c.words());
        assert_ne!(generate().unwrap().words(), c.words());
    }

    #[test]
    fn typed_codes_are_checked() {
        assert!(parse(&w(&V0.to_uppercase())).is_ok(), "case is ignored");
        assert!(parse(&w(&V0.replace(' ', "-"))).is_ok(), "dashes work");
        assert!(parse(&w(&format!("  {}  ", V0.replace(' ', "  ")))).is_ok());
        let eight = "abandon abandon abandon abandon abandon abandon abandon abandon";
        assert_eq!(parse(&w(eight)).unwrap_err().key, "recovery.chain_code");
        let thirteen: Vec<String> = V0.split(' ').take(13).map(String::from).collect();
        assert_eq!(parse(&thirteen).unwrap_err().key, "recovery.word_count");
        let mut typo: Vec<String> = V0.split(' ').map(String::from).collect();
        typo[3] = "abandn".into();
        let e = parse(&typo).unwrap_err();
        assert_eq!((e.key, e.index), ("recovery.word_unknown", Some(4)));
        let mut bad: Vec<String> = V0.split(' ').map(String::from).collect();
        bad[14] = "abandon".into();
        assert_eq!(parse(&bad).unwrap_err().key, "recovery.checksum");
    }

    #[test]
    fn passphrase_rules() {
        assert!(check_passphrase("long enough").is_ok());
        assert_eq!(
            check_passphrase("short").unwrap_err().key,
            "recovery.passphrase"
        );
        assert!(check_passphrase("tab\there").is_err());
        assert!(check_passphrase(&"x".repeat(129)).is_err());
    }

    #[test]
    fn storage_seam_messages() {
        // No archive here (no record on a development machine): not open.
        if !std::path::Path::new("/var/lib/alp/live/archive.toml").exists()
            && !crate::pool::record_there()
        {
            assert_eq!(bind("x").unwrap_err(), NOT_OPEN);
        }
        assert!(OLD_ARCHIVE.contains("64-letter recovery key still works"));
    }

    #[test]
    fn recovery_input_edges() {
        // --- split_words -------------------------------------------------------
        assert_eq!(
            split_words("  Abandon\tABOUT\nzoo  "),
            vec![
                "abandon".to_string(),
                "about".to_string(),
                "zoo".to_string()
            ]
        );
        assert_eq!(
            split_words("a,b, c"),
            vec!["a".to_string(), "b".to_string(), "c".to_string()]
        );
        assert_eq!(split_words("a--b"), vec!["a".to_string(), "b".to_string()]);
        assert_eq!(split_words(""), Vec::<String>::new());
        assert_eq!(split_words("   "), Vec::<String>::new());
        assert_eq!(
            split_words("alparchive-recovery:1:abandon-zoo"),
            vec!["abandon".to_string(), "zoo".to_string()]
        );
        assert_eq!(
            split_words("1. abandon 2) zoo 3.ability"),
            vec![
                "abandon".to_string(),
                "zoo".to_string(),
                "ability".to_string()
            ]
        );
        assert_eq!(split_words("abandon."), vec!["abandon.".to_string()]);

        // --- parse ---------------------------------------------------------------
        // Prepare the original word list
        let v0_words: Vec<String> = V0.split_whitespace().map(String::from).collect();
        let v0_lower: Vec<String> = v0_words.clone();

        // 14 words: pop last
        let mut v0_14 = v0_words.clone();
        v0_14.pop();
        let res = parse(&v0_14);
        assert!(!res.is_ok(), "parse should fail for 14 words");
        let err = res.unwrap_err();
        assert_eq!(err.key, "recovery.word_count", "wrong key for 14 words");

        // 16 words: push an extra word
        let mut v0_16 = v0_words.clone();
        v0_16.push("zoo".to_string());
        let res = parse(&v0_16);
        assert!(!res.is_ok(), "parse should fail for 16 words");
        let err = res.unwrap_err();
        assert_eq!(err.key, "recovery.word_count", "wrong key for 16 words");

        // word unknown: replace 5th word
        let mut v0_unknown = v0_words.clone();
        v0_unknown[4] = "notaword".to_string(); // index 4 -> 5th word
        let res = parse(&v0_unknown);
        assert!(!res.is_ok(), "parse should fail for unknown word");
        let err = res.unwrap_err();
        assert_eq!(
            err.key, "recovery.word_unknown",
            "wrong key for unknown word"
        );
        assert_eq!(err.index, Some(5), "index mismatch for unknown word");

        // V1 mixed case
        let mixed_v1 = V1
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if i % 2 == 0 {
                    c.to_ascii_lowercase()
                } else {
                    c.to_ascii_uppercase()
                }
            })
            .collect::<String>();
        let res = parse(&w(&mixed_v1));
        assert!(res.is_ok(), "mixed case V1 should parse");
        let code = res.unwrap();
        let lower_v1: Vec<String> = V1.split_whitespace().map(String::from).collect();
        assert_eq!(
            code.words(),
            &lower_v1,
            "parsed words differ from lower case V1"
        );

        // V0 typed as 15 separate strings
        let res = parse(&v0_words);
        assert!(res.is_ok(), "V0 separate strings should parse");
        let code2 = res.unwrap();
        assert_eq!(code2.words(), &v0_lower, "parsed words differ from V0");

        // numbered input, as written on a numbered paper sheet
        let num_str = v0_lower
            .iter()
            .enumerate()
            .map(|(i, word)| format!("{}. {word}", i + 1))
            .collect::<Vec<_>>()
            .join(" ");
        let res = parse(&w(&num_str));
        assert_eq!(
            res.expect("numbered input parses").words(),
            &v0_lower,
            "numbers in front of the words are dropped"
        );

        // round trip: generate -> words -> join -> parse
        let code_gen = generate().unwrap();
        let words_gen = code_gen.words().to_vec();
        let joined = words_gen.join(" ");
        let res = parse(&w(&joined));
        assert!(res.is_ok(), "round trip parse should succeed");
        let code_round = res.unwrap();
        assert_eq!(code_round.words(), &words_gen, "round trip words differ");

        // --- check_passphrase -----------------------------------------------------
        // 8 chars OK
        assert!(check_passphrase("abcdefgh").is_ok(), "8 chars should be OK");

        // 7 chars not OK
        let res = check_passphrase("abcdefg");
        assert!(!res.is_ok(), "7 chars should fail");
        let err = res.unwrap_err();
        assert_eq!(err.key, "recovery.passphrase", "wrong key for 7 chars");

        // 128 chars OK
        assert!(
            check_passphrase(&"a".repeat(128)).is_ok(),
            "128 chars should be OK"
        );

        // 129 chars not OK
        let res = check_passphrase(&"a".repeat(129));
        assert!(!res.is_ok(), "129 chars should fail");
        let err = res.unwrap_err();
        assert_eq!(err.key, "recovery.passphrase", "wrong key for 129 chars");

        // 8 non-ASCII chars OK
        assert!(
            check_passphrase("\u{e9}".repeat(8).as_str()).is_ok(),
            "8 non-ASCII chars should be OK"
        );

        // newline inside not OK
        let res = check_passphrase("abc\ndef");
        assert!(!res.is_ok(), "newline inside should fail");
        let err = res.unwrap_err();
        assert_eq!(err.key, "recovery.passphrase", "wrong key for newline");

        // 8 spaces OK
        assert!(
            check_passphrase("        ").is_ok(),
            "8 spaces should be OK"
        );
    }
}
