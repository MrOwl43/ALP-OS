// SPDX-License-Identifier: AGPL-3.0-or-later
//! "No network cable?" on Welcome (demo 0.28 `tether26`): an Android phone
//! on a USB cable gives this computer internet, for the Wi-Fi driver. The
//! window follows alpd's state, so it goes on by itself once the phone's
//! connection is there.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::i18n::Texts;
use alp_screen::start::{PhoneNet, phone_net};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::Value;

use crate::style::{self, Tone};

pub struct PhoneNetUi {
    texts: Rc<Texts>,
    open: RefCell<Option<glib::WeakRef<adw::Dialog>>>,
    /// The phone picked: an iPhone?
    apple: Cell<Option<bool>>,
    shown: RefCell<Option<PhoneNet>>,
    last: RefCell<Value>,
    /// alpd did not even begin to install.
    refused: RefCell<Option<String>>,
    install: Rc<dyn Fn()>,
}

fn words(s: &str, classes: &[&str]) -> gtk4::Label {
    style::text(s, classes, false)
}

impl PhoneNetUi {
    /// `install`: the same as Install on Welcome.
    pub fn new(texts: &Rc<Texts>, install: impl Fn() + 'static) -> Rc<Self> {
        Rc::new(Self {
            texts: texts.clone(),
            open: RefCell::new(None),
            apple: Cell::new(None),
            shown: RefCell::new(None),
            last: RefCell::new(Value::Null),
            refused: RefCell::new(None),
            install: Rc::new(install),
        })
    }

    pub fn show(self: &Rc<Self>, over: &impl IsA<gtk4::Widget>) {
        self.apple.set(None);
        *self.shown.borrow_mut() = None;
        let d = adw::Dialog::builder()
            .title(self.texts.t("phonenet.title"))
            .content_width(style::px(540))
            // Room for the longest step, so the window does not jump.
            .content_height(style::px(386))
            .build();
        *self.open.borrow_mut() = Some(d.downgrade());
        self.draw();
        d.present(Some(over));
    }

    /// alpd's state (every few seconds).
    pub fn update(self: &Rc<Self>, w: &Value) {
        *self.last.borrow_mut() = w.clone();
        self.draw();
    }

    pub fn refused(self: &Rc<Self>, why: String) {
        *self.refused.borrow_mut() = Some(why);
        *self.shown.borrow_mut() = None;
        self.draw();
    }

    fn go(self: &Rc<Self>) {
        *self.refused.borrow_mut() = None;
        (self.install)();
    }

    fn pick(self: &Rc<Self>, apple: Option<bool>) {
        self.apple.set(apple);
        self.draw();
    }

