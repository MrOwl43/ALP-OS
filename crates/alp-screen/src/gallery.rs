// SPDX-License-Identifier: AGPL-3.0-or-later
//! The gallery view: the photo service's web pages in a locked embedded
//! viewer (ADR 0028 #5), the native twin of the web console's gallery frame.
//!
//! - Only the gallery proxy's own origin is ever loaded
//!   (`model::gallery::allowed`); every other navigation, every new window
//!   and every download is refused.
//! - The view has no credential of the photo service. It carries only the
//!   console session cookie, in a throwaway (ephemeral) web session made
//!   for each opening; nginx asks alpd with that cookie whether the console
//!   is signed in (`gallery/gate`) and adds the family key itself. Locking
//!   the console closes the gallery at once.
//! - No developer tools, no context menu.

use alp_screen::api::Client;
use alp_screen::i18n::Texts;
use alp_screen::model::gallery;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::style::{self, Tone};
use webkit6::prelude::*;
use webkit6::{NetworkSession, PolicyDecisionType, WebView};

/// The console session cookie (alpd `COOKIE`), scoped like alpd's.
const COOKIE: &str = "alp_console";

pub struct GalleryUi {
    pub page: gtk4::Box,
    holder: gtk4::Box,
    view: RefCell<Option<WebView>>,
    /// Our own page when the gallery does not answer (never WebKit's
    /// "Could not connect" page): what is wrong and a way to try again.
    fail: gtk4::Box,
    fail_line: gtk4::Label,
    retry: gtk4::Button,
    texts: Rc<Texts>,
    last: RefCell<Option<(String, Arc<Client>)>>,
}

impl GalleryUi {
    /// The way back is the top bar's Home button (main.rs).
    pub fn new(texts: &Rc<Texts>) -> Rc<Self> {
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
        let fail = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .vexpand(true)
            .visible(false)
            .build();
        fail.append(&style::scroll(&style::panel(
            &[
                style::hero("image-x-generic-symbolic", Tone::Blue).upcast_ref(),
                style::text(&texts.t("gallery.fail.title"), &["title-1"], true).upcast_ref(),
                fail_line.upcast_ref(),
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
            retry: retry.clone(),
            texts: texts.clone(),
            last: RefCell::new(None),
        });
        let u = Rc::downgrade(&ui);
        retry.connect_clicked(move |_| {
            if let Some(u) = u.upgrade() {
                let last = u.last.borrow().clone();
                if let Some((url, c)) = last {
                    u.open(&url, &c);
                }
            }
        });
        ui
    }

    /// Shows our own page instead of the web view.
    fn show_fail(holder: &gtk4::Box, fail: &gtk4::Box, line: &gtk4::Label, text: &str) {
        line.set_label(text);
        holder.set_visible(false);
        fail.set_visible(true);
    }

    /// Opens `url` (already checked) with the console session `token`.
    pub fn open(&self, url: &str, client: &Arc<Client>) {
        self.close();
        *self.last.borrow_mut() = Some((url.to_string(), client.clone()));
        self.fail.set_visible(false);
        self.holder.set_visible(true);
        self.retry.grab_focus();
        if !gallery::allowed(url) {
            return;
        }
        // No session with "No password" (protection none): alpd's gate
        // lets the gallery in without one, so the page loads without the
        // cookie (0.2.85 field report: Photos stayed blank).
        let token = client.session();
        let session = NetworkSession::new_ephemeral();
        let view = WebView::builder()
            .network_session(&session)
            .vexpand(true)
            .hexpand(true)
            .build();
        if let Some(s) = WebViewExt::settings(&view) {
            s.set_enable_developer_extras(false);
        }
        view.connect_context_menu(|_, _, _| true);
        view.connect_create(|_, _| None);
        let texts = self.texts.clone();
        let (holder, fail, line) = (
            self.holder.clone(),
            self.fail.clone(),
            self.fail_line.clone(),
        );
        {
            let (holder, fail, line, texts) =
                (holder.clone(), fail.clone(), line.clone(), texts.clone());
            view.connect_load_failed(move |_, _, _, e| {
                if e.matches(webkit6::NetworkError::Cancelled) {
                    return false;
                }
                Self::show_fail(&holder, &fail, &line, &texts.t("gallery.fail.slow"));
                true
            });
        }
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
                            502..=504 => "gallery.fail.starting",
                            _ => "gallery.fail.slow",
                        };
                        Self::show_fail(&holder, &fail, &line, &texts.t(key));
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
        session.connect_download_started(|_, d| d.cancel());
        let host = gallery::ORIGIN.trim_start_matches("http://");
        let domain = host.split(':').next().unwrap_or("127.0.0.1");
        match (token, session.cookie_manager()) {
            (Some(token), Some(cm)) => {
                let mut cookie =
                    webkit6::soup::Cookie::new(COOKIE, token.as_str(), domain, "/api/", -1);
                cookie.set_http_only(true);
                let (v, u) = (view.clone(), url.to_string());
                cm.add_cookie(&cookie, None::<&gtk4::gio::Cancellable>, move |r| {
                    if r.is_ok() {
                        v.load_uri(&u);
                    }
                });
            }
            (Some(_), None) => return,
            (None, _) => view.load_uri(url),
        }
        self.holder.append(&view);
        *self.view.borrow_mut() = Some(view);
    }

    /// Drops the view and its web session (cookie included).
    pub fn close(&self) {
        if let Some(v) = self.view.borrow_mut().take() {
            v.try_close();
            self.holder.remove(&v);
        }
    }
}
