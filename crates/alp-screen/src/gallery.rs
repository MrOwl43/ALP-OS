// SPDX-License-Identifier: AGPL-3.0-or-later
//! The gallery view: the photo service's web pages in a locked embedded
//! viewer (ADR 0028 #5), the native twin of the web console's gallery frame.
//! It runs in the web window process (`alp-screen --web gallery`,
//! webproc.rs), never in the main screen: a WebKit fault ends only that
//! window (field report 0.2.86).
//!
//! - Only the gallery proxy's own origin is ever loaded
//!   (`model::gallery::allowed`); every other navigation, every new window
//!   and every download is refused.
//! - The view has no credential of the photo service. It carries only the
//!   console session cookie, in a throwaway (ephemeral) web session made
//!   for this window; nginx asks alpd with that cookie whether the console
//!   is signed in (`gallery/gate`) and adds the family key itself. Locking
//!   the console closes the window at once (the main screen stops it).
//! - One view per window: trying again loads the page again in the same
//!   view, it never makes a second one.
//! - No developer tools, no context menu.

use alp_screen::i18n::Texts;
use alp_screen::model::gallery;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::style::{self, Tone};
use webkit6::prelude::*;
use webkit6::{PolicyDecisionType, WebView};

/// The console session cookie (alpd `COOKIE`), scoped like alpd's.
const COOKIE: &str = "alp_console";

/// Seconds between automatic tries while the photo service is starting.
const RETRY_SECS: u32 = 5;
/// So often a page whose parts do not load is tried again by itself; then
/// only when the person asks.
const BROKEN_TRIES: u32 = 24;
/// After so long without a broken part the page was well: a new count.
const BROKEN_APART: std::time::Duration = std::time::Duration::from_secs(5 * 60);
/// How long a page may hang (WebKit's own word for it comes after 3 s)
/// before our page shows.
const HANG_SECS: u32 = 12;

/// What the fail page needs inside the web view's callbacks.
#[derive(Clone)]
struct Fail {
    holder: gtk4::Box,
    fail: gtk4::Box,
    line: gtk4::Label,
    title: gtk4::Label,
    spin: gtk4::Spinner,
    retry: gtk4::Button,
    texts: Rc<Texts>,
    opening: Rc<Cell<u64>>,
}

pub struct GalleryUi {
    pub page: gtk4::Box,
    holder: gtk4::Box,
    view: RefCell<Option<WebView>>,
    /// Our own page when the gallery does not answer (never WebKit's
    /// "Could not connect" page): what is wrong and a way to try again.
    fail: gtk4::Box,
    fail_line: gtk4::Label,
    fail_title: gtk4::Label,
    spin: gtk4::Spinner,
    retry: gtk4::Button,
    texts: Rc<Texts>,
    /// Opens the page, with its sign-in; once the view was opened.
    start: RefCell<Option<Rc<dyn Fn()>>>,
    /// Changes on every try: a pending automatic try from an older one
    /// does nothing.
    opening: Rc<Cell<u64>>,
    /// Draw without the graphics chip (after a crash).
    safe: bool,
}

impl GalleryUi {
    /// The way back is the top bar's Home button (main.rs).
    pub fn new(texts: &Rc<Texts>, safe: bool) -> Rc<Self> {
        let page = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        let holder = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .vexpand(true)
            .hexpand(true)
            .build();
        let fail_line = style::text(&texts.t("gallery.fail.slow"), &["lead"], true);
        let retry = style::button(
            "view-refresh-symbolic",
            &texts.t("gallery.retry"),
            &["pill", "suggested-action"],
        );
        retry.set_halign(gtk4::Align::Center);
        let fail_title = style::text(&texts.t("gallery.fail.title"), &["title-1"], true);
        let spin = gtk4::Spinner::builder()
            .spinning(true)
            .visible(false)
            .halign(gtk4::Align::Center)
            .build();
        let fail = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .vexpand(true)
            .visible(false)
            .build();
        fail.append(&style::scroll(&style::panel(
            &[
                style::hero("image-x-generic-symbolic", Tone::Blue).upcast_ref(),
                fail_title.upcast_ref(),
                fail_line.upcast_ref(),
                spin.upcast_ref(),
                retry.upcast_ref(),
            ],
            560,
        )));
        page.append(&holder);
        page.append(&fail);
        let ui = Rc::new(GalleryUi {
            page,
            holder,
            view: RefCell::new(None),
            fail,
            fail_line,
            fail_title,
            spin,
            retry: retry.clone(),
            texts: texts.clone(),
            start: RefCell::new(None),
            opening: Rc::new(Cell::new(0)),
            safe,
        });
        let u = Rc::downgrade(&ui);
        retry.connect_clicked(move |_| {
            if let Some(u) = u.upgrade() {
                u.again();
            }
        });
        ui
    }

