// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Photos page of the main screen. The gallery itself runs in its own
//! window process (webproc.rs, gallery.rs), started out of sight right after
//! signing in and kept until the console locks, so opening it only changes
//! the window (owner, 2026-12-24). This page is what lies under it:
//! "Opening your photos…" for the moment it takes, and our own page with Try
//! again when it stopped by itself (field report 0.2.86: a WebKit fault
//! used to take the whole screen down). The way back is the top bar's
//! Home button (main.rs) or the gallery window's own Home.

use alp_screen::api::Client;
use alp_screen::i18n::Texts;
use alp_screen::webview::{self, Ended, Kind, Tell};
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use crate::style::{self, Tone};
use crate::webproc::{self, WebChild};

/// What the main screen does for a bar button pressed in the gallery.
type OnBar = Rc<dyn Fn(alp_screen::webview::BarPress)>;

pub struct PhotosUi {
    pub page: gtk4::Box,
    title: gtk4::Label,
    line: gtk4::Label,
    spin: gtk4::Spinner,
    retry: gtk4::Button,
    /// "Restart gallery" once alpd says it is not starting (UX strategy
    /// 0.2.89: no wait without a way out).
    restart: gtk4::Button,
    on_restart: RefCell<Option<Rc<dyn Fn()>>>,
    texts: Rc<Texts>,
    /// The running gallery window (at most one).
    child: RefCell<Option<WebChild>>,
    last: RefCell<Option<(String, Arc<Client>)>>,
    /// The gallery window is in front.
    shown: Cell<bool>,
    /// It stopped by itself: not loaded early again until it was opened.
    fell: Cell<bool>,
    /// The size and colours the running window was drawn with.
    look: RefCell<String>,
    /// The console session the running window was given.
    session: RefCell<Option<zeroize::Zeroizing<String>>>,
    /// Goes to the Secret folder (set by main.rs).
    on_secret: RefCell<Option<Rc<dyn Fn()>>>,
    on_upload: RefCell<Option<Rc<dyn Fn()>>>,
    on_search: RefCell<Option<Rc<dyn Fn()>>>,
    /// A top bar button pressed in the gallery window.
    on_bar: RefCell<Option<OnBar>>,
    /// Goes to Home (set by main.rs).
    on_home: RefCell<Option<Box<dyn Fn()>>>,
}

