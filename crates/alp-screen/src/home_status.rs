// crates/alp-screen/src/home_status.rs

/// Storage state of the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageState {
    Ok,
    Low,
    Full,
    Unknown,
}

/// Resulting state of the home screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeState {
    /// Current storage situation.
    pub storage: StorageState,
    /// Key for the i18n label that indicates whether data is kept.
    pub kept_label_key: &'static str,
    /// Whether the archive is empty.
    pub empty_archive: bool,
}

/// Returns the current state of the home screen.
///
/// * `free_bytes` – Optional amount of free space in bytes.
/// * `total_bytes` – Optional total capacity of the device in bytes.
/// * `encrypted` – Whether the data is encrypted.
/// * `photos` – Number of photos in the archive.
///
/// Thresholds are:
/// - **Low** – free space ≤ 10 % of total.
/// - **Full** – free space ≤ 2 % of total.
/// - **Ok** – otherwise.
///
/// If any value is missing or total is zero, the state is **Unknown**.
pub fn home_status(
    free_bytes: Option<u64>,
    total_bytes: Option<u64>,
    encrypted: bool,
    photos: u64,
) -> HomeState {
    // Determine storage state
    let storage = match (free_bytes, total_bytes) {
        (Some(free), Some(total)) if total > 0 => {
            // Compared without rounding: 2.9 % is not "2 % or less".
            let at_most = |percent: u128| u128::from(free) * 100 <= u128::from(total) * percent;
            if at_most(2) {
                StorageState::Full
            } else if at_most(10) {
                StorageState::Low
            } else {
                StorageState::Ok
            }
        }
        _ => StorageState::Unknown,
    };

    // i18n key for kept label
    let kept_label_key = if encrypted {
        "home.encrypted_kept_label"
    } else {
        "home.kept_label"
    };

    // Archive empty flag
    let empty_archive = photos == 0;

    HomeState {
        storage,
        kept_label_key,
        empty_archive,
    }
}

#[cfg(test)]
mod tests {
    use super::{StorageState, home_status};

    #[test]
    fn test_unknown_when_no_total() {
        let state = home_status(Some(50), None, false, 0);
        assert_eq!(state.storage, StorageState::Unknown);
    }

    #[test]
    fn test_unknown_when_zero_total() {
        let state = home_status(Some(50), Some(0), false, 0);
        assert_eq!(state.storage, StorageState::Unknown);
    }

    #[test]
    fn test_ok_when_above_low() {
        let state = home_status(Some(50_000), Some(100_000), false, 0);
        assert_eq!(state.storage, StorageState::Ok);
    }

    #[test]
    fn test_low_when_below_low() {
        let state = home_status(Some(9_000), Some(100_000), false, 0);
        assert_eq!(state.storage, StorageState::Low);
    }

    #[test]
    fn test_full_when_below_full() {
        let state = home_status(Some(1_000), Some(100_000), false, 0);
        assert_eq!(state.storage, StorageState::Full);
    }

    #[test]
    fn test_empty_archive_when_zero() {
        let state = home_status(Some(50_000), Some(100_000), false, 0);
        assert!(state.empty_archive);
    }

    #[test]
    fn test_non_empty_archive_when_present() {
        let state = home_status(Some(50_000), Some(100_000), false, 10);
        assert!(!state.empty_archive);
    }

    #[test]
    fn test_kept_label_key_encrypted() {
        let state = home_status(Some(50_000), Some(100_000), true, 0);
        assert_eq!(state.kept_label_key, "home.encrypted_kept_label");
    }

    #[test]
    fn test_kept_label_key_plain() {
        let state = home_status(Some(50_000), Some(100_000), false, 0);
        assert_eq!(state.kept_label_key, "home.kept_label");
    }
}