    fn draw(self: &Rc<Self>) {
        let d = self.open.borrow().as_ref().and_then(glib::WeakRef::upgrade);
        let Some(d) = d else {
            return;
        };
        let refused = self.refused.borrow().clone();
        let net = phone_net(&self.last.borrow(), self.apple.get());
        let now = match (net, refused) {
            (PhoneNet::Online { driver: true }, Some(why)) => PhoneNet::Failed(why),
            (n, _) => n,
        };
        if self.shown.borrow().as_ref() == Some(&now) {
            return;
        }
        let t = &self.texts;
        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(14))
            .margin_top(style::px(22))
            .margin_bottom(style::px(20))
            .margin_start(style::px(26))
            .margin_end(style::px(26))
            .build();
        // From the download on it is about the driver, not the phone.
        let title = t.t(match now {
            PhoneNet::Installing(_) | PhoneNet::Failed(_) | PhoneNet::Done => "phonenet.install",
            _ => "phonenet.title",
        });
        d.set_title(&title);
        col.append(&words(&title, &["title-2"]));
        let acts = gtk4::Box::builder()
            .spacing(style::px(10))
            .vexpand(true)
            .valign(gtk4::Align::End)
            .margin_top(style::px(6))
            .build();
        let button = |key: &str, main: bool| {
            gtk4::Button::builder()
                .label(t.t(key))
                .css_classes(if main {
                    vec!["pill", "suggested-action"]
                } else {
                    vec!["pill"]
                })
                .build()
        };
        let close = button(
            match now {
                PhoneNet::Online { driver: false } | PhoneNet::Done => "common.close",
                _ => "common.cancel",
            },
            false,
        );
        {
            let d = d.downgrade();
            close.connect_clicked(move |_| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
            });
        }
        acts.append(&close);
        let gap = gtk4::Box::builder().hexpand(true).build();
        let back = |acts: &gtk4::Box| {
            let b = button("common.back", false);
            let me = self.clone();
            b.connect_clicked(move |_| me.pick(None));
            acts.append(&b);
        };
        let status = |icon: &str, tone: Tone, key: &str| {
            let b = gtk4::Box::builder().spacing(style::px(10)).build();
            b.append(&style::glyph(icon, tone, 22));
            let l = words(&t.t(key), &["title-4"]);
            l.set_hexpand(true);
            b.append(&l);
            b
        };
        let waiting = |line: &str| {
            let b = gtk4::Box::builder().spacing(style::px(10)).build();
            b.append(&gtk4::Spinner::builder().spinning(true).build());
            let l = words(line, &[]);
            l.set_hexpand(true);
            b.append(&l);
            b
        };
        match &now {
            PhoneNet::Choose => {
                col.append(&words(&t.t("phonenet.lead"), &[]));
                col.append(&words(&t.t("phonenet.which"), &["title-4"]));
                let two = gtk4::Box::builder()
                    .spacing(style::px(12))
                    .homogeneous(true)
                    .build();
                for (name, apple) in [("Android", false), ("iPhone", true)] {
                    let b = style::button("phone-symbolic", name, &["pill"]);
                    let me = self.clone();
                    b.connect_clicked(move |_| me.pick(Some(apple)));
                    two.append(&b);
                }
                col.append(&two);
            }
            PhoneNet::Apple => {
                col.append(&status("alp:info", Tone::Blue, "phonenet.apple"));
                col.append(&words(&t.t("phonenet.apple.d"), &[]));
                acts.append(&gap);
                back(&acts);
            }
            PhoneNet::Guide => {
                for (i, key) in ["phonenet.1", "phonenet.2", "phonenet.3"]
                    .iter()
                    .enumerate()
                {
                    let l = gtk4::Box::builder().spacing(style::px(12)).build();
                    let n = gtk4::Label::builder()
                        .label((i + 1).to_string())
                        .css_classes(["step-no"])
                        .valign(gtk4::Align::Start)
                        .build();
                    l.append(&n);
                    let w = words(&t.t(key), &[]);
                    w.set_hexpand(true);
                    l.append(&w);
                    col.append(&l);
                }
                col.append(&waiting(&t.t("phonenet.wait")));
                col.append(&words(&t.t("phonenet.hint"), &["dim-label"]));
                acts.append(&gap);
                back(&acts);
            }
            PhoneNet::Online { driver } => {
                col.append(&status("alp:done", Tone::Ok, "phonenet.on"));
                col.append(&words(
                    &t.t(if *driver {
                        "phonenet.on.d"
                    } else {
                        "phonenet.on.only"
                    }),
                    &[],
                ));
                if *driver {
                    acts.append(&gap);
                    let go = button("phonenet.install", true);
                    let me = self.clone();
                    go.connect_clicked(move |b| {
                        b.set_sensitive(false);
                        me.go();
                    });
                    acts.append(&go);
                }
            }
            PhoneNet::Installing(line) => {
                let line = if line.is_empty() {
                    t.t("work.wifi_driver")
                } else {
                    line.clone()
                };
                col.append(&waiting(&line));
                col.append(&words(&t.t("phonenet.leave"), &[]));
            }
            PhoneNet::Failed(line) => {
                let n = style::Note::new("bad", line);
                col.append(&n.root);
                acts.append(&gap);
                let go = button("common.retry", true);
                let me = self.clone();
                go.connect_clicked(move |b| {
                    b.set_sensitive(false);
                    me.go();
                });
                acts.append(&go);
            }
            PhoneNet::Done => {
                col.append(&status("alp:done", Tone::Ok, "phonenet.done"));
                col.append(&words(&t.t("phonenet.done.d"), &[]));
            }
        }
        col.append(&acts);
        d.set_child(Some(&style::scroll(&col)));
        *self.shown.borrow_mut() = Some(now);
    }
}