impl PhotosUi {
    pub fn new(texts: &Rc<Texts>) -> Rc<Self> {
        let title = style::text(&texts.t("home.gallery"), &["title-1"], true);
        let line = style::text(&texts.t("gallery.opening"), &["lead"], true);
        let spin = gtk4::Spinner::builder()
            .spinning(true)
            .halign(gtk4::Align::Center)
            .build();
        let retry = style::button(
            "view-refresh-symbolic",
            &texts.t("gallery.retry"),
            &["pill", "suggested-action"],
        );
        retry.set_halign(gtk4::Align::Center);
        retry.set_visible(false);
        let restart = style::button(
            "view-refresh-symbolic",
            &texts.t("gallery.restart"),
            &["pill", "suggested-action"],
        );
        restart.set_halign(gtk4::Align::Center);
        restart.set_visible(false);
        let page = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .vexpand(true)
            .build();
        page.append(&style::scroll(&style::panel(
            &[
                style::hero("image-x-generic-symbolic", Tone::Blue).upcast_ref(),
                title.upcast_ref(),
                line.upcast_ref(),
                spin.upcast_ref(),
                retry.upcast_ref(),
                restart.upcast_ref(),
            ],
            560,
        )));
        let ui = Rc::new(PhotosUi {
            page,
            title,
            line,
            spin,
            retry: retry.clone(),
            restart: restart.clone(),
            on_restart: RefCell::new(None),
            texts: texts.clone(),
            child: RefCell::new(None),
            last: RefCell::new(None),
            shown: Cell::new(false),
            fell: Cell::new(false),
            look: RefCell::new(String::new()),
            session: RefCell::new(None),
            on_secret: RefCell::new(None),
            on_upload: RefCell::new(None),
            on_search: RefCell::new(None),
            on_bar: RefCell::new(None),
            on_home: RefCell::new(None),
        });
        let u = Rc::downgrade(&ui);
        restart.connect_clicked(move |b| {
            let f = u.upgrade().and_then(|u| u.on_restart.borrow().clone());
            if let Some(f) = f {
                b.set_sensitive(false);
                f();
            }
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

    pub fn set_on_restart(&self, f: impl Fn() + 'static) {
        *self.on_restart.borrow_mut() = Some(Rc::new(f));
    }

    /// alpd answered the restart: a no can be asked again.
    pub fn restart_answered(&self) {
        self.restart.set_sensitive(true);
    }

    pub fn set_on_bar(&self, f: impl Fn(alp_screen::webview::BarPress) + 'static) {
        *self.on_bar.borrow_mut() = Some(Rc::new(f));
    }

    pub fn set_on_secret(&self, f: impl Fn() + 'static) {
        *self.on_secret.borrow_mut() = Some(Rc::new(f));
    }

    /// The gallery window's Upload: Files' import page (demo 0.36).
    pub fn set_on_upload(&self, f: impl Fn() + 'static) {
        *self.on_upload.borrow_mut() = Some(Rc::new(f));
    }

    /// The gallery's search page sent the person to smart search's settings.
    pub fn set_on_search(&self, f: impl Fn() + 'static) {
        *self.on_search.borrow_mut() = Some(Rc::new(f));
    }

    pub fn set_on_home(&self, f: impl Fn() + 'static) {
        *self.on_home.borrow_mut() = Some(Box::new(f));
    }

    /// Brings the gallery window for `url` (already checked) to the front.
    pub fn open(self: &Rc<Self>, url: &str, client: &Arc<Client>) {
        self.show_opening();
        self.fell.set(false);
        let show = Tell::Show {
            dark: style::dark(),
        };
        let tell = |u: &Self| u.child.borrow().as_ref().is_some_and(|c| c.tell(show));
        if !self.fits(url, client) || !tell(self) {
            self.start(url, client);
            if !tell(self) {
                self.close();
                self.show_stopped();
                return;
            }
        }
        self.shown.set(true);
    }

    /// Loads the gallery out of sight, so that it is there when it is
    /// opened. Called with every state while the console is signed in.
    pub fn load_early(self: &Rc<Self>, url: &str, client: &Arc<Client>) {
        if self.shown.get() || self.fell.get() || self.fits(url, client) {
            return;
        }
        let room =
            std::fs::read_to_string("/proc/meminfo").is_ok_and(|m| webview::room_to_load_early(&m));
        // One that is loaded is let go only for a new size or colour.
        if room {
            self.start(url, client);
        } else {
            self.close();
        }
    }

    /// A window for `url` is running, drawn in today's size and colours, and
    /// signed in with today's session (it gets that only at its start).
    fn fits(&self, url: &str, client: &Client) -> bool {
        self.child.borrow().as_ref().is_some_and(WebChild::running)
            && *self.look.borrow() == look()
            && *self.session.borrow() == client.session()
            && self.last.borrow().as_ref().is_some_and(|l| l.0 == url)
    }

    /// Starts the gallery window, out of sight, with the console session;
    /// an older one is stopped first.
    fn start(self: &Rc<Self>, url: &str, client: &Arc<Client>) {
        self.close();
        *self.last.borrow_mut() = Some((url.to_string(), client.clone()));
        *self.look.borrow_mut() = look();
        let token = client.session();
        self.session.borrow_mut().clone_from(&token);
        let u = Rc::downgrade(self);
        let child = webproc::start(
            Kind::Gallery,
            url,
            token.as_deref().map(|t| t.as_str()),
            move |how| {
                let Some(u) = u.upgrade() else { return };
                let was_shown = u.shown.replace(false);
                match how {
                    Ended::Home => {
                        if let Some(f) = u.on_home.borrow().as_ref() {
                            f();
                        }
                    }
                    Ended::Secret => {
                        let f = u.on_secret.borrow().clone();
                        if let Some(f) = f {
                            f();
                        }
                    }
                    Ended::Upload => {
                        let f = u.on_upload.borrow().clone();
                        if let Some(f) = f {
                            f();
                        }
                    }
                    Ended::Search => {
                        let f = u.on_search.borrow().clone();
                        if let Some(f) = f {
                            f();
                        }
                    }
                    Ended::Bar(p) => {
                        let f = u.on_bar.borrow().clone();
                        if let Some(f) = f {
                            f(p);
                        }
                    }
                    Ended::Stopped => {
                        u.close();
                        u.fell.set(true);
                        if was_shown {
                            u.show_stopped();
                        }
                    }
                }
            },
        );
        // Not once more at every new state, until it is opened.
        self.fell.set(child.is_none());
        *self.child.borrow_mut() = child;
    }

    /// Takes the gallery window out of sight; it stays loaded.
    pub fn hide(&self) {
        if self.shown.replace(false) {
            let child = self.child.borrow();
            if let Some(c) = child.as_ref() {
                c.tell(Tell::Hide);
            }
        }
    }

    /// Stops the gallery window (locking, the photo frame, no gallery).
    pub fn close(&self) {
        self.shown.set(false);
        // Taken out first: dropping it stops the process.
        let old = self.child.borrow_mut().take();
        drop(old);
    }

    /// The gallery window is in front (VM test diagnostics).
    pub fn running(&self) -> bool {
        self.shown.get() && self.child.borrow().as_ref().is_some_and(WebChild::running)
    }

    /// The person used the gallery window since the last look.
    pub fn take_touched(&self) -> bool {
        self.child
            .borrow()
            .as_ref()
            .is_some_and(WebChild::take_touched)
    }

    /// The gallery is not ready yet: says why and waits (0.2.87 report:
    /// the Photos button used to stay hidden with no word). main.rs opens
    /// the gallery by itself once alpd gives its address.
    /// Waiting for the gallery; `stuck`: alpd says it is not starting, so
    /// the spinner stops and Restart gallery shows.
    pub fn show_waiting(&self, why: &str, stuck: bool) {
        self.close();
        self.title.set_label(&self.texts.t(if stuck {
            "gallery.stuck.title"
        } else {
            "gallery.wait.title"
        }));
        self.line.set_label(why);
        self.spin.set_visible(!stuck);
        self.retry.set_visible(false);
        if stuck && !self.restart.is_visible() {
            self.restart.set_sensitive(true);
        }
        self.restart.set_visible(stuck);
    }

    fn show_opening(&self) {
        self.title.set_label(&self.texts.t("home.gallery"));
        self.line.set_label(&self.texts.t("gallery.opening"));
        self.spin.set_visible(true);
        self.retry.set_visible(false);
        self.restart.set_visible(false);
    }

    fn show_stopped(&self) {
        self.title.set_label(&self.texts.t("gallery.stopped.title"));
        self.line.set_label(&self.texts.t("gallery.stopped"));
        self.spin.set_visible(false);
        self.retry.set_visible(true);
        self.retry.grab_focus();
    }
}

/// What a running window cannot change any more: the size, the colours and
/// the movement it was built with. (It follows light and dark itself.)
fn look() -> String {
    format!(
        "{} {:?} {:?}",
        style::scale(),
        style::colours(),
        gtk4::Settings::default().map(|s| s.is_gtk_enable_animations())
    )
}
