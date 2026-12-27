// SPDX-License-Identifier: AGPL-3.0-or-later
//! The keyboard layouts of the computer's own screen (ADR 0059, demo 0.28:
//! up to three, and the keys that switch between them).
//!
//! cage makes its keymap from an xkb rules file each time a keyboard
//! appears. alp-screen.service points it at a rules file of ours
//! (`XKB_DEFAULT_RULES=alp`), which this module writes under `/run`; the
//! image carries the same file with English for the case that there is none
//! yet. After a change the keyboards are taken away and given back through
//! udev (the kernel's `uevent` files; the devices stay as they are), so cage
//! reads the file again: no restart of the screen, nothing unplugged.
//!
//! Every name written comes from the lists here, never from a request.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

/// Where the rules file goes: `XKB_CONFIG_EXTRA_PATH` of alp-screen.service.
pub const XKB_DIR: &str = "/run/alp/xkb";
/// The most layouts at once (demo 0.28; an xkb keymap holds four).
pub const MOST: usize = 3;

/// One layout the screen offers.
#[derive(Debug, PartialEq, Eq)]
pub struct Layout {
    /// The xkb layout, also its name in the API and in the stored settings.
    pub id: &'static str,
    /// Shown in the list.
    pub name: &'static str,
    /// Shown in the top bar.
    pub short: &'static str,
    /// It types the letters a to z. The 12 recovery words need them.
    pub latin: bool,
}

impl Layout {
    fn json(&self) -> Value {
        json!({"id": self.id, "name": self.name, "short": self.short})
    }
}

const fn l(id: &'static str, name: &'static str, short: &'static str, latin: bool) -> Layout {
    Layout {
        id,
        name,
        short,
        latin,
    }
}

/// The demo's list (`KBL`).
pub const LAYOUTS: [Layout; 13] = [
    l("us", "English (US)", "EN", true),
    l("gb", "English (UK)", "UK", true),
    l("ara", "Arabic", "AR", false),
    l("fr", "French", "FR", true),
    l("de", "German", "DE", true),
    l("il", "Hebrew", "HE", false),
    l("it", "Italian", "IT", true),
    l("pl", "Polish", "PL", true),
    l("pt", "Portuguese", "PT", true),
    l("ru", "Russian", "RU", false),
    l("es", "Spanish", "ES", true),
    l("tr", "Turkish", "TR", true),
    l("ua", "Ukrainian", "UA", false),
];

/// The keys that switch: (name in the API, xkb symbols, the two keys as
/// Linux key codes).
const SWITCHES: [(&str, &str, [u16; 2]); 3] = [
    ("alt_shift", "alt_shift_toggle", [56, 42]),
    ("ctrl_shift", "ctrl_shift_toggle", [29, 42]),
    ("super_space", "win_space_toggle", [125, 57]),
];

/// The chosen layouts, the first one used after a start, and the keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub layouts: Vec<&'static str>,
    pub switch: &'static str,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            layouts: vec!["us"],
            switch: "alt_shift",
        }
    }
}

pub fn find(id: &str) -> Option<&'static Layout> {
    LAYOUTS.iter().find(|l| l.id == id)
}

/// Why settings are refused: (error key, plain words).
pub type Refusal = (&'static str, &'static str);

impl Settings {
    /// From a request or the stored file, checked the same way.
    pub fn from_json(v: &Value) -> Result<Self, Refusal> {
        const WRONG: Refusal = ("keyboard.layout", "This keyboard layout is not offered.");
        let mut layouts = Vec::new();
        for x in v["layouts"].as_array().ok_or(WRONG)? {
            let id = x.as_str().and_then(find).ok_or(WRONG)?.id;
            if layouts.contains(&id) {
                return Err(WRONG);
            }
            layouts.push(id);
        }
        if layouts.is_empty() {
            return Err(("keyboard.none", "At least one keyboard layout must stay."));
        }
        if layouts.len() > MOST {
            return Err((
                "keyboard.most",
                "Three layouts at most. Remove one to add another.",
            ));
        }
        if !layouts.iter().filter_map(|i| find(i)).any(|l| l.latin) {
            return Err((
                "keyboard.latin",
                "Keep one layout with the letters a to z. The 12 recovery words are written with them.",
            ));
        }
        let switch = match &v["switch"] {
            Value::Null => Settings::default().switch,
            s => {
                SWITCHES
                    .iter()
                    .find(|(n, _, _)| s == n)
                    .ok_or(("keyboard.switch", "These keys are not offered."))?
                    .0
            }
        };
        Ok(Settings { layouts, switch })
    }

    pub fn json(&self) -> Value {
        json!({"layouts": self.layouts, "switch": self.switch})
    }

