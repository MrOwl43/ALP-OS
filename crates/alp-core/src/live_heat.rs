// SPDX-License-Identifier: AGPL-3.0-or-later
//! The computer's heat (field report 0.3.3: a laptop above 90 °C while
//! smart search started).
//!
//! Every sensor is measured against the limit its maker gave it (hwmon
//! `temp*_crit`: for a processor the highest temperature it may reach), at
//! most 100 °C, which also stands in where a sensor names none. All numbers
//! below are for a limit of 100 °C; a part with a lower limit gets as much
//! less. Two things follow:
//!
//! - **Slower background work** from [`HOT`] until [`COOL`]: smart search,
//!   face recognition and the photo service. Nothing is stopped or lost.
//!   (Smart search and face recognition never use more than one processor:
//!   `CPUQuota=` in their units.)
//! - **A warning** on Home and in the messages (owner 2026-12-24): above
//!   [`WARN`] for more than [`WARN_AFTER`]. It stays until the computer is
//!   down to [`WARN_ENDS`].

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Slower from here, in °C.
pub const HOT: i64 = 85;
/// Full speed again from here down.
pub const COOL: i64 = 75;
pub const WARN: i64 = 95;
pub const WARN_ENDS: i64 = 90;
pub const WARN_AFTER: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(5);

/// The limit used where a part names none, and the highest one believed.
const LIMIT: i64 = 100;
/// A limit below this is a wrong entry in the computer's tables.
const LOWEST_LIMIT: i64 = 60;
/// For slower work only limits from here up count: a disk with a limit of
/// 70 °C is at 45 °C and more all day, and work would stay slow for good.
const LOWEST_FOR_SPEED: i64 = 80;
/// Processors switch themselves off before this: a broken sensor.
const NOISE: i64 = 115;

static TOO_HOT: AtomicBool = AtomicBool::new(false);

/// The warning is on (`state.system.too_hot`).
pub fn too_hot() -> bool {
    TOO_HOT.load(Ordering::Relaxed)
}

/// How hot the computer is, as if every part's limit were 100 °C: the part
/// nearest to its own limit counts (limits below `lowest` are not used).
/// `None` without sensors.
fn heat(sys: &Path, lowest: i64) -> Option<i64> {
    crate::live_api::sensors(sys)
        .into_iter()
        .filter(|(c, _)| *c <= NOISE)
        .map(|(c, limit)| {
            let limit = limit
                .filter(|l| (lowest..=LIMIT).contains(l))
                .unwrap_or(LIMIT);
            c + LIMIT - limit
        })
        .max()
}

/// When the warning starts and ends.
#[derive(Default)]
struct Warning {
    /// Above [`WARN`] without a break since then; kept while the warning
    /// is on.
    since: Option<Instant>,
    on: bool,
}

impl Warning {
    fn on(&mut self, heat: Option<i64>, now: Instant) -> bool {
        match heat {
            Some(c) if c > WARN => {
                self.since.get_or_insert(now);
            }
            Some(c) if c > WARN_ENDS && self.on => {}
            _ => self.since = None,
        }
        self.on = self
            .since
            .is_some_and(|t| now.duration_since(t) > WARN_AFTER);
        self.on
    }
}

/// Unit, `CPUQuota=` when cool (as in the unit; empty: no limit), when hot.
/// `user@50000.service` holds the photo service's containers.
const UNITS: [(&str, &str, &str); 3] = [
    ("alp-ml.service", "100%", "20%"),
    ("alp-faces-sync.service", "100%", "20%"),
    ("user@50000.service", "", "100%"),
];

/// Is it (still) hot? No sensor: never.
pub fn hot(was: bool, celsius: Option<i64>) -> bool {
    celsius.is_some_and(|c| c >= HOT || (was && c > COOL))
}

/// The `systemctl` calls for a change. Kept in /run, so a unit that starts
/// later has the limit too, and a restart of the computer forgets it.
pub fn calls(hot: bool) -> Vec<[String; 4]> {
    UNITS
        .iter()
        .map(|(unit, cool, slow)| {
            let quota = if hot { slow } else { cool };
            [
                "set-property".into(),
                "--runtime".into(),
                (*unit).into(),
                format!("CPUQuota={quota}"),
            ]
        })
        .collect()
}

