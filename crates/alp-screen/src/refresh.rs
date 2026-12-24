// SPDX-License-Identifier: AGPL-3.0-or-later
//! Ctrl+Alt+R, and "Refresh now" in Settings > Display (demo 0.36): the
//! whole screen is drawn again and alpd is asked for its state, under a
//! short "Refreshing the screen..." veil; the archive is not touched. A
//! second press within 10 seconds asks whether to restart ALP-OS (only on
//! a signed-in screen, where Power works too).
//!
//! A screen that is frozen for good never sees the keys: then [`watchdog`]
//! ends it, and alp-screen.service starts it again.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use alp_screen::i18n::Texts;
use gtk4::glib;
use gtk4::prelude::*;

use crate::style::{self, Tone};

/// A second press within this long offers the restart.
const AGAIN: Duration = Duration::from_secs(10);
/// How long the veil stays (demo: 1.6 s).
const VEIL_MS: u64 = 1600;
/// How long the message under it stays.
const TOAST_SECS: u32 = 6;

type Hook = Rc<dyn Fn()>;

struct Refresh {
    texts: Rc<Texts>,
    over: gtk4::Overlay,
    veil: RefCell<Option<gtk4::Box>>,
    toast: RefCell<Option<gtk4::Label>>,
    last: Cell<Option<Instant>>,
    /// Asks alpd for its state again.
    reload: Hook,
    /// Restarts ALP-OS; `None` while it cannot (not signed in).
    restart: Rc<dyn Fn() -> Option<Hook>>,
}

thread_local! {
    static ME: RefCell<Option<Rc<Refresh>>> = const { RefCell::new(None) };
}

/// Over the whole window, once.
pub fn attach(
    texts: &Rc<Texts>,
    over: &gtk4::Overlay,
    reload: impl Fn() + 'static,
    restart: impl Fn() -> Option<Hook> + 'static,
) {
    let me = Rc::new(Refresh {
        texts: texts.clone(),
        over: over.clone(),
        veil: RefCell::new(None),
        toast: RefCell::new(None),
        last: Cell::new(None),
        reload: Rc::new(reload),
        restart: Rc::new(restart),
    });
    ME.set(Some(me));
}

/// The keys: Ctrl and Alt held, R, nothing else (Shift may be held: the
/// keyboard layout can need it).
pub fn keys(letter: Option<char>, ctrl: bool, alt: bool, other: bool) -> bool {
    ctrl && alt && !other && letter == Some('r')
}

/// Ctrl+Alt+R or "Refresh now".
pub fn press() {
    let Some(me) = ME.with_borrow(Clone::clone) else {
        return;
    };
    if me.veil.borrow().is_some() {
        return;
    }
    let again = me.last.get().is_some_and(|t| t.elapsed() < AGAIN);
    if again && let Some(restart) = (me.restart)() {
        me.last.set(None);
        me.ask(restart);
        return;
    }
    me.refresh();
}

impl Refresh {
    fn t(&self, k: &str) -> String {
        self.texts.t(k)
    }

    /// The veil with its box in the middle.
    fn veil(&self, parts: &[&gtk4::Widget]) -> gtk4::Box {
        self.close_toast();
        let b = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .css_classes(["refresh-box"])
            .build();
        for p in parts {
            if let Some(l) = p.downcast_ref::<gtk4::Label>() {
                l.set_wrap(true);
                l.set_max_width_chars(44);
            }
            b.append(*p);
        }
        let veil = gtk4::Box::builder()
            .css_classes(["refresh-veil"])
            .hexpand(true)
            .vexpand(true)
            .build();
        let center = gtk4::CenterBox::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .center_widget(&b)
            .build();
        veil.append(&center);
        self.over.add_overlay(&veil);
        *self.veil.borrow_mut() = Some(veil.clone());
        veil
    }

    fn close_veil(&self) {
        let veil = self.veil.borrow_mut().take();
        if let Some(v) = veil {
            self.over.remove_overlay(&v);
        }
    }

    fn close_toast(&self) {
        let toast = self.toast.borrow_mut().take();
        if let Some(t) = toast {
            self.over.remove_overlay(&t);
        }
    }

