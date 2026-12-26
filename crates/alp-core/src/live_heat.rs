// SPDX-License-Identifier: AGPL-3.0-or-later
//! The computer's heat (field report 0.3.3: a laptop above 90 °C while
//! smart search started).
//!
//! - **Slower background work** (owner 2026-12-26): only while the processor
//!   or the graphics card itself is above [`HOT`] for [`HOT_AFTER`] without a
//!   break, until it is down to [`COOL`]. Real degrees of those two parts
//!   only: a disk that is warm after a backup, a sensor on the board or one
//!   short peak never slows anything. It slows smart search, face
//!   recognition and the photo service. Nothing is stopped or lost.
//!   (Smart search and face recognition never use more than one processor:
//!   `CPUQuota=` in their units.)
//! - **A warning** on Home and in the messages (owner 2026-12-24): above
//!   [`WARN`] for more than [`WARN_AFTER`]. It stays until the computer is
//!   down to [`WARN_ENDS`]. Here every sensor is measured against the limit
//!   its maker gave it (hwmon `temp*_crit`: for a processor the highest
//!   temperature it may reach), at most 100 °C, which also stands in where a
//!   sensor names none. The warning's numbers are for a limit of 100 °C; a
//!   part with a lower limit gets as much less.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::live_api::Sensor;

/// Slower above this, in °C, when it lasts [`HOT_AFTER`].
pub const HOT: i64 = 91;
/// A processor reaches such a heat for some seconds with every short piece of
/// work; one that stays there for a minute does not get rid of it by itself.
pub const HOT_AFTER: Duration = Duration::from_secs(60);
/// Full speed again from here down.
pub const COOL: i64 = 85;
pub const WARN: i64 = 95;
pub const WARN_ENDS: i64 = 90;
pub const WARN_AFTER: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(5);

/// The limit used where a part names none, and the highest one believed.
const LIMIT: i64 = 100;
/// A limit below this is a wrong entry in the computer's tables.
const LOWEST_LIMIT: i64 = 60;
/// Processors switch themselves off before this: a broken sensor.
const NOISE: i64 = 115;

/// A limit that could not be set is tried again this often.
const TRY_AGAIN: Duration = Duration::from_secs(60);

/// The sensors of processors and graphics cards (the drivers' names).
const PROCESSORS: [&str; 7] = [
    "coretemp",
    "k10temp",
    "k8temp",
    "zenpower",
    "via_cputemp",
    "cpu_thermal",
    "x86_pkg_temp",
];
const CARDS: [&str; 5] = ["amdgpu", "radeon", "nouveau", "i915", "xe"];

static TOO_HOT: AtomicBool = AtomicBool::new(false);
static SLOWED_BY: Mutex<Option<Slowed>> = Mutex::new(None);

/// Why background work goes slower.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slowed {
    /// "processor" or "card".
    pub part: &'static str,
    pub c: i64,
}