    /// The chosen layouts with the names people see, in order.
    pub fn names_json(&self) -> Value {
        self.layouts
            .iter()
            .filter_map(|id| find(id))
            .map(Layout::json)
            .collect()
    }

    /// Whether going from `self` to `new` takes nothing away: every layout
    /// so far stays in its place, so everything typed before (the password
    /// too) can be typed in the same way.
    pub fn only_adds(&self, new: &Settings) -> bool {
        new.layouts.starts_with(&self.layouts)
    }

    fn switch_keys(&self) -> [u16; 2] {
        SWITCHES
            .iter()
            .find(|s| s.0 == self.switch)
            .map_or([56, 42], |s| s.2)
    }

    /// The rules file for cage.
    fn rules(&self) -> String {
        let mut symbols = String::from("pc");
        for (i, id) in self.layouts.iter().enumerate() {
            symbols.push('+');
            symbols.push_str(id);
            if i > 0 {
                symbols.push_str(&format!(":{}", i + 1));
            }
        }
        symbols.push_str("+inet(evdev)");
        if self.layouts.len() > 1
            && let Some(s) = SWITCHES.iter().find(|s| s.0 == self.switch)
        {
            symbols.push_str(&format!("+group({})", s.1));
        }
        format!(
            "// Written by ALP-OS (ADR 0059): the keyboard layouts chosen in Settings.\n\
             ! model = keycodes\n  * = evdev+aliases(qwerty)\n\n\
             ! model = types\n  * = complete\n\n\
             ! model = compat\n  * = complete\n\n\
             ! layout = symbols\n  * = {symbols}\n\n\
             ! model = geometry\n  * = pc(pc105)\n"
        )
    }
}

/// `GET keyboard`: everything that can be chosen.
pub fn choices_json() -> Value {
    LAYOUTS.iter().map(Layout::json).collect()
}

/// Writes the rules file; true when it changed.
pub fn write(dir: &Path, s: &Settings) -> io::Result<bool> {
    let rules = dir.join("rules");
    let file = rules.join("alp");
    let text = s.rules();
    if fs::read_to_string(&file).is_ok_and(|t| t == text) {
        return Ok(false);
    }
    // One at a time: they share the name of the new file.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    fs::create_dir_all(&rules)?;
    let tmp = rules.join("alp.new");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &file)?;
    Ok(true)
}

/// The event devices udev calls keyboards, by their folder in sysfs and
/// their device number.
/// An error: the folder cannot be read. One device that goes away meanwhile
/// is only left out.
fn keyboards_in(sys: &Path, udev: &Path) -> io::Result<Vec<PathBuf>> {
    let mut v: Vec<PathBuf> = fs::read_dir(sys)?
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_prefix("event"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|e| e.path())
        .filter(|p| {
            fs::read_to_string(p.join("dev")).is_ok_and(|n| {
                fs::read_to_string(udev.join(format!("c{}", n.trim())))
                    .is_ok_and(|t| t.lines().any(|l| l == "E:ID_INPUT_KEYBOARD=1"))
            })
        })
        .collect();
    v.sort();
    Ok(v)
}

const SYS_INPUT: &str = "/sys/class/input";
const UDEV_DATA: &str = "/run/udev/data";

fn settle() {
    let _ = std::process::Command::new("udevadm")
        .args(["settle", "--timeout=5"])
        .status();
}

/// Lets cage read the rules file again: every keyboard goes and comes back.
/// What was taken away is given back even when something fails on the way.
pub fn reload() -> Result<(), String> {
    let now = || keyboards_in(Path::new(SYS_INPUT), Path::new(UDEV_DATA));
    let all = now().map_err(|e| format!("{SYS_INPUT}: {e}"))?;
    let send = |what: &str, to: &[&PathBuf]| {
        let mut bad = None;
        for k in to {
            if let Err(e) = fs::write(k.join("uevent"), what) {
                bad = Some(format!("{}: {e}", k.display()));
            }
        }
        settle();
        bad
    };
    let every: Vec<&PathBuf> = all.iter().collect();
    let gone = send("remove", &every);
    let mut back = send("add", &every);
    // udev must know every one again, or that keyboard would stay silent.
    let silent = || -> Vec<&PathBuf> {
        let now = now().unwrap_or_default();
        all.iter()
            .filter(|k| k.exists() && !now.contains(k))
            .collect()
    };
    for _ in 0..3 {
        // Only those: the others work already.
        let left = silent();
        if left.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
        back = send("add", &left);
    }
    let still = silent()
        .first()
        .map(|k| format!("{}: did not come back", k.display()));
    match still.or(back).or(gone) {
        None => Ok(()),
        Some(e) => Err(e),
    }
}