    /// Ctrl+Alt+R: the page begins anew, also one that hangs.
    pub fn refresh(&self) {
        let view = self.view.borrow().clone();
        if let Some(v) = view {
            // The signal for it says that it was asked for.
            v.terminate_web_process();
        }
        self.again();
    }

    /// Loads the page again in the same view.
    fn again(&self) {
        self.opening.set(self.opening.get().wrapping_add(1));
        let (view, start) = (self.view.borrow().clone(), self.start.borrow().clone());
        if let (Some(v), Some(start)) = (view, start) {
            if !v.is_web_process_responsive() {
                v.terminate_web_process();
            }
            self.fail.set_visible(false);
            self.holder.set_visible(true);
            start();
        }
    }

    /// Shows our own page instead of the web view. When `again` is set
    /// (the service is starting or slow, not refused) it tries again by
    /// itself after a few seconds, as long as nothing else happened.
    fn show_fail(f: &Fail, key: &str, again: bool) {
        // The clock of the line before ends: it must not load again what
        // stopped since.
        f.opening.set(f.opening.get().wrapping_add(1));
        f.line.set_label(&f.texts.t(key));
        f.title.set_label(&f.texts.t(if again {
            "gallery.wait.title"
        } else if key == "gallery.stopped" {
            "gallery.stopped.title"
        } else {
            "gallery.fail.title"
        }));
        f.spin.set_visible(again);
        f.holder.set_visible(false);
        f.fail.set_visible(true);
        if !again {
            return;
        }
        let (opening, at, retry, fail) = (
            f.opening.clone(),
            f.opening.get(),
            f.retry.clone(),
            f.fail.clone(),
        );
        gtk4::glib::timeout_add_seconds_local_once(RETRY_SECS, move || {
            // Also out of sight: it is there once the person opens it.
            if opening.get() == at && fail.get_visible() {
                retry.emit_clicked();
            }
        });
    }

