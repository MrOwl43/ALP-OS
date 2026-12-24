// SPDX-License-Identifier: AGPL-3.0-or-later
//! The computer's clock (alpha 0.2.61).
//!
//! The system clock is UTC and is set from the network by
//! systemd-timesyncd. Until that happens it is whatever the hardware clock
//! held at start, read as UTC. A computer that also runs Windows keeps its
//! hardware clock in local time, so the system clock is then off by the
//! time zone's offset (alpha 0.2.5 and 0.2.6 field reports: seven hours
//! ahead). Two helpers for the console:
//!
//! - [`sync_now`]: ask systemd-timesyncd to ask a time server again;
//! - [`set_base`]: the person says whether the hardware clock holds local
//!   time; the system clock is moved by the chosen zone's offset (with
//!   `date`, the zone's rules from tzdata). Refused once the network set
//!   the clock.
//!
//! The hardware clock itself is never written: `/etc/adjtime` in the image
//! says LOCAL, and systemd-timesyncd then leaves it alone
//! (timesyncd.c: "All system time to RTC updates are disabled"), so the
//! computer's other system finds its clock as it left it.
//!
//! **The last known time** (ADR 0024, 2026-12-23): an empty hardware clock
//! starts every time at the image's date. [`remember`] keeps a time that was
//! right in this start ([`LAST`], on the state partition) and [`restore`]
//! moves an empty clock (no later than the image's date) up to it. A clock
//! that reads later than that is never touched by the kept time.
//!
//! Not timesyncd's own clock file (v257): `load_clock_timestamp` writes the
//! current clock into it at every start before any sync (`advance_tstamp`),
//! and the save timer keeps writing it unsynced, so a hardware clock set
//! into the future would be remembered; it has no upper limit; and PID 1
//! reads it before the state partition is mounted.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Touched by systemd-timesyncd on each successful synchronisation
/// (systemd-timesyncd.service(8), FILES); `/run` is empty at every start.
const SYNCED: &str = "/run/systemd/timesync/synchronized";
/// The seconds [`set_base`] took off the system clock since this start
/// (0: the hardware clock was said to be UTC).
const BASE: &str = "/run/alp/clock-base";
/// The last time known to be right, seconds since 1970, kept over restarts.
const LAST: &str = "/var/lib/alp/live/last-time";
/// [`LAST`] minus the hardware clock, as [`restore`] found them.
const FLOOR: &str = "/run/alp/clock-floor";
/// There once the clock was right in this start (network or the person).
const RIGHT: &str = "/run/alp/clock-right";
/// The image's date is this file's time (`SourceDateEpoch`).
const IMAGE: &str = "/usr/lib/os-release";
/// A kept time further past the image's date is damage (systemd's own valid
/// range is 15 years).
const MAX_AHEAD: u64 = 15 * 365 * 86_400;
/// An empty clock reads at most this far past the image's date when
/// [`restore`] runs: systemd moved it to that date a few seconds earlier.
const EMPTY_SLACK: u64 = 600;
/// Between writes of [`LAST`] while running (each one is a synced write to
/// the stick).
const SAVE_EVERY: Duration = Duration::from_secs(30 * 60);
const ZONEINFO: &str = "/usr/share/zoneinfo";
/// No zone is further from UTC than this (tzdata: -12:00 to +14:00).
const MAX_OFFSET: i64 = 14 * 3600;

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn synced() -> bool {
    Path::new(SYNCED).exists()
}

/// When the network last set the clock (seconds since 1970).
pub fn synced_at() -> Option<u64> {
    fs::metadata(SYNCED)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

/// What was said about the hardware clock since this start: `Some(true)`
/// local time, `Some(false)` UTC, `None` nothing yet.
pub fn base() -> Option<bool> {
    applied().map(|s| s != 0)
}

fn applied() -> Option<i64> {
    fs::read_to_string(BASE).ok()?.trim().parse().ok()
}

/// A tz database name by its shape: one to three parts of letters, digits,
/// `_`, `+`, `-`; at most 64 bytes. No dot and no empty part, so it cannot
/// leave the zone folder.
pub fn zone_shape(s: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-'))
    };
    s.len() <= 64 && s.split('/').count() <= 3 && s.split('/').all(part)
}

/// `+HHMM` / `-HHMM` as seconds east of UTC.
pub fn parse_offset(text: &str) -> Option<i64> {
    let t = text.trim();
    let sign = match t.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let d = &t[1..];
    if d.len() != 4 || !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m) = (d[..2].parse::<i64>().ok()?, d[2..].parse::<i64>().ok()?);
    let secs = h * 3600 + m * 60;
    (m < 60 && secs <= MAX_OFFSET).then_some(sign * secs)
}

