// SPDX-License-Identifier: AGPL-3.0-or-later
//! Photos and Terminal in their own window process (field report 0.2.86:
//! the second Photos, or the Terminal, took the whole screen down; why in
//! docs/research/screen-webview-crash.md, shared logic in
//! `alp_screen::webview`).
//!
//! - Main screen side ([`start`]): `alp-screen --web <kind>` is started
//!   with the address and the session on its stdin. cage shows its window
//!   on top; when it ends, the main window is shown again. Only one web
//!   window runs at a time (each owner stops its old one first), and it
//!   ends when the main screen stops it or ends (stdin closes).
//! - Web window side ([`main`]): one locked WebKit view (ADR 0028 #5),
//!   the top strip with Home (or Back), our own pages when the page does
//!   not answer or its web process stops.
//! - After a web window stopped by itself (not Home), the next one draws
//!   in the safe mode (`webview::SAFE_ENV`, no hardware acceleration, no
//!   WebGL) for as long as the screen runs.

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::io::{BufRead, Write as _};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alp_screen::api::Client;
use alp_screen::i18n::{self, Texts};
use alp_screen::webview::{self, Ended, Kind};
use gtk4::prelude::*;
use gtk4::{gio, glib};
use libadwaita as adw;
use webkit6::prelude::*;
use webkit6::{HardwareAccelerationPolicy, NetworkSession, WebView};

use crate::style;

/// The main screen's answer to the gallery's light/dark switch.
type OnLook = Rc<dyn Fn(bool)>;

thread_local! {
    /// A web window stopped by itself: the next ones draw in safe mode.
    static SAFE: Cell<bool> = const { Cell::new(false) };
    /// What the main screen does when the light/dark switch is pressed in
    /// the gallery window ([`set_on_look`]).
    static ON_LOOK: RefCell<Option<OnLook>> = const { RefCell::new(None) };
}

/// The main screen's answer to the gallery window's light/dark switch:
/// the same as its own switch (the look at once, then kept by alpd).
pub fn set_on_look(f: impl Fn(bool) + 'static) {
    ON_LOOK.with(|o| *o.borrow_mut() = Some(Rc::new(f)));
}

/// A running web window, seen from the main screen. Dropping it stops it.
pub struct WebChild {
    proc: gio::Subprocess,
    /// Set when the main screen stops it: its ending is then not reported.
    stopped: Rc<Cell<bool>>,
    /// Set when the process has ended.
    gone: Rc<Cell<bool>>,
    /// The person used the web window since the last look.
    touched: Rc<Cell<bool>>,
}

impl WebChild {
    pub fn take_touched(&self) -> bool {
        self.touched.replace(false)
    }
}

impl Drop for WebChild {
    fn drop(&mut self) {
        self.stopped.set(true);
        if !self.gone.get() {
            self.proc.force_exit();
        }
    }
}

