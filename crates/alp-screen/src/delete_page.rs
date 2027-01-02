// SPDX-License-Identifier: AGPL-3.0-or-later
//! The delete wizard's screens (demo 0.70): the first question as a dialog,
//! STOP and LAST CHANCE! on paper inside a red-and-white striped frame. The
//! logic is [`alp_screen::delete_wizard`]; this file only draws its pages
//! and reports the end: `on_end(true)` once LAST CHANCE! is slid (or Enter
//! held), `on_end(false)` on any Cancel. Nothing is deleted here: the
//! caller sends the confirmed choice to alpd (`install/plan` with
//! `delete_os`, then the summary page's start).

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::delete_wizard::{Choice, Page, State, Way, Wizard, text};
use alp_screen::i18n::Texts;
use alp_screen::pictures::{Computer, Picture};
use gtk4::prelude::*;
use libadwaita as adw;

use crate::style::motion::{self, On, Stage};
use crate::style::{self, Tone};

type OnEnd = Box<dyn Fn(&Wizard)>;

pub struct DeletePage {
    /// The whole screen under the top bar: the page itself with Back in its
    /// bar, or a shade over the page behind while it is only a dialog.
    pub root: gtk4::Box,
    frame: gtk4::Box,
    foot: gtk4::Box,
    wizard: RefCell<Wizard>,
    texts: Rc<Texts>,
    /// The page under an overlay of the whole window ([`Self::stand_over`]).
    under: RefCell<Option<gtk4::Widget>>,
    /// Gone once the end was reported, or the page was taken off the screen
    /// (the lock): it can hold a password, and the page's own buttons keep
    /// the page.
    on_end: RefCell<Option<OnEnd>>,
}

/// STOP or LAST CHANCE! stands in the place of `under`.
pub fn covers(under: &impl IsA<gtk4::Widget>) -> bool {
    under.opacity() == 0.0
}

fn big(label: &str, classes: &[&str]) -> gtk4::Button {
    let mut all = classes.to_vec();
    all.extend(["pill", "wiz-btn"]);
    gtk4::Button::builder()
        .label(label)
        .css_classes(all)
        .build()
}

fn line(s: &str, classes: &[&str]) -> gtk4::Label {
    let l = style::text(s, classes, true);
    l.set_halign(gtk4::Align::Center);
    l
}

/// A centred line with the words between two `*` heavier.
fn strong(s: &str, classes: &[&str]) -> gtk4::Label {
    let l = line("", classes);
    style::set_strong(&l, s);
    l
}

/// The first popup's width, and the room its words have between its edges.
const POPUP: (i32, i32) = (520, 468);

/// The lines of a popup break at its edge: not earlier, and a long line does
/// not make it wider.
fn in_the_box(l: &gtk4::Label) -> adw::Clamp {
    l.set_halign(gtk4::Align::Fill);
    l.set_natural_wrap_mode(gtk4::NaturalWrapMode::None);
    let c = style::clamp(POPUP.1);
    c.set_child(Some(l));
    c
}

/// A picture beside the words that say the same: silent for a reader.
fn scene(behind: On, zoom: f64, p: Picture) -> gtk4::Box {
    let s = Stage::new(behind, zoom);
    s.show(p);
    s.root
        .set_accessible_role(gtk4::AccessibleRole::Presentation);
    s.root
}

/// "?" after a line, in the middle of the page.
fn with_help(l: &gtk4::Label, help: &str) -> gtk4::Box {
    let row = gtk4::Box::builder()
        .spacing(style::px(6))
        .halign(gtk4::Align::Center)
        .build();
    row.append(l);
    row.append(&style::Help::new(help, &l.text()).button);
    row
}

/// What a page puts into its frame, and the widget the keyboard starts on.
struct Drawn {
    inner: gtk4::Box,
    first: gtk4::Widget,
}

fn column(class: &str, spacing: i32) -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(spacing))
        .css_classes([class])
        .build()
}

