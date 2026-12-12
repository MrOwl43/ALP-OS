// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_random_hex_length() {
        let s = random_hex();
        assert_eq!(s.len(), 64, "random_hex should return 64 hex characters");
    }

    #[test]
    fn test_random_hex_hex_only() {
        let s = random_hex();
        for c in s.chars() {
            assert!(
                c.is_ascii_hexdigit(),
                "random_hex contains non‑hex character: {}",
                c
            );
        }
    }

    #[test]
    fn test_random_hex_not_all_zero() {
        let s = random_hex();
        assert_ne!(&*s, &"0".repeat(64), "random_hex should not be all zeros");
    }

    #[test]
    fn test_random_hex_different() {
        let s1 = random_hex();
        let s2 = random_hex();
        assert_ne!(s1, s2, "random_hex should produce different values");
    }
}
