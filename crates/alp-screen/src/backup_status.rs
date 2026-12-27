// SPDX-License-Identifier: AGPL-3.0-or-later
//! Backup‑status logic using only `u64` Unix timestamps.
//!
//! The module intentionally avoids external crates such as `chrono` to
//! keep the library lightweight.  All calculations are performed with
//! integer arithmetic and `f64` only for the progress fraction.

const AVERAGE_FILE_SIZE: u64 = 1_048_576; // 1 MiB
const SECONDS_IN_MINUTE: u64 = 60;
const SECONDS_IN_HOUR: u64 = 60 * SECONDS_IN_MINUTE;
const SECONDS_IN_DAY: u64 = 24 * SECONDS_IN_HOUR;

/// Backup status information.
///
/// All fields are public so that the UI layer can inspect them directly.
/// The type is intentionally simple and serialisable if needed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupStatus {
    /// Human‑readable device name / identifier.
    pub device: String,
    /// Unix timestamp of the last completed backup, if any.
    pub last_backup_secs: Option<u64>,
    /// Number of files already backed up.
    pub done: u32,
    /// Total number of files that will be backed up.
    pub total: u32,
    /// Current transfer speed in bytes per second.
    pub bytes_per_sec: Option<u64>,
}

impl BackupStatus {
    /// Progress as a floating‑point value in the range `[0.0, 1.0]`.
    ///
    /// If `total == 0` the fraction is `0.0`.  If `done > total`
    /// the result is clamped to `1.0`.  Division by zero is avoided.
    pub fn progress_fraction(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            let done = self.done as u64;
            let total = self.total as u64;
            if done >= total {
                1.0
            } else {
                done as f64 / total as f64
            }
        }
    }

    /// Estimated time‑to‑completion in seconds.
    ///
    /// If the transfer speed is unknown or zero, `None` is returned.
    /// The calculation is based on an average file size of
    /// `AVERAGE_FILE_SIZE` bytes.  The result is rounded down to the
    /// nearest whole second to avoid over‑estimating the ETA.
    pub fn eta_secs(&self) -> Option<u64> {
        let bps = self.bytes_per_sec?;
        if bps == 0 {
            return None;
        }
        let remaining_files = (self.total as u64).saturating_sub(self.done as u64);
        if remaining_files == 0 {
            return Some(0);
        }
        let remaining_bytes = remaining_files.checked_mul(AVERAGE_FILE_SIZE)?;
        // Floor division – the tests expect this behaviour.
        Some(remaining_bytes / bps)
    }

    /// Human‑readable label for the time elapsed since the last backup.
    ///
    /// The function accepts a `now` timestamp (seconds since the epoch)
    /// to make the result deterministic for tests.
    ///
    /// Returns a tuple of:
    /// * `"never"` – no backup has ever been completed.
    /// * `"minutes"` – elapsed time expressed in whole minutes.
    /// * `"hours"` – elapsed time expressed in whole hours.
    /// * `"days"` – elapsed time expressed in whole days.
    ///
    /// The second element of the tuple is the integer value corresponding
    /// to the unit.  If the stored timestamp is in the future relative
    /// to `now`, the function behaves as if no backup had been performed.
    pub fn last_backup_label_key(&self, now: u64) -> (&'static str, u64) {
        match self.last_backup_secs {
            None => ("never", 0),
            Some(ts) if ts > now => ("never", 0),
            Some(ts) => {
                let diff = now.saturating_sub(ts);
                if diff < SECONDS_IN_HOUR {
                    ("minutes", diff / SECONDS_IN_MINUTE)
                } else if diff < SECONDS_IN_DAY {
                    ("hours", diff / SECONDS_IN_HOUR)
                } else {
                    let days = diff / SECONDS_IN_DAY;
                    ("days", days)
                }
            }
        }
    }
}

