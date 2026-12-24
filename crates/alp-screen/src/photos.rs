// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Photos page of the main screen. The gallery itself runs in its own
//! window process (webproc.rs, gallery.rs); this page is what lies under
//! it: "Opening your photos…" while it starts, and our own page with Try
//! again when it stopped by itself (field report 0.2.86: a WebKit fault
//! used to take the whole screen down). The way back is the top bar's
//! Home button (main.rs) or the gallery window's own Home.

use alp_screen::api::Client;
use alp_screen::i18n::Texts;
use alp_screen::webview::{Ended, Kind};
use gtk4::prelude::*;
use std::cell::RefCell;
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
    on_restart: RefCell<Option<Box<dyn Fn()>>>,
    texts: Rc<Texts>,
    /// The running gallery window (at most one).
    child: RefCell<Option<WebChild>>,
    last: RefCell<Option<(String, Arc<Client>)>>,
    /// Goes to the Secret folder (set by main.rs).
    on_secret: RefCell<Option<Rc<dyn Fn()>>>,
    on_upload: RefCell<Option<Rc<dyn Fn()>>>,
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
            on_secret: RefCell::new(None),
            on_upload: RefCell::new(None),
            on_bar: RefCell::new(None),
            on_home: RefCell::new(None),
        });
        let u = Rc::downgrade(&ui);
        restart.connect_clicked(move |b| {
            if let Some(u) = u.upgrade()
                && let Some(f) = u.on_restart.borrow().as_ref()
            {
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
        *self.on_restart.borrow_mut() = Some(Box::new(f));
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

    pub fn set_on_home(&self, f: impl Fn() + 'static) {
        *self.on_home.borrow_mut() = Some(Box::new(f));
    }

    /// Starts the gallery window for `url` (already checked) with the
    /// console session; an older one is stopped first.
    pub fn open(self: &Rc<Self>, url: &str, client: &Arc<Client>) {
        self.close();
        *self.last.borrow_mut() = Some((url.to_string(), client.clone()));
        self.show_opening();
        let token = client.session();
        let u = Rc::downgrade(self);
        let child = webproc::start(
            Kind::Gallery,
            url,
            token.as_deref().map(|t| t.as_str()),
            move |how| {
                let Some(u) = u.upgrade() else { return };
                u.child.borrow_mut().take();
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
                    Ended::Bar(p) => {
                        let f = u.on_bar.borrow().clone();
                        if let Some(f) = f {
                            f(p);
                        }
                    }
                    Ended::Stopped => u.show_stopped(),
                }
            },
        );
        if child.is_none() {
            self.show_stopped();
        }
        *self.child.borrow_mut() = child;
    }

    /// Stops the gallery window (Home, Settings, locking, the photo frame).
    pub fn close(&self) {
        // Taken out first: dropping it stops the process.
        let old = self.child.borrow_mut().take();
        drop(old);
    }

    /// A gallery window is running (VM test diagnostics).
    pub fn running(&self) -> bool {
        self.child.borrow().is_some()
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
