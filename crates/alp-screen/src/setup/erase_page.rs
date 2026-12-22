// SPDX-License-Identifier: AGPL-3.0-or-later
//! The page of the one delete confirmation of the first setup (UX review
//! 2026-12-22): after "Ready to set up", inside the red-and-white frame the
//! owner chose for STOP. It only draws [`alp_screen::erase`]'s listing and
//! reports what the person did; setup.rs keeps the answer and sends it.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::erase::Listing;
use alp_screen::i18n::Texts;
use gtk4::prelude::*;

use crate::dialogs::Slide;
use crate::style;

/// What the person did on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// "I have a copy of everything I need".
    Tick(bool),
    /// The slide reached its end.
    Slid,
    Cancel,
    /// The problem's button (choose the disk again, or read them again).
    Again,
}

type OnAct = Rc<dyn Fn(Act)>;

pub struct ErasePage {
    pub root: gtk4::ScrolledWindow,
    texts: Rc<Texts>,
    inner: gtk4::Box,
    /// Slides only when it may ([`ErasePage::set_ready`]).
    slide: RefCell<Option<Rc<Slide>>>,
    first: RefCell<Option<gtk4::Widget>>,
    on_act: RefCell<Option<OnAct>>,
}

/// The STOP sign, drawn here so it never depends on an icon theme.
fn stop_sign() -> gtk4::DrawingArea {
    let size = style::px(72);
    let a = gtk4::DrawingArea::builder()
        .content_width(size)
        .content_height(size)
        .valign(gtk4::Align::Center)
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .build();
    a.set_draw_func(|_, c, w, h| {
        let (w, h) = (f64::from(w), f64::from(h));
        let s = w.min(h);
        let octagon = |inset: f64| {
            let (a, b) = (inset, s - inset);
            let k = (b - a) * 0.293;
            for (i, (x, y)) in [
                (a + k, a),
                (b - k, a),
                (b, a + k),
                (b, b - k),
                (b - k, b),
                (a + k, b),
                (a, b - k),
                (a, a + k),
            ]
            .into_iter()
            .enumerate()
            {
                if i == 0 {
                    c.move_to(x, y);
                } else {
                    c.line_to(x, y);
                }
            }
            c.close_path();
        };
        octagon(0.0);
        c.set_source_rgb(1.0, 1.0, 1.0);
        let _ = c.fill();
        octagon(s * 0.05);
        c.set_source_rgb(0.83, 0.12, 0.17);
        let _ = c.fill();
        c.set_source_rgb(1.0, 1.0, 1.0);
        c.select_font_face(
            "Sans",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Bold,
        );
        c.set_font_size(s * 0.27);
        if let Ok(e) = c.text_extents("STOP") {
            c.move_to(
                (s - e.width()) / 2.0 - e.x_bearing(),
                (s - e.height()) / 2.0 - e.y_bearing(),
            );
            let _ = c.show_text("STOP");
        }
    });
    a
}

impl ErasePage {
    pub fn new(texts: Rc<Texts>) -> Self {
        let inner = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .css_classes(["hazard-inner", "erase-inner"])
            .build();
        let frame = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(["hazard-frame"])
            .build();
        frame.append(&inner);
        let c = style::card_clamp(style::SETUP_W);
        c.set_child(Some(&frame));
        ErasePage {
            root: style::scroll(&c),
            texts,
            inner,
            slide: RefCell::new(None),
            first: RefCell::new(None),
            on_act: RefCell::new(None),
        }
    }

    pub fn connect(&self, f: impl Fn(Act) + 'static) {
        *self.on_act.borrow_mut() = Some(Rc::new(f));
    }

