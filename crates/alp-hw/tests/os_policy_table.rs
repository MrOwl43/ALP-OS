// SPDX-License-Identifier: AGPL-3.0-or-later
use alp_hw::inspect::blockdev::{OsPolicy, System, os_policy};

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_policy(found: &[System], internal: bool, from_settings: bool, expected: OsPolicy) {
        let result = os_policy(found, internal, from_settings);
        assert_eq!(
            result, expected,
            "found: {:?}, internal: {}, from_settings: {}",
            found, internal, from_settings
        );
    }

    #[test]
    fn test_empty_found_all_flags() {
        let combos = [(true, false), (true, true), (false, false), (false, true)];
        for (internal, from_settings) in combos.iter() {
            assert_policy(&[], *internal, *from_settings, OsPolicy::Free);
        }
    }

    #[test]
    fn test_non_desktop_found_all_flags() {
        // All combinations of non‑desktop systems.
        let non_desktop_sets: [&[System]; 7] = [
            &[System::AlpOs],
            &[System::Linux],
            &[System::ChromeOs],
            &[System::Other],
            &[System::StartMedia],
            &[System::Unknown],
            &[System::AlpOs, System::Linux],
        ];

        for found in non_desktop_sets.iter() {
            for &(internal, from_settings) in
                &[(true, false), (true, true), (false, false), (false, true)]
            {
                // Pass `found` directly; auto‑deref will convert `&&[System]` to `&[System]`.
                assert_policy(found, internal, from_settings, OsPolicy::AfterWarnings);
            }
        }
    }

    #[test]
    fn test_windows_blocked_in_setup() {
        let found = &[System::Windows];
        assert_policy(found, true, false, OsPolicy::BlockedInSetup);
    }

    #[test]
    fn test_windows_not_blocked_other_flags() {
        let found = &[System::Windows];
        assert_policy(found, true, true, OsPolicy::AfterWarnings);
        assert_policy(found, false, false, OsPolicy::AfterWarnings);
        assert_policy(found, false, true, OsPolicy::AfterWarnings);
    }

    #[test]
    fn test_macos_blocked_in_setup() {
        let found = &[System::MacOs];
        assert_policy(found, true, false, OsPolicy::BlockedInSetup);
    }

    #[test]
    fn test_macos_not_blocked_other_flags() {
        let found = &[System::MacOs];
        assert_policy(found, true, true, OsPolicy::AfterWarnings);
        assert_policy(found, false, false, OsPolicy::AfterWarnings);
        assert_policy(found, false, true, OsPolicy::AfterWarnings);
    }

    #[test]
    fn test_windows_with_other_mixed() {
        let found = &[System::Windows, System::Linux];
        assert_policy(found, true, false, OsPolicy::BlockedInSetup);
        assert_policy(found, true, true, OsPolicy::AfterWarnings);
        assert_policy(found, false, false, OsPolicy::AfterWarnings);
        // The order they were found in changes nothing.
        let found = &[System::Linux, System::Windows];
        assert_policy(found, true, false, OsPolicy::BlockedInSetup);
        assert_policy(found, true, true, OsPolicy::AfterWarnings);
        assert_policy(found, false, false, OsPolicy::AfterWarnings);
    }
}
