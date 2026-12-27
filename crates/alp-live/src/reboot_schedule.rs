// SPDX-License-Identifier: AGPL-3.0-or-later
//! Scheduled restart (owner 2026-12-21, ADR 0053): Settings > Advanced sets
//! a routine restart: off (the default), every day, every week (a weekday),
//! every month (day 1 to 28, so that every month has it) or once (a date),
//! at a time of day in the screen's time zone. Kept with the console
//! preferences; alpd turns it into a transient systemd timer
//! (`systemd-run --on-calendar`), made again at every alpd start, so the
//! image needs no unit for it. The timer runs `alpctl live power
//! scheduled`, which asks alpd for the same restart as the Restart button
//! (the archive opens by itself afterwards).
//!
//! **The timer firing is not enough** (field, 0.2.95: a restart loop). A
//! computer with an empty hardware clock starts at the image's date; when
//! the network then moves the clock forward, systemd fires the calendar
//! timer at once. So alpd restarts only when [`gate`] says the restart is
//! really due.
//!
//! Only a restart asked by a signed-in console or by root on this computer
//! (the timer) opens the archive by itself (crypto review 2026-12-22). Root
//! proves itself with [`ROOT_TOKEN`]: a random value alpd writes at every
//! start, readable by root only, sent back in [`ROOT_HEADER`]. (The socket
//! peer's credentials would say the same, but reading them needs code this
//! workspace forbids or a Rust API that is not stable yet.)

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Value, json};
use zeroize::Zeroizing;

/// The transient timer and service.
pub const UNIT: &str = "alp-scheduled-reboot";
/// What the timer runs.
pub const COMMAND: [&str; 4] = ["/usr/bin/alpctl", "live", "power", "scheduled"];
/// alpd's token for calls from root (0600, root; made at every alpd start).
pub const ROOT_TOKEN: &str = "/run/alp/root.token";
/// The request header that carries it (lower case, as alpd reads headers).
pub const ROOT_HEADER: &str = "x-alp-root";
static TOKEN: OnceLock<Zeroizing<String>> = OnceLock::new();

/// At alpd's start: make [`ROOT_TOKEN`] (a new value each start). An error
/// leaves no token: the timer's restarts then ask for the password.
pub fn root_token_init() -> Result<(), String> {
    // Once: the file must hold what this alpd knows.
    if TOKEN.get().is_some() {
        return Ok(());
    }
    let t = root_token_write(Path::new(ROOT_TOKEN))?;
    let _ = TOKEN.set(t);
    Ok(())
}

/// The token alpd made (None: not made).
pub fn root_token() -> Option<&'static str> {
    TOKEN.get().map(|t| t.as_str())
}

/// Write a new random token to `path`, readable by its owner only: a
/// fresh file (create_new, 0600) renamed over the old one.
fn root_token_write(path: &Path) -> Result<Zeroizing<String>, String> {
    let key = alp_crypto::keys::UnlockKey::generate().map_err(|e| e.to_string())?;
    let mut text = Zeroizing::new(Vec::with_capacity(alp_crypto::keys::UNLOCK_KEY_HEX));
    key.write_hex(&mut *text).map_err(|e| e.to_string())?;
    let token = Zeroizing::new(String::from_utf8_lossy(&text).into_owned());
    let dir = path.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(token.as_bytes())
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(token)
}