/// Starts the web window for `url` (already checked by the caller).
/// `on_end` runs once when it ends by itself: Home (or Back) pressed, or
/// stopped (a crash). None when it could not start (logged).
pub fn start(
    kind: Kind,
    url: &str,
    session: Option<&str>,
    on_end: impl FnOnce(Ended) + 'static,
) -> Option<WebChild> {
    let data = zeroize::Zeroizing::new(webview::handoff(url, session)?);
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            eprintln!(
                "alp-screen: cannot find its own program for the {} window: {e}",
                kind.arg()
            );
            return None;
        }
    };
    let safe = SAFE.with(Cell::get);
    let l = gio::SubprocessLauncher::new(
        gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE,
    );
    // No session bus: pam_systemd names /run/user/<uid>/bus, which this
    // unit hides (ProtectHome=yes). WebKit then starts xdg-dbus-proxy in
    // its sandbox for that address, bubblewrap cannot find the path, and
    // WebKit ends the whole window with g_error ("Failed to fully launch
    // dbus-proxy", SIGTRAP; T-SCREEN-02, the 0.2.86 field crash). The
    // screen uses no session bus. The unit unsets it too.
    l.unsetenv("DBUS_SESSION_BUS_ADDRESS");
    if safe {
        for (k, v) in webview::SAFE_ENV {
            l.setenv(k, v, true);
        }
    }
    let mut argv: Vec<&OsStr> = vec![exe.as_os_str()];
    argv.extend(webview::child_args(kind, safe).into_iter().map(OsStr::new));
    let proc = match l.spawn(&argv) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("alp-screen: the {} window did not start: {e}", kind.arg());
            return None;
        }
    };
    // Two short lines: far below the pipe's buffer, so this never waits.
    let sent = proc
        .stdin_pipe()
        .map(|i| i.write_all(data.as_bytes(), None::<&gio::Cancellable>));
    if !matches!(sent, Some(Ok(_))) {
        eprintln!(
            "alp-screen: the {} window did not take its address",
            kind.arg()
        );
        proc.force_exit();
        return None;
    }
    let (stopped, gone, touched, home) = (
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new(None)),
    );
    if let Some(out) = proc.stdout_pipe() {
        read_signs(out, touched.clone(), home.clone());
    }
    {
        let (p, st, g) = (proc.clone(), stopped.clone(), gone.clone());
        proc.wait_async(None::<&gio::Cancellable>, move |_| {
            g.set(true);
            if st.get() {
                return;
            }
            let exited = p.has_exited();
            let how = home.get().unwrap_or_else(|| {
                webview::ended(exited, if exited { p.exit_status() } else { 0 })
            });
            if how == Ended::Stopped {
                let why = if exited {
                    format!("exit status {}", p.exit_status())
                } else if p.has_signaled() {
                    format!("signal {}", p.term_sig())
                } else {
                    "unknown".into()
                };
                eprintln!(
                    "alp-screen: the {} window stopped by itself ({why}); the main screen goes on, the next one draws in safe mode",
                    kind.arg()
                );
                SAFE.with(|s| s.set(true));
            }
            on_end(how);
        });
    }
    Some(WebChild {
        proc,
        stopped,
        gone,
        touched,
    })
}

/// Reads what the web window says on its stdout: "touch" (used), "home"
/// (Home pressed), "secret" (Secret folder pressed) or "upload" (Upload
/// pressed); it exits after those.
fn read_signs(s: gio::InputStream, touched: Rc<Cell<bool>>, home: Rc<Cell<Option<Ended>>>) {
    let s2 = s.clone();
    s.read_bytes_async(
        256,
        glib::Priority::DEFAULT,
        None::<&gio::Cancellable>,
        move |r| {
            let Ok(b) = r else { return };
            if b.is_empty() {
                return;
            }
            let text = String::from_utf8_lossy(&b);
            if let Some(to) = webview::goes_to(&text) {
                home.set(Some(to));
            }
            if let Some(dark) = webview::look_said(&text)
                && let Some(f) = ON_LOOK.with(|o| o.borrow().clone())
            {
                f(dark);
            }
            touched.set(true);
            read_signs(s2, touched, home);
        },
    );
}

// ------------------------------------------------------- web window side

/// A locked view: a throwaway web session, no developer tools, no context
/// menu, no new windows, no downloads. Safe mode: no hardware
/// acceleration and no WebGL.
pub fn locked_view(safe: bool) -> (WebView, NetworkSession) {
    let session = NetworkSession::new_ephemeral();
    let view = WebView::builder()
        .network_session(&session)
        .vexpand(true)
        .hexpand(true)
        .build();
    if let Some(s) = WebViewExt::settings(&view) {
        s.set_enable_developer_extras(false);
        if safe {
            s.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
            s.set_enable_webgl(false);
        }
    }
    view.connect_context_menu(|_, _, _| true);
    view.connect_create(|_, _| None);
    session.connect_download_started(|_, d| d.cancel());
    // No file picker: under the kiosk's window manager it opened nowhere
    // and the page waited for it for ever (QA 0.3.0 Immich #2, Upload).
    // Files come in through Files > Import.
    view.connect_run_file_chooser(|_, r| {
        r.cancel();
        true
    });
    (view, session)
}

