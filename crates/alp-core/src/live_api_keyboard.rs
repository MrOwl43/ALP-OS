// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Time and language > Keyboard layouts (ADR 0059): the console
//! API around `alp_live::keyboard`.
//!
//! Adding a layout, or other switch keys, takes nothing away: it is applied
//! and kept at once. Taking a layout away could leave a person with a
//! password they can no longer type. So that change is only tried: it goes
//! back by itself after [`TRY`] unless `keyboard/keep` comes with the ALP-OS
//! Password, typed on the new layouts. A restart in between also goes back,
//! because only a kept change is stored.
//!
//! Routes behind the console sign-in: `GET keyboard`, `POST keyboard
//! {layouts, switch}`, `POST keyboard/keep {password}`, `POST
//! keyboard/revert`. `POST keyboard/next` also answers while the screen is
//! locked: it is where the password is typed. It does what the switch keys
//! do for anyone at the keyboard.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alp_live::fail::Fail;
use alp_live::keyboard::{self, Settings};
use alp_live::{archive, index};
use serde_json::{Value, json};

use super::{Live, PREFS_WRITE, body, lock, password_field};
use crate::console::{Request, Response};

/// How long a change waits for the password.
const TRY: Duration = Duration::from_secs(120);

static SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
struct Pending {
    serial: u64,
    new: Settings,
    until: Instant,
}

pub(super) struct Keyboard {
    /// A change waiting for the password. Held while the files change, so
    /// changes come one after the other.
    pending: Mutex<Option<Pending>>,
    dir: PathBuf,
    /// Lets cage read the layouts again (replaced in unit tests).
    reload: fn() -> Result<(), String>,
    /// Presses the switch keys (replaced in unit tests).
    next: fn(&Settings) -> Result<(), String>,
    wait: Duration,
    /// The rules were written but cage has not read them yet (a reload
    /// failed): the next [`Keyboard::apply`] reloads even when they match.
    owed: AtomicBool,
}

impl Keyboard {
    pub(super) fn new() -> Self {
        Self {
            pending: Mutex::new(None),
            dir: keyboard::XKB_DIR.into(),
            reload: keyboard::reload,
            next: keyboard::next,
            wait: TRY,
            owed: AtomicBool::new(false),
        }
    }

    #[cfg(test)]
    pub(super) fn for_test(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("alpd-xkb-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self {
            pending: Mutex::new(None),
            dir,
            reload: || Ok(()),
            next: |_| Ok(()),
            wait: Duration::from_millis(300),
            owed: AtomicBool::new(false),
        }
    }

    /// Gives cage `s`; nothing to do when it has it.
    fn apply(&self, s: &Settings) -> Result<(), Fail> {
        let failed = |e: String| {
            eprintln!("alpd: keyboard layouts not set: {e}");
            Fail::new(
                "keyboard.failed",
                "The keyboard layouts could not be changed. Please try again.",
            )
        };
        let changed = keyboard::write(&self.dir, s).map_err(|e| {
            // Part of it may be new already.
            self.owed.store(true, Ordering::SeqCst);
            failed(e.to_string())
        })?;
        if changed || self.owed.load(Ordering::SeqCst) {
            self.owed.store(true, Ordering::SeqCst);
            (self.reload)().map_err(failed)?;
            self.owed.store(false, Ordering::SeqCst);
        }
        Ok(())
    }
}

fn left(p: &Pending) -> u64 {
    p.until.saturating_duration_since(Instant::now()).as_secs()
}

fn no_pending() -> Fail {
    Fail::new(
        "keyboard.no_pending",
        "There is no keyboard change waiting.",
    )
}

impl Live {
    /// At start: the kept layouts, also after a change that was not kept.
    pub(super) fn restore_keyboard(&self) {
        // Only where the native screen's rules file is in use.
        if self.require_index && !Path::new("/usr/share/X11/xkb/rules/alp").exists() {
            return;
        }
        let _pending = lock(&self.keyboard.pending);
        let kept = lock(&self.prefs).keyboard.clone();
        if let Err(e) = self.keyboard.apply(&kept) {
            eprintln!("alpd: keyboard layouts not restored: {}", e.message);
        }
    }

    /// `state.keyboard`: what is in use now, and the seconds left of a try.
    pub(super) fn keyboard_state(&self) -> Value {
        let p = lock(&self.keyboard.pending);
        let mut v = match p.as_ref() {
            Some(p) => p.new.json(),
            None => lock(&self.prefs).keyboard.json(),
        };
        v["names"] = p
            .as_ref()
            .map_or_else(|| lock(&self.prefs).keyboard.clone(), |p| p.new.clone())
            .names_json();
        v["pending"] = p.as_ref().map(left).into();
        v
    }

