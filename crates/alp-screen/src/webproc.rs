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
//!   ends when the main screen stops it or ends (stdin closes). The
//!   gallery starts out of sight, and only goes out of sight when it is
//!   left ([`webview::Tell`]); locking stops it.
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
use alp_screen::webview::{self, Ended, Kind, Tell};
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

    pub fn running(&self) -> bool {
        !self.gone.get()
    }

    /// Shows or hides the gallery window. False: it does not listen.
    pub fn tell(&self, t: Tell) -> bool {
        // A few bytes: far below the pipe's buffer, so this never waits.
        !self.gone.get()
            && self.proc.stdin_pipe().is_some_and(|i| {
                i.write_all(t.line().as_bytes(), None::<&gio::Cancellable>)
                    .is_ok()
            })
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

/// Starts the web window for `url` (already checked by the caller); the
/// gallery's stays out of sight until [`WebChild::tell`]. `on_go` runs when
/// the person leaves the window (Home, Back and the others), and when it
/// stopped by itself (a crash). None when it could not start (logged).
pub fn start(
    kind: Kind,
    url: &str,
    session: Option<&str>,
    on_go: impl Fn(Ended) + 'static,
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
    let on_go = Rc::new(on_go);
    // Looks since its last word, and whether there was one.
    let silent = Rc::new(Cell::new((0u32, false)));
    let (stopped, gone, touched, left) = (
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new(false)),
    );
    if let Some(out) = proc.stdout_pipe() {
        let (st, go, l) = (stopped.clone(), on_go.clone(), left.clone());
        read_signs(
            out,
            touched.clone(),
            silent.clone(),
            Rc::new(move |to| {
                l.set(true);
                if !st.get() {
                    go(to);
                }
            }),
            String::new(),
        );
    }
    {
        let (p, st, g) = (proc.clone(), stopped.clone(), gone.clone());
        proc.wait_async(None::<&gio::Cancellable>, move |_| {
            g.set(true);
            if st.get() {
                return;
            }
            let exited = p.has_exited();
            let how = webview::ended(exited, if exited { p.exit_status() } else { 0 });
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
            // Said already ([`read_signs`]).
            if how == Ended::Stopped || !left.get() {
                on_go(how);
            }
        });
    }
    {
        let (p, g) = (proc.downgrade(), gone.clone());
        glib::timeout_add_seconds_local(1, move || {
            let Some(p) = p.upgrade().filter(|_| !g.get()) else {
                return glib::ControlFlow::Break;
            };
            let (n, spoke) = silent.get();
            silent.set((n + 1, spoke));
            if webview::frozen(n + 1, spoke) {
                eprintln!(
                    "alp-screen: the {} window does not move any more; it is ended",
                    kind.arg()
                );
                // Its end is told as any other that was not asked for.
                p.force_exit();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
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
/// pressed); it hides or exits after those. "alive" is only that.
fn read_signs(
    s: gio::InputStream,
    touched: Rc<Cell<bool>>,
    silent: Rc<Cell<(u32, bool)>>,
    go: Rc<dyn Fn(Ended)>,
    // The start of a word whose end is still to come.
    begun: String,
) {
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
            let mut text = begun;
            text.push_str(&String::from_utf8_lossy(&b));
            let whole = text.rfind('\n').map_or(0, |i| i + 1);
            let mut rest = text.split_off(whole);
            if rest.len() > 256 {
                // No word of ours is that long.
                rest.clear();
            }
            if let Some(to) = webview::goes_to(&text) {
                go(to);
            }
            if let Some(dark) = webview::look_said(&text)
                && let Some(f) = ON_LOOK.with(|o| o.borrow().clone())
            {
                f(dark);
            }
            silent.set((0, true));
            if webview::used(&text) {
                touched.set(true);
            }
            read_signs(s2, touched, silent, go, rest);
        },
    );
}

// ------------------------------------------------------- web window side

/// A locked view: a throwaway web session, no developer tools, no context
/// menu, no new windows, no downloads. Safe mode: no hardware
/// acceleration and no WebGL.
pub fn locked_view(safe: bool) -> (WebView, NetworkSession) {
    let session = NetworkSession::new_ephemeral();
    let mut memory = webkit6::MemoryPressureSettings::new();
    memory.set_memory_limit(webview::page_limit_mib(
        &std::fs::read_to_string("/proc/meminfo").unwrap_or_default(),
    ));
    // Off unless it is set: at the limit itself the page ends.
    memory.set_kill_threshold(1.0);
    let context = webkit6::WebContext::builder()
        .memory_pressure_settings(&memory)
        .build();
    let view = WebView::builder()
        .web_context(&context)
        .user_content_manager(&webkit6::UserContentManager::new())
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
    // When the memory is used up, this window and its web page end, not the
    // screen (cage and alp-screen have -500). WebKit's programs inherit it.
    if let Err(e) = std::fs::write(webview::OOM_FILE, webview::OOM_SCORE) {
        eprintln!("alp-screen --web: could not offer itself first when memory runs out: {e}");
    }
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
    let (tx, rx) = std::sync::mpsc::channel::<Tell>();
    std::thread::spawn(move || {
        let mut line = String::new();
        while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
            if let Some(t) = Tell::parse(&line) {
                let _ = tx.send(t);
                glib::MainContext::default().wakeup();
            }
            line.clear();
        }
        std::process::exit(0);
    });
    let app = adw::Application::builder()
        .application_id("org.alparchive.Screen.Web")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let once = Rc::new(RefCell::new(Some((url, session, rx))));
    app.connect_activate(move |app| {
        let first = once.borrow_mut().take();
        if let Some((url, session, rx)) = first {
            build(app, kind, safe, &url, session.as_deref(), rx);
        }
    });
    app.run_with_args::<&str>(&[])
}

thread_local! {
    /// The gallery's window: leaving it only takes it out of sight.
    static STAYS: RefCell<Option<glib::WeakRef<adw::ApplicationWindow>>> = const { RefCell::new(None) };
}

/// The person goes somewhere else (`word`): the gallery goes out of sight,
/// any other window ends.
fn leave(word: &str) {
    let win = STAYS.with(|s| s.borrow().as_ref().and_then(glib::WeakRef::upgrade));
    match win {
        Some(w) => {
            if !w.is_visible() {
                return;
            }
            w.set_visible(false);
            say(word);
        }
        None => {
            say(word);
            std::process::exit(0);
        }
    }
}

fn build(
    app: &adw::Application,
    kind: Kind,
    safe: bool,
    url: &str,
    session: Option<&str>,
    rx: std::sync::mpsc::Receiver<Tell>,
) {
    crate::prepare_look(&Arc::new(Client::default()));
    let texts = Rc::new(Texts::load(Path::new(i18n::DIR), "en"));
    crate::style::explain_with(&texts);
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
    back.connect_clicked(|_| leave("home"));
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
            // Secret folder and Upload in the page's own side menu
            // (gallery.js). Both open on the main screen: nothing of the
            // Secret folder ever reaches the photo service or this view.
            g.open(url, session, |word| {
                if matches!(word, "secret" | "upload" | "search") {
                    leave(word);
                }
            });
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
    let page = gallery.clone();
    // The gallery's state lives as long as the window.
    let bar_alive = full.clone();
    win.connect_close_request(move |_| {
        let _ = (&gallery, &bar_alive);
        glib::Propagation::Proceed
    });
    // The keys of the main screen: this window has them while it is in
    // front, and they did nothing here (owner report 0.3.5).
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, k, code, mods| {
        use gtk4::gdk::ModifierType as M;
        let held = |m: M| mods.contains(m);
        let other = mods.intersects(M::SUPER_MASK | M::HYPER_MASK | M::META_MASK);
        let (ctrl, alt) = (held(M::CONTROL_MASK), held(M::ALT_MASK));
        if crate::refresh::keys(k.to_lower().to_unicode(), ctrl, alt, other) {
            if let Some(g) = &page {
                g.refresh();
            }
            return glib::Propagation::Stop;
        }
        if alp_screen::set::maintenance_login_keys(k.name().as_deref(), code, ctrl, alt, other) {
            std::thread::spawn(|| {
                let c = Client::default();
                if let Err(e) = c.post("live/console/tty2", &serde_json::json!({})) {
                    eprintln!("alp-screen --web: the maintenance login (tty2): {}", e.key);
                }
            });
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.add_controller(keys);
    say(webview::ALIVE);
    glib::timeout_add_seconds_local(webview::BEAT_SECS, || {
        say(webview::ALIVE);
        glib::ControlFlow::Continue
    });
    win.fullscreen();
    crate::display::screenoff::guard(&win);
    let Some(tb) = full else {
        win.present();
        back.grab_focus();
        return;
    };
    STAYS.with(|s| *s.borrow_mut() = Some(win.downgrade()));
    glib::timeout_add_local(Duration::from_millis(30), move || {
        for t in rx.try_iter() {
            match t {
                Tell::Show { dark } => {
                    style::set_dark(dark);
                    tb.show_theme(&texts);
                    // Again each time: a window that was out of sight is
                    // a new one for the window manager.
                    win.unfullscreen();
                    win.fullscreen();
                    win.present();
                    tb.home.grab_focus();
                }
                Tell::Hide => win.set_visible(false),
            }
        }
        glib::ControlFlow::Continue
    });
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
    tb.home.connect_clicked(|_| leave("home"));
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
        b.connect_clicked(move |_| leave(p.word()));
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
            let (v, u, t, now) = (v.clone(), u.clone(), t.clone(), t.get());
            glib::timeout_add_local_once(Duration::from_secs(1), move || {
                // Loaded or stopped meanwhile: left alone.
                if t.get() == now {
                    v.load_uri(&u);
                }
            });
            true
        });
        let (w, t) = (wait.clone(), tries.clone());
        view.connect_load_changed(move |v, ev| {
            if ev == webkit6::LoadEvent::Committed {
                t.set(0);
                w.set_visible(false);
                v.set_visible(true);
            }
        });
        // Its web process stopped: our line, never a blank page. Back
        // closes the window; opening the Terminal again starts afresh.
        let (w, stopped) = (wait.clone(), texts.t("term.stopped"));
        view.connect_web_process_terminated(move |v, why| {
            eprintln!("alp-screen --web terminal: the web process ended ({why:?})");
            // Past every try: nothing loads over this line.
            tries.set(TERM_TRIES + 1);
            v.set_visible(false);
            w.set_label(&stopped);
            w.set_visible(true);
        });
    }
    view.load_uri(url);
    holder
}
