// SPDX-License-Identifier: AGPL-3.0-or-later
//! The time set by hand (demo 0.70, ADR 0107). The time service stops until
//! "Use internet time", or until the computer starts again and is online.
//! The hardware clock is not written here either: what is kept is how far
//! the person's time is from it, for the starts without a network.

use std::process::Command;

use super::*;

/// The hardware clock as it reads, taken as UTC (Linux, Documentation/ABI/
/// testing/rtc-cdev and sysfs-class-rtc: seconds since 1970).
const RTC: &str = "/sys/class/rtc/rtc0/since_epoch";
const SERVICE: &str = "systemd-timesyncd.service";

/// The person's time counts: it was set by hand, and the network has not set
/// the clock since.
pub fn by_hand() -> bool {
    !synced() && fs::read_to_string(BASE).is_ok_and(|t| is_hand(&t))
}

/// [`BASE`] after a time set by hand.
pub(super) fn is_hand(text: &str) -> bool {
    text.split_whitespace().nth(1) == Some("hand")
}

pub(super) fn text(offset: i64) -> String {
    format!("{offset} hand\n")
}

/// A time a person may set: from the day this system was built, as far
/// ahead as a kept time is believed.
pub fn allowed(at: u64, built: u64) -> bool {
    (built..=built.saturating_add(MAX_AHEAD)).contains(&at)
}

fn built() -> u64 {
    fs::read_to_string("/usr/lib/alp/build")
        .ok()
        .and_then(|t| build_day(&t))
        .unwrap_or_else(image_date)
}

fn service(what: &str) -> Result<(), String> {
    let ok = Command::new("systemctl")
        .args([what, SERVICE])
        .status()
        .map_err(|e| e.to_string())?
        .success();
    if ok {
        Ok(())
    } else {
        Err(format!("the time service did not {what}"))
    }
}

/// A typed time further than this from the last one known is asked about: a
/// wrong year is one key away, and what goes by the clock goes with it.
const FAR: u64 = 3 * 86_400;
/// Where no time is known, the day this system was built stands for it: a
/// new stick is used within this long after it.
const NEW_FOR: u64 = 2 * 365 * 86_400;

fn is_far(at: u64, known: Option<u64>, built: u64) -> bool {
    match known {
        Some(k) => at.abs_diff(k) > FAR,
        None => at.saturating_add(FAR) < built || at > built.saturating_add(NEW_FOR),
    }
}

/// The last time that was right: the clock's, or the one kept.
fn known() -> Option<u64> {
    if synced() || Path::new(RIGHT).exists() {
        return Some(now());
    }
    remembered(Path::new(LAST), image_date())
}

/// Why a time was not set.
#[derive(Debug, PartialEq, Eq)]
pub enum NotSet {
    /// It is far from the last time known: to be asked once more.
    Far,
    Failed(String),
}

impl From<String> for NotSet {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}

/// The time and the seconds the next starts add to the hardware clock; or
/// `None`: the internet sets the clock again.
pub type Kept = Option<i64>;

/// `at`: the time now, in seconds since 1970; `None`: from the internet.
/// `sure`: the person was asked about a time that is far away.
pub fn set_hand(at: Option<u64>, sure: bool) -> Result<Kept, NotSet> {
    let _one = one_at_a_time();
    let Some(at) = at else {
        let _ = fs::remove_file(BASE);
        service("restart")?;
        return Ok(None);
    };
    let built = built();
    if !allowed(at, built) {
        return Err(String::from("this time cannot be").into());
    }
    if !sure && is_far(at, known(), built) {
        return Err(NotSet::Far);
    }
    let raw = fs::read_to_string(RTC)
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or_else(hardware_now);
    // First: it would set the clock back at its next answer.
    service("stop")?;
    let kept = at as i64 - raw as i64;
    let had = fs::read_to_string(BASE).ok();
    let set = put_base(&text(-kept)).and_then(|()| set_clock(at));
    if let Err(e) = set {
        match had {
            Some(h) => put_base(&h)?,
            None => drop(fs::remove_file(BASE)),
        }
        service("start")?;
        return Err(e.into());
    }
    note(Path::new(RIGHT), 1);
    remember();
    Ok(Some(kept))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_time_that_can_be_is_set() {
        let built = 1_798_070_400;
        assert!(allowed(built, built) && allowed(built + 86_400, built));
        assert!(allowed(built + MAX_AHEAD, built));
        assert!(!allowed(built - 1, built) && !allowed(0, built));
        assert!(!allowed(built + MAX_AHEAD + 1, built) && !allowed(u64::MAX, built));
    }

    #[test]
    fn a_wrong_year_is_asked_about_and_a_wrong_hour_is_not() {
        let now = 1_798_880_400;
        for near in [now, now + 3600, now - 2 * 86_400, now + FAR] {
            assert!(!is_far(near, Some(now), 0), "{near}");
        }
        for far in [now + FAR + 1, now - FAR - 1, now + 365 * 86_400] {
            assert!(is_far(far, Some(now), now), "{far}");
        }
    }

    /// A first start with an empty clock battery (R09-A3).
    #[test]
    fn without_a_known_time_the_day_of_the_build_counts() {
        let built = 1_798_880_400;
        for near in [built - FAR, built, built + 365 * 86_400, built + NEW_FOR] {
            assert!(!is_far(near, None, built), "{near}");
        }
        for far in [built - FAR - 1, built + NEW_FOR + 1, 0, u64::MAX] {
            assert!(is_far(far, None, built), "{far}");
        }
    }

    /// A time by hand is not an answer about the hardware clock, and the next
    /// answer about that clock starts from its true reading.
    #[test]
    fn a_time_by_hand_is_told_from_an_answer() {
        let t = text(-7200);
        assert!(is_hand(&t) && !is_hand("-7200 local\n") && !is_hand("0\n") && !is_hand(""));
        assert_eq!(read_base(&t), Some((-7200, false)));
        assert_eq!(read_base("-7200 local\n"), Some((-7200, true)));
        // Where an empty clock started from the kept time as well.
        assert_eq!(shift(&t, Some(900_000)), 7200);
        assert_eq!(shift("0\n", Some(900_000)), 900_000);
    }
}