/// Background work goes slower now, and why.
pub fn slowed() -> Option<Slowed> {
    *SLOWED_BY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The warning is on (`state.system.too_hot`).
pub fn too_hot() -> bool {
    TOO_HOT.load(Ordering::Relaxed)
}

/// How hot the computer is, as if every part's limit were 100 °C: the part
/// nearest to its own limit counts. `None` without sensors.
fn heat(all: &[Sensor]) -> Option<i64> {
    all.iter()
        .filter(|s| s.c <= NOISE)
        .map(|s| {
            let limit = s
                .limit
                .filter(|l| (LOWEST_LIMIT..=LIMIT).contains(l))
                .unwrap_or(LIMIT);
            s.c + LIMIT - limit
        })
        .max()
}

/// The hotter of the processor and the graphics card, in real degrees.
fn hottest(all: &[Sensor]) -> Option<Slowed> {
    // Some AMD processors report a control number up to 27 °C above the real
    // one ("Tctl") beside the real one ("Tdie").
    let real = all.iter().any(|s| s.part == "k10temp" && s.label == "Tdie");
    all.iter()
        .filter(|s| s.c <= NOISE)
        .filter(|s| !(real && s.part == "k10temp" && s.label == "Tctl"))
        // The hottest spot and the memory of an AMD card are made for more.
        .filter(|s| s.part != "amdgpu" || matches!(s.label.as_str(), "edge" | "temp1"))
        .filter_map(|s| {
            let part = if PROCESSORS.contains(&s.part.as_str()) {
                "processor"
            } else if CARDS.contains(&s.part.as_str()) {
                "card"
            } else {
                return None;
            };
            Some(Slowed { part, c: s.c })
        })
        .max_by_key(|s| s.c)
}

/// When background work goes slower, and when at full speed again.
#[derive(Default)]
struct Speed {
    /// Above [`HOT`] without a break since then.
    since: Option<Instant>,
    slow: bool,
}

impl Speed {
    fn slow(&mut self, c: Option<i64>, now: Instant) -> bool {
        if self.slow {
            self.slow = c.is_some_and(|c| c > COOL);
            self.since = None;
        } else if c.is_some_and(|c| c > HOT) {
            let since = *self.since.get_or_insert(now);
            self.slow = now.duration_since(since) >= HOT_AFTER;
        } else {
            self.since = None;
        }
        self.slow
    }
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

/// Sets the units' limits; `false` when one was not set.
fn set(slow: bool) -> bool {
    let mut all = true;
    for args in calls(slow) {
        if !std::process::Command::new("systemctl")
            .args(&args)
            .status()
            .is_ok_and(|s| s.success())
        {
            eprintln!("alpd: {}: the limit was not set", args[2]);
            all = false;
        }
    }
    all
}

/// Watches the heat for as long as alpd runs.
pub fn watch() {
    let mut speed = Speed::default();
    let mut warning = Warning::default();
    // What the units were told. Unknown at first: an earlier alpd may have
    // left its limits in /run.
    let mut told: Option<bool> = None;
    let mut tried: Option<Instant> = None;
    loop {
        let all = crate::live_api::sensors(Path::new("/sys"));
        let now = Instant::now();
        let warn = warning.on(heat(&all), now);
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
        let hottest = hottest(&all);
        let slow = speed.slow(hottest.map(|s| s.c), now);
        let was = std::mem::replace(
            &mut *SLOWED_BY
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            hottest.filter(|_| slow),
        );
        if was.is_some() != slow {
            let at = hottest.map_or_else(String::new, |s| format!(" ({} at {} °C)", s.part, s.c));
            eprintln!(
                "alpd: background work goes {}{at}",
                if slow {
                    "slower: the computer stays hot"
                } else {
                    "at full speed again"
                }
            );
            tried = None;
        }
        if told != Some(slow) && tried.is_none_or(|t| t.elapsed() >= TRY_AGAIN) {
            tried = Some(Instant::now());
            if set(slow) {
                told = Some(slow);
            }
        }
        std::thread::sleep(EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_part_is_measured_against_its_makers_limit() {
        let heat = |sys: &Path| super::heat(&crate::live_api::sensors(sys));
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

    /// Owner 2026-12-26: only a heat above 91 °C that lasts.
    #[test]
    fn slow_only_after_a_minute_above_91_until_85() {
        let mut s = Speed::default();
        let t = Instant::now();
        let mut at = |sec: u64, c: i64| s.slow(Some(c), t + Duration::from_secs(sec));
        assert!(!at(0, 91) && !at(300, 91), "91 is not above 91");
        assert!(!at(400, 99) && !at(455, 99), "not a minute yet");
        assert!(!at(456, 90) && !at(460, 99), "a break counts anew");
        assert!(!at(515, 93) && at(520, 92));
        assert!(at(525, 86) && !at(530, 85) && !at(535, 90));
        assert!(!at(540, 95));
        assert!(!s.slow(None, t + Duration::from_secs(700)), "no sensor");
    }

    #[test]
    fn only_the_processor_and_the_card_slow_work_down() {
        let s = |part: &str, label: &str, c: i64| Sensor {
            c,
            limit: Some(85),
            part: part.into(),
            label: label.into(),
        };
        // A disk near its limit, the board, the Wi-Fi: never.
        let others = [
            s("nvme", "Composite", 95),
            s("drivetemp", "temp1", 95),
            s("acpitz", "temp1", 99),
            s("iwlwifi_1", "temp1", 99),
        ];
        assert_eq!(hottest(&others), None);
        let is = |all: &[Sensor]| hottest(all).map(|x| (x.part, x.c));
        assert_eq!(
            is(&[s("coretemp", "Core 0", 70), s("coretemp", "Core 1", 72)]),
            Some(("processor", 72)),
            "real degrees, whatever its limit"
        );
        // AMD's control number is not a temperature.
        assert_eq!(
            is(&[s("k10temp", "Tctl", 97), s("k10temp", "Tdie", 70)]),
            Some(("processor", 70))
        );
        assert_eq!(is(&[s("k10temp", "Tctl", 93)]), Some(("processor", 93)));
        assert_eq!(
            is(&[s("amdgpu", "edge", 80), s("amdgpu", "junction", 98)]),
            Some(("card", 80))
        );
        // A broken sensor.
        assert_eq!(hottest(&[s("coretemp", "Core 0", 129)]), None);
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
