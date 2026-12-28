// SPDX-License-Identifier: AGPL-3.0-or-later
//! The terminal window over the screen (ADR 0047): GNOME's terminal widget
//! (VTE) in a panel that floats over every page, with a title bar to drag
//! it, Hide and Close. cage shows each program full screen and cannot
//! move windows, so the panel lives inside the screen's own window.
//!
//! The shell is not started here. The screen makes the pseudo-terminal
//! (VTE), keeps its other end (`/dev/pts/N`) open itself until alpd has
//! started the shell on it, and sends `{password, pts: N}`; alpd checks
//! both and starts the shell's unit on that pty as `admin` (Ctrl+Alt+Shift+T)
//! or as the limited user (Settings > Terminal). When the shell ends (exit,
//! lock, an hour), VTE sees the end and the window closes; closing the
//! window ends the shell (its terminal goes away).

use std::cell::{Cell, RefCell};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::rc::Rc;
use std::time::{Duration, Instant};

use alp_screen::api::ApiError;
use alp_screen::termwindow::{self, Kind};
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::{Value, json};
use vte4::prelude::*;
use zeroize::Zeroizing;

use crate::dialogs::Ctx;
use crate::style;

/// `O_NOCTTY` (the same number on every Linux architecture the image has):
/// opening the pty must never make it this program's controlling terminal.
const O_NOCTTY: i32 = 0o400;

struct Session {
    term: vte4::Terminal,
    /// Since when it runs: alpd's answer, not the press.
    opened: Cell<Instant>,
    /// alpd answered the start with success.
    answered: Cell<bool>,
    /// alpd's state said the session runs.
    seen_on: Cell<bool>,
}

/// What the person asked for while an earlier start was not answered.
type Waiting = RefCell<Option<Zeroizing<String>>>;
type OnError = Rc<dyn Fn(&ApiError)>;

pub struct TermWin {
    ctx: Ctx,
    kind: Kind,
    root: gtk4::Box,
    body: gtk4::Box,
    overlay: RefCell<Option<gtk4::Overlay>>,
    session: RefCell<Option<Rc<Session>>>,
    /// alpd did not answer the last start yet: no other one meanwhile, or the
    /// answer would be taken for the new window's.
    starting: Cell<bool>,
    next: Waiting,
    pos: Cell<(i32, i32)>,
    placed: Cell<bool>,
    touched: Cell<bool>,
    on_started: RefCell<Option<Rc<dyn Fn()>>>,
    on_error: RefCell<Option<OnError>>,
}

