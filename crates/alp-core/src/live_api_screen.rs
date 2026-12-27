// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Display and Power on the computer's own screen (ADR 0059):
//! the brightness of a built-in screen. (When the screen turns off is a
//! preference, `prefs.screen_off_seconds`; the native screen acts on it.)
//!
//! Route, behind the console sign-in: `POST display/brightness {percent}`.
//! `state.display.brightness` is the brightness now, or null where the
//! screen has its own buttons.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use alp_live::backlight;
use alp_live::fail::Fail;
use serde_json::json;

use super::{Live, PREFS_WRITE, body, field, lock};
use crate::console::{Request, Response};

/// The kernel's brightness control (replaced in unit tests).
pub(super) struct Panel {
    pub get: fn() -> Option<u8>,
    pub set: fn(u8) -> Result<(), String>,
    /// The kept value is not on the stick yet: saved with the next change,
    /// also when that is the same one.
    pub unsaved: AtomicBool,
}

impl Panel {
    pub(super) fn new() -> Self {
        Self {
            get: backlight::get,
            set: backlight::set,
            unsaved: AtomicBool::new(false),
        }
    }
}

impl Live {
    /// `POST display/brightness {percent}`: at once, and kept for the next
    /// start.
    pub(super) fn brightness_set(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let percent = field(&b, "percent")?
            .as_u64()
            .and_then(backlight::percent_ok)
            .ok_or_else(|| {
                Fail::new(
                    "display.brightness",
                    "The brightness must be from 10 to 100 percent.",
                )
            })?;
        if (self.panel.get)().is_none() {
            return Err(Fail::new(
                "display.no_brightness",
                "This screen has its own buttons for the brightness.",
            ));
        }
        // One change of the screen and of what is kept at a time, the one at
        // start included (audit K004-03).
        let _write = lock(&PREFS_WRITE);
        (self.panel.set)(percent).map_err(|e| {
            eprintln!("alpd: brightness not set: {e}");
            Fail::new("display.failed", "The screen did not take this setting.")
        })?;
        let mut next = lock(&self.prefs).clone();
        if next.brightness != Some(percent) || self.panel.unsaved.load(Ordering::SeqCst) {
            next.brightness = Some(percent);
            // The screen has it already; a stick that cannot be written now
            // only means that the next start does not know it.
            let mut saved = false;
            if self.require_index && alp_live::archive::state_ready().is_err() {
                eprintln!("alpd: brightness not kept (the stick's storage is not ready)");
            } else if let Err(e) = next.save_to(&self.prefs_file) {
                eprintln!("alpd: prefs not saved: {e}");
            } else {
                saved = true;
            }
            self.panel.unsaved.store(!saved, Ordering::SeqCst);
            *lock(&self.prefs) = next;
        }
        Ok(Response::json(200, &json!({ "brightness": percent })))
    }

    /// At start: the kept brightness, once the graphics driver is there
    /// (it loads while alpd starts; tried for a minute).
    pub(super) fn restore_brightness(self: &Arc<Self>) {
        let Some(want) = lock(&self.prefs).brightness else {
            return;
        };
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            for _ in 0..30 {
                if (me.panel.get)().is_some() {
                    // Changed on the screen meanwhile: that one stays.
                    let _write = lock(&PREFS_WRITE);
                    if lock(&me.prefs).brightness != Some(want) {
                        return;
                    }
                    match (me.panel.set)(want) {
                        Ok(_) => return,
                        // Tried again like a driver that is not there yet.
                        Err(e) => eprintln!("alpd: brightness not restored: {e}"),
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{call, key, live_with};
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU8;

    static NOW: AtomicU8 = AtomicU8::new(80);
    /// One test at a time uses the fake screen.
    static ONE: Mutex<()> = Mutex::new(());

    fn laptop() -> Panel {
        Panel {
            get: || Some(NOW.load(Ordering::SeqCst)),
            set: |p| {
                NOW.store(p, Ordering::SeqCst);
                Ok(())
            },
            unsaved: AtomicBool::new(false),
        }
    }

    #[test]
    fn the_brightness_is_set_kept_and_comes_back_after_a_restart() {
        let _one = lock(&ONE);
        let l = live_with("bright", |l| l.panel = laptop());
        let (s, r) = call(&l, "POST", "display/brightness", r#"{"percent": 35}"#);
        assert_eq!((s, &r["brightness"]), (200, &json!(35)));
        assert_eq!(NOW.load(Ordering::SeqCst), 35);
        assert_eq!(
            alp_live::prefs::Prefs::load_from(&l.prefs_file).brightness,
            Some(35)
        );
        // The computer starts bright again; alpd brings the choice back.
        NOW.store(100, Ordering::SeqCst);
        l.restore_brightness();
        for _ in 0..2000 {
            if NOW.load(Ordering::SeqCst) == 35 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(NOW.load(Ordering::SeqCst), 35);
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    #[test]
    fn wrong_values_and_other_screens_are_refused() {
        let _one = lock(&ONE);
        let l = live_with("bright-bad", |l| l.panel = laptop());
        NOW.store(80, Ordering::SeqCst);
        for bad in [
            r#"{"percent": 0}"#,
            r#"{"percent": 9}"#,
            r#"{"percent": 101}"#,
            r#"{"percent": -5}"#,
            r#"{"percent": "50"}"#,
            r#"{"percent": 50.5}"#,
        ] {
            assert_eq!(
                key(&call(&l, "POST", "display/brightness", bad)),
                (400, Some("display.brightness")),
                "{bad}"
            );
        }
        assert_eq!(NOW.load(Ordering::SeqCst), 80, "nothing changed");
        assert_eq!(call(&l, "GET", "display/brightness", "").0, 405);
        // A computer whose screen is on a cable.
        let l = live_with("bright-desktop", |l| {
            l.panel = Panel {
                get: || None,
                set: |_| panic!("nothing to set"),
                unsaved: AtomicBool::new(false),
            }
        });
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "display/brightness",
                r#"{"percent": 50}"#
            )),
            (400, Some("display.no_brightness"))
        );
        l.restore_brightness();
    }
}