/// One key event as the kernel reads it (`struct input_event`, 64 bit; the
/// kernel fills in the time).
fn event(kind: u16, code: u16, value: i32) -> [u8; 24] {
    let mut b = [0u8; 24];
    b[16..18].copy_from_slice(&kind.to_ne_bytes());
    b[18..20].copy_from_slice(&code.to_ne_bytes());
    b[20..24].copy_from_slice(&value.to_ne_bytes());
    b
}

/// The events of one press of both keys, each followed by its report.
fn press(keys: [u16; 2]) -> Vec<[u8; 24]> {
    let [hold, tap] = keys;
    [(hold, 1), (tap, 1), (tap, 0), (hold, 0)]
        .into_iter()
        .flat_map(|(k, v)| [event(1, k, v), event(0, 0, 0)])
        .collect()
}

/// The next layout, as if the person had pressed the switch keys: for the
/// button on the screen. Every keyboard shares one state in cage, so one
/// keyboard is enough.
pub fn next(s: &Settings) -> Result<(), String> {
    if s.layouts.len() < 2 {
        return Ok(());
    }
    let keys = s.switch_keys();
    let all = keyboards_in(Path::new(SYS_INPUT), Path::new(UDEV_DATA))
        .map_err(|e| format!("{SYS_INPUT}: {e}"))?;
    // Some that call themselves a keyboard have only a few keys, and the
    // kernel drops the others from them.
    let first = all
        .iter()
        .find(|k| {
            fs::read_to_string(k.join("device/capabilities/key"))
                .is_ok_and(|t| keys.iter().all(|c| has_key(&t, *c)))
        })
        .or(all.first())
        .ok_or("no keyboard")?;
    let name = first.file_name().ok_or("no keyboard")?;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .open(Path::new("/dev/input").join(name))
        .map_err(|e| e.to_string())?;
    for e in press(keys) {
        if let Err(e) = f.write_all(&e) {
            // No key stays pressed.
            for k in keys {
                let _ = f.write_all(&event(1, k, 0));
            }
            let _ = f.write_all(&event(0, 0, 0));
            return Err(e.to_string());
        }
    }
    Ok(())
}