/// The zone's offset from UTC at `at`, by tzdata's rules (`date`).
pub fn zone_offset(zone: &str, at: u64) -> Result<i64, String> {
    if !zone_shape(zone) || !Path::new(ZONEINFO).join(zone).is_file() {
        return Err("the time zone is not known".into());
    }
    let out = Command::new("date")
        .env("TZ", zone)
        .args(["-d", &format!("@{at}"), "+%z"])
        .output()
        .map_err(|e| e.to_string())?;
    parse_offset(&String::from_utf8_lossy(&out.stdout))
        .filter(|_| out.status.success())
        .ok_or_else(|| "the time zone's offset could not be read".into())
}

/// Seconds between the hardware clock's reading and the system clock:
/// `offset` is taken off (the zone's, when the hardware clock holds local
/// time), but never past the remembered time (`floor`: remembered minus
/// hardware). A remembered time is UTC, so no zone moves it.
fn moved(offset: i64, floor: Option<i64>) -> i64 {
    floor.map_or(-offset, |d| d.max(-offset))
}

/// The system clock for the hardware reading `raw`.
fn based(raw: u64, offset: i64, floor: Option<i64>) -> u64 {
    raw.saturating_add_signed(moved(offset, floor))
}

fn floor() -> Option<i64> {
    fs::read_to_string(FLOOR).ok()?.trim().parse().ok()
}

/// What a start does with the hardware reading `raw`: the clock to set, the
/// kept time minus `raw` where the kept time counts, and whether the clock to
/// set is the kept time. It counts only for
/// an empty clock. A working one, also in local time or a bit behind, is
/// left to the zone's answer alone: the kept time may be wrong, and the
/// restart ticket's age is judged on this clock (ADR 0053).
fn at_start(raw: u64, image: u64, last: Option<u64>, offset: i64) -> (u64, Option<i64>, bool) {
    let d = last
        .filter(|_| raw < image.saturating_add(EMPTY_SLACK))
        .map(|t| t as i64 - raw as i64);
    let to = based(raw, offset, d);
    (to, d, d.is_some() && last == Some(to))
}

/// The kept time, if the file holds one that can be believed.
fn remembered(file: &Path, image: u64) -> Option<u64> {
    let t: u64 = fs::read_to_string(file).ok()?.trim().parse().ok()?;
    (t <= image.saturating_add(MAX_AHEAD)).then_some(t)
}