/// Weekdays as the API names them (systemd's names, lower case).
pub const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
/// The last day of the month offered: every month has it.
pub const MONTH_DAY_MAX: u8 = 28;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Every {
    Day,
    /// Index into [`WEEKDAYS`].
    Week(u8),
    /// Day of the month, 1 to [`MONTH_DAY_MAX`].
    Month(u8),
    Once {
        year: u16,
        month: u8,
        day: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    pub every: Every,
    pub hour: u8,
    pub minute: u8,
}

fn days_in(year: u16, month: u8) -> u8 {
    match month {
        2 if (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `"HH:MM"`, 00:00 to 23:59.
fn time_of(s: &str) -> Option<(u8, u8)> {
    let (h, m) = s.split_once(':')?;
    if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m) = (h.parse::<u8>().ok()?, m.parse::<u8>().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

/// `"YYYY-MM-DD"`, a real day of the years 2000 to 2199.
fn date_of(s: &str) -> Option<(u16, u8, u8)> {
    let mut p = s.split('-');
    let (y, m, d) = (p.next()?, p.next()?, p.next()?);
    if p.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    if !s.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return None;
    }
    let (y, m, d) = (
        y.parse::<u16>().ok()?,
        m.parse::<u8>().ok()?,
        d.parse::<u8>().ok()?,
    );
    ((2000..=2199).contains(&y) && (1..=12).contains(&m) && d >= 1 && d <= days_in(y, m))
        .then_some((y, m, d))
}

impl Schedule {
    /// From the API (`POST prefs`, `reboot_schedule`) or the kept file:
    /// null or `{"every":"off"}` is off. Anything not listed is refused.
    pub fn from_json(v: &Value) -> Result<Option<Self>, String> {
        if v.is_null() {
            return Ok(None);
        }
        let every = v
            .get("every")
            .and_then(Value::as_str)
            .ok_or("\"reboot_schedule\" needs \"every\": off, day, week, month or once.")?;
        if every == "off" {
            return Ok(None);
        }
        let (hour, minute) = v
            .get("time")
            .and_then(Value::as_str)
            .and_then(time_of)
            .ok_or("The restart time must be HH:MM, from 00:00 to 23:59.")?;
        let every = match every {
            "day" => Every::Day,
            "week" => {
                let w = v.get("weekday").and_then(Value::as_str).unwrap_or("");
                let i = WEEKDAYS
                    .iter()
                    .position(|d| *d == w)
                    .ok_or("The weekday must be mon, tue, wed, thu, fri, sat or sun.")?;
                Every::Week(i as u8)
            }
            "month" => {
                let d = v
                    .get("day")
                    .and_then(Value::as_u64)
                    .filter(|d| (1..=u64::from(MONTH_DAY_MAX)).contains(d))
                    .ok_or("The day of the month must be 1 to 28.")?;
                Every::Month(d as u8)
            }
            "once" => {
                let (year, month, day) = v
                    .get("date")
                    .and_then(Value::as_str)
                    .and_then(date_of)
                    .ok_or("The date must be a real day, written YYYY-MM-DD.")?;
                Every::Once { year, month, day }
            }
            _ => return Err("\"every\" must be off, day, week, month or once.".into()),
        };
        Ok(Some(Self {
            every,
            hour,
            minute,
        }))
    }

    /// The API form (`state.prefs.reboot_schedule`).
    pub fn json(&self) -> Value {
        let time = format!("{:02}:{:02}", self.hour, self.minute);
        match &self.every {
            Every::Day => json!({"every": "day", "time": time}),
            Every::Week(w) => {
                json!({"every": "week", "time": time, "weekday": WEEKDAYS[usize::from(*w) % WEEKDAYS.len()]})
            }
            Every::Month(d) => json!({"every": "month", "time": time, "day": d}),
            Every::Once { year, month, day } => json!({"every": "once", "time": time,
                "date": format!("{year:04}-{month:02}-{day:02}")}),
        }
    }

    /// systemd's `OnCalendar=` text, in `zone` (a tz database name the
    /// caller checked exists; None: UTC, the system clock's zone).
    pub fn on_calendar(&self, zone: Option<&str>) -> String {
        let at = format!("{:02}:{:02}:00", self.hour, self.minute);
        let day = match &self.every {
            Every::Day => "*-*-*".to_string(),
            Every::Week(w) => {
                let name = WEEKDAYS[usize::from(*w) % WEEKDAYS.len()];
                let mut c = name.chars();
                let cap: String = c
                    .next()
                    .map(|f| f.to_ascii_uppercase())
                    .into_iter()
                    .chain(c)
                    .collect();
                format!("{cap} *-*-*")
            }
            Every::Month(d) => format!("*-*-{d:02}"),
            Every::Once { year, month, day } => format!("{year:04}-{month:02}-{day:02}"),
        };
        format!("{day} {at} {}", zone.unwrap_or("UTC"))
    }
}

/// `state.prefs.reboot_schedule` for a setting that may be off.
pub fn json_of(s: Option<&Schedule>) -> Value {
    s.map_or_else(|| json!({"every": "off"}), Schedule::json)
}

/// The zone for the timer: the screen's time zone if this system has it
/// (systemd refuses a name tzdata does not know), else UTC.
fn zone_for_timer(zone: Option<&str>) -> Option<&str> {
    let known = |z: &&str| {
        crate::clock::zone_shape(z)
            && std::path::Path::new("/usr/share/zoneinfo")
                .join(z)
                .is_file()
    };
    let there = zone.filter(known);
    if let (Some(z), None) = (zone, there) {
        eprintln!("alpd: the time zone {z:?} is not in this system; UTC counts");
    }
    there
}

/// The `systemd-run` arguments that make the timer.
pub fn run_args(s: &Schedule, zone: Option<&str>) -> Vec<String> {
    let mut a = vec![
        format!("--unit={UNIT}"),
        "--description=ALP-OS scheduled restart".to_string(),
        format!("--on-calendar={}", s.on_calendar(zone)),
        // A time missed while the computer was off is not caught up.
        "--timer-property=Persistent=false".to_string(),
        "--timer-property=AccuracySec=1min".to_string(),
        // 1: alpd answered "not now" ([`cli`]); that is no failed service.
        "--property=SuccessExitStatus=1".to_string(),
        "--collect".to_string(),
    ];
    a.extend(COMMAND.iter().map(|c| c.to_string()));
    a
}

/// Make the timer follow the setting: the old one goes, a new one is made
/// when the setting is on. Called at alpd's start and after a change.
pub fn apply(s: Option<&Schedule>, zone: Option<&str>) -> Result<(), String> {
    let quiet = |args: &[&str]| {
        let _ = crate::within::output(
            std::process::Command::new("systemctl").args(args),
            SYSTEMD_WITHIN,
        );
    };
    // One change at a time: an older retry must never stop a newer timer.
    static CHANGING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = CHANGING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (timer, service) = (format!("{UNIT}.timer"), format!("{UNIT}.service"));
    let clear = || {
        // Both: systemd-run makes the two, and refuses ("already loaded")
        // while either is still loaded.
        quiet(&["stop", &timer, &service]);
        quiet(&["reset-failed", &timer, &service]);
    };
    clear();
    let Some(s) = s else {
        // Off means off: a stop that did not work is not reported as done.
        let active = std::process::Command::new("systemctl")
            .args(["is-active", "--quiet", &timer])
            .status()
            .is_ok_and(|st| st.success());
        return if active {
            Err("the scheduled restart could not be switched off".into())
        } else {
            Ok(())
        };
    };
    let args = run_args(s, zone_for_timer(zone));
    // A stopped transient unit is unloaded by systemd shortly after, not
    // always before the next call: tried again a few times (any failure;
    // systemd-run has no exit code of its own for that case).
    let mut last = String::new();
    for attempt in 0..APPLY_TRIES {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            clear();
        }
        let o = crate::within::output(
            std::process::Command::new("systemd-run").args(&args),
            SYSTEMD_WITHIN,
        )
        .map_err(|e| format!("systemd-run: {e}"))?;
        if o.status.success() {
            return Ok(());
        }
        last = String::from_utf8_lossy(&o.stderr).trim().to_string();
    }
    Err(format!("systemd-run failed: {last}"))
}

/// How often [`apply`] tries `systemd-run`.
const APPLY_TRIES: u32 = 4;
const SYSTEMD_WITHIN: std::time::Duration = std::time::Duration::from_secs(20);

/// Why a scheduled restart must wait, from what alpd knows now (the first
/// reason found), or None when it may restart.
#[derive(Debug, Clone, Copy, Default)]
pub struct Busy {
    pub setup_unfinished: bool,
    /// An archive or disk job (create, format, encrypt, check, Start over).
    pub archive_job: Option<&'static str>,
    pub install: bool,
    pub update: bool,
    pub encrypting: bool,
    /// An import, an export or the photo service's restore. It would go on
    /// after the restart, but no routine restart is worth the interruption.
    pub copying: bool,
    pub power: bool,
}

pub fn skip_reason(b: &Busy) -> Option<String> {
    if b.power {
        return Some("a restart or shutdown is already under way".into());
    }
    if b.setup_unfinished {
        return Some("the setup is not finished".into());
    }
    if b.install {
        return Some("an install is running".into());
    }
    if b.update {
        return Some("an update is running".into());
    }
    if b.encrypting {
        return Some("the archive is being encrypted".into());
    }
    if b.copying {
        return Some("files are being copied".into());
    }
    b.archive_job.map(|j| {
        let what = match j {
            "reset" => "Start over",
            "disk.format" | "disk.prepare" => "a disk format",
            "disk.check" => "a disk check",
            "disk.rename" => "a new name for a disk",
            "archive.encrypt" => "encrypting the archive",
            _ => "work on the archive",
        };
        format!("{what} is running ({j})")
    })
}

/// A restart is due for this long after its scheduled time, and never
/// earlier than this after a start (by /proc/uptime, not the clock).
pub const DUE_SECS: u64 = 600;
/// The file beside the preferences that keeps the last scheduled time acted
/// on (local date and time of the schedule's zone).
pub const DONE_FILE: &str = "scheduled-restart";

/// Seconds since this computer started.
pub fn uptime_secs() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/uptime").ok()?;
    text.split(['.', ' ']).next()?.parse().ok()
}

/// `t` as `"YYYY-MM-DD <weekday 1=Monday> HH:MM"` in the timer's zone
/// (tzdata's rules, by `date`).
pub fn local_in(zone: Option<&str>) -> impl Fn(u64) -> Option<String> {
    let zone = zone_for_timer(zone).unwrap_or("UTC").to_string();
    move |t| {
        let o = std::process::Command::new("date")
            .env("TZ", &zone)
            .args(["-d", &format!("@{t}"), "+%Y-%m-%d %u %H:%M"])
            .output()
            .ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }
}

/// May the timer's restart happen now? Yes when the scheduled time lies
/// within the last [`DUE_SECS`], the computer has been up longer than that,
/// and `done` does not already hold that time: a clock that starts over at
/// the same date after each restart (no network) comes back to it. The time
/// is written to `done` before the answer is yes.
pub fn gate(
    s: &Schedule,
    now: u64,
    uptime: Option<u64>,
    local: impl Fn(u64) -> Option<String>,
    done: &Path,
) -> Result<(), String> {
    if uptime.is_none_or(|u| u <= DUE_SECS) {
        return Err("this computer started only a moment ago".into());
    }
    let at = format!("{:02}:{:02}", s.hour, s.minute);
    let day_matches = |date: &str, weekday: &str| match &s.every {
        Every::Day => true,
        Every::Week(w) => weekday.parse() == Ok(w + 1),
        Every::Month(d) => date.rsplit('-').next().and_then(|x| x.parse().ok()) == Some(*d),
        Every::Once { year, month, day } => date == format!("{year:04}-{month:02}-{day:02}"),
    };
    let moment = (0..=DUE_SECS / 60)
        .filter_map(|back| local(now.saturating_sub(back * 60)))
        .find(|l| {
            let mut p = l.split(' ');
            matches!((p.next(), p.next(), p.next()),
                (Some(date), Some(wd), Some(time)) if time == at && day_matches(date, wd))
        })
        .ok_or("it is not the scheduled time (the clock was moved)")?;
    if std::fs::read_to_string(done).is_ok_and(|d| d == moment) {
        return Err("it already restarted for this time".into());
    }
    crate::index::write_atomic(done, &moment)
        .map_err(|e| format!("the restart could not be noted ({e})"))
}

/// The request the timer's `alpctl live power scheduled` sends to alpd's
/// console socket (Origin and JSON as the console requires), with root's
/// token when it could be read (else the restart asks for the password).
pub fn request(token: Option<&str>) -> Zeroizing<String> {
    let body = r#"{"restart":true,"scheduled":true}"#;
    let root = token.map_or(String::new(), |t| format!("X-Alp-Root: {t}\r\n"));
    let root = Zeroizing::new(root);
    Zeroizing::new(format!(
        "POST /api/v1/live/power/off HTTP/1.0\r\nHost: 127.0.0.1:8411\r\nOrigin: http://127.0.0.1:8411\r\nContent-Type: application/json\r\n{}Content-Length: {}\r\n\r\n{body}",
        root.as_str(),
        body.len()
    ))
}

/// `alpctl live power scheduled` (the timer's command): ask alpd for the
/// planned restart. 0: restarting; 1: skipped or refused (alpd's answer is
/// printed for the journal); 2: alpd did not answer.
pub fn cli(args: &[&str]) -> i32 {
    use std::io::{Read, Write};
    if args != ["scheduled"] {
        eprintln!("usage: alpctl live power scheduled");
        return 2;
    }
    let ask = || -> Result<String, String> {
        let mut s = std::os::unix::net::UnixStream::connect("/run/alp/api/console.sock")
            .map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(std::time::Duration::from_secs(30)))
            .and_then(|()| s.set_write_timeout(Some(std::time::Duration::from_secs(30))))
            .map_err(|e| e.to_string())?;
        let token = std::fs::read_to_string(ROOT_TOKEN).ok().map(Zeroizing::new);
        if token.is_none() {
            eprintln!("scheduled restart: no {ROOT_TOKEN}; the archive will ask for the password");
        }
        s.write_all(request(token.as_ref().map(|t| t.trim())).as_bytes())
            .map_err(|e| e.to_string())?;
        let mut answer = String::new();
        // alpd's answer is one line; it closes the connection after it.
        s.take(64 << 10)
            .read_to_string(&mut answer)
            .map_err(|e| e.to_string())?;
        if !answer.starts_with("HTTP/1.") {
            return Err("it said nothing".into());
        }
        Ok(answer)
    };
    match ask() {
        Ok(a) => {
            let status = a.split_whitespace().nth(1).unwrap_or("");
            let body = a.split_once("\r\n\r\n").map_or("", |(_, b)| b);
            if status == "202" {
                println!("scheduled restart: restarting");
                0
            } else {
                println!("scheduled restart not done ({status}): {body}");
                1
            }
        }
        Err(e) => {
            eprintln!("scheduled restart: alpd did not answer: {e}");
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: Value) -> Result<Option<Schedule>, String> {
        Schedule::from_json(&v)
    }

    #[test]
    fn off_is_the_default_and_null() {
        assert_eq!(s(Value::Null), Ok(None));
        assert_eq!(s(json!({"every": "off"})), Ok(None));
        assert_eq!(json_of(None), json!({"every": "off"}));
    }

    #[test]
    fn each_kind_reads_back_and_makes_its_calendar() {
        let cases = [
            (
                json!({"every": "day", "time": "03:00"}),
                "*-*-* 03:00:00 UTC",
            ),
            (
                json!({"every": "week", "time": "04:30", "weekday": "sun"}),
                "Sun *-*-* 04:30:00 UTC",
            ),
            (
                json!({"every": "month", "time": "23:59", "day": 1}),
                "*-*-01 23:59:00 UTC",
            ),
            (
                json!({"every": "once", "time": "00:00", "date": "2027-01-02"}),
                "2027-01-02 00:00:00 UTC",
            ),
        ];
        for (v, cal) in cases {
            let got = s(v.clone()).unwrap().unwrap();
            assert_eq!(got.on_calendar(None), cal);
            assert_eq!(got.json(), v, "round trip");
        }
        let w = s(json!({"every": "week", "time": "03:00", "weekday": "mon"}))
            .unwrap()
            .unwrap();
        assert_eq!(
            w.on_calendar(Some("Asia/Tokyo")),
            "Mon *-*-* 03:00:00 Asia/Tokyo"
        );
    }

    #[test]
    fn wrong_values_are_refused() {
        for v in [
            json!({}),
            json!({"every": "hourly", "time": "03:00"}),
            json!({"every": "day"}),
            json!({"every": "day", "time": "24:00"}),
            json!({"every": "day", "time": "3:00"}),
            json!({"every": "day", "time": "03:60"}),
            json!({"every": "day", "time": "03:0x"}),
            json!({"every": "week", "time": "03:00"}),
            json!({"every": "week", "time": "03:00", "weekday": "Monday"}),
            json!({"every": "month", "time": "03:00", "day": 0}),
            json!({"every": "month", "time": "03:00", "day": 29}),
            json!({"every": "month", "time": "03:00", "day": "5"}),
            json!({"every": "once", "time": "03:00", "date": "2027-02-29"}),
            json!({"every": "once", "time": "03:00", "date": "2027-13-01"}),
            json!({"every": "once", "time": "03:00", "date": "27-01-01"}),
            json!({"every": "once", "time": "03:00", "date": "2027-1-1"}),
            json!({"every": "once", "time": "03:00", "date": "1999-12-31"}),
            json!({"every": "once", "time": "03:00", "date": "2027-01-01; reboot"}),
        ] {
            assert!(s(v.clone()).is_err(), "{v}");
        }
        // Leap days are real days.
        assert!(s(json!({"every": "once", "time": "03:00", "date": "2028-02-29"})).is_ok());
        assert!(s(json!({"every": "once", "time": "03:00", "date": "2100-02-29"})).is_err());
        assert!(s(json!({"every": "once", "time": "03:00", "date": "2000-02-29"})).is_ok());
    }

    #[test]
    fn the_timer_runs_alpctl_and_never_catches_up() {
        let d = s(json!({"every": "day", "time": "03:15"}))
            .unwrap()
            .unwrap();
        let a = run_args(&d, None);
        assert_eq!(a[0], "--unit=alp-scheduled-reboot");
        assert!(a.contains(&"--on-calendar=*-*-* 03:15:00 UTC".to_string()));
        assert!(a.contains(&"--timer-property=Persistent=false".to_string()));
        assert!(a.contains(&"--property=SuccessExitStatus=1".to_string()));
        assert_eq!(a[a.len() - 4..], COMMAND.map(String::from));
        // An unknown or odd zone is not passed to systemd.
        assert_eq!(zone_for_timer(Some("../../etc/passwd")), None);
        assert_eq!(zone_for_timer(Some("No/SuchZone")), None);
    }

    #[test]
    fn the_request_carries_roots_token_only_when_read() {
        let r = request(Some("abc123"));
        assert!(r.contains("\r\nX-Alp-Root: abc123\r\n"));
        assert!(!request(None).to_lowercase().contains(ROOT_HEADER));
        // The header alpd reads is the lower-case name of the one sent.
        assert!(
            r.to_lowercase()
                .contains(&format!("\r\n{ROOT_HEADER}: abc123\r\n"))
        );
    }

    #[test]
    fn the_root_token_is_new_each_time_and_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("alp-root-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("root.token");
        let a = root_token_write(&p).unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), *a);
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let b = root_token_write(&p).unwrap();
        assert_ne!(a, b);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), *b);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_request_is_a_console_post() {
        let r = request(None);
        assert!(r.starts_with("POST /api/v1/live/power/off HTTP/1.0\r\n"));
        assert!(r.contains("\r\nOrigin: http://127.0.0.1:8411\r\n"));
        assert!(r.contains("\r\nContent-Type: application/json\r\n"));
        let body = r.split_once("\r\n\r\n").unwrap().1;
        assert_eq!(
            serde_json::from_str::<Value>(body).unwrap(),
            json!({"restart": true, "scheduled": true})
        );
        assert!(r.contains(&format!("Content-Length: {}\r\n", body.len())));
        assert_eq!(cli(&["now"]), 2);
    }

    /// 2026-10-16 02:32:45 UTC, a Friday: the image's date, where a
    /// computer with an empty hardware clock starts.
    const IMAGE: u64 = 1_792_117_965;
    /// 2026-12-23 10:04:00 UTC, a Wednesday.
    const DEC_23: u64 = 1_798_020_240;
    /// 2026-12-27 03:00:00 UTC, a Sunday.
    const SUN_3AM: u64 = 1_798_340_400;

    fn done_file(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("alp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn sched(v: Value) -> Schedule {
        s(v).unwrap().unwrap()
    }

    #[test]
    fn a_clock_that_jumps_after_a_start_restarts_nothing() {
        // The field loop (0.2.95): October at the start, the network moves
        // the clock to December, systemd fires the timer 40 s after it.
        let weekly = sched(json!({"every": "week", "time": "03:00", "weekday": "sun"}));
        let done = done_file("loop");
        let utc = local_in(None);
        assert!(gate(&weekly, DEC_23, Some(40), &utc, &done).is_err());
        // The same jump after hours without a network.
        assert!(gate(&weekly, DEC_23, Some(9000), &utc, &done).is_err());
        // A start inside the window, and no uptime at all.
        assert!(gate(&weekly, SUN_3AM + 120, Some(40), &utc, &done).is_err());
        assert!(gate(&weekly, SUN_3AM + 120, None, &utc, &done).is_err());
        assert!(!done.exists(), "a skip notes nothing");
    }

    #[test]
    fn without_a_network_one_scheduled_time_restarts_once() {
        // Every start begins at the image's date: 03:00 comes 27 minutes
        // later, again and again.
        let daily = sched(json!({"every": "day", "time": "03:00"}));
        let done = done_file("nonet");
        let utc = local_in(None);
        let three = IMAGE + 27 * 60 + 15;
        assert_eq!(gate(&daily, three, Some(1650), &utc, &done), Ok(()));
        assert!(gate(&daily, three, Some(1650), &utc, &done).is_err());
        let _ = std::fs::remove_file(&done);
    }

    #[test]
    fn a_restart_that_is_due_happens() {
        let weekly = sched(json!({"every": "week", "time": "03:00", "weekday": "sun"}));
        let done = done_file("due");
        let utc = local_in(None);
        let up = Some(3 * 86_400);
        assert!(gate(&weekly, SUN_3AM - 60, up, &utc, &done).is_err());
        assert!(gate(&weekly, SUN_3AM + 660, up, &utc, &done).is_err());
        assert_eq!(gate(&weekly, SUN_3AM + 20, up, &utc, &done), Ok(()));
        assert_eq!(gate(&weekly, SUN_3AM + 7 * 86_400, up, &utc, &done), Ok(()));
        let _ = std::fs::remove_file(&done);
        // Past midnight it is still yesterday's time.
        let late = sched(json!({"every": "once", "time": "23:55", "date": "2026-12-26"}));
        assert_eq!(
            gate(&late, SUN_3AM - 3 * 3600 + 180, up, &utc, &done),
            Ok(())
        );
        let _ = std::fs::remove_file(&done);
        let month = sched(json!({"every": "month", "time": "03:00", "day": 27}));
        assert_eq!(gate(&month, SUN_3AM, up, &utc, &done), Ok(()));
        let _ = std::fs::remove_file(&done);
        // Daylight saving ends: 02:30 comes twice in Berlin, one restart.
        let night = sched(json!({"every": "day", "time": "02:30"}));
        let berlin = local_in(Some("Europe/Berlin"));
        let first = 1_792_888_200; // 2026-10-25 00:30 UTC
        assert_eq!(gate(&night, first, up, &berlin, &done), Ok(()));
        assert!(gate(&night, first + 3600, up, &berlin, &done).is_err());
        let _ = std::fs::remove_file(&done);
    }

    #[test]
    fn busy_work_skips_the_restart_and_says_why() {
        assert_eq!(skip_reason(&Busy::default()), None);
        let r = |b: Busy| skip_reason(&b).unwrap();
        assert!(
            r(Busy {
                setup_unfinished: true,
                ..Busy::default()
            })
            .contains("setup")
        );
        assert!(
            r(Busy {
                install: true,
                ..Busy::default()
            })
            .contains("install")
        );
        assert!(
            r(Busy {
                update: true,
                ..Busy::default()
            })
            .contains("update")
        );
        assert!(
            r(Busy {
                encrypting: true,
                ..Busy::default()
            })
            .contains("encrypted")
        );
        assert!(
            r(Busy {
                copying: true,
                ..Busy::default()
            })
            .contains("copied")
        );
        assert!(
            r(Busy {
                power: true,
                ..Busy::default()
            })
            .contains("under way")
        );
        assert!(
            r(Busy {
                archive_job: Some("reset"),
                ..Busy::default()
            })
            .contains("Start over")
        );
        assert!(
            r(Busy {
                archive_job: Some("disk.format"),
                ..Busy::default()
            })
            .contains("format")
        );
        assert!(
            r(Busy {
                archive_job: Some("archive.create"),
                ..Busy::default()
            })
            .contains("archive.create")
        );
    }
}
