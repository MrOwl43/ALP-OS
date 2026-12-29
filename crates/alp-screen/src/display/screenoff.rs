// SPDX-License-Identifier: AGPL-3.0-or-later
//! The screen turns off when nobody uses the computer (ADR 0059): keeps
//! swayidle running with the time chosen in Settings > Power, and the row
//! for it. swayidle asks cage, which sees every key, click and movement,
//! also in the Photos window and while the screen is off; this program does
//! not get mouse movements then, so it could not wake the screen itself.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use alp_screen::screenoff as model;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

#[derive(Default)]
struct Runner {
    child: Option<Child>,
    secs: u64,
    guarded: bool,
    started: Option<Instant>,
}

thread_local! {
    /// One per program (the main screen; the web windows start none).
    static RUNNER: RefCell<Runner> = RefCell::new(Runner::default());
    static LAST_WAKE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Follows the state: starts, stops or restarts swayidle when the time
/// changed. Called with every state, also while the screen is locked.
pub fn follow(w: &Value, saver: bool) {
    let secs = model::seconds(w, saver);
    RUNNER.with(|r| {
        let mut r = r.borrow_mut();
        if !r.guarded
            && let Some(win) = gtk4::Window::toplevels()
                .item(0)
                .and_downcast::<gtk4::Window>()
        {
            guard(&win);
            r.guarded = true;
        }
        let had = r.child.is_some();
        let running = r
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        if had && !running {
            // It ended by itself, maybe while the screen was off: nothing
            // else would turn it on (the next one never saw it go off).
            r.child = None;
            wake();
        }
        if r.secs == secs && (running || secs == 0) {
            return;
        }
        if r.secs == secs
            && r.started
                .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
        {
            // It ended by itself: tried again once a minute at most.
            return;
        }
        if let Some(mut c) = r.child.take() {
            let _ = c.kill();
            let _ = c.wait();
            // The same: the new one does not know that the screen is off.
            wake();
        }
        r.secs = secs;
        if secs == 0 || std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return;
        }
        r.started = Some(Instant::now());
        match Command::new(model::SWAYIDLE)
            .args(model::args(secs))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
        {
            Ok(c) => r.child = Some(c),
            Err(e) => eprintln!("alp-screen: the screen will not turn off: {e}"),
        }
    });
}

fn is_off() -> bool {
    std::env::var_os("XDG_RUNTIME_DIR")
        .is_some_and(|d| PathBuf::from(d).join(model::OFF_LIST).exists())
}

/// Turns the screen on when it is off, without waiting for it. swayidle does
/// it too; the helper runs one at a time and does nothing when it is on.
fn wake() {
    if !is_off() {
        return;
    }
    LAST_WAKE.with(|l| l.set(Some(Instant::now())));
    std::thread::spawn(|| {
        if let Err(e) = Command::new(model::HELPER)
            .arg("on")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
        {
            eprintln!("alp-screen: the screen could not be turned on: {e}");
        }
    });
}

/// Is the screen off? Then this key or click also turns it on.
fn woke() -> bool {
    let off = is_off();
    if off && model::wake_due(LAST_WAKE.with(Cell::get).map(|t| t.elapsed())) {
        wake();
    }
    off
}

/// The key or click that wakes the screen does nothing else in `win`:
/// nobody could see what it would have pressed.
pub fn guard(win: &impl IsA<gtk4::Widget>) {
    let key = gtk4::EventControllerKey::new();
    key.set_propagation_phase(gtk4::PropagationPhase::Capture);
    key.connect_key_pressed(|_, _, _, _| {
        if woke() {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    win.add_controller(key);
    let click = gtk4::GestureClick::builder().button(0).build();
    click.set_propagation_phase(gtk4::PropagationPhase::Capture);
    click.connect_pressed(|g, _, _, _| {
        g.set_state(if woke() {
            gtk4::EventSequenceState::Claimed
        } else {
            gtk4::EventSequenceState::Denied
        });
    });
    win.add_controller(click);
}

/// "Turn the screen off after" for Settings > Power.
pub struct OffRow {
    ctx: Ctx,
    pub row: adw::ComboRow,
    last: RefCell<Option<(u64, bool)>>,
    quiet: Cell<bool>,
}

impl OffRow {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let names: Vec<String> = model::CHOICES
            .iter()
            .map(|s| match s {
                0 => ctx.t("scroff.never"),
                s => ctx.fill("scroff.min", &[("n", &(s / 60).to_string())]),
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let row = adw::ComboRow::builder()
            .title(ctx.t("scroff.title"))
            .subtitle(ctx.t("scroff.d"))
            .model(&gtk4::StringList::new(&names))
            .visible(false)
            .build();
        crate::style::as_select(&row);
        row.add_prefix(&style::chip("alp:moon", Tone::Violet, 20));
        style::row_more(&row);
        let u = Rc::new(OffRow {
            ctx: ctx.clone(),
            row,
            last: RefCell::new(None),
            quiet: Cell::new(false),
        });
        let weak = Rc::downgrade(&u);
        u.row.connect_selected_notify(move |r| {
            let Some(v) = weak.upgrade().filter(|v| !v.quiet.get()) else {
                return;
            };
            let Some(secs) = model::CHOICES.get(r.selected() as usize).copied() else {
                return;
            };
            let v2 = v.clone();
            v.ctx.post(
                "live/prefs",
                json!({ "screen_off_seconds": secs }),
                move |res| {
                    if let Err(e) = res {
                        // Back to what alpd has.
                        let last = v2.last.borrow_mut().take();
                        if let Some((s, _)) = last {
                            v2.pick(s);
                        }
                        v2.ctx.fail(&e);
                    }
                    v2.ctx.refresh();
                },
            );
        });
        u
    }

    fn pick(&self, secs: u64) {
        self.quiet.set(true);
        self.row.set_selected(model::index(secs) as u32);
        self.quiet.set(false);
    }

    pub fn update(&self, w: &Value) {
        self.row.set_visible(model::offered(w));
        let now = (model::chosen(w), self.ctx.local.get().saver);
        if *self.last.borrow() == Some(now) {
            return;
        }
        *self.last.borrow_mut() = Some(now);
        self.pick(now.0);
        self.row.set_subtitle(
            &self
                .ctx
                .t(if now.1 { "scroff.d.frame" } else { "scroff.d" }),
        );
    }
}