/// The computer that starts from the stick (demo 0.28 `usbStart`).
pub fn start_picture(t: &Texts, behind: On) -> gtk4::Box {
    let s = Stage::new(behind, 1.2);
    let on = motion::computer();
    let name = match on {
        Computer::Laptop => "scene.laptop",
        Computer::Desktop => "scene.desktop",
    };
    s.show(Picture::Start {
        on,
        words: ["scene.stick", name, "scene.ready"].map(|k| t.t(k)),
    });
    s.root.add_css_class("boot-stage");
    s.root.set_halign(gtk4::Align::Center);
    s.root
}

impl DeletePage {
    /// `on_end(true)`: every page was confirmed.
    pub fn new(wizard: Wizard, texts: Rc<Texts>, on_end: impl Fn(bool) + 'static) -> Rc<Self> {
        Self::with_end(wizard, texts, move |w| {
            on_end(*w.state() == State::Confirmed)
        })
    }

    /// [`DeletePage::new`] with the wizard as it ended, for its
    /// [`Wizard::way`].
    pub fn with_end(
        wizard: Wizard,
        texts: Rc<Texts>,
        on_end: impl Fn(&Wizard) + 'static,
    ) -> Rc<Self> {
        let frame = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(["hazard-frame"])
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .vexpand(true)
            .build();
        let back = style::button(
            "go-previous-symbolic",
            &texts.t("common.back"),
            &["pill", "start"],
        );
        let foot_line = gtk4::Box::builder().build();
        foot_line.append(&back);
        let foot = style::foot_bar(foot_line.upcast_ref());
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .build();
        root.append(&frame);
        root.append(&foot);
        let p = Rc::new(DeletePage {
            root,
            frame,
            foot,
            wizard: RefCell::new(wizard),
            texts,
            under: RefCell::new(None),
            on_end: RefCell::new(Some(Box::new(on_end))),
        });
        {
            // Back leaves without deleting, like Cancel.
            let me = Rc::downgrade(&p);
            back.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.step(false);
                }
            });
        }
        let gone = Rc::downgrade(&p);
        p.root.connect_unrealize(move |_| {
            let Some(p) = gone.upgrade() else { return };
            drop(p.on_end.take());
            p.hide_under(false);
            // Its buttons keep the page: gone from the screen, they go too.
            gtk4::glib::idle_add_local_once(move || {
                while let Some(c) = p.frame.first_child() {
                    p.frame.remove(&c);
                }
            });
        });
        p.render();
        p
    }

    /// The page lies over the whole window, and `under` is what shows there
    /// below the top bar: STOP and LAST CHANCE! take its place, the top bar
    /// stays.
    pub fn stand_over(&self, under: &gtk4::Widget) {
        *self.under.borrow_mut() = Some(under.clone());
    }

    fn hide_under(&self, hide: bool) {
        let under = self.under.borrow();
        let Some(under) = under.as_ref() else { return };
        under.set_opacity(if hide { 0.0 } else { 1.0 });
        let bar = under
            .parent()
            .and_then(|p| under.compute_bounds(&p))
            .map_or(0, |b| b.y() as i32);
        self.root.set_margin_top(if hide { bar } else { 0 });
    }

    /// The two ways as cards side by side, none chosen; `chosen` runs after
    /// each choice. The first card too, for the keyboard.
    fn ways(
        self: &Rc<Self>,
        c: &Choice,
        chosen: Rc<dyn Fn()>,
    ) -> (gtk4::Box, Option<gtk4::CheckButton>) {
        let row = gtk4::Box::builder()
            .spacing(style::px(14))
            .homogeneous(true)
            .halign(gtk4::Align::Center)
            .build();
        row.set_size_request(style::px(if style::roomy() { 940 } else { 840 }), -1);
        row.set_accessible_role(gtk4::AccessibleRole::RadioGroup);
        style::say(&row, text::HOW);
        let mut group: Option<gtk4::CheckButton> = None;
        for way in [Way::Safe, Way::Quick] {
            let (title, time, words) = c.words(way);
            let lines = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(4))
                .hexpand(true)
                .build();
            for (s, class) in [
                (title, "wiz-way"),
                (&time, "wiz-time"),
                (words, "wiz-words"),
            ] {
                let l = style::text(s, &[class], false);
                l.set_xalign(0.0);
                l.set_max_width_chars(39);
                lines.append(&l);
            }
            let card = gtk4::CheckButton::builder()
                .child(&lines)
                .css_classes(["wiz-card"])
                .build();
            card.set_group(group.as_ref());
            style::name(&card, &format!("{title}. {time} {words}"));
            let (me, chosen) = (self.clone(), chosen.clone());
            card.connect_toggled(move |b| {
                if b.is_active() {
                    me.wizard.borrow_mut().way = Some(way);
                    chosen();
                }
            });
            row.append(&card);
            group.get_or_insert(card);
        }
        (row, group)
    }

    fn step(self: &Rc<Self>, forward: bool) {
        {
            let mut w = self.wizard.borrow_mut();
            if forward {
                w.next();
            } else {
                w.cancel();
            }
        }
        // Read the state with the borrow released before calling out.
        let state = self.wizard.borrow().state().clone();
        if let State::Showing(_) = state {
            return self.render();
        }
        // Report the end once: a Cancel pressed after the slide (the page
        // may stay while the caller waits for alpd) changes nothing and
        // must not report the confirm again.
        let end = self.on_end.take();
        if let Some(end) = end {
            let w = self.wizard.borrow().clone();
            end(&w);
        }
    }

    fn render(self: &Rc<Self>) {
        while let Some(c) = self.frame.first_child() {
            self.frame.remove(&c);
        }
        let w = self.wizard.borrow().clone();
        let State::Showing(page) = *w.state() else {
            return;
        };
        let drawn = match page {
            Page::LiveStickOnly => self.live(),
            Page::Popup => self.popup(&w),
            Page::Stop => self.stop(&w),
            Page::LastChance => self.last_chance(&w),
        };
        // STOP and LAST CHANCE in the striped frame; the first popup and the
        // Live notice as a dialog with a yellow edge.
        let striped = matches!(page, Page::Stop | Page::LastChance);
        self.root
            .set_css_classes(if striped { &[] } else { &["wiz-shade"] });
        self.hide_under(striped);
        // With large text the frame needs the room; Cancel does the same.
        self.foot.set_visible(striped && style::roomy());
        self.frame
            .set_css_classes(&[if striped { "hazard-frame" } else { "wiz-popup" }]);
        // The demo's size where it fits: large text on a small screen takes
        // the height it needs.
        let (wide, high) = match (page, style::roomy()) {
            (Page::Popup, _) => (POPUP.0, -1),
            (Page::LiveStickOnly, _) => (680, -1),
            (_, true) => (1078, 578),
            (_, false) => (900, -1),
        };
        self.frame
            .set_size_request(style::px(wide), style::px(high));
        if striped {
            self.frame.append(&in_the_middle(&drawn.inner));
        } else {
            self.frame.append(&drawn.inner);
        }
        // Once the page is on the screen: before that nothing takes the
        // keyboard, and it stayed on the page behind. Cancel first, so
        // Enter never deletes by itself.
        gtk4::glib::idle_add_local_once(move || {
            drawn.first.grab_focus();
        });
    }

    /// The button that leaves everything as it is.
    fn cancel(self: &Rc<Self>, classes: &[&str]) -> gtk4::Button {
        let b = big(&self.texts.t("common.cancel"), classes);
        // Escape presses it.
        b.add_css_class("way-back");
        let me = self.clone();
        b.connect_clicked(move |_| me.step(false));
        b
    }

    /// `b` goes on; the two stand side by side under the page.
    fn answers(self: &Rc<Self>, gap: i32, cancel: &gtk4::Button, b: &gtk4::Button) -> gtk4::Box {
        let me = self.clone();
        b.connect_clicked(move |_| me.step(true));
        let row = gtk4::Box::builder()
            .spacing(style::px(gap))
            .halign(gtk4::Align::Center)
            .css_classes(["wiz-answers"])
            .build();
        row.append(cancel);
        row.append(b);
        row
    }

    /// ALP-OS stays on the stick, the archive goes on the computer's disk.
    fn live(self: &Rc<Self>) -> Drawn {
        let inner = column("wiz-popup-inner", 10);
        if style::roomy() {
            inner.append(&style::hero("dialog-warning-symbolic", Tone::Blue));
        }
        inner.append(&line(text::LIVE_TITLE, &["wiz-title"]));
        inner.append(&line(text::LIVE_ADVICE, &["lead"]));
        inner.append(&start_picture(&self.texts, On::Card));
        inner.append(&with_help(&line(text::LIVE_TEXT, &[]), text::LIVE_HELP));
        let cancel = self.cancel(&[]);
        let go = big(text::LIVE_OK, &["suggested-action"]);
        inner.append(&self.answers(12, &cancel, &go));
        Drawn {
            inner,
            first: cancel.upcast(),
        }
    }

    /// "WINDOWS found on this hard disk".
    fn popup(self: &Rc<Self>, w: &Wizard) -> Drawn {
        let inner = column("wiz-popup-inner", 8);
        let disk = w.glyph(motion::computer()).to_string();
        let zoom = if style::roomy() { 0.74 } else { 0.6 };
        inner.append(&scene(On::Frame, zoom, Picture::Bin { disk }));
        let (title, body) = w.popup();
        inner.append(&line(&title, &["wiz-title"]));
        let body = strong(&body, &["lead"]);
        inner.append(&in_the_box(&body));
        if let Some(said) = &w.archive {
            let l = line(said, &["wiz-unsure", "small"]);
            inner.append(&in_the_box(&l));
        }
        let cancel = self.cancel(&[]);
        let delete = style::button(
            "alp:trash",
            &self.texts.t(w.popup_button()),
            &["destructive-action", "pill", "wiz-btn"],
        );
        inner.append(&self.answers(12, &cancel, &delete));
        Drawn {
            inner,
            first: cancel.upcast(),
        }
    }

    fn stop(self: &Rc<Self>, w: &Wizard) -> Drawn {
        let inner = column("hazard-inner", 14);
        let sign = style::glyph("alp:stop", Tone::Bad, if style::roomy() { 236 } else { 96 });
        sign.set_margin_bottom(style::px(if style::roomy() { 12 } else { 0 }));
        inner.append(&sign);
        inner.append(&strong(
            &format!("You are about to DELETE {}.", w.what_marked()),
            &["wiz-what"],
        ));
        inner.append(&line(text::STOP_UNSURE, &["wiz-unsure"]));
        if let Some(more) = w.stop_more() {
            inner.append(&line(more, &["wiz-more"]));
        }
        let cancel = self.cancel(&["suggested-action"]);
        let go = big(&self.texts.t("common.continue"), &["destructive-action"]);
        inner.append(&self.answers(18, &cancel, &go));
        Drawn {
            inner,
            first: cancel.upcast(),
        }
    }

    /// Two ticks and the slide; for the archive also the way it is deleted.
    fn last_chance(self: &Rc<Self>, w: &Wizard) -> Drawn {
        let two = w.choice.is_some();
        let inner = column("hazard-inner", if two || !style::roomy() { 7 } else { 10 });
        inner.append(&last_title(w));
        inner.append(&with_help(
            &line(text::LAST_WHY, &["wiz-why"]),
            text::LAST_WHY_HELP,
        ));
        let words: &[&str] = if two {
            &["wiz-last", "small"]
        } else {
            &["wiz-last"]
        };
        inner.append(&strong(&w.last_words(), words));
        // The slide (or Enter held for two seconds) is the last
        // confirmation. Locked until both ticks; the wizard itself refuses
        // without them too.
        let me = self.clone();
        let slide = crate::dialogs::Slide::with_texts(&self.texts, text::SLIDE, move || {
            // After this change is done (the step replaces or closes the page).
            let me = me.clone();
            gtk4::glib::idle_add_local_once(move || me.step(true));
        });
        slide.root.set_width_request(style::px(480));
        slide.root.set_halign(gtk4::Align::Center);
        slide.set_open(false);
        let (me, s) = (self.clone(), slide.clone());
        let changed: Rc<dyn Fn()> = Rc::new(move || s.set_open(me.wizard.borrow().can_slide()));
        let mut first = None;
        if let Some(c) = &w.choice {
            if !c.missing.is_empty() {
                let s = format!("{} {}", text::NOT_CONNECTED, c.missing);
                inner.append(&line(&s, words));
            }
            inner.append(&line(text::HOW, words));
            let (ways, card) = self.ways(c, changed.clone());
            inner.append(&ways);
            first = card;
        }
        let (ticks, tick) = self.ticks(w, changed);
        inner.append(&ticks);
        inner.append(&slide.root);
        let cancel = self.cancel(&["suggested-action"]);
        cancel.set_halign(gtk4::Align::Center);
        inner.append(&cancel);
        Drawn {
            inner,
            first: first.unwrap_or(tick).upcast(),
        }
    }

    /// The two ticks, and the first of them for the keyboard; `changed`
    /// runs after each.
    fn ticks(self: &Rc<Self>, w: &Wizard, changed: Rc<dyn Fn()>) -> (gtk4::Box, gtk4::CheckButton) {
        let ticks = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .halign(gtk4::Align::Center)
            .spacing(style::px(if style::roomy() { 10 } else { 4 }))
            .css_classes(["wiz-ticks"])
            .build();
        let tick = |words: &str, set: fn(&mut Wizard, bool)| {
            let t = gtk4::CheckButton::with_label(words);
            let (me, changed) = (self.clone(), changed.clone());
            t.connect_toggled(move |b| {
                set(&mut me.wizard.borrow_mut(), b.is_active());
                changed();
            });
            ticks.append(&t);
            t
        };
        let first = tick(text::TICK_UNDERSTAND, |w, on| w.understood = on);
        tick(w.tick_two(), |w, on| w.not_my_backup = on);
        (ticks, first)
    }
}

