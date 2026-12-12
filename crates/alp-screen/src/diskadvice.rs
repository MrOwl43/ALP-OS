// SPDX-License-Identifier: AGPL-3.0-or-later
//
// This module provides simple advice about disk usage based on the type of
// storage (SSD/HDD/USB/Unknown), the size in bytes, and the intended role
// (Archive/Backup). The logic is intentionally minimal: archiving is
// recommended on HDDs, while SSDs or USBs are discouraged for archives
// but acceptable as a second backup.
//
// The function returns an `Advice` struct that contains a key describing
// the decision and a `Level` indicating the quality of the advice.

#![allow(dead_code)]

/// Type of storage device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ssd,
    Hdd,
    Usb,
    Unknown,
}

/// Intended role for the storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Archive,
    Backup,
}

/// Severity of the advice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Good,
    Ok,
    Warn,
}

/// Result of the advice computation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advice {
    /// A key that can be used to identify the advice.
    pub key: String,
    /// Severity level of the advice.
    pub level: Level,
}

/// Compute advice for a given storage kind, size and role.
///
/// # Parameters
/// - `kind`: the storage device type.
/// - `_size_bytes`: the capacity in bytes (currently unused in the logic,
///   but kept for future extensions).
/// - `role`: the intended usage role.
///
/// # Returns
/// An `Advice` struct containing a key and a severity level.
pub fn advice(kind: Kind, _size_bytes: u64, role: Role) -> Advice {
    // Determine the level based on the role and storage type.
    let level = match role {
        Role::Archive => match kind {
            Kind::Hdd => Level::Good,
            Kind::Ssd | Kind::Usb | Kind::Unknown => Level::Warn,
        },
        Role::Backup => Level::Ok,
    };

    // Build a deterministic key. The size is not used for the key in the
    // current logic but is part of the signature for extensibility.
    let key = format!("{:?}:{:?}", kind, role);

    Advice { key, level }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::field_reassign_with_default)]
    #[test]
    fn test_advice_levels() {
        let test_cases = vec![
            // Archive role
            (Kind::Hdd, Role::Archive, Level::Good),
            (Kind::Ssd, Role::Archive, Level::Warn),
            (Kind::Usb, Role::Archive, Level::Warn),
            (Kind::Unknown, Role::Archive, Level::Warn),
            // Backup role
            (Kind::Hdd, Role::Backup, Level::Ok),
            (Kind::Ssd, Role::Backup, Level::Ok),
            (Kind::Usb, Role::Backup, Level::Ok),
            (Kind::Unknown, Role::Backup, Level::Ok),
        ];

        for (kind, role, expected_level) in test_cases {
            let advice = advice(kind, 1_000_000, role);
            assert_eq!(advice.level, expected_level);
            let expected_key = format!("{:?}:{:?}", kind, role);
            assert_eq!(advice.key, expected_key);
        }
    }
}
