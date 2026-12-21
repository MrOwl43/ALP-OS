// SPDX-License-Identifier: AGPL-3.0-or-later
//! Key types and the key hierarchy of spec block 5.
//!
//! Key bytes can only be created and read inside this crate. Other crates
//! receive opaque values that print as `<redacted>` and are wiped on drop.

use std::fmt;
use std::io::Write;

use zeroize::Zeroizing;

use crate::Result;

/// Secret bytes, wiped from memory when dropped. Never printed.
/// Only this crate can create one or read its bytes.
pub struct Secret(Zeroizing<Vec<u8>>);

impl Secret {
    #[allow(dead_code)] // used by the block 5 implementations
    pub(crate) fn new(bytes: Vec<u8>) -> Self {
        Self(Zeroizing::new(bytes))
    }

    #[allow(dead_code)] // used by the block 5 implementations
    pub(crate) fn expose(&self) -> &[u8] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// A secret typed by the user (console PIN, hardened-mode passphrase).
/// The UI layer may create it; only this crate can read it.
pub struct Passphrase(Zeroizing<String>);

impl Passphrase {
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    #[allow(dead_code)] // used by the block 5 implementations
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Passphrase(<redacted>)")
    }
}

/// The pool key that unlocks every LUKS container of the data pool
/// (spec block 5: random 512-bit). Only this crate can create it or see its
/// bytes; `alp-storage` hands it to `cryptsetup` with [`PoolKey::write_key_file`].
pub struct PoolKey(Zeroizing<[u8; 64]>);

impl PoolKey {
    /// Generate a new random pool key: 64 bytes from the kernel's random
    /// source (`/dev/urandom`, the same source Live's archive key uses).
    pub fn generate() -> Result<Self> {
        let mut f = std::fs::File::open("/dev/urandom").map_err(key_error)?;
        Self::read_from(&mut f)
    }

    /// Read a 64-byte key, e.g. the pool key file in the unlocked index.
    pub fn read_from(r: &mut dyn std::io::Read) -> Result<Self> {
        let mut bytes = Zeroizing::new([0u8; 64]);
        r.read_exact(&mut bytes[..]).map_err(key_error)?;
        Ok(Self(bytes))
    }

    /// Write the raw key to `out`, e.g. the stdin pipe of
    /// `cryptsetup --key-file=-`. Never to a file, a log or a buffer that
    /// is not wiped (spec Section 2 rule 4).
    pub fn write_key_file(&self, out: &mut dyn Write) -> std::io::Result<()> {
        out.write_all(self.0.as_slice())
    }
}

fn key_error(e: std::io::Error) -> crate::CryptoError {
    crate::CryptoError {
        code: "ALP-KEY-004",
        detail: format!("pool key: {e}"),
    }
}

impl fmt::Debug for PoolKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PoolKey(<redacted>)")
    }
}

/// A random 256-bit key for the index's restart slots (ADR 0051): the
/// permanent restart slot (kept inside the index) and the one-time slot of
/// a planned restart. Used as text: 64 lowercase hex characters, which is
/// what reaches `cryptsetup` on stdin (a binary key could hold the newline
/// that ends a passphrase there). Never printed; wiped on drop.
pub struct UnlockKey(Zeroizing<[u8; 32]>);

/// Length of an [`UnlockKey`] as text.
pub const UNLOCK_KEY_HEX: usize = 64;

impl UnlockKey {
    /// A new key: 32 bytes from the kernel's random source (`/dev/urandom`,
    /// the same source as [`PoolKey::generate`]).
    pub fn generate() -> Result<Self> {
        let mut f = std::fs::File::open("/dev/urandom").map_err(unlock_error)?;
        let mut bytes = Zeroizing::new([0u8; 32]);
        std::io::Read::read_exact(&mut f, &mut bytes[..]).map_err(unlock_error)?;
        Ok(Self(bytes))
    }

    /// Read the key from its text form (surrounding white space is
    /// ignored). Anything but 64 hex characters is refused.
    pub fn from_hex(text: &str) -> Result<Self> {
        let t = text.trim().as_bytes();
        if t.len() != UNLOCK_KEY_HEX {
            return Err(bad_unlock_key());
        }
        let mut bytes = Zeroizing::new([0u8; 32]);
        for (i, pair) in t.chunks(2).enumerate() {
            let hi = hex_value(pair[0]).ok_or_else(bad_unlock_key)?;
            let lo = hex_value(pair[1]).ok_or_else(bad_unlock_key)?;
            bytes[i] = (hi << 4) | lo;
        }
        Ok(Self(bytes))
    }

