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
        let page = Page::new(&self.texts, &now);
        d.set_title(&page.title);
        {
            let d = d.downgrade();
            page.close.connect_clicked(move |_| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
            });
        }
        self.fill(&page, &now);
        page.col.append(&page.acts);
        d.set_child(Some(&style::scroll(&page.col)));
        *self.shown.borrow_mut() = Some(now);
    }

    fn fill(self: &Rc<Self>, page: &Page, now: &PhoneNet) {
        let t = &self.texts;
        match now {
            PhoneNet::Choose => {
                page.say("phonenet.lead", &[]);
                page.say("phonenet.which", &["title-4"]);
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
                page.col.append(&two);
            }
            PhoneNet::Apple => {
                page.status("alp:info", Tone::Blue, "phonenet.apple");
                page.say("phonenet.apple.d", &[]);
                self.back(page);
            }
            PhoneNet::Guide => {
                for (i, key) in ["phonenet.1", "phonenet.2", "phonenet.3"]
                    .iter()
                    .enumerate()
                {
                    let n = gtk4::Label::builder()
                        .label((i + 1).to_string())
                        .css_classes(["step-no"])
                        .valign(gtk4::Align::Start)
                        .build();
                    page.line(&n, &t.t(key), &[]);
                }
                page.waiting(&t.t("phonenet.wait"));
                page.say("phonenet.hint", &["dim-label"]);
                self.back(page);
            }
            PhoneNet::Online { driver } => {
                page.status("alp:done", Tone::Ok, "phonenet.on");
                page.say(
                    if *driver {
                        "phonenet.on.d"
                    } else {
                        "phonenet.on.only"
                    },
                    &[],
                );
                if *driver {
                    self.installs(page, "phonenet.install");
                }
            }
            PhoneNet::Installing(line) => {
                match line.is_empty() {
                    true => page.waiting(&t.t("work.wifi_driver")),
                    false => page.waiting(line),
                }
                page.say("phonenet.leave", &[]);
            }
            PhoneNet::Failed(line) => {
                page.col.append(&style::Note::new("bad", line).root);
                self.installs(page, "common.retry");
            }
            PhoneNet::Done => {
                page.status("alp:done", Tone::Ok, "phonenet.done");
                page.say("phonenet.done.d", &[]);
            }
        }
    }

    fn back(self: &Rc<Self>, page: &Page) {
        let b = page.at_end("common.back", &["pill"]);
        let me = self.clone();
        b.connect_clicked(move |_| me.pick(None));
    }

    /// The blue button that gets the driver.
    fn installs(self: &Rc<Self>, page: &Page, key: &str) {
        let go = page.at_end(key, &["pill", "suggested-action"]);
        let me = self.clone();
        go.connect_clicked(move |b| {
            b.set_sensitive(false);
            me.go();
        });
    }
}

/// What the window shows for one state: its words, and its buttons below.
struct Page {
    texts: Rc<Texts>,
    title: String,
    col: gtk4::Box,
    acts: gtk4::Box,
    close: gtk4::Button,
}

impl Page {
    fn new(t: &Rc<Texts>, now: &PhoneNet) -> Self {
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
        col.append(&words(&title, &["title-2"]));
        let acts = gtk4::Box::builder()
            .spacing(style::px(10))
            .vexpand(true)
            .valign(gtk4::Align::End)
            .margin_top(style::px(6))
            .build();
        let close = gtk4::Button::builder()
            .label(t.t(match now {
                PhoneNet::Online { driver: false } | PhoneNet::Done => "common.close",
                _ => "common.cancel",
            }))
            .css_classes(["pill"])
            .build();
        acts.append(&close);
        Self {
            texts: t.clone(),
            title,
            col,
            acts,
            close,
        }
    }

    fn say(&self, key: &str, classes: &[&str]) {
        self.col.append(&words(&self.texts.t(key), classes));
    }

    /// A sign, and words beside it.
    fn line(&self, sign: &impl IsA<gtk4::Widget>, said: &str, classes: &[&str]) {
        let b = gtk4::Box::builder().spacing(style::px(10)).build();
        b.append(sign);
        let l = words(said, classes);
        l.set_hexpand(true);
        b.append(&l);
        self.col.append(&b);
    }

    fn status(&self, icon: &str, tone: Tone, key: &str) {
        self.line(
            &style::glyph(icon, tone, 22),
            &self.texts.t(key),
            &["title-4"],
        );
    }

    fn waiting(&self, said: &str) {
        let ring = gtk4::Spinner::builder().spinning(true).build();
        self.line(&ring, said, &[]);
    }

    /// A button at the right end.
    fn at_end(&self, key: &str, classes: &[&str]) -> gtk4::Button {
        self.acts
            .append(&gtk4::Box::builder().hexpand(true).build());
        let b = gtk4::Button::builder()
            .label(self.texts.t(key))
            .css_classes(classes.to_vec())
            .build();
        self.acts.append(&b);
        b
    }
}