/// Tells the main screen something on stdout (it only looks for words).
fn say(word: &str) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{word}");
    let _ = o.flush();
}

/// `alp-screen --web <kind> [--safe]`: the web window's program.
pub fn main(kind: Kind, safe: bool) -> glib::ExitCode {
    let mut url = String::new();
    let mut session = zeroize::Zeroizing::new(String::new());
    {
        let mut i = std::io::stdin().lock();
        if i.read_line(&mut url).is_err() || i.read_line(&mut session).is_err() {
            eprintln!("alp-screen --web: no address on stdin");
            return glib::ExitCode::from(2);
        }
    }
    let Some((url, session)) = webview::read_handoff(kind, &url, &session) else {
        eprintln!("alp-screen --web: the address is not one this window may show");
        return glib::ExitCode::from(2);
    };
    // The main screen ended or stopped us: stdin closes, the window ends.
    std::thread::spawn(|| {
        let mut sink = String::new();
        while std::io::stdin().read_line(&mut sink).is_ok_and(|n| n > 0) {
            sink.clear();
        }
        std::process::exit(0);
    });
    let app = adw::Application::builder()
        .application_id("org.alparchive.Screen.Web")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let once = Rc::new(RefCell::new(Some((url, session))));
    app.connect_activate(move |app| {
        if let Some((url, session)) = once.borrow_mut().take() {
            build(app, kind, safe, &url, session.as_deref());
        }
    });
    app.run_with_args::<&str>(&[])
}

fn build(app: &adw::Application, kind: Kind, safe: bool, url: &str, session: Option<&str>) {
    crate::prepare_look(&Arc::new(Client::default()));
    let texts = Rc::new(Texts::load(Path::new(i18n::DIR), "en"));
    let (icon, label, title) = match kind {
        Kind::Gallery => (
            "go-home-symbolic",
            texts.t("tray.home"),
            texts.t("bar.gallery"),
        ),
        Kind::Terminal => (
            "go-previous-symbolic",
            texts.t("common.back"),
            texts.t("set.term"),
        ),
    };
    let back = style::button(icon, &label, &["home-btn", "flat"]);
    back.connect_clicked(|_| {
        say("home");
        std::process::exit(0);
    });
    let start = gtk4::Box::builder().spacing(style::px(12)).build();
    start.append(&back);
    start.append(
        &gtk4::Label::builder()
            .label(title)
            .css_classes(["brand"])
            .build(),
    );
    let bar = gtk4::CenterBox::builder()
        .css_classes(["topbar"])
        .start_widget(&start)
        .build();
    // The gallery has the same top bar as every other page (owner,
    // 2026-12-23): its light/dark switch works here, the other buttons
    // close the window and do on the main screen what they always do.
    let full = (kind == Kind::Gallery).then(|| gallery_bar(&texts));
    if let Some(tb) = &full {
        let own = gtk4::Box::builder().spacing(style::px(6)).build();
        own.append(&secret_button(&texts));
        own.append(&upload_button(&texts));
        tb.add_end(&own);
    }
    let shell = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .build();
    match &full {
        Some(tb) => shell.append(&tb.root),
        None => shell.append(&bar),
    }
    let gallery = match kind {
        Kind::Gallery => {
            let g = crate::gallery::GalleryUi::new(&texts, safe);
            shell.append(&g.page);
            g.open(url, session);
            Some(g)
        }
        Kind::Terminal => {
            shell.append(&terminal_body(&texts, url, safe));
            None
        }
    };
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .content(&shell)
        .default_width(1280)
        .default_height(800)
        .css_classes(["alp"])
        .build();
    // The main screen's idle lock counts use of this window too.
    let last = Cell::new(None::<Instant>);
    let watch = gtk4::EventControllerLegacy::new();
    watch.connect_event(move |_, _| {
        if last
            .get()
            .is_none_or(|t| t.elapsed() > Duration::from_secs(15))
        {
            last.set(Some(Instant::now()));
            say("touch");
        }
        glib::Propagation::Proceed
    });
    win.add_controller(watch);
    // The gallery's state lives as long as the window.
    let bar_alive = full.clone();
    win.connect_close_request(move |_| {
        let _ = (&gallery, &bar_alive);
        glib::Propagation::Proceed
    });
    win.fullscreen();
    crate::display::screenoff::guard(&win);
    win.present();
    match &full {
        Some(tb) => {
            tb.home.grab_focus();
        }
        None => {
            back.grab_focus();
        }
    }
}

