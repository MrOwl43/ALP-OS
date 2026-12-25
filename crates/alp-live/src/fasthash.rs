// SPDX-License-Identifier: AGPL-3.0-or-later
//! SHA-256 and SHA-1 of whole files, fast. The copy of every photo is hashed
//! while it is written and again when it is read back (export, import), so
//! the hash speed is the speed of both. RustCrypto's `sha2` and `sha1` use
//! the processor's SHA instructions when it has them (picked while running,
//! no unsafe code of ours); the same digest as `bitcoin_hashes`, which stays
//! for the short texts (checksums, numbers). Measured by the ignored test
//! `export::tests::hash_speed`.

use sha1::Digest;

/// A SHA-256 being fed with the bytes of a file.
#[derive(Default)]
pub struct Sha256(sha2::Sha256);

impl Sha256 {
    pub fn input(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The digest as 64 lower-case hex digits (what `bitcoin_hashes` printed).
    pub fn finish(self) -> String {
        hex(&self.0.finalize())
    }
}

/// A SHA-1 being fed with the bytes of a file (Immich names a file by it).
#[derive(Default)]
pub struct Sha1(sha1::Sha1);

impl Sha1 {
    pub fn input(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finish(self) -> String {
        hex(&self.0.finalize())
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin_hashes::{Hash, HashEngine, sha1 as old1, sha256 as old256};

    /// Known answers (FIPS 180 examples).
    #[test]
    fn the_known_digests() {
        let mut a = Sha256::default();
        a.input(b"abc");
        assert_eq!(
            a.finish(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let mut b = Sha1::default();
        b.input(b"abc");
        assert_eq!(b.finish(), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            Sha256::default().finish(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    /// The same text as the digests of the old crate, in pieces of every
    /// size, so a file read in blocks is the same as one hashed whole.
    #[test]
    fn the_same_as_before_for_any_split() {
        let data: Vec<u8> = (0..70_000u32).map(|n| (n * 31 % 251) as u8).collect();
        let mut e = old256::HashEngine::default();
        e.input(&data);
        let want256 = old256::Hash::from_engine(e).to_string();
        let mut e = old1::HashEngine::default();
        e.input(&data);
        let want1 = old1::Hash::from_engine(e).to_string();
        for piece in [1usize, 63, 64, 65, 4096, 1 << 20] {
            let (mut a, mut b) = (Sha256::default(), Sha1::default());
            for c in data.chunks(piece) {
                a.input(c);
                b.input(c);
            }
            assert_eq!(a.finish(), want256, "piece {piece}");
            assert_eq!(b.finish(), want1, "piece {piece}");
        }
    }
}
