// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Sound (ADR 0059): the console API around `alp_live::sound`.
//!
//! Routes, all behind the console sign-in: `POST sound {volume}` (0 to
//! 100), `POST sound {output}` (an id from `state.sound.outputs`) and `POST
//! sound/test`. `state.sound` is null where no sound system runs (no sound
//! card).
//!
//! PipeWire remembers nothing itself. A thread here follows it and sets the
//! kept volume and output again: at its start, on every other output, and
//! when the kept output is plugged in again. What is plugged in new plays at
//! once, as people expect; the kept output does not take it back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alp_live::archive;
use alp_live::fail::Fail;
use alp_live::sound::{self, Output, Sound};
use serde_json::{Value, json};

use super::{Live, PREFS_WRITE, body, lock};
use crate::console::{Request, Response};

/// The sound system (replaced in unit tests).
pub(super) struct Speakers {
    now: Mutex<Option<Sound>>,
    /// One change at a time.
    turn: Mutex<()>,
    /// What is kept is not on the stick yet: saved with the next change,
    /// also when that is the same one.
    unsaved: AtomicBool,
    set: fn(u8) -> Result<(), String>,
    choose: fn(&Output) -> Result<(), String>,
    test: fn() -> Result<(), String>,
}

impl Speakers {
    pub(super) fn new() -> Self {
        Self {
            now: Mutex::new(None),
            turn: Mutex::new(()),
            unsaved: AtomicBool::new(false),
            set: sound::set_volume,
            choose: sound::choose,
            test: sound::test,
        }
    }
}

/// What to set again after a change.
#[derive(Debug, PartialEq)]
enum Again<'a> {
    Nothing,
    Output(&'a Output),
    Volume,
}

fn again<'a>(
    before: Option<&Sound>,
    now: &'a Sound,
    volume: u8,
    output: Option<&str>,
) -> Again<'a> {
    // Between two outputs, for a moment.
    let Some(plays) = &now.output else {
        return Again::Nothing;
    };
    let there =
        |s: Option<&Sound>, id: &str| s.is_some_and(|s| s.outputs.iter().any(|o| o.id == id));
    if let Some(id) = output
        && id != plays
        && !there(before, id)
        && let Some(o) = now.outputs.iter().find(|o| o.id == id)
    {
        return Again::Output(o);
    }
    if before.and_then(|s| s.output.as_ref()) != Some(plays) && now.volume != Some(volume) {
        return Again::Volume;
    }
    Again::Nothing
}

fn none() -> Fail {
    Fail::new(
        "sound.none",
        "Nothing that plays sound is connected to this computer.",
    )
}

fn failed(e: &str) -> Fail {
    eprintln!("alpd: sound: {e}");
    Fail::new("sound.failed", "The sound did not take this setting.")
}

impl Live {
    pub(super) fn sound_state(&self) -> Value {
        lock(&self.speakers.now)
            .as_ref()
            .map_or(Value::Null, Sound::json)
    }