/// "LAST CHANCE!" under the papers that fly into the bin; alone where two
/// ways need the room.
fn last_title(w: &Wizard) -> gtk4::Widget {
    let title = line(text::LAST_TITLE, &["wiz-chance"]);
    title.set_accessible_role(gtk4::AccessibleRole::Heading);
    if w.choice.is_some() {
        title.add_css_class("small");
        return title.upcast();
    }
    let from = w.source(motion::computer());
    let zoom = if style::roomy() { 1.0 } else { 0.8 };
    let over = gtk4::Overlay::builder()
        .child(&scene(On::Frame, zoom, Picture::Last { from }))
        .build();
    title.set_valign(gtk4::Align::End);
    title.set_margin_bottom(style::px(12));
    over.add_overlay(&title);
    over.upcast()
}

/// `inner` in the middle of the striped frame; where it does not fit, it
/// scrolls and Cancel is never cut off.
fn in_the_middle(inner: &gtk4::Box) -> gtk4::ScrolledWindow {
    inner.set_valign(gtk4::Align::Center);
    let paper = gtk4::Box::builder().css_classes(["hazard-paper"]).build();
    inner.set_hexpand(true);
    paper.append(inner);
    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .propagate_natural_height(true)
        .propagate_natural_width(true)
        .vexpand(true)
        .child(&paper)
        .css_classes(["hazard-scroll"])
        .build()
}

/// A sample wizard (Windows on the computer's own disk) for the tests.
#[cfg(test)]
pub fn preview_wizard() -> Wizard {
    let a = serde_json::json!({
        "do": "delete",
        "loss": "windows",
        "confirm": ["popup", "stop", "last_chance"],
    });
    Wizard::from_offer(&a, "Internal disk (512 GB)").unwrap_or_else(|| unreachable!())
}
