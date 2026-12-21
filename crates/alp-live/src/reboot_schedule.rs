// SPDX-License-Identifier: AGPL-3.0-or-later
//! Scheduled restart (owner 2026-12-21, ADR 0051): Settings > Advanced sets
//! a routine restart: off (the default), every day, every week (a weekday),
//! every month (day 1 to 28, so that every month has it) or once (a date),
//! at a time of day in the screen's time zone. Kept with the console
//! preferences; alpd turns it into a transient systemd timer
//! (`systemd-run --on-calendar`), made again at every alpd start, so the
//! image needs no unit for it. The timer runs `alpctl live power
//! scheduled`, which asks alpd for the same restart as the Restart button
//! (the archive opens by itself afterwards).

use serde_json::{Value, json};

/// The transient timer and service.
pub const UNIT: &str = "alp-scheduled-reboot";
/// What the timer runs.
pub const COMMAND: [&str; 4] = ["/usr/bin/alpctl", "live", "power", "scheduled"];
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
                json!({"every": "week", "time": time, "weekday": WEEKDAYS[usize::from(*w)]})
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
                let name = WEEKDAYS[usize::from(*w)];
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
    zone.filter(|z| {
        crate::clock::zone_shape(z)
            && std::path::Path::new("/usr/share/zoneinfo")
                .join(z)
                .is_file()
    })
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
        "--collect".to_string(),
    ];
    a.extend(COMMAND.iter().map(|c| c.to_string()));
    a
}

/// Make the timer follow the setting: the old one goes, a new one is made
/// when the setting is on. Called at alpd's start and after a change.
pub fn apply(s: Option<&Schedule>, zone: Option<&str>) -> Result<(), String> {
    let quiet = |args: &[&str]| {
        let _ = std::process::Command::new("systemctl")
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    };
    quiet(&["stop", &format!("{UNIT}.timer")]);
    quiet(&[
        "reset-failed",
        &format!("{UNIT}.timer"),
        &format!("{UNIT}.service"),
    ]);
    let Some(s) = s else {
        return Ok(());
    };
    let o = std::process::Command::new("systemd-run")
        .args(run_args(s, zone_for_timer(zone)))
        .output()
        .map_err(|e| format!("systemd-run: {e}"))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!(
            "systemd-run failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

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
    b.archive_job.map(|j| {
        let what = match j {
            "reset" => "Start over",
            "disk.format" | "disk.prepare" => "a disk format",
            "disk.check" => "a disk check",
            "archive.encrypt" => "encrypting the archive",
            _ => "work on the archive",
        };
        format!("{what} is running ({j})")
    })
}

/// The request the timer's `alpctl live power scheduled` sends to alpd's
/// console socket (Origin and JSON as the console requires).
pub fn request() -> String {
    let body = r#"{"restart":true,"scheduled":true}"#;
    format!(
        "POST /api/v1/live/power/off HTTP/1.0\r\nHost: 127.0.0.1:8411\r\nOrigin: http://127.0.0.1:8411\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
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
        let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(30)));
        s.write_all(request().as_bytes())
            .map_err(|e| e.to_string())?;
        let mut answer = String::new();
        s.read_to_string(&mut answer).map_err(|e| e.to_string())?;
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
            w.on_calendar(Some("Asia/Jerusalem")),
            "Mon *-*-* 03:00:00 Asia/Jerusalem"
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
        assert_eq!(a[a.len() - 4..], COMMAND.map(String::from));
        // An unknown or odd zone is not passed to systemd.
        assert_eq!(zone_for_timer(Some("../../etc/passwd")), None);
        assert_eq!(zone_for_timer(Some("No/SuchZone")), None);
    }

    #[test]
    fn the_request_is_a_console_post() {
        let r = request();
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