fn image_date() -> u64 {
    fs::metadata(IMAGE)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

fn set_clock(to: u64) -> Result<(), String> {
    let ok = Command::new("date")
        .args(["-u", "-s", &format!("@{to}")])
        .output()
        .map_err(|e| e.to_string())?
        .status
        .success();
    if ok {
        Ok(())
    } else {
        Err("the clock could not be set".into())
    }
}

fn note(file: &Path, value: i64) {
    if let Err(e) = crate::index::write_atomic(file, &format!("{value}\n")) {
        eprintln!("ALP-OS: clock: {}: {e}", file.display());
    }
}

/// At the state partition's mount, before anything that reads the clock:
/// the kept answer about the hardware clock (`local`) and the last known
/// time are applied in one step. Never fails a start.
pub fn restore(local: bool, zone: Option<&str>) {
    if synced() {
        return;
    }
    let raw = now();
    let image = image_date();
    let last = remembered(Path::new(LAST), image);
    let offset = zone
        .filter(|_| local)
        .and_then(|z| zone_offset(z, raw).ok());
    let (to, d, kept) = at_start(raw, image, last, offset.unwrap_or(0));
    if to != raw {
        if let Err(e) = set_clock(to) {
            eprintln!("ALP-OS: clock: {e}");
            return;
        }
        eprintln!("ALP-OS: clock: moved from {raw} to {to} (kept time or time zone)");
    }
    if let Some(d) = d {
        note(Path::new(FLOOR), d);
    }
    if let Some(o) = offset {
        note(Path::new(BASE), o);
    }
    // The kept time counts as right for keeping it on: else a computer with
    // an empty clock and no network would stay at the same time for ever.
    if kept {
        note(Path::new(RIGHT), 1);
    }
}

/// Keep the time for the next start, if it was right at some point in this
/// one, or the start used the kept time. Called by [`keep_saving`] and at
/// alpd's restarts and shutdowns. `false`: there was nothing to keep.
pub fn remember() -> bool {
    // A mount check only: state_ready() looks at the disks.
    crate::archive::is_mounted(crate::archive::STATE_DIR)
        && keep(synced(), Path::new(RIGHT), Path::new(LAST), now())
}

/// Whether to write now; `saved`: how long ago the last write was and
/// whether the network had set the clock then.
fn save_due(saved: Option<(Duration, bool)>, synced: bool) -> bool {
    saved.is_none_or(|(ago, was_synced)| ago >= SAVE_EVERY || (synced && !was_synced))
}

/// alpd's thread: keep the time soon after it first is right, again soon
/// after the network first set the clock, then every [`SAVE_EVERY`].
pub fn keep_saving() -> ! {
    let mut saved: Option<(Instant, bool)> = None;
    loop {
        let synced = synced();
        if save_due(saved.map(|(at, s)| (at.elapsed(), s)), synced) && remember() {
            saved = Some((Instant::now(), synced));
        }
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// `right` stays once the network set the clock: "Sync now" removes
/// timesyncd's own flag until the next answer.
fn keep(synced: bool, right: &Path, last: &Path, now: u64) -> bool {
    if synced {
        note(right, 1);
    }
    let is_right = right.exists();
    if is_right {
        note(last, now as i64);
    }
    is_right
}

/// [`set_base`] for the person's own answer: that time is kept too.
pub fn set_by_person(zone: Option<&str>) -> Result<(), String> {
    set_base(zone)?;
    note(Path::new(RIGHT), 1);
    remember();
    Ok(())
}

/// Say whether the hardware clock holds local time (`zone`: the chosen
/// time zone) or UTC (`None`), and move the system clock to match. An
/// earlier answer since this start is undone first, so answering twice
/// never moves the clock twice. Refused once the network set the clock.
pub fn set_base(zone: Option<&str>) -> Result<(), String> {
    if synced() {
        return Err("the clock is already set from the network".into());
    }
    let before = applied().unwrap_or(0);
    let floor = floor();
    let raw = now().saturating_add_signed(-moved(before, floor));
    let offset = match zone {
        Some(z) => zone_offset(z, raw)?,
        None => 0,
    };
    if moved(offset, floor) != moved(before, floor) {
        // The network may have set the clock while the offset was read.
        if synced() {
            return Err("the clock is already set from the network".into());
        }
        set_clock(based(raw, offset, floor))?;
    }
    if let Some(dir) = Path::new(BASE).parent() {
        let _ = fs::create_dir_all(dir);
    }
    fs::write(BASE, format!("{offset}\n")).map_err(|e| e.to_string())
}

/// At start: the answer kept on the stick ("the hardware clock holds local
/// time", with the chosen zone) is applied again, once, while the network
/// has not set the clock.
pub fn apply_kept(local: bool, zone: Option<&str>) {
    if !local || synced() || applied().is_some() {
        return;
    }
    let Some(z) = zone else { return };
    match set_base(Some(z)) {
        Ok(()) => eprintln!("alpd: clock: hardware clock taken as local time"),
        Err(e) => eprintln!("alpd: clock: kept answer not applied: {e}"),
    }
}

/// Ask systemd-timesyncd to ask a time server now: a restart makes it
/// send a request at once. The answer shows as a new [`synced_at`].
pub fn sync_now() -> Result<(), String> {
    let ok = Command::new("systemctl")
        .args(["--no-block", "restart", "systemd-timesyncd.service"])
        .status()
        .map_err(|e| e.to_string())?
        .success();
    if ok {
        Ok(())
    } else {
        Err("the time service could not be asked".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_are_read_strictly() {
        assert_eq!(parse_offset("+0700\n"), Some(7 * 3600));
        assert_eq!(parse_offset("-0330"), Some(-(3 * 3600 + 1800)));
        assert_eq!(parse_offset("+0000"), Some(0));
        assert_eq!(parse_offset("+1400"), Some(MAX_OFFSET));
        for bad in [
            "", "0700", "+07", "+07:00", "+1500", "+0760", "+07000", "UTC",
        ] {
            assert_eq!(parse_offset(bad), None);
        }
    }

    #[test]
    fn zone_names_cannot_leave_the_folder() {
        for ok in ["Etc/GMT-2", "UTC", "America/Argentina/Ushuaia"] {
            assert!(zone_shape(ok), "{ok}");
        }
        for bad in ["", "../x", "/etc/passwd", "a//b", "a/b/c/d", "a b", "a.b"] {
            assert!(!zone_shape(bad), "{bad}");
        }
        assert!(!zone_shape(&"z".repeat(65)));
        assert!(zone_offset("../../etc/passwd", 0).is_err());
        assert!(zone_offset("Etc/No_Such_Zone", 0).is_err());
    }

    /// A hardware clock in local time reads seven hours ahead in a zone
    /// seven hours east: the offset is taken off.
    #[test]
    fn a_local_hardware_clock_is_moved_back_by_the_offset() {
        assert_eq!(
            based(1_800_000_000, 7 * 3600, None),
            1_800_000_000 - 7 * 3600
        );
        assert_eq!(
            based(1_800_000_000, -5 * 3600, None),
            1_800_000_000 + 5 * 3600
        );
        assert_eq!(based(1_800_000_000, 0, None), 1_800_000_000);
    }

    #[test]
    fn the_zone_offset_comes_from_tzdata() {
        // Skipped where the test machine has no tzdata.
        if Path::new(ZONEINFO).join("Etc/GMT-2").is_file() {
            assert_eq!(zone_offset("Etc/GMT-2", 1_800_000_000), Ok(2 * 3600));
        }
    }

    #[test]
    fn clock_helpers_edges() {
        // zone_shape tests
        assert!(zone_shape("Etc/GMT-1"));
        assert!(zone_shape("UTC"));
        assert!(zone_shape("America/Argentina/Buenos_Aires"));
        assert!(zone_shape("Etc/GMT+3"));

        assert!(!zone_shape(""));
        assert!(!zone_shape("../etc"));
        assert!(!zone_shape("Europe//X"));
        assert!(!zone_shape("a b"));
        assert!(!zone_shape(&"a".repeat(200)));
        assert!(!zone_shape("/Europe"));
        assert!(!zone_shape("Europe/"));
        assert!(!zone_shape("a/b/c/d"));
        assert!(!zone_shape("Etc/GMT-1.bak"));

        // parse_offset tests
        assert_eq!(parse_offset("+0100"), Some(3600));
        assert_eq!(parse_offset("-0530"), Some(-19800));
        assert_eq!(parse_offset("+1400"), Some(50400));
        assert_eq!(parse_offset(" +0200\n"), Some(7200));

        assert_eq!(parse_offset("Z"), None);
        assert_eq!(parse_offset(""), None);
        assert_eq!(parse_offset("garbage"), None);
        assert_eq!(parse_offset("+2500"), None);
        assert_eq!(parse_offset("+0160"), None);
        assert_eq!(parse_offset("+100"), None);
        assert_eq!(parse_offset("+01000"), None);
        assert_eq!(parse_offset("0100"), None);
        assert_eq!(parse_offset("+01a0"), None);

        // based tests
        assert_eq!(based(1000, 3600, None), 0);
        assert_eq!(based(10_000, 3600, None), 6400);
        assert_eq!(based(10_000, -3600, None), 13_600);
        assert_eq!(based(u64::MAX, -1, None), u64::MAX);
        assert_eq!(based(0, 0, None), 0);
    }

    /// 2026-10-16 02:32:45 UTC, the image's date.
    const IMAGE_DATE: u64 = 1_792_117_965;
    /// A true time two months later.
    const TRUE: u64 = 1_798_020_240;
    const H: i64 = 3600;

    /// The system clock after a start: what `restore` sets.
    fn start(raw: u64, last: Option<u64>, offset: i64) -> u64 {
        at_start(raw, IMAGE_DATE, last, offset).0
    }

    /// A working clock in UTC is left exactly as it is, so the restart
    /// ticket's age is judged on the same time as before.
    #[test]
    fn a_working_clock_is_not_changed() {
        for off in [1, 600, 86_400, 30 * 86_400] {
            assert_eq!(start(TRUE, Some(TRUE - off), 0), TRUE);
        }
        assert_eq!(start(TRUE, None, 0), TRUE);
    }

    #[test]
    fn a_clock_in_local_time_is_corrected_once() {
        for zone in [7 * H, -5 * H] {
            let raw = TRUE.saturating_add_signed(zone);
            // Off for an hour, for two days, never kept before.
            for last in [Some(TRUE - 3600), Some(TRUE - 2 * 86_400), None] {
                assert_eq!(start(raw, last, zone), TRUE, "{zone} {last:?}");
            }
        }
    }

    #[test]
    fn an_empty_clock_starts_at_the_kept_time_whatever_the_zone_says() {
        for zone in [0, 7 * H, -5 * H, 14 * H, -12 * H] {
            assert_eq!(start(IMAGE_DATE, Some(TRUE), zone), TRUE, "{zone}");
        }
    }

    #[test]
    fn a_clock_in_the_future_is_never_moved_back_by_the_kept_time() {
        let ahead = TRUE + 400 * 86_400;
        assert_eq!(start(ahead, Some(TRUE), 0), ahead);
    }

    /// The person's answer after the start (`set_base`) reads the hardware
    /// clock back correctly and still never goes behind the kept time.
    #[test]
    fn an_answer_given_later_reads_the_hardware_clock_back() {
        for (raw, last) in [(IMAGE_DATE, TRUE), (IMAGE_DATE - 86_400, TRUE - 600)] {
            let d = Some(last as i64 - raw as i64);
            for before in [0, 7 * H, -5 * H] {
                let clock = based(raw, before, d);
                assert_eq!(clock.saturating_add_signed(-moved(before, d)), raw);
                for after in [0, 7 * H, -5 * H] {
                    assert!(based(raw, after, d) >= last);
                }
            }
        }
    }

    /// A working clock that is behind the kept time stays: west of UTC and
    /// never answered, a time server once a year ahead, "local" answered and
    /// not yet changed for summer time, a date some weeks behind.
    #[test]
    fn only_an_empty_clock_takes_the_kept_time() {
        let west = TRUE - 5 * H as u64;
        assert_eq!(start(west, Some(TRUE - 600), 0), west);
        assert_eq!(start(TRUE, Some(TRUE + 365 * 86_400), 0), TRUE);
        let winter = TRUE + H as u64;
        assert_eq!(start(winter, Some(TRUE - 600), 2 * H), TRUE - H as u64);
        let behind = TRUE - 60 * 86_400;
        assert_eq!(start(behind, Some(TRUE), 0), behind);
        for empty in [IMAGE_DATE - 90 * 86_400, IMAGE_DATE, IMAGE_DATE + 599] {
            assert_eq!(start(empty, Some(TRUE), 0), TRUE, "{empty}");
        }
        assert_eq!(start(IMAGE_DATE + 600, Some(TRUE), 0), IMAGE_DATE + 600);
    }

    /// Empty clock, no network, nobody answers: the start that used the kept
    /// time keeps it on, so a planned restart's next start is not before the
    /// ticket. No other start counts as right by this.
    #[test]
    fn a_start_from_the_kept_time_keeps_it_on() {
        let kept = |raw, last, offset| at_start(raw, IMAGE_DATE, last, offset).2;
        assert!(kept(IMAGE_DATE, Some(TRUE), 0));
        assert!(kept(IMAGE_DATE, Some(TRUE), -5 * H));
        assert!(!kept(IMAGE_DATE, None, 0));
        assert!(!kept(TRUE, Some(TRUE - 600), 0));
        // The zone's answer gave the time, not the kept one.
        assert!(!kept(IMAGE_DATE, Some(IMAGE_DATE), -5 * H));
    }

    #[test]
    fn the_time_is_written_rarely() {
        let min = |m: u64| Duration::from_secs(m * 60);
        assert!(save_due(None, false));
        assert!(!save_due(Some((min(1), false)), false));
        assert!(save_due(Some((min(1), false)), true), "the first sync");
        assert!(!save_due(Some((min(29), true)), true));
        assert!(!save_due(Some((min(29), true)), false), "Sync now");
        assert!(save_due(Some((min(30), true)), true));
    }

    #[test]
    fn a_damaged_or_absurd_kept_time_is_ignored() {
        let d = std::env::temp_dir().join(format!("alp-last-time-{}", std::process::id()));
        let _ = fs::remove_file(&d);
        assert_eq!(remembered(&d, IMAGE_DATE), None);
        for bad in [
            "",
            "soon",
            "-1",
            "1e9",
            "99999999999999999999",
            "4000000000",
        ] {
            fs::write(&d, bad).unwrap();
            assert_eq!(remembered(&d, IMAGE_DATE), None, "{bad}");
        }
        fs::write(&d, format!("{TRUE}\n")).unwrap();
        assert_eq!(remembered(&d, IMAGE_DATE), Some(TRUE));
        // No image date to judge by: nothing is believed.
        assert_eq!(remembered(&d, 0), None);
        let _ = fs::remove_file(&d);
    }

    #[test]
    fn only_a_time_that_was_right_is_kept() {
        let d = std::env::temp_dir().join(format!("alp-keep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (right, last) = (d.join("right"), d.join("last"));
        keep(false, &right, &last, IMAGE_DATE);
        assert!(!last.exists(), "an unsynced clock is not kept");
        keep(true, &right, &last, TRUE);
        assert_eq!(remembered(&last, IMAGE_DATE), Some(TRUE));
        // Once right in this start, later times are kept too.
        keep(false, &right, &last, TRUE + 60);
        assert_eq!(remembered(&last, IMAGE_DATE), Some(TRUE + 60));
        let _ = fs::remove_dir_all(&d);
    }
}