    fn refresh(self: &Rc<Self>) {
        let spin = gtk4::Spinner::builder()
            .spinning(true)
            .width_request(style::px(34))
            .height_request(style::px(34))
            .halign(gtk4::Align::Center)
            .build();
        let title = style::text(&self.t("refresh.busy"), &["title-2"], true);
        let line = style::text(&self.t("refresh.busy.d"), &["dim-label"], true);
        self.veil(&[spin.upcast_ref(), title.upcast_ref(), line.upcast_ref()]);
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(VEIL_MS), move || {
            me.close_veil();
            // Every widget measured and drawn again, and the newest state.
            if let Some(root) = me.over.root() {
                root.queue_resize();
                root.queue_draw();
            }
            (me.reload)();
            me.last.set(Some(Instant::now()));
            me.say(&me.t("refresh.done"));
        });
    }

    /// The short message at the bottom.
    fn say(self: &Rc<Self>, words: &str) {
        self.close_toast();
        let l = style::text(words, &["refresh-toast"], true);
        l.set_halign(gtk4::Align::Center);
        l.set_valign(gtk4::Align::End);
        l.set_can_target(false);
        l.set_accessible_role(gtk4::AccessibleRole::Alert);
        self.over.add_overlay(&l);
        *self.toast.borrow_mut() = Some(l.clone());
        let me = Rc::downgrade(self);
        glib::timeout_add_seconds_local_once(TOAST_SECS, move || {
            if let Some(me) = me.upgrade()
                && me.toast.borrow().as_ref() == Some(&l)
            {
                me.close_toast();
            }
        });
    }

    /// "Restart ALP-OS?" with Cancel and Restart now.
    fn ask(self: &Rc<Self>, restart: Hook) {
        let icon = style::glyph("alp:restart", Tone::Warn, 46);
        icon.set_halign(gtk4::Align::Center);
        let title = style::text(&self.t("refresh.ask"), &["title-2"], true);
        let line = style::text(&self.t("refresh.ask.d"), &["dim-label"], true);
        let cancel = gtk4::Button::builder()
            .label(self.t("common.cancel"))
            .css_classes(["pill"])
            .build();
        let go = gtk4::Button::builder()
            .label(self.t("refresh.ask.go"))
            .css_classes(["pill", "suggested-action"])
            .build();
        let acts = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::Center)
            .margin_top(style::px(10))
            .build();
        acts.append(&cancel);
        acts.append(&go);
        self.veil(&[
            icon.upcast_ref(),
            title.upcast_ref(),
            line.upcast_ref(),
            acts.upcast_ref(),
        ]);
        cancel.grab_focus();
        let me = Rc::downgrade(self);
        cancel.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.close_veil();
            }
        });
        let me = Rc::downgrade(self);
        go.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.close_veil();
            }
            restart();
        });
    }
}

/// Looks since the main loop last answered.
static MISSED: AtomicU32 = AtomicU32::new(0);

/// One more look without an answer; true at the ninth (45 s). Looks are
/// counted, not time: a computer that slept or stood still froze nothing.
fn frozen(missed: &AtomicU32) -> bool {
    missed.fetch_add(1, Ordering::Relaxed) + 1 >= 9
}

/// A frozen screen restarts by itself (owner decision 2026-12-23): the main
/// loop answers every 5 s, and after 45 s without an answer alp-screen ends
/// itself, cage with it, and systemd starts the unit again like after a
/// crash. Not `WatchdogSec=`: pam_systemd moves alp-screen out of the unit
/// into the session's scope, so systemd never counts its WATCHDOG=1 for the
/// unit and killed a healthy screen every 45 s (T-SCREEN-01, 2026-12-24).
pub fn watchdog() {
    static ON: AtomicBool = AtomicBool::new(false);
    if ON.swap(true, Ordering::Relaxed) {
        return;
    }
    glib::timeout_add_seconds_local(5, || {
        MISSED.store(0, Ordering::Relaxed);
        glib::ControlFlow::Continue
    });
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            if frozen(&MISSED) {
                eprintln!("alp-screen: the screen is frozen: starting it again");
                std::process::abort();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{frozen, keys};
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn frozen_only_after_45_s_without_an_answer() {
        let missed = AtomicU32::new(0);
        assert!((0..8).all(|_| !frozen(&missed)));
        missed.store(0, Ordering::Relaxed); // It answered.
        assert!((0..8).all(|_| !frozen(&missed)));
        assert!(frozen(&missed));
    }

    #[test]
    fn only_ctrl_alt_r() {
        assert!(keys(Some('r'), true, true, false));
        assert!(!keys(Some('r'), true, false, false));
        assert!(!keys(Some('r'), false, true, false));
        assert!(!keys(Some('r'), true, true, true));
        assert!(!keys(Some('t'), true, true, false));
        assert!(!keys(None, true, true, false));
    }
}
