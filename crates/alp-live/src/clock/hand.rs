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

/// The time and the seconds the next starts add to the hardware clock; or
/// `None`: the internet sets the clock again.
pub type Kept = Option<i64>;

/// `at`: the time now, in seconds since 1970; `None`: from the internet.
pub fn set_hand(at: Option<u64>) -> Result<Kept, String> {
    let _one = one_at_a_time();
    let Some(at) = at else {
        let _ = fs::remove_file(BASE);
        service("restart")?;
        return Ok(None);
    };
    if !allowed(at, built()) {
        return Err("this time cannot be".into());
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
        return Err(e);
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
