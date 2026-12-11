// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure logic for the backup‑overload overlay.
//!
//! The decision is based on three factors:
//! 1. The current network and disk speeds.
//! 2. Whether a backup is running (`backup_running`).
//! 3. Whether the user has closed the overlay during an ongoing backup
//!    (`user_closed_at`).
//!
//! The overlay is shown only when *both* speeds exceed their thresholds
//! **and** the backup is running.  If the user closes the overlay,
//! it stays hidden until the backup finishes, implementing hysteresis
//! to avoid flickering.

use std::time::Instant;

/// Speed thresholds – the values are chosen to be conservative
/// enough to avoid unnecessary interruption for normal workloads.
///
/// * `NET_THRESHOLD`: 10 MiB/s (≈ 10 000 000 B/s) – roughly the
///   throughput of a single 5 Gbps Ethernet link in real‑world use.
/// * `DISK_THRESHOLD`: 50 MiB/s – typical sustained write speed for
///   modern SSDs; a higher value would cause too many false positives.
pub const NET_THRESHOLD: u64 = 10 * 1024 * 1024; // 10 MiB/s
pub const DISK_THRESHOLD: u64 = 50 * 1024 * 1024; // 50 MiB/s

/// Returns `true` if the overload overlay should be displayed.
///
/// * `net_speed` – current network throughput in bytes per second.
/// * `disk_speed` – current disk throughput in bytes per second.
/// * `backup_running` – `true` while a backup is in progress.
/// * `user_closed_at` – `Some(Instant)` if the user closed the overlay
///   during an ongoing backup; `None` otherwise.
/// * `now` – the current instant; kept for future extensions.
///
/// The logic is intentionally stateless – all hysteresis is expressed
/// by the `user_closed_at` flag supplied by the caller.
pub fn should_show_overload(
    net_speed: u64,
    disk_speed: u64,
    backup_running: bool,
    user_closed_at: Option<Instant>,
    _now: Instant,
) -> bool {
    // If no backup is running, never show the overlay.
    if !backup_running {
        return false;
    }

    // If the user closed it during this backup run, keep it hidden.
    if user_closed_at.is_some() {
        return false;
    }

    // Finally, check the thresholds.
    net_speed > NET_THRESHOLD && disk_speed > DISK_THRESHOLD
}

#[cfg(test)]
#[allow(clippy::field_reassign_with_default, unused_mut)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Helper to create a dummy `Instant` offset by `secs`.
    fn instant_offset(secs: i64) -> Instant {
        // In a test environment `Instant::now()` is stable, so we can
        // subtract a duration to simulate past times.
        Instant::now() - Duration::from_secs(secs.unsigned_abs())
    }

    #[test]
    fn test_no_backup_running() {
        assert!(!should_show_overload(
            NET_THRESHOLD * 2,
            DISK_THRESHOLD * 2,
            false,
            None,
            Instant::now()
        ));
        assert!(!should_show_overload(0, 0, false, None, Instant::now()));
    }

    #[test]
    fn test_threshold_below() {
        assert!(!should_show_overload(
            NET_THRESHOLD - 1,
            DISK_THRESHOLD - 1,
            true,
            None,
            Instant::now()
        ));
    }

    #[test]
    fn test_thresholds_met_and_user_not_closed() {
        assert!(should_show_overload(
            NET_THRESHOLD * 2,
            DISK_THRESHOLD * 2,
            true,
            None,
            Instant::now()
        ));
    }

    #[test]
    fn test_user_closed_during_backup() {
        assert!(!should_show_overload(
            NET_THRESHOLD * 2,
            DISK_THRESHOLD * 2,
            true,
            Some(instant_offset(10)),
            Instant::now()
        ));
    }

    #[test]
    fn test_user_closed_before_backup() {
        // User closed *before* backup started – flag should be ignored
        // because backup_running is false.
        assert!(!should_show_overload(
            NET_THRESHOLD * 2,
            DISK_THRESHOLD * 2,
            false,
            Some(instant_offset(100)),
            Instant::now()
        ));
    }

    #[test]
    fn test_exact_thresholds() {
        assert!(!should_show_overload(
            NET_THRESHOLD,
            DISK_THRESHOLD,
            true,
            None,
            Instant::now()
        ));
    }

    #[test]
    fn test_net_above_disk_below() {
        assert!(!should_show_overload(
            NET_THRESHOLD * 2,
            DISK_THRESHOLD - 1,
            true,
            None,
            Instant::now()
        ));
    }

    #[test]
    fn test_net_below_disk_above() {
        assert!(!should_show_overload(
            NET_THRESHOLD - 1,
            DISK_THRESHOLD * 2,
            true,
            None,
            Instant::now()
        ));
    }

    #[test]
    fn test_multiple_calls_with_same_state() {
        let now = Instant::now();
        let user_closed = Some(instant_offset(5));
        for _ in 0..5 {
            assert!(!should_show_overload(
                NET_THRESHOLD * 2,
                DISK_THRESHOLD * 2,
                true,
                user_closed,
                now
            ));
        }
    }

    #[test]
    fn test_hysteresis_after_user_closed() {
        let now = Instant::now();
        // User closes the overlay during a backup.
        assert!(!should_show_overload(
            NET_THRESHOLD * 2,
            DISK_THRESHOLD * 2,
            true,
            Some(instant_offset(5)),
            now
        ));
        // Even if speeds drop below thresholds, overlay stays hidden
        // until backup ends.
        assert!(!should_show_overload(
            NET_THRESHOLD / 2,
            DISK_THRESHOLD / 2,
            true,
            Some(instant_offset(5)),
            now
        ));
    }

    #[test]
    fn test_backup_ends_user_closed() {
        // Backup ends – overlay should not be shown regardless of
        // user_closed flag.
        assert!(!should_show_overload(
            NET_THRESHOLD * 2,
            DISK_THRESHOLD * 2,
            false,
            Some(instant_offset(5)),
            Instant::now()
        ));
    }

    #[test]
    fn test_now_is_ignored() {
        let now = Instant::now();
        let later = now + Duration::from_secs(10);
        assert_eq!(
            should_show_overload(NET_THRESHOLD * 2, DISK_THRESHOLD * 2, true, None, now),
            should_show_overload(NET_THRESHOLD * 2, DISK_THRESHOLD * 2, true, None, later),
            "The `now` argument should have no effect on the result."
        );
    }

    #[test]
    fn backup_running_user_closed_and_low_speeds_hidden() {
        // Even with low speeds, a user‑closed overlay remains hidden.
        assert!(!should_show_overload(
            NET_THRESHOLD / 2,
            DISK_THRESHOLD / 2,
            true,
            Some(instant_offset(3)),
            Instant::now()
        ));
    }

    #[test]
    fn backup_running_user_closed_and_high_speeds_hidden() {
        // User closed overlay during backup → still hidden even if speeds high.
        assert!(!should_show_overload(
            NET_THRESHOLD * 3,
            DISK_THRESHOLD * 3,
            true,
            Some(instant_offset(3)),
            Instant::now()
        ));
    }

    #[test]
    fn backup_running_user_closed_some_at_threshold_hidden() {
        // User closed, speeds at threshold → hidden.
        assert!(!should_show_overload(
            NET_THRESHOLD,
            DISK_THRESHOLD,
            true,
            Some(instant_offset(2)),
            Instant::now()
        ));
    }

    #[test]
    fn backup_running_user_closed_none_high_speeds_true() {
        assert!(should_show_overload(
            NET_THRESHOLD * 5,
            DISK_THRESHOLD * 5,
            true,
            None,
            Instant::now()
        ));
    }
}