/// The Secret folder button at the gallery's top right (owner, 2026-12-22).
/// The folder opens on the main screen: nothing of it ever reaches the
/// photo service or this web view.
fn secret_button(texts: &Texts) -> gtk4::Button {
    let inside = gtk4::Box::builder().spacing(style::px(8)).build();
    inside.append(&style::glyph("alp:lockC", style::Tone::Violet, 18));
    inside.append(&gtk4::Label::new(Some(&texts.t("files3.secret"))));
    let b = gtk4::Button::builder()
        .child(&inside)
        .css_classes(["flat", "gallery-secret"])
        .valign(gtk4::Align::Center)
        .build();
    style::name(&b, &texts.t("files3.secret"));
    b.set_tooltip_text(Some(&texts.t("files3.secret.ask")));
    b.connect_clicked(|_| {
        say("secret");
        std::process::exit(0);
    });
    b
}

/// Upload at the gallery's top right (demo 0.36): Files' import page opens
/// on the main screen, where the person picks a camera, a phone or a
/// folder. The photo service's own Upload stays hidden (gallery.css).
fn upload_button(texts: &Texts) -> gtk4::Button {
    let b = style::button("alp:imp", &texts.t("gallery.upload"), &["suggested-action"]);
    b.set_valign(gtk4::Align::Center);
    b.set_tooltip_text(Some(&texts.t("gallery.upload.tip")));
    b.connect_clicked(|_| {
        say("upload");
        std::process::exit(0);
    });
    b
}