    /// Write the text form (64 hex characters, no newline) to `out`: the
    /// stdin pipe of `cryptsetup`, or a wiped buffer that becomes a 0600
    /// file (the restart key inside the index, the one-time ticket).
    pub fn write_hex(&self, out: &mut dyn Write) -> std::io::Result<()> {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut text = Zeroizing::new([0u8; UNLOCK_KEY_HEX]);
        for (i, b) in self.0.iter().enumerate() {
            text[2 * i] = DIGITS[usize::from(b >> 4)];
            text[2 * i + 1] = DIGITS[usize::from(b & 0x0f)];
        }
        out.write_all(&text[..])
    }
}

fn hex_value(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn unlock_error(e: std::io::Error) -> crate::CryptoError {
    crate::CryptoError {
        code: "ALP-KEY-004",
        detail: format!("restart key: {e}"),
    }
}

fn bad_unlock_key() -> crate::CryptoError {
    crate::CryptoError {
        code: "ALP-KEY-004",
        detail: "restart key: not 64 hex characters".into(),
    }
}

impl fmt::Debug for UnlockKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnlockKey(<redacted>)")
    }
}

/// The node identity (Ed25519), root of trust for the ledger and device
/// certificates (spec block 5). Holds the private key; never printed.
pub struct Identity {
    _private: (),
}

impl Identity {
    /// Public key bytes (Ed25519, 32 bytes), safe to share.
    pub fn public_key(&self) -> [u8; 32] {
        todo!("block 5")
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Identity(<private key redacted>)")
    }
}

/// Generate the node identity on first boot (block 5).
pub fn generate_identity() -> Result<Identity> {
    todo!("block 5")
}

/// Replace the pool key in every LUKS keyslot. Atomic and resumable
/// (spec block 5); recorded in the ledger by the caller.
pub fn rotate_pool_key(_current: &PoolKey) -> Result<PoolKey> {
    todo!("block 5")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_types_never_print_their_bytes() {
        let s = Secret::new(b"hunter2".to_vec());
        assert_eq!(format!("{s:?}"), "Secret(<redacted>)");
        let p = Passphrase::new("hunter2".to_string());
        assert_eq!(format!("{p:?}"), "Passphrase(<redacted>)");
        let k = PoolKey(Zeroizing::new([7u8; 64]));
        assert_eq!(format!("{k:?}"), "PoolKey(<redacted>)");
    }

    #[test]
    fn generated_keys_differ_and_short_input_is_refused() {
        let a = PoolKey::generate().unwrap();
        let b = PoolKey::generate().unwrap();
        assert_ne!(a.0.as_slice(), b.0.as_slice());
        let mut short: &[u8] = &[1u8; 63];
        assert_eq!(
            PoolKey::read_from(&mut short).unwrap_err().code,
            "ALP-KEY-004"
        );
        let mut exact: &[u8] = &[9u8; 64];
        assert_eq!(
            PoolKey::read_from(&mut exact).unwrap().0.as_slice(),
            &[9u8; 64]
        );
    }

    #[test]
    fn pool_key_is_512_bits_and_written_verbatim() {
        let k = PoolKey(Zeroizing::new([7u8; 64]));
        let mut out = Vec::new();
        k.write_key_file(&mut out).unwrap();
        assert_eq!(out.len(), 64);
    }

    #[test]
    fn unlock_key_is_256_bits_as_64_hex_and_reads_back() {
        let a = UnlockKey::generate().unwrap();
        let b = UnlockKey::generate().unwrap();
        assert_ne!(a.0.as_slice(), b.0.as_slice());
        let mut text = Vec::new();
        a.write_hex(&mut text).unwrap();
        assert_eq!(text.len(), 64);
        assert!(
            text.iter()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        let back = UnlockKey::from_hex(&format!("{}\n", String::from_utf8(text).unwrap())).unwrap();
        assert_eq!(back.0.as_slice(), a.0.as_slice());
        assert_eq!(format!("{a:?}"), "UnlockKey(<redacted>)");
    }

    #[test]
    fn unlock_key_refuses_wrong_text() {
        for bad in ["", "abc", &"g".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
            assert_eq!(UnlockKey::from_hex(bad).unwrap_err().code, "ALP-KEY-004");
        }
        let k = UnlockKey::from_hex(&format!("0F{}", "0".repeat(62))).unwrap();
        assert_eq!(k.0[0], 0x0f);
    }
}