    /// Opens `url` (already checked) with the console session `token`.
    /// Once per window. `on_word`: what the page's own script says
    /// (`gallery.js`, one word); "broken" is ours.
    pub fn open(&self, url: &str, token: Option<&str>, on_word: impl Fn(&str) + 'static) {
        if self.view.borrow().is_some() || !gallery::allowed(url) {
            return;
        }
        self.fail.set_visible(false);
        self.holder.set_visible(true);
        // No session with "No password" (protection none): alpd's gate
        // lets the gallery in without one, so the page loads without the
        // cookie (0.2.85 field report: Photos stayed blank).
        let (view, session) = crate::webproc::locked_view(self.safe);
        let f = Fail {
            holder: self.holder.clone(),
            fail: self.fail.clone(),
            line: self.fail_line.clone(),
            title: self.fail_title.clone(),
            spin: self.spin.clone(),
            retry: self.retry.clone(),
            texts: self.texts.clone(),
            opening: self.opening.clone(),
        };
        if let Some(m) = view.user_content_manager() {
            m.register_script_message_handler("alp", None);
            let (f, broken) = (f.clone(), Cell::new((0, std::time::Instant::now())));
            m.connect_script_message_received(Some("alp"), move |_, v| {
                if !v.is_string() {
                    return;
                }
                let word = v.to_str();
                if word != "broken" {
                    return on_word(&word);
                }
                // A part of the page did not load: nearly always the photo
                // service was not there for a moment (field report 0.3.5).
                let (before, last) = broken.get();
                let n = if last.elapsed() < BROKEN_APART {
                    before + 1
                } else {
                    1
                };
                broken.set((n, std::time::Instant::now()));
                eprintln!("alp-screen --web gallery: a part of the page did not load");
                let again = n <= BROKEN_TRIES;
                let key = if again {
                    "gallery.wait.starting"
                } else {
                    "gallery.stopped"
                };
                Self::show_fail(&f, key, again);
            });
        }
        {
            let f = f.clone();
            view.connect_load_failed(move |_, _, _, e| {
                // Cancelled, or our own refusal of an error page in
                // decide_policy (which already chose what to show: a 401
                // must not turn into endless automatic tries).
                if e.matches(webkit6::NetworkError::Cancelled)
                    || e.matches(webkit6::PolicyError::FrameLoadInterruptedByPolicyChange)
                {
                    return false;
                }
                Self::show_fail(&f, "gallery.wait.slow", true);
                true
            });
        }
        {
            // The web process ended (a crash, or out of memory): our page
            // with Try again, never a blank or frozen view.
            let f = f.clone();
            view.connect_web_process_terminated(move |_, why| {
                if why == webkit6::WebProcessTerminationReason::TerminatedByApi {
                    // By us: it is loaded again at once.
                    return;
                }
                eprintln!("alp-screen --web gallery: the web process ended ({why:?})");
                Self::show_fail(&f, "gallery.stopped", false);
            });
        }
        {
            // It hangs, and with it the drawing of this whole window: after
            // a while it is ended and our page with Try again shows. It is
            // loaded again only when the person asks (owner, 2026-12-24).
            let f = f.clone();
            view.connect_is_web_process_responsive_notify(move |v| {
                if v.is_web_process_responsive() {
                    return;
                }
                let (f, v) = (f.clone(), v.downgrade());
                gtk4::glib::timeout_add_seconds_local_once(HANG_SECS, move || {
                    if let Some(v) = v.upgrade()
                        && !v.is_web_process_responsive()
                        && !f.fail.get_visible()
                    {
                        eprintln!(
                            "alp-screen --web gallery: the page does not answer; it is ended"
                        );
                        v.terminate_web_process();
                        Self::show_fail(&f, "gallery.stopped", false);
                    }
                });
            });
        }
        let after = f.clone();
        view.connect_decide_policy(move |_, decision, kind| {
            let uri = match kind {
                PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction => {
                    decision
                        .downcast_ref::<webkit6::NavigationPolicyDecision>()
                        .and_then(|d| d.navigation_action())
                        .and_then(|a| a.request())
                        .and_then(|r| r.uri())
                        .map(|u| u.to_string())
                }
                // A response is shown, never saved (downloads refused).
                PolicyDecisionType::Response => {
                    let d = decision.downcast_ref::<webkit6::ResponsePolicyDecision>();
                    let shown = d.is_some_and(|d| d.is_mime_type_supported());
                    // The page itself answered with an error (the photo
                    // service starting: 502; signed out: 401): our page.
                    let status = d
                        .filter(|d| d.is_main_frame_main_resource())
                        .and_then(|d| d.response())
                        .map_or(200, |r| r.status_code());
                    if status >= 400 {
                        let key = match status {
                            401 | 403 => "gallery.fail.blocked",
                            502..=504 => "gallery.wait.starting",
                            _ => "gallery.wait.slow",
                        };
                        // A page that is not there does not come by waiting.
                        let again = !matches!(status, 401 | 403 | 404 | 410);
                        let key = if matches!(status, 404 | 410) {
                            "gallery.fail.slow"
                        } else {
                            key
                        };
                        Self::show_fail(&f, key, again);
                        decision.ignore();
                        return true;
                    }
                    if !shown {
                        decision.ignore();
                        return true;
                    }
                    return false;
                }
                _ => None,
            };
            let ok = kind == PolicyDecisionType::NavigationAction
                && uri.as_deref().is_some_and(gallery::allowed);
            if ok {
                decision.use_();
            } else {
                decision.ignore();
            }
            true
        });
        let host = gallery::ORIGIN.trim_start_matches("http://");
        let domain = host.split(':').next().unwrap_or("127.0.0.1");
        let cookie = token.map(|token| {
            let mut c = webkit6::soup::Cookie::new(COOKIE, token, domain, "/api/", -1);
            c.set_http_only(true);
            c
        });
        let (v, u) = (view.downgrade(), url.to_string());
        let start: Rc<dyn Fn()> = Rc::new(move || {
            let Some(v) = v.upgrade() else { return };
            match (&cookie, session.cookie_manager()) {
                (Some(cookie), Some(cm)) => {
                    let (v, u, f) = (v.clone(), u.clone(), after.clone());
                    cm.add_cookie(cookie, None::<&gtk4::gio::Cancellable>, move |r| match r {
                        Ok(()) => v.load_uri(&u),
                        // Never a blank page: ours, which tries again.
                        Err(e) => {
                            eprintln!("alp-screen --web gallery: no sign-in: {e}");
                            Self::show_fail(&f, "gallery.wait.slow", true);
                        }
                    });
                }
                (Some(_), None) => {
                    eprintln!("alp-screen --web gallery: no place for the sign-in");
                    Self::show_fail(&after, "gallery.wait.slow", true);
                }
                (None, _) => v.load_uri(&u),
            }
        });
        *self.start.borrow_mut() = Some(start.clone());
        self.holder.append(&view);
        *self.view.borrow_mut() = Some(view);
        start();
    }
}