    /// `POST sound {volume?, output?}`.
    pub(super) fn sound_set(&self, req: &Request) -> Result<Response, Fail> {
        let b = body(req)?;
        let _turn = lock(&self.speakers.turn);
        let now = lock(&self.speakers.now).clone().ok_or_else(none)?;
        let volume = match &b["volume"] {
            Value::Null => None,
            v => Some(v.as_u64().and_then(sound::volume_ok).ok_or_else(|| {
                Fail::new("sound.volume", "The volume must be from 0 to 100 percent.")
            })?),
        };
        let output = match &b["output"] {
            Value::Null => None,
            v => Some(
                v.as_str()
                    .and_then(|id| now.outputs.iter().find(|o| o.id == id))
                    .ok_or_else(|| Fail::new("sound.output", "This is not connected any more."))?,
            ),
        };
        if now.outputs.is_empty() || (volume.is_none() && output.is_none()) {
            return Err(none());
        }
        if let Some(o) = output {
            (self.speakers.choose)(o).map_err(|e| failed(&e))?;
        }
        // The output plays already when the volume is refused: it is kept
        // like that, and the refusal told after it (audit K004-06).
        let refused = volume.and_then(|v| (self.speakers.set)(v).err());
        let volume = volume.filter(|_| refused.is_none());
        if let Some(v) = volume
            && let Some(s) = lock(&self.speakers.now).as_mut()
        {
            s.volume = Some(v);
        }
        let _write = lock(&PREFS_WRITE);
        let now = lock(&self.prefs).clone();
        let mut next = now.clone();
        if let Some(o) = output {
            next.sound_output = Some(o.id.clone());
        }
        if let Some(v) = volume {
            next.volume = v;
        }
        if next != now || self.speakers.unsaved.load(Ordering::SeqCst) {
            // It plays so already; a stick that cannot be written now only
            // means that the next start does not know it.
            let mut saved = false;
            if self.require_index && archive::state_ready().is_err() {
                eprintln!("alpd: sound not kept (the stick's storage is not ready)");
            } else if let Err(e) = next.save_to(&self.prefs_file) {
                eprintln!("alpd: prefs not saved: {e}");
            } else {
                saved = true;
            }
            self.speakers.unsaved.store(!saved, Ordering::SeqCst);
            *lock(&self.prefs) = next;
        }
        match refused {
            Some(e) => Err(failed(&e)),
            None => Ok(Response::json(200, &json!({}))),
        }
    }

    /// `POST sound/test`: answers when the sound has ended.
    pub(super) fn sound_test(&self, req: &Request) -> Result<Response, Fail> {
        body(req)?;
        // After a change that is being made, never instead of it (audit
        // K004-10). The button waits for the answer, so none pile up.
        let _turn = lock(&self.speakers.turn);
        if lock(&self.speakers.now)
            .as_ref()
            .is_none_or(|s| s.outputs.is_empty())
        {
            return Err(none());
        }
        (self.speakers.test)().map_err(|e| failed(&e))?;
        Ok(Response::json(200, &json!({})))
    }