impl TermWin {
    pub fn new(ctx: &Ctx, kind: Kind) -> Rc<Self> {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.add_css_class("term-window");
        if kind == Kind::Admin {
            root.add_css_class("term-admin");
        }
        root.set_halign(gtk4::Align::Start);
        root.set_valign(gtk4::Align::Start);
        root.set_visible(false);
        let head = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        head.add_css_class("term-head");
        let title = gtk4::Label::new(Some(ctx.t(kind.title_key()).as_str()));
        title.set_hexpand(true);
        title.set_xalign(0.0);
        let hide = style::button("go-down-symbolic", &ctx.t("term.hide"), &["flat"]);
        let close = style::button("window-close-symbolic", &ctx.t("term.close"), &["flat"]);
        head.append(&title);
        head.append(&hide);
        head.append(&close);
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        body.add_css_class("term-body");
        body.set_vexpand(true);
        root.append(&head);
        root.append(&body);
        let me = Rc::new(TermWin {
            ctx: ctx.clone(),
            kind,
            root: root.clone(),
            body,
            overlay: RefCell::new(None),
            session: RefCell::new(None),
            starting: Cell::new(false),
            next: RefCell::new(None),
            pos: Cell::new((0, 0)),
            placed: Cell::new(false),
            touched: Cell::new(false),
            on_started: RefCell::new(None),
            on_error: RefCell::new(None),
        });
        // Drag the title bar to move the window.
        {
            let drag = gtk4::GestureDrag::new();
            let from = Rc::new(Cell::new((0, 0)));
            let (m, f) = (Rc::downgrade(&me), from.clone());
            drag.connect_drag_begin(move |_, _, _| {
                if let Some(m) = m.upgrade() {
                    f.set(m.pos.get());
                }
            });
            let m = Rc::downgrade(&me);
            drag.connect_drag_update(move |_, dx, dy| {
                if let Some(m) = m.upgrade() {
                    let (x, y) = from.get();
                    m.move_to((x + dx as i32, y + dy as i32));
                }
            });
            head.add_controller(drag);
        }
        {
            let m = Rc::downgrade(&me);
            hide.connect_clicked(move |_| {
                if let Some(m) = m.upgrade() {
                    m.root.set_visible(false);
                }
            });
            let m = Rc::downgrade(&me);
            close.connect_clicked(move |_| {
                if let Some(m) = m.upgrade() {
                    m.close();
                }
            });
        }
        // Typing and clicks in the window are use of the screen (the photo
        // frame and the lock wait).
        {
            let key = gtk4::EventControllerKey::new();
            key.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let m = Rc::downgrade(&me);
            key.connect_key_pressed(move |_, _, _, _| {
                if let Some(m) = m.upgrade() {
                    m.touched.set(true);
                }
                glib::Propagation::Proceed
            });
            root.add_controller(key);
            let click = gtk4::GestureClick::new();
            click.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let m = Rc::downgrade(&me);
            click.connect_pressed(move |g, _, _, _| {
                g.set_state(gtk4::EventSequenceState::None);
                if let Some(m) = m.upgrade() {
                    m.touched.set(true);
                }
            });
            root.add_controller(click);
        }
        me
    }

    /// Puts the window over the screen (once, at start).
    pub fn attach(&self, overlay: &gtk4::Overlay) {
        overlay.add_overlay(&self.root);
        *self.overlay.borrow_mut() = Some(overlay.clone());
    }

    /// Runs once alpd started a session.
    pub fn on_started(&self, f: impl Fn() + 'static) {
        *self.on_started.borrow_mut() = Some(Rc::new(f));
    }

    /// Runs when alpd refused a start (the window is closed by then).
    pub fn on_error(&self, f: impl Fn(&ApiError) + 'static) {
        *self.on_error.borrow_mut() = Some(Rc::new(f));
    }

    /// A session is open (shown or hidden).
    pub fn is_open(&self) -> bool {
        self.session.borrow().is_some()
    }

    /// The person used the window since the last look.
    pub fn take_touched(&self) -> bool {
        self.touched.replace(false)
    }

    fn area(&self) -> (i32, i32) {
        self.overlay
            .borrow()
            .as_ref()
            .map_or((1280, 800), |o| (o.width().max(1), o.height().max(1)))
    }

    fn size(&self) -> (i32, i32) {
        let (w, h) = (self.root.width(), self.root.height());
        if w > 0 && h > 0 {
            (w, h)
        } else {
            termwindow::window_size(self.area())
        }
    }

    fn move_to(&self, want: (i32, i32)) {
        let p = termwindow::clamp_position(want, self.size(), self.area());
        self.root.set_margin_start(p.0);
        self.root.set_margin_top(p.1);
        self.pos.set(p);
    }

    /// Shows the window in front of everything and gives it the keyboard.
    pub fn show_front(&self) {
        let Some(o) = self.overlay.borrow().clone() else {
            return;
        };
        crate::quicklook::forget_full();
        if !self.placed.get() {
            let size = termwindow::window_size(self.area());
            self.root.set_size_request(size.0, size.1);
            self.move_to(termwindow::first_position(size, self.area()));
            self.placed.set(true);
        } else {
            // The screen may be smaller than when it was put there.
            let area = self.area();
            let size = termwindow::window_size(area);
            self.root.set_size_request(size.0, size.1);
            let p = termwindow::clamp_position(self.pos.get(), size, area);
            self.root.set_margin_start(p.0);
            self.root.set_margin_top(p.1);
            self.pos.set(p);
        }
        self.root.set_visible(true);
        // Last among the overlay's children: drawn on top.
        if self.root.next_sibling().is_some() {
            self.root.insert_before(&o, gtk4::Widget::NONE);
        }
        let session = self.session.borrow().clone();
        if let Some(s) = session {
            s.term.grab_focus();
        }
    }