/// Is `code` in the kernel's list of a device's keys? Words of 64 keys in
/// hex, the last keys first (`capabilities/key`).
fn has_key(text: &str, code: u16) -> bool {
    text.split_whitespace()
        .rev()
        .nth(usize::from(code / 64))
        .and_then(|w| u64::from_str_radix(w, 16).ok())
        .is_some_and(|w| w >> (code % 64) & 1 == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernels_list_of_keys() {
        // A laptop's keyboard: left Alt is 56, left Shift 42, 125 the logo.
        let t = "402000000 3803078f800d001 feffffdfffefffff fffffffffffffffe\n";
        assert!(has_key(t, 56) && has_key(t, 42) && has_key(t, 125));
        assert!(!has_key(t, 0) && !has_key(t, 1000));
        // A power button.
        assert!(!has_key("10000000000000 0\n", 42) && has_key("10000000000000 0\n", 116));
    }

    fn of(layouts: &[&str], switch: &str) -> Result<Settings, Refusal> {
        Settings::from_json(&json!({"layouts": layouts, "switch": switch}))
    }

    #[test]
    fn the_rules_file_for_one_and_for_three_layouts() {
        let one = Settings::default().rules();
        assert!(one.contains("  * = pc+us+inet(evdev)\n"), "{one}");
        assert!(!one.contains("group("), "nothing to switch");
        let three = of(&["us", "il", "ru"], "super_space").unwrap().rules();
        assert!(
            three.contains("  * = pc+us+il:2+ru:3+inet(evdev)+group(win_space_toggle)\n"),
            "{three}"
        );
        // The image carries the default, word for word.
        let shipped = include_str!(
            "../../../image/mkosi.profiles/installed/extra/usr/share/X11/xkb/rules/alp"
        );
        assert_eq!(shipped, one);
    }

    #[test]
    fn the_screens_unit_reads_what_is_written_here() {
        let unit = include_str!(
            "../../../image/mkosi.profiles/installed/extra/usr/lib/systemd/system/alp-screen.service"
        );
        assert!(unit.contains(&format!(
            "Environment=XKB_CONFIG_EXTRA_PATH={XKB_DIR} XKB_DEFAULT_RULES=alp\n"
        )));
    }

    #[test]
    fn a_layout_with_a_to_z_always_stays() {
        for bad in [&["il"][..], &["il", "ru"], &["ara", "il", "ua"]] {
            assert_eq!(of(bad, "alt_shift").unwrap_err().0, "keyboard.latin");
        }
        for l in LAYOUTS.iter().filter(|l| l.latin) {
            assert!(of(&[l.id, "il"], "alt_shift").is_ok(), "{}", l.id);
        }
    }

    #[test]
    fn only_listed_names_once_each_and_three_at_most() {
        assert_eq!(of(&[], "alt_shift").unwrap_err().0, "keyboard.none");
        assert_eq!(
            of(&["us", "de", "fr", "it"], "alt_shift").unwrap_err().0,
            "keyboard.most"
        );
        for bad in ["xx", "us+il", "../us", "us(intl)", "", "US", "us\n! x"] {
            assert_eq!(of(&[bad], "alt_shift").unwrap_err().0, "keyboard.layout");
            assert_eq!(of(&["us"], bad).unwrap_err().0, "keyboard.switch");
        }
        assert_eq!(
            of(&["us", "us"], "alt_shift").unwrap_err().0,
            "keyboard.layout"
        );
        for bad in [json!({}), json!([]), json!({"layouts": "us"}), json!(null)] {
            assert!(Settings::from_json(&bad).is_err());
        }
        let s = of(&["de", "us"], "ctrl_shift").unwrap();
        assert_eq!(Settings::from_json(&s.json()), Ok(s));
        // No keys named: the usual ones.
        assert_eq!(
            Settings::from_json(&json!({"layouts": ["us"]})),
            Ok(Settings::default())
        );
    }

    #[test]
    fn adding_takes_nothing_away_but_the_rest_does() {
        let us = Settings::default();
        let two = of(&["us", "il"], "alt_shift").unwrap();
        assert!(us.only_adds(&two));
        assert!(two.only_adds(&of(&["us", "il", "ru"], "ctrl_shift").unwrap()));
        assert!(two.only_adds(&two));
        assert!(!two.only_adds(&us));
        // Another first layout: the password would type differently.
        assert!(!us.only_adds(&of(&["de", "us"], "alt_shift").unwrap()));
        assert!(!us.only_adds(&of(&["de"], "alt_shift").unwrap()));
    }

    #[test]
    fn the_file_is_written_once_and_replaced_whole() {
        let d = std::env::temp_dir().join(format!("alp-xkb-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let us = Settings::default();
        assert!(write(&d, &us).unwrap());
        assert!(!write(&d, &us).unwrap(), "the same again: nothing to do");
        assert!(write(&d, &of(&["us", "il"], "alt_shift").unwrap()).unwrap());
        let t = fs::read_to_string(d.join("rules/alp")).unwrap();
        assert!(t.contains("il:2"));
        assert_eq!(fs::read_dir(d.join("rules")).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn only_what_udev_calls_a_keyboard() {
        let d = std::env::temp_dir().join(format!("alp-kbd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (sys, udev) = (d.join("sys"), d.join("udev"));
        fs::create_dir_all(&udev).unwrap();
        for (name, dev, props) in [
            (
                "event1",
                "13:65",
                "E:ID_INPUT=1\nE:ID_INPUT_KEY=1\nE:ID_INPUT_KEYBOARD=1\n",
            ),
            ("event0", "13:64", "E:ID_INPUT=1\nE:ID_INPUT_KEY=1\n"),
            ("event2", "13:66", "E:ID_INPUT_MOUSE=1\n"),
            ("input1", "13:65", ""),
        ] {
            fs::create_dir_all(sys.join(name)).unwrap();
            fs::write(sys.join(name).join("dev"), format!("{dev}\n")).unwrap();
            if !props.is_empty() {
                fs::write(udev.join(format!("c{dev}")), props).unwrap();
            }
        }
        assert_eq!(keyboards_in(&sys, &udev).unwrap(), [sys.join("event1")]);
        let _ = fs::remove_dir_all(&d);
        assert!(keyboards_in(&sys, &udev).is_err());
    }

    #[test]
    fn the_switch_keys_are_pressed_and_let_go() {
        let e = press([56, 42]);
        assert_eq!(e.len(), 8);
        let read = |b: &[u8; 24]| {
            (
                u16::from_ne_bytes([b[16], b[17]]),
                u16::from_ne_bytes([b[18], b[19]]),
                i32::from_ne_bytes([b[20], b[21], b[22], b[23]]),
            )
        };
        let keys: Vec<_> = e.iter().map(read).filter(|e| e.0 == 1).collect();
        assert_eq!(keys, [(1, 56, 1), (1, 42, 1), (1, 42, 0), (1, 56, 0)]);
        assert_eq!(read(&e[1]), (0, 0, 0));
    }
}