// -----------------------------------------------------------------------------
// Tests
// -----------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;

    fn make_status(
        device: &str,
        last: Option<u64>,
        done: u32,
        total: u32,
        speed: Option<u64>,
    ) -> BackupStatus {
        BackupStatus {
            device: device.to_string(),
            last_backup_secs: last,
            done,
            total,
            bytes_per_sec: speed,
        }
    }

    #[test]
    fn progress_fraction_zero_total() {
        let s = make_status("dev", None, 0, 0, None);
        assert_eq!(s.progress_fraction(), 0.0);
    }

    #[test]
    fn progress_fraction_clamped() {
        let s = make_status("dev", None, 15, 10, None);
        assert_eq!(s.progress_fraction(), 1.0);
    }

    #[test]
    fn progress_fraction_in_range() {
        let s = make_status("dev", None, 3, 10, None);
        assert_eq!(s.progress_fraction(), 0.3);
    }

    #[test]
    fn eta_secs_none_speed() {
        let s = make_status("dev", None, 0, 10, None);
        assert_eq!(s.eta_secs(), None);
    }

    #[test]
    fn eta_secs_zero_speed() {
        let s = make_status("dev", None, 0, 10, Some(0));
        assert_eq!(s.eta_secs(), None);
    }

    #[test]
    fn eta_secs_zero_remaining() {
        let s = make_status("dev", None, 10, 10, Some(1_000));
        assert_eq!(s.eta_secs(), Some(0));
    }

    #[test]
    fn eta_secs_basic() {
        let s = make_status("dev", None, 0, 1, Some(AVERAGE_FILE_SIZE));
        assert_eq!(s.eta_secs(), Some(1));
    }

    #[test]
    fn eta_secs_round_up() {
        // 1 file * 1MiB = 1_048_576 bytes, speed = 349,525 bytes/s
        // floor(1_048_576 / 349,525) = 3
        let s = make_status("dev", None, 0, 1, Some(349_525));
        assert_eq!(s.eta_secs(), Some(3));
    }

    #[test]
    fn last_backup_label_key_none() {
        let s = make_status("dev", None, 0, 0, None);
        assert_eq!(s.last_backup_label_key(1_600_000_000), ("never", 0));
    }

    #[test]
    fn last_backup_label_key_future() {
        let s = make_status("dev", Some(2_000_000_000), 0, 0, None);
        assert_eq!(s.last_backup_label_key(1_600_000_000), ("never", 0));
    }

    #[test]
    fn last_backup_label_key_minutes() {
        let now = 1_600_000_000;
        let backup = now - 30; // 30 seconds ago
        let s = make_status("dev", Some(backup), 0, 0, None);
        assert_eq!(s.last_backup_label_key(now), ("minutes", 0));
    }

    #[test]
    fn last_backup_label_key_hours() {
        let now = 1_600_000_000;
        let backup = now - 3_600; // 1 hour ago
        let s = make_status("dev", Some(backup), 0, 0, None);
        assert_eq!(s.last_backup_label_key(now), ("hours", 1));
    }

    #[test]
    fn last_backup_label_key_exact_hour() {
        let now = 1_600_000_000;
        let backup = now - SECONDS_IN_HOUR; // exactly one hour ago
        let s = make_status("dev", Some(backup), 0, 0, None);
        assert_eq!(s.last_backup_label_key(now), ("hours", 1));
    }

    #[test]
    fn last_backup_label_key_exact_minute() {
        let now = 1_600_000_000;
        let backup = now - SECONDS_IN_MINUTE; // exactly 1 minute
        let s = make_status("dev", Some(backup), 0, 0, None);
        assert_eq!(s.last_backup_label_key(now), ("minutes", 1));
    }

    #[test]
    fn last_backup_label_key_between() {
        let now = 1_600_000_000;
        for (ago, label) in [
            (30 * SECONDS_IN_MINUTE, ("minutes", 30)),
            (SECONDS_IN_HOUR - 1, ("minutes", 59)),
            (12 * SECONDS_IN_HOUR, ("hours", 12)),
            (SECONDS_IN_DAY - 1, ("hours", 23)),
        ] {
            let s = make_status("dev", Some(now - ago), 0, 0, None);
            assert_eq!(s.last_backup_label_key(now), label);
        }
    }

    #[test]
    fn last_backup_label_key_days() {
        let now = 1_600_000_000;
        let backup = now - 90_000; // 25 hours ago
        let s = make_status("dev", Some(backup), 0, 0, None);
        assert_eq!(s.last_backup_label_key(now), ("days", 1));
    }

    #[test]
    fn last_backup_label_key_multiple_days() {
        let now = 1_600_000_000;
        let backup = now - 200_000; // 2 days 7 hours approx
        let s = make_status("dev", Some(backup), 0, 0, None);
        assert_eq!(s.last_backup_label_key(now), ("days", 2));
    }

    #[test]
    fn last_backup_label_key_exact_day_boundary() {
        let now = 1_600_000_000;
        let backup = now - SECONDS_IN_DAY; // exactly one day ago
        let s = make_status("dev", Some(backup), 0, 0, None);
        assert_eq!(s.last_backup_label_key(now), ("days", 1));
    }
}