    /// Opens a new session with this password (or shows the open one).
    pub fn open(self: &Rc<Self>, pw: Zeroizing<String>) {
        if self.is_open() {
            self.show_front();
            return;
        }
        if self.starting.get() {
            *self.next.borrow_mut() = Some(pw);
            return;
        }
        let Some((term, n, hold)) = self.new_terminal() else {
            self.refused(&ApiError {
                key: "term.fail".into(),
                message: String::new(),
                status: 0,
                retry_after: 0,
                index: None,
            });
            return;
        };
        self.body.append(&term);
        *self.session.borrow_mut() = Some(Rc::new(Session {
            term,
            opened: Cell::new(Instant::now()),
            answered: Cell::new(false),
            seen_on: Cell::new(false),
        }));
        self.show_front();
        let m = self.clone();
        self.starting.set(true);
        let route = self.kind.start_route();
        // The screen's own hold on `/dev/pts/N` lasts until alpd answered,
        // even when the window closes (or the person presses Close) while
        // the start is on its way (review S1): while it is open no other
        // program can be given pty number N, so the shell alpd starts on
        // `/dev/pts/N` is always on this window's pty, never on one another
        // user made in the meantime. It also keeps the window's side from
        // ending when a step of the unit opens and closes the pty before
        // the shell runs.
        self.ctx.run(
            move |c| c.post(route, &json!({"password": pw.as_str(), "pts": n})),
            move |r| {
                m.answer(r);
                drop(hold);
            },
        );
    }