    fn act(&self) -> impl Fn(Act) + 'static {
        let f = self.on_act.borrow().clone();
        move |a| {
            if let Some(f) = &f {
                f(a);
            }
        }
    }

    fn clear(&self) {
        while let Some(c) = self.inner.first_child() {
            self.inner.remove(&c);
        }
        self.slide.borrow_mut().take();
        self.first.borrow_mut().take();
    }

    fn head(&self, stop: bool, title: &str, lead: &str) {
        let row = gtk4::Box::builder().spacing(style::px(18)).build();
        if stop {
            row.append(&stop_sign());
        }
        let words = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .valign(gtk4::Align::Center)
            .hexpand(true)
            .build();
        words.append(&style::text(title, &["title-1"], false));
        words.append(&style::text(lead, &["lead"], false));
        row.append(&words);
        self.inner.append(&row);
    }

    fn cancel(&self) -> gtk4::Button {
        let b = gtk4::Button::builder()
            .label(self.texts.t("common.cancel"))
            .css_classes(["pill", "cancel-big", "wiz-cancel"])
            .halign(gtk4::Align::Center)
            .build();
        let act = self.act();
        b.connect_clicked(move |_| act(Act::Cancel));
        b
    }

    /// The disks are being read again; nothing can be confirmed yet.
    pub fn checking(&self) {
        self.clear();
        let t = &self.texts;
        self.head(false, &t.t("erase.checking"), "");
        let spin = gtk4::Spinner::builder().spinning(true).build();
        self.inner.append(&spin);
        let b = self.cancel();
        self.inner.append(&b);
        *self.first.borrow_mut() = Some(b.upcast());
    }

    /// The disks could not be shown (`why`): nothing was deleted; the
    /// button asks again.
    pub fn problem(&self, why: &str, button: &str) {
        self.clear();
        let t = &self.texts;
        self.head(false, &t.t("erase.nothing"), why);
        let b = style::button(
            "view-refresh-symbolic",
            button,
            &["suggested-action", "pill"],
        );
        b.set_halign(gtk4::Align::Center);
        let act = self.act();
        b.connect_clicked(move |_| act(Act::Again));
        self.inner.append(&b);
        self.inner.append(&self.cancel());
        *self.first.borrow_mut() = Some(b.upcast());
    }

    /// Every disk by name: what is deleted, and what is not touched.
    /// `stick_only`: from now on the computer needs the stick to start.
    pub fn show(&self, l: &Listing, stick_only: bool) {
        self.clear();
        let t = &self.texts;
        let loses = l.loses_something();
        if loses {
            self.head(true, &t.t("erase.title"), &t.t("erase.lead"));
        } else {
            self.head(false, &t.t("erase.title.empty"), &t.t("erase.lead.empty"));
        }
        for r in &l.erased {
            let row = gtk4::Box::builder()
                .spacing(style::px(14))
                .css_classes(["erase-row"])
                .build();
            row.append(&style::icon("drive-harddisk-symbolic", 28));
            let words = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .hexpand(true)
                .build();
            let name = if r.size.is_empty() {
                r.title.clone()
            } else {
                format!("{}, {}", r.title, r.size)
            };
            words.append(&style::text(&name, &["heading"], false));
            words.append(&style::text(&r.what.text(t), &["erase-what"], false));
            row.append(&words);
            self.inner.append(&row);
        }
        if !l.kept.is_empty() {
            let kept = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(2))
                .css_classes(["erase-kept"])
                .build();
            let head = gtk4::Box::builder().spacing(style::px(8)).build();
            head.append(&style::icon("object-select-symbolic", 18));
            head.append(&style::text(&t.t("erase.kept"), &["heading"], false));
            kept.append(&head);
            let same = t.t("erase.kept.same");
            let names: Vec<String> = l
                .kept
                .iter()
                .map(|r| {
                    let what = r.what.text(t);
                    if what == same {
                        format!("{} ({})", r.title, r.size)
                    } else {
                        format!("{} ({}, {what})", r.title, r.size)
                    }
                })
                .collect();
            kept.append(&style::text(&names.join(" · "), &[], false));
            self.inner.append(&kept);
        }
        if stick_only {
            self.inner
                .append(&style::text(&t.t("erase.stick_only"), &["wiz-why"], false));
        }
        let act = self.act();
        let slide = Slide::with_texts(
            t,
            &t.t(if loses {
                "erase.slide"
            } else {
                "erase.slide.empty"
            }),
            move || act(Act::Slid),
        );
        slide.root.set_sensitive(!loses);
        let cancel = self.cancel();
        if loses {
            let tick = gtk4::CheckButton::with_label(&t.t("erase.tick"));
            let act = self.act();
            tick.connect_toggled(move |b| act(Act::Tick(b.is_active())));
            self.inner.append(&tick);
            *self.first.borrow_mut() = Some(tick.upcast());
        } else {
            // Never the slide: one key press must not start it.
            *self.first.borrow_mut() = Some(cancel.clone().upcast());
        }
        self.inner.append(&slide.root);
        self.inner.append(&cancel);
        *self.slide.borrow_mut() = Some(slide);
    }

    /// The slide can be used (the tick is on, or nothing is lost).
    pub fn set_ready(&self, on: bool) {
        if let Some(s) = &*self.slide.borrow() {
            s.root.set_sensitive(on);
        }
    }

    pub fn focus_first(&self) {
        if let Some(w) = &*self.first.borrow() {
            w.grab_focus();
        }
    }
}