    /// `GET keyboard`.
    pub(super) fn keyboard_choices(&self) -> Result<Response, Fail> {
        let mut v = self.keyboard_state();
        v["offered"] = keyboard::choices_json();
        v["most"] = keyboard::MOST.into();
        Ok(Response::json(200, &v))
    }

    fn keyboard_save(&self, s: &Settings) -> Result<(), Fail> {
        let not_saved = |e: String| {
            eprintln!("alpd: keyboard layouts not saved: {e}");
            Fail::new(
                "keyboard.not_saved",
                "The keyboard layouts were not saved. Please try again.",
            )
        };
        if self.require_index {
            archive::state_ready().map_err(not_saved)?;
        }
        let _write = lock(&PREFS_WRITE);
        let mut next = lock(&self.prefs).clone();
        next.keyboard = s.clone();
        next.save_to(&self.prefs_file).map_err(not_saved)?;
        *lock(&self.prefs) = next;
        Ok(())
    }

    /// `POST keyboard {layouts, switch}`.
    pub(super) fn keyboard_set(self: &Arc<Self>, req: &Request) -> Result<Response, Fail> {
        let new = Settings::from_json(&*body(req)?).map_err(|(k, m)| Fail::new(k, m))?;
        let mut pending = lock(&self.keyboard.pending);
        if pending.is_some() {
            return Err(Fail::new(
                "keyboard.busy",
                "Another keyboard change is waiting for your answer.",
            ));
        }
        let kept = lock(&self.prefs).keyboard.clone();
        if kept.only_adds(&new) {
            // Kept first: what cage has is then never more than what a
            // restart brings back.
            if new != kept {
                self.keyboard_save(&new)?;
            }
            self.keyboard.apply(&new)?;
            return Ok(Response::json(200, &json!({"try_seconds": null})));
        }
        if let Err(e) = self.keyboard.apply(&new) {
            let _ = self.keyboard.apply(&kept);
            return Err(e);
        }
        let serial = SERIAL.fetch_add(1, Ordering::SeqCst);
        *pending = Some(Pending {
            serial,
            new,
            until: Instant::now() + self.keyboard.wait,
        });
        drop(pending);
        eprintln!("alpd: keyboard layouts tried; waiting for the password");
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            // Ends with the answer: no thread stays behind for each try.
            super::sleep_while(me.keyboard.wait, || {
                lock(&me.keyboard.pending)
                    .as_ref()
                    .is_some_and(|p| p.serial == serial)
            });
            // A failed way back is tried again for a minute; after that the
            // change stays waiting (Undo stays offered), as for the network.
            for attempt in 0..12 {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_secs(5));
                }
                let mut p = lock(&me.keyboard.pending);
                if p.as_ref().is_none_or(|p| p.serial != serial) {
                    return;
                }
                if attempt == 0 {
                    eprintln!("alpd: keyboard layouts not kept; going back");
                }
                if me.keyboard_back(&mut p).is_ok() {
                    return;
                }
            }
        });
        Ok(Response::json(
            200,
            &json!({"try_seconds": self.keyboard.wait.as_secs()}),
        ))
    }

    /// Back to the kept layouts. The change is over only when cage has them:
    /// "undone" is never said while the tried layouts still are in use
    /// (audit K003-02).
    fn keyboard_back(&self, pending: &mut Option<Pending>) -> Result<(), Fail> {
        let kept = lock(&self.prefs).keyboard.clone();
        self.keyboard.apply(&kept)?;
        *pending = None;
        Ok(())
    }

    /// `POST keyboard/keep {password}`: the password, typed on the new
    /// layouts, shows that it still can be typed.
    pub(super) fn keyboard_keep(&self, req: &Request) -> Result<Response, Fail> {
        body(req)?;
        // The trial this answer is about: a later one is not confirmed by it.
        let serial = lock(&self.keyboard.pending)
            .as_ref()
            .ok_or_else(no_pending)?
            .serial;
        // As for the network settings: nothing to ask where there is none.
        if !self.require_index || (index::lock_state() != "setup" && index::protection() != "none")
        {
            // Not under the lock: checking a password takes a while, and
            // the way back must not wait for it.
            let pw = password_field(req)?;
            self.check_password(&pw)?;
        }
        let mut pending = lock(&self.keyboard.pending);
        let Some(trial) = pending.as_ref().filter(|p| p.serial == serial) else {
            return Err(no_pending());
        };
        let new = trial.new.clone();
        self.keyboard_save(&new)?;
        *pending = None;
        eprintln!("alpd: keyboard layouts kept");
        Ok(Response::json(200, &json!({})))
    }

    /// `POST keyboard/revert`: back at once.
    pub(super) fn keyboard_revert(&self, req: &Request) -> Result<Response, Fail> {
        body(req)?;
        let mut pending = lock(&self.keyboard.pending);
        if pending.is_none() {
            return Err(no_pending());
        }
        self.keyboard_back(&mut pending)?;
        Ok(Response::json(200, &json!({})))
    }

    /// `POST keyboard/next`: the next layout.
    pub(super) fn keyboard_next(&self, req: &Request) -> Result<Response, Fail> {
        body(req)?;
        let now = {
            let p = lock(&self.keyboard.pending);
            match p.as_ref() {
                Some(p) => p.new.clone(),
                None => lock(&self.prefs).keyboard.clone(),
            }
        };
        (self.keyboard.next)(&now).map_err(|e| {
            eprintln!("alpd: keyboard layout not switched: {e}");
            Fail::new(
                "keyboard.no_keyboard",
                "No keyboard is connected to this computer.",
            )
        })?;
        Ok(Response::json(200, &json!({})))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{call, key, live_with};
    use super::*;

    fn on_disk(l: &Live) -> Vec<&'static str> {
        alp_live::prefs::Prefs::load_from(&l.prefs_file)
            .keyboard
            .layouts
    }

    fn rules(l: &Live) -> String {
        std::fs::read_to_string(l.keyboard.dir.join("rules/alp")).unwrap_or_default()
    }

    const TWO: &str = r#"{"layouts": ["us", "il"], "switch": "alt_shift"}"#;

    #[test]
    fn adding_a_layout_needs_no_answer() {
        let l = live_with("kb-add", |_| {});
        let (s, r) = call(&l, "POST", "keyboard", TWO);
        assert_eq!((s, &r["try_seconds"]), (200, &Value::Null));
        assert_eq!(on_disk(&l), ["us", "il"]);
        assert!(rules(&l).contains("us+il:2"));
        let st = l.state(true);
        assert_eq!(st["keyboard"]["layouts"], json!(["us", "il"]));
        assert_eq!(st["keyboard"]["pending"], Value::Null);
        // The list to choose from.
        let (_, r) = call(&l, "GET", "keyboard", "");
        assert_eq!(r["offered"].as_array().unwrap().len(), 13);
        assert_eq!(r["most"], 3);
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    #[test]
    fn taking_one_away_stays_only_with_the_password() {
        let l = live_with("kb-keep", |l| l.keyboard.wait = Duration::from_secs(60));
        call(&l, "POST", "keyboard", TWO);
        let one = r#"{"layouts": ["de"], "switch": "alt_shift"}"#;
        let (s, r) = call(&l, "POST", "keyboard", one);
        assert_eq!((s, &r["try_seconds"]), (200, &json!(60)));
        assert!(rules(&l).contains("pc+de+"), "tried at once");
        assert_eq!(on_disk(&l), ["us", "il"], "not stored yet");
        assert_eq!(l.state(true)["keyboard"]["layouts"], json!(["de"]));
        assert_eq!(
            key(&call(&l, "POST", "keyboard", TWO)).1,
            Some("keyboard.busy")
        );
        // A password typed wrong keeps nothing and ends nothing.
        let wrong = call(
            &l,
            "POST",
            "keyboard/keep",
            r#"{"password": "right passzord"}"#,
        );
        assert_eq!(key(&wrong).1, Some("password.wrong"));
        assert_eq!(on_disk(&l), ["us", "il"]);
        assert_eq!(
            key(&call(&l, "POST", "keyboard/keep", "{}")).1,
            Some("request.json"),
            "no password, no keep"
        );
        let ok = call(
            &l,
            "POST",
            "keyboard/keep",
            r#"{"password": "right password"}"#,
        );
        assert_eq!(ok.0, 200);
        assert_eq!(on_disk(&l), ["de"]);
        assert_eq!(l.state(true)["keyboard"]["pending"], Value::Null);
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    /// Audit K003-02 and K003-03: a reload that failed is never "done".
    #[test]
    fn a_failed_reload_is_not_said_to_be_done() {
        static FAIL: AtomicBool = AtomicBool::new(false);
        let l = live_with("kb-flaky", |l| {
            l.keyboard.wait = Duration::from_secs(60);
            l.keyboard.reload = || match FAIL.load(Ordering::SeqCst) {
                true => Err("no cage".into()),
                false => Ok(()),
            };
        });
        FAIL.store(true, Ordering::SeqCst);
        for _ in 0..2 {
            assert_eq!(
                key(&call(&l, "POST", "keyboard", TWO)).1,
                Some("keyboard.failed")
            );
        }
        FAIL.store(false, Ordering::SeqCst);
        assert_eq!(call(&l, "POST", "keyboard", TWO).0, 200);
        let one = r#"{"layouts": ["de"], "switch": "alt_shift"}"#;
        assert_eq!(call(&l, "POST", "keyboard", one).0, 200);
        FAIL.store(true, Ordering::SeqCst);
        assert_eq!(
            key(&call(&l, "POST", "keyboard/revert", "{}")).1,
            Some("keyboard.failed")
        );
        assert_ne!(l.state(true)["keyboard"]["pending"], Value::Null);
        FAIL.store(false, Ordering::SeqCst);
        assert_eq!(call(&l, "POST", "keyboard/revert", "{}").0, 200);
        assert_eq!(l.state(true)["keyboard"]["layouts"], json!(["us", "il"]));
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    #[test]
    fn without_an_answer_it_goes_back_by_itself() {
        let l = live_with("kb-back", |_| {});
        call(&l, "POST", "keyboard", TWO);
        call(
            &l,
            "POST",
            "keyboard",
            r#"{"layouts": ["us"], "switch": "alt_shift"}"#,
        );
        assert!(!rules(&l).contains("il"));
        for _ in 0..1000 {
            if rules(&l).contains("il:2") {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(rules(&l).contains("us+il:2"));
        assert_eq!(l.state(true)["keyboard"]["layouts"], json!(["us", "il"]));
        assert_eq!(
            key(&call(
                &l,
                "POST",
                "keyboard/keep",
                r#"{"password": "right password"}"#
            ))
            .1,
            Some("keyboard.no_pending")
        );
        // Undo does the same at once.
        call(
            &l,
            "POST",
            "keyboard",
            r#"{"layouts": ["us"], "switch": "alt_shift"}"#,
        );
        assert_eq!(call(&l, "POST", "keyboard/revert", "{}").0, 200);
        assert!(rules(&l).contains("us+il:2"));
        assert_eq!(
            key(&call(&l, "POST", "keyboard/revert", "{}")).1,
            Some("keyboard.no_pending")
        );
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    #[test]
    fn a_restart_in_the_waiting_time_goes_back() {
        let l = live_with("kb-restart", |l| l.keyboard.wait = Duration::from_secs(60));
        call(&l, "POST", "keyboard", TWO);
        call(
            &l,
            "POST",
            "keyboard",
            r#"{"layouts": ["fr"], "switch": "alt_shift"}"#,
        );
        assert!(rules(&l).contains("pc+fr+"));
        // What alpd does at its next start.
        l.restore_keyboard();
        assert!(rules(&l).contains("us+il:2"));
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    #[test]
    fn wrong_lists_change_nothing() {
        let l = live_with("kb-bad", |_| {});
        for (b, k) in [
            (r#"{"layouts": ["il"]}"#, "keyboard.latin"),
            (r#"{"layouts": []}"#, "keyboard.none"),
            (r#"{"layouts": ["us", "x y"]}"#, "keyboard.layout"),
            (
                r#"{"layouts": ["us"], "switch": "caps"}"#,
                "keyboard.switch",
            ),
            (r#"{"layouts": ["us", "il", "ru", "fr"]}"#, "keyboard.most"),
        ] {
            assert_eq!(key(&call(&l, "POST", "keyboard", b)), (400, Some(k)));
        }
        assert_eq!(rules(&l), "");
    }

    #[test]
    fn the_button_works_on_the_lock_screen_and_nothing_else_does() {
        let l = live_with("kb-lock", |l| {
            l.keyboard.next = |s| {
                if s.layouts.len() == 2 {
                    Ok(())
                } else {
                    Err("wrong layouts".into())
                }
            }
        });
        call(&l, "POST", "keyboard", TWO);
        assert!(super::super::free_route("keyboard/next"));
        for p in ["keyboard", "keyboard/keep", "keyboard/revert", "prefs"] {
            assert!(!super::super::free_route(p), "{p}");
        }
        assert_eq!(call(&l, "POST", "keyboard/next", "{}").0, 200);
        assert_eq!(call(&l, "GET", "keyboard/next", "").0, 405);
        let _ = std::fs::remove_file(&l.prefs_file);
    }
}