/// The main screen's top bar, in the gallery window: the state from alpd
/// every few seconds (clock, network, battery).
fn gallery_bar(texts: &Rc<Texts>) -> Rc<crate::topbar::TopBar> {
    use alp_screen::model::bar::Bar;
    use alp_screen::webview::BarPress;
    let tb = Rc::new(crate::topbar::TopBar::new(texts));
    tb.show(
        texts,
        &Bar::from_state(&serde_json::Value::Null),
        "gallery",
        true,
        false,
    );
    tb.home.connect_clicked(|_| {
        say("home");
        std::process::exit(0);
    });
    // alpd keeps the new look a moment later; until then its old answer
    // must not turn the switch back.
    let switched = Rc::new(Cell::new(None::<Instant>));
    {
        let (t, w, sw) = (texts.clone(), Rc::downgrade(&tb), switched.clone());
        tb.theme.connect_clicked(move |_| {
            sw.set(Some(Instant::now()));
            let on = !style::dark();
            style::set_dark(on);
            if let Some(tb) = w.upgrade() {
                tb.show_theme(&t);
            }
            say(if on { "look:dark" } else { "look:light" });
        });
    }
    for (b, p) in [
        (&tb.settings, BarPress::Settings),
        (&tb.power, BarPress::Power),
        (&tb.errors, BarPress::Bell),
        (&tb.net_btn, BarPress::Network),
        (&tb.battery_btn, BarPress::Battery),
        (&tb.clock_btn, BarPress::Clock),
    ] {
        b.connect_clicked(move |_| {
            say(p.word());
            std::process::exit(0);
        });
    }
    let (tx, rx) = std::sync::mpsc::channel::<serde_json::Value>();
    std::thread::spawn(move || {
        let c = Client::default();
        loop {
            if let Ok(w) = c.get("live/state")
                && tx.send(w).is_err()
            {
                return;
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    let (t, w) = (texts.clone(), Rc::downgrade(&tb));
    glib::timeout_add_local(Duration::from_millis(500), move || {
        let Some(tb) = w.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if let Some(s) = rx.try_iter().last() {
            // The look the main screen keeps (its switch, or this one's).
            if switched
                .get()
                .is_none_or(|t| t.elapsed() > Duration::from_secs(12))
            {
                style::set_dark(alp_screen::set::DisplayPrefs::from_state(&s).dark);
            }
            tb.show(&t, &Bar::from_state(&s), "gallery", true, false);
        }
        glib::ControlFlow::Continue
    });
    tb
}

/// Quiet retries (one a second) while the terminal's server starts.
const TERM_TRIES: u32 = 8;

/// The terminal page (as in Settings > Advanced before 0.2.87): the note
/// that everything typed is logged, our own line while its server starts
/// or when its web process stops, then the view.
fn terminal_body(texts: &Rc<Texts>, url: &str, safe: bool) -> gtk4::Box {
    let (view, _session) = locked_view(safe);
    view.connect_decide_policy(|_, decision, kind| {
        if kind != webkit6::PolicyDecisionType::NavigationAction {
            return false;
        }
        let uri = decision
            .downcast_ref::<webkit6::NavigationPolicyDecision>()
            .and_then(|d| d.navigation_action())
            .and_then(|a| a.request())
            .and_then(|r| r.uri())
            .map(|u| u.to_string());
        if uri.as_deref().is_some_and(alp_screen::set::terminal_url_ok) {
            decision.use_();
        } else {
            decision.ignore();
        }
        true
    });
    view.update_property(&[gtk4::accessible::Property::Label(&texts.t("set.term"))]);
    let holder = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .vexpand(true)
        .build();
    let note = style::Note::new("", &texts.t("term.logged"));
    note.root.set_margin_start(style::px(20));
    note.root.set_margin_end(style::px(20));
    note.root.set_margin_top(style::px(8));
    note.root.set_margin_bottom(style::px(8));
    holder.append(&note.root);
    let wait = style::text(&texts.t("term.starting"), &["lead"], true);
    wait.set_margin_top(style::px(40));
    wait.set_visible(false);
    holder.append(&wait);
    holder.append(&view);
    {
        let tries = Rc::new(Cell::new(0u32));
        let (w, t, u) = (wait.clone(), tries.clone(), url.to_string());
        let fail_text = texts.t("term.fail");
        view.connect_load_failed(move |v, _, _, e| {
            if e.matches(webkit6::NetworkError::Cancelled) {
                return false;
            }
            t.set(t.get() + 1);
            v.set_visible(false);
            w.set_visible(true);
            if t.get() > TERM_TRIES {
                w.set_label(&fail_text);
                return true;
            }
            let (v, u) = (v.clone(), u.clone());
            glib::timeout_add_local_once(Duration::from_secs(1), move || {
                v.load_uri(&u);
            });
            true
        });
        let w = wait.clone();
        view.connect_load_changed(move |v, ev| {
            if ev == webkit6::LoadEvent::Committed {
                w.set_visible(false);
                v.set_visible(true);
            }
        });
        // Its web process stopped: our line, never a blank page. Back
        // closes the window; opening the Terminal again starts afresh.
        let (w, stopped) = (wait.clone(), texts.t("term.stopped"));
        view.connect_web_process_terminated(move |v, why| {
            eprintln!("alp-screen --web terminal: the web process ended ({why:?})");
            v.set_visible(false);
            w.set_label(&stopped);
            w.set_visible(true);
        });
    }
    view.load_uri(url);
    holder
}