/// Watches the heat for as long as alpd runs.
pub fn watch() {
    // Unknown at first: an earlier alpd may have left its limits in /run.
    let mut was: Option<bool> = None;
    let mut warning = Warning::default();
    loop {
        let sys = Path::new("/sys");
        let warn = warning.on(heat(sys, LOWEST_LIMIT), Instant::now());
        if TOO_HOT.swap(warn, Ordering::Relaxed) != warn {
            eprintln!(
                "alpd: {}",
                if warn {
                    "ALP-HW-110: the computer is too hot"
                } else {
                    "the computer is no longer too hot"
                }
            );
        }
        let now = hot(was == Some(true), heat(sys, LOWEST_FOR_SPEED));
        if was != Some(now) {
            eprintln!(
                "alpd: background work goes {}",
                if now {
                    "slower: the computer is hot"
                } else {
                    "at full speed again"
                }
            );
            for args in calls(now) {
                if !std::process::Command::new("systemctl")
                    .args(&args)
                    .status()
                    .is_ok_and(|s| s.success())
                {
                    eprintln!("alpd: {}: the limit was not set", args[2]);
                }
            }
            was = Some(now);
        }
        std::thread::sleep(EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_part_is_measured_against_its_makers_limit() {
        let heat = |sys: &Path| super::heat(sys, LOWEST_LIMIT);
        let d = std::env::temp_dir().join(format!("alp-heat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let h = d.join("class/hwmon/hwmon0");
        std::fs::create_dir_all(&h).unwrap();
        let put = |f: &str, v: &str| std::fs::write(h.join(f), v).unwrap();
        assert_eq!(heat(&d), None);
        // No limit, or a senseless one: 100 °C.
        put("temp1_input", "70000\n");
        assert_eq!(heat(&d), Some(70));
        put("temp1_crit", "0\n");
        assert_eq!(heat(&d), Some(70));
        put("temp1_crit", "127000\n");
        assert_eq!(heat(&d), Some(70));
        // A disk that may reach 85 °C is nearer to its limit at 72 °C.
        put("temp2_input", "72000\n");
        put("temp2_crit", "85000\n");
        assert_eq!(heat(&d), Some(87));
        // Below 80 °C a limit counts for the warning, not for the speed.
        put("temp2_crit", "75000\n");
        assert_eq!(super::heat(&d, LOWEST_FOR_SPEED), Some(72));
        put("temp2_crit", "85000\n");
        // A broken sensor says 129 °C all day.
        put("temp3_input", "129000\n");
        assert_eq!(heat(&d), Some(87));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_warning_needs_more_than_20_seconds_and_ends_at_90() {
        let mut w = Warning::default();
        let t = Instant::now();
        let mut at = |s: u64, c: i64| w.on(Some(c), t + Duration::from_secs(s));
        assert!(!at(0, 95) && !at(60, 95), "95 is not above 95");
        assert!(!at(100, 96) && !at(120, 97), "not more than 20 s yet");
        assert!(at(121, 97) && at(130, 93) && at(200, 91));
        assert!(!at(205, 90), "it ends at 90");
        // It starts again only above 95, and a moment at 95 counts anew.
        assert!(!at(210, 94) && !at(300, 94));
        assert!(!at(305, 96) && !at(330, 91) && !at(335, 96) && !at(355, 96));
        assert!(at(356, 96) && at(400, 92));
        assert!(!w.on(None, t + Duration::from_secs(405)));
    }

    #[test]
    fn slow_from_hot_until_cool() {
        assert!(!hot(false, None) && !hot(true, None));
        assert!(!hot(false, Some(84)) && hot(false, Some(85)));
        assert!(hot(true, Some(76)) && !hot(true, Some(75)));
        assert!(!hot(false, Some(80)));
    }

    #[test]
    fn the_cool_limit_is_the_units_own() {
        for (unit, text) in [
            (
                "alp-ml.service",
                include_str!("../../../image/ml/alp-ml.service"),
            ),
            (
                "alp-faces-sync.service",
                include_str!("../../../image/faces/alp-faces-sync.service"),
            ),
        ] {
            let (_, cool, _) = UNITS.iter().find(|u| u.0 == unit).unwrap();
            assert!(text.contains(&format!("\nCPUQuota={cool}\n")), "{unit}");
            assert!(text.contains("--threads 1 "), "{unit}");
        }
        assert_eq!(
            calls(true)[2].join(" "),
            "set-property --runtime user@50000.service CPUQuota=100%"
        );
        assert_eq!(calls(false)[2][3], "CPUQuota=");
    }
}