    /// The terminal widget on a new pty, its number and the hold on it.
    fn new_terminal(self: &Rc<Self>) -> Option<(vte4::Terminal, u32, File)> {
        let pty = vte4::Pty::new_sync(vte4::PtyFlags::DEFAULT, gtk4::gio::Cancellable::NONE)
            .map_err(|e| eprintln!("alp-screen: terminal: no pty: {e}"))
            .ok()?;
        let fd = pty.fd().as_raw_fd();
        let n = std::fs::read_to_string(format!("/proc/self/fdinfo/{fd}"))
            .ok()
            .and_then(|t| termwindow::tty_index(&t))?;
        let hold = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(O_NOCTTY)
            .open(format!("/dev/pts/{n}"))
            .map_err(|e| eprintln!("alp-screen: terminal: pts {n}: {}", e.kind()))
            .ok()?;
        let term = vte4::Terminal::new();
        term.set_pty(Some(&pty));
        term.set_scrollback_lines(5000);
        term.set_hexpand(true);
        term.set_vexpand(true);
        let m = Rc::downgrade(self);
        // Never close the window inside VTE's own "eof" signal: dropping
        // the pty and the last reference to the terminal while VTE is still
        // in its read callback crashed the screen (SIGSEGV, CI run
        // 50203019872, when the archive's close ended the shell). The
        // window closes right after, from the main loop, and only if it
        // still shows this terminal.
        term.connect_eof(move |t| {
            let (m, t) = (m.clone(), t.downgrade());
            glib::idle_add_local_once(move || {
                if let (Some(m), Some(t)) = (m.upgrade(), t.upgrade()) {
                    m.ended(&t);
                }
            });
        });
        // Ctrl+Shift+C and Ctrl+Shift+V copy and paste, as in GNOME's
        // terminals (Ctrl+C stays the shell's interrupt).
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let t = term.downgrade();
        keys.connect_key_pressed(move |_, key, _, mods| {
            use gtk4::gdk::{Key, ModifierType as M};
            let Some(t) = t.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if mods.contains(M::CONTROL_MASK | M::SHIFT_MASK) {
                let k = key.to_lower();
                if k == Key::c {
                    t.copy_clipboard_format(vte4::Format::Text);
                    return glib::Propagation::Stop;
                }
                if k == Key::v {
                    t.paste_clipboard();
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        term.add_controller(keys);
        Some((term, n, hold))
    }

    fn answer(self: &Rc<Self>, r: Result<Value, ApiError>) {
        self.starting.set(false);
        let next = self.next.borrow_mut().take();
        match r {
            Ok(_) => {
                let s = self.session.borrow().clone();
                let Some(s) = s else {
                    // Closed meanwhile: end what alpd just started, then open
                    // the one asked for since.
                    let m = self.clone();
                    self.starting.set(next.is_some());
                    self.ctx.post(self.kind.stop_route(), json!({}), move |_| {
                        if let Some(pw) = next {
                            m.starting.set(false);
                            if m.ctx.open.get() {
                                m.open(pw);
                            }
                        }
                    });
                    return;
                };
                // The shell runs on the pty now (the unit is Type=exec); the
                // hold ends after this answer.
                s.opened.set(Instant::now());
                s.answered.set(true);
                let hook = self.on_started.borrow().clone();
                if let Some(f) = hook {
                    f();
                }
            }
            Err(e) if self.is_open() => {
                self.close_local();
                self.refused(&e);
            }
            // Closed meanwhile, and nothing started.
            Err(_) => {
                if let Some(pw) = next.filter(|_| self.ctx.open.get()) {
                    self.open(pw);
                }
            }
        }
    }

    fn refused(&self, e: &ApiError) {
        let hook = self.on_error.borrow().clone();
        match hook {
            Some(f) => f(e),
            None => self.ctx.fail(e),
        }
    }

    /// The shell ended (VTE saw the end of its terminal).
    fn ended(&self, term: &vte4::Terminal) {
        let shows = self
            .session
            .borrow()
            .as_ref()
            .is_some_and(|s| &s.term == term);
        if shows {
            self.close_local();
            self.ctx.post(self.kind.stop_route(), json!({}), |_| {});
        }
    }

    /// Close: ends the session on alpd and closes the window.
    pub fn close(&self) {
        if self.is_open() {
            self.ctx.post(self.kind.stop_route(), json!({}), |_| {});
        }
        self.close_local();
    }

    /// Closes the window here: the terminal widget goes, and with it the
    /// pty, which ends the shell. Never `set_pty(None)` while the shell
    /// runs: VTE 0.80.1 crashes in it (SIGSEGV), and the whole screen went
    /// away on Close or a lock (field logs 0.2.93 and 0.2.95).
    fn close_local(&self) {
        self.next.borrow_mut().take();
        let s = self.session.borrow_mut().take();
        if let Some(s) = s {
            self.body.remove(&s.term);
        }
        self.root.set_visible(false);
    }

    /// Follows alpd's state: a session alpd ended (lock, an hour, an alpd
    /// restart) closes the window even if VTE has not seen the end yet.
    pub fn follow(&self, state: &Value) {
        let s = self.session.borrow().clone();
        let Some(s) = s else {
            return;
        };
        if termwindow::running(state, self.kind) {
            s.seen_on.set(true);
            return;
        }
        let late = s.answered.get() && s.opened.get().elapsed() > Duration::from_secs(8);
        if termwindow::off(state, self.kind) && (s.seen_on.get() || late) {
            self.close_local();
        }
    }
}

/// Closing a terminal whose shell still runs (Close, a lock, a refused
/// start) ends its pty and not the screen. Called from the one test that
/// has a display (lockdown.rs).
#[cfg(test)]
pub fn closing_ends_the_pty(ctx: &Ctx) {
    let win = TermWin::new(ctx, Kind::Admin);
    let (term, n, hold) = win.new_terminal().unwrap();
    win.body.append(&term);
    *win.session.borrow_mut() = Some(Rc::new(Session {
        term,
        opened: Cell::new(Instant::now()),
        answered: Cell::new(true),
        seen_on: Cell::new(true),
    }));
    let pts = format!("/dev/pts/{n}");
    assert!(std::path::Path::new(&pts).exists());
    win.close();
    drop(hold);
    assert!(!win.is_open());
    assert!(!std::path::Path::new(&pts).exists(), "the pty stayed open");
}