    fn sound_changed(&self, s: Sound) {
        let before = lock(&self.speakers.now).replace(s.clone());
        if before.as_ref() == Some(&s) {
            return;
        }
        // A device that was just plugged in may not take it yet (audit
        // K004-07).
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(1));
            }
            // Never against a change somebody makes now, and with what is
            // kept after it (audit K004-04).
            let _turn = lock(&self.speakers.turn);
            let Some(now) = lock(&self.speakers.now).clone() else {
                return;
            };
            let (volume, output) = {
                let p = lock(&self.prefs);
                (p.volume, p.sound_output.clone())
            };
            let r = match again(before.as_ref(), &now, volume, output.as_deref()) {
                Again::Nothing => return,
                Again::Output(o) => (self.speakers.choose)(o),
                Again::Volume => (self.speakers.set)(volume),
            };
            match r {
                Ok(()) => return,
                Err(e) => eprintln!("alpd: sound not set again: {e}"),
            }
        }
    }

    /// Follows PipeWire for as long as alpd runs. Without a sound card it
    /// never starts, and this only looks for its folder now and then.
    pub(super) fn watch_sound(self: &Arc<Self>) {
        if !sound::supported() {
            return;
        }
        let me = Arc::clone(self);
        std::thread::spawn(move || {
            loop {
                if let Ok(mut c) = sound::Changes::follow() {
                    while let Some(s) = c.wait() {
                        me.sound_changed(s);
                    }
                    *lock(&me.speakers.now) = None;
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{call, live_with};
    use super::*;
    use std::sync::atomic::AtomicU8;

    const LAPTOP: &str = include_str!("../../alp-live/tests/data/sound-laptop.json");
    const SPEAKER: &str = "alsa_card.pci|speaker-out";
    const USB: &str = "alsa_card.usb|analog-output";

    static SET: AtomicU8 = AtomicU8::new(255);
    static CHOSEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static ONE: Mutex<()> = Mutex::new(());

    fn fake() -> Speakers {
        Speakers {
            now: Mutex::new(Some(sound::parse(LAPTOP).unwrap())),
            turn: Mutex::new(()),
            unsaved: AtomicBool::new(false),
            set: |v| {
                SET.store(v, Ordering::SeqCst);
                Ok(())
            },
            choose: |o| {
                lock(&CHOSEN).push(o.id.clone());
                Ok(())
            },
            test: || Ok(()),
        }
    }

    #[test]
    fn the_volume_and_the_output_are_set_and_kept() {
        let _one = lock(&ONE);
        lock(&CHOSEN).clear();
        let l = live_with("sound", |l| l.speakers = fake());
        let (s, _) = call(&l, "POST", "sound", r#"{"volume": 25}"#);
        assert_eq!((s, SET.load(Ordering::SeqCst)), (200, 25));
        assert_eq!(l.sound_state()["volume"], 25);
        let (s, _) = call(&l, "POST", "sound", &json!({ "output": USB }).to_string());
        assert_eq!((s, lock(&CHOSEN).as_slice()), (200, &[USB.to_string()][..]));
        let p = alp_live::prefs::Prefs::load_from(&l.prefs_file);
        assert_eq!((p.volume, p.sound_output.as_deref()), (25, Some(USB)));
        assert_eq!(call(&l, "POST", "sound/test", "{}").0, 200);
        let _ = std::fs::remove_file(&l.prefs_file);
    }

    #[test]
    fn only_what_is_connected_and_only_percentages() {
        let _one = lock(&ONE);
        lock(&CHOSEN).clear();
        SET.store(255, Ordering::SeqCst);
        let l = live_with("sound-bad", |l| l.speakers = fake());
        for (b, key) in [
            (r#"{"volume": 101}"#, "sound.volume"),
            (r#"{"volume": -1}"#, "sound.volume"),
            (r#"{"volume": "50"}"#, "sound.volume"),
            (r#"{"output": "45; reboot"}"#, "sound.output"),
            // The headphone socket is empty.
            (
                r#"{"output": "alsa_card.pci|headphones-out"}"#,
                "sound.output",
            ),
            (r#"{"output": 45}"#, "sound.output"),
            // One wrong half: nothing happens.
            (r#"{"volume": 50, "output": "x"}"#, "sound.output"),
            ("{}", "sound.none"),
        ] {
            let (s, r) = call(&l, "POST", "sound", b);
            assert!(s >= 400, "{b}");
            assert_eq!(r["error"]["key"], key, "{b}");
        }
        assert_eq!(SET.load(Ordering::SeqCst), 255);
        assert!(lock(&CHOSEN).is_empty());
        *lock(&l.speakers.now) = None;
        for r in ["sound", "sound/test"] {
            let (_, r) = call(&l, "POST", r, r#"{"volume": 50}"#);
            assert_eq!(r["error"]["key"], "sound.none");
        }
        assert_eq!(l.sound_state(), Value::Null);
    }

    #[test]
    fn what_was_kept_comes_back_at_the_right_moments() {
        let s = sound::parse(LAPTOP).unwrap();
        let mut without = s.clone();
        without.outputs.retain(|o| o.id != USB);
        // The start: the kept output first, then its volume.
        assert!(matches!(again(None, &s, 60, Some(USB)), Again::Output(o) if o.id == USB));
        assert_eq!(again(None, &s, 30, Some(SPEAKER)), Again::Volume);
        assert_eq!(again(None, &s, 60, None), Again::Nothing);
        // Plugged in again.
        assert!(matches!(
            again(Some(&without), &s, 60, Some(USB)),
            Again::Output(_)
        ));
        // The person kept the speakers and plugs headphones in: those play.
        let mut plugged = s.clone();
        plugged.output = Some(USB.into());
        plugged.volume = Some(80);
        assert_eq!(
            again(Some(&without), &plugged, 60, Some(SPEAKER)),
            Again::Volume
        );
        // Settled: nothing more, whatever others do to the volume.
        assert_eq!(
            again(Some(&plugged), &plugged, 60, Some(SPEAKER)),
            Again::Nothing
        );
        // Between two outputs.
        let mut none = s.clone();
        none.output = None;
        assert_eq!(again(None, &none, 60, Some(USB)), Again::Nothing);
    }
}
