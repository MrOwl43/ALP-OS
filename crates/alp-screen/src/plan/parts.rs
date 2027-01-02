// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the setup's first pages are made of: their bottom bar, the large
//! cards, the buttons between them, and the line from one picture to another.

use std::rc::{Rc, Weak};

use alp_screen::i18n::Texts;
use alp_screen::pictures::{Computer, Ink};
use gtk4::prelude::*;
use libadwaita as adw;

use crate::style::{self, Tone};

/// What a press does; nothing once its pages are gone.
pub fn act<T: 'static>(me: &Weak<T>, f: impl Fn(&Rc<T>) + 'static) -> impl Fn() + 'static {
    let me = me.clone();
    move || {
        if let Some(me) = me.upgrade() {
            f(&me);
        }
    }
}

/// The bottom bar of a page: Back, `start`, the line in the middle, and the
/// main button.
pub struct Foot {
    pub bar: gtk4::Box,
    pub back: gtk4::Button,
    pub why: gtk4::Label,
    pub wait: gtk4::Spinner,
    pub go: gtk4::Button,
}

impl Foot {
    pub fn new(t: &Texts, start: &[&gtk4::Widget]) -> Self {
        let back = style::button("go-previous-symbolic", &t.t("common.back"), &["pill"]);
        let go = style::button(
            "go-next-symbolic",
            &t.t("common.continue"),
            &["suggested-action", "pill"],
        );
        let why = style::text("", &["foot-why"], true);
        let wait = gtk4::Spinner::builder()
            .spinning(true)
            .visible(false)
            .build();
        let middle = gtk4::Box::builder()
            .spacing(style::px(9))
            .hexpand(true)
            .halign(gtk4::Align::Center)
            .build();
        middle.append(&wait);
        middle.append(&why);
        let bar = gtk4::Box::builder().spacing(style::px(12)).build();
        bar.append(&back);
        for w in start {
            bar.append(*w);
        }
        bar.append(&middle);
        bar.append(&go);
        for w in [back.upcast_ref::<gtk4::Widget>(), go.upcast_ref()] {
            w.set_valign(gtk4::Align::Center);
        }
        Self {
            bar,
            back,
            why,
            wait,
            go,
        }
    }

    /// Without a way back.
    pub fn ahead(t: &Texts, go: &str) -> Self {
        let f = Self::new(t, &[]);
        f.back.set_visible(false);
        style::set_button_text(&f.go, go);
        f
    }

    /// A quieter button before the main one.
    pub fn beside(&self, words: &str) -> gtk4::Button {
        let b = gtk4::Button::builder()
            .label(words)
            .css_classes(["flat", "foot-pill"])
            .valign(gtk4::Align::Center)
            .build();
        self.bar
            .insert_child_after(&b, self.go.prev_sibling().as_ref());
        b
    }

    /// What is said in the middle; `wait`: something is being looked at.
    pub fn say(&self, words: &str, wait: bool) {
        self.why.set_label(words);
        self.why.remove_css_class("error");
        self.wait.set_visible(wait);
    }

    pub fn fail(&self, words: &str) {
        self.say(words, false);
        self.why.add_css_class("error");
    }
}

/// `w` in the middle of a page, `width` wide where there is room.
pub fn middle(w: &impl IsA<gtk4::Widget>, width: i32) -> adw::Clamp {
    let c = style::clamp(width);
    c.set_child(Some(w));
    c
}

/// A page of the setup; `bare`: on the landscape itself, without a sheet.
pub fn page(inside: &impl IsA<gtk4::Widget>, foot: &Foot, width: i32, bare: bool) -> gtk4::Box {
    let p = style::panel_pinned(&[inside.upcast_ref()], foot.bar.upcast_ref(), width);
    if bare && let Some(panel) = style::find_class(p.upcast_ref(), "panel") {
        panel.add_css_class("bare");
    }
    p
}

/// The roomier sheet of "Create your password" and "Lock your archive?".
pub fn page_wide(inside: &impl IsA<gtk4::Widget>, foot: &Foot) -> gtk4::Box {
    let p = page(inside, foot, 960, false);
    p.add_css_class("pg-wide");
    p
}

pub fn column(gap: i32) -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(gap))
        .build()
}

/// One of two answers side by side (demo `.pk62`). A press chooses it, one
/// more goes on.
pub struct Choice {
    pub root: gtk4::Overlay,
    pub button: gtk4::Button,
    pub help: style::Help,
    /// What stands under the name.
    pub lines: gtk4::Box,
    picture: gtk4::Box,
    ring: gtk4::Box,
    tick: gtk4::Image,
    recommended: gtk4::Box,
}

impl Choice {
    pub fn new(t: &Texts, name: &str) -> Self {
        let picture = gtk4::Box::builder()
            .halign(gtk4::Align::Center)
            .height_request(style::px(80))
            .build();
        let inside = column(3);
        inside.append(&picture);
        let title = style::text(name, &["pick-name"], true);
        inside.append(&title);
        let lines = column(6);
        inside.append(&lines);
        let button = gtk4::Button::builder()
            .child(&inside)
            .css_classes(["flat", "pick-card"])
            .accessible_role(gtk4::AccessibleRole::Radio)
            .build();
        button.update_property(&[gtk4::accessible::Property::Label(name)]);
        let root = gtk4::Overlay::builder()
            .child(&button)
            .css_classes(["pick"])
            .build();
        let corner = |w: &gtk4::Widget, side: gtk4::Align, gap: i32| {
            w.set_halign(side);
            w.set_valign(gtk4::Align::Start);
            w.set_margin_top(style::px(gap));
            w.set_margin_start(style::px(gap));
            w.set_margin_end(style::px(gap));
            root.add_overlay(w);
        };
        let ring = gtk4::Box::builder()
            .css_classes(["pick-ring"])
            .can_target(false)
            .build();
        let tick = style::glyph("alp:done", Tone::Blue, 26);
        tick.add_css_class("in-pine");
        tick.set_can_target(false);
        corner(ring.upcast_ref(), gtk4::Align::End, 15);
        corner(tick.upcast_ref(), gtk4::Align::End, 14);
        let help = style::Help::new("", name);
        help.button.add_css_class("large");
        corner(help.button.upcast_ref(), gtk4::Align::Start, 14);
        let recommended = gtk4::Box::builder()
            .css_classes(["pick-rec"])
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::End)
            .can_target(false)
            .build();
        recommended.append(&style::text(&t.t("plan.recommended"), &[], false));
        root.add_overlay(&recommended);
        Self {
            root,
            button,
            help,
            lines,
            picture,
            ring,
            tick,
            recommended,
        }
    }

    pub fn picture(&self, name: &str) {
        clear(&self.picture);
        let i = style::glyph(name, Tone::Blue, 72);
        i.add_css_class("in-picture");
        i.add_css_class("own-colours");
        self.picture.append(&i);
    }

    pub fn show(&self, chosen: bool, recommended: bool) {
        self.ring.set_visible(!chosen);
        self.tick.set_visible(chosen);
        self.recommended.set_visible(recommended);
        mark(&self.button, chosen);
        self.button
            .update_state(&[gtk4::accessible::State::Checked(if chosen {
                gtk4::AccessibleTristate::True
            } else {
                gtk4::AccessibleTristate::False
            })]);
    }
}

/// The class `sel` only while it is chosen.
pub fn mark(w: &impl IsA<gtk4::Widget>, on: bool) {
    if on {
        w.add_css_class("sel");
    } else {
        w.remove_css_class("sel");
    }
}

pub fn clear(b: &gtk4::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

/// Two cards side by side, one over the other where the text is large.
pub fn pair(a: &Choice, b: &Choice) -> gtk4::Box {
    let row = gtk4::Box::builder()
        .halign(gtk4::Align::Center)
        .homogeneous(true)
        .spacing(style::px(20))
        .build();
    for c in [a, b] {
        c.root.set_width_request(style::px(330));
        row.append(&c.root);
    }
    row
}

/// A rounded button between the cards and the bottom bar: an icon, the
/// words, and a thin arrow.
pub fn link(icon: &str, words: &str, class: &str, ink: &str) -> gtk4::Button {
    let i = style::glyph(icon, Tone::Blue, 18);
    i.add_css_class(ink);
    let b = gtk4::Box::builder().spacing(style::px(9)).build();
    b.append(&i);
    let l = style::text(words, &[], false);
    l.set_natural_wrap_mode(gtk4::NaturalWrapMode::None);
    b.append(&l);
    let arrow = gtk4::Label::builder().label("\u{203a}").build();
    b.append(&arrow);
    let button = gtk4::Button::builder()
        .child(&b)
        .css_classes(["flat", "way-link", class])
        .build();
    button.update_property(&[gtk4::accessible::Property::Label(words)]);
    button
}

/// Red words under a card: the warning triangle and what is deleted.
pub fn red(words: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(5))
        .halign(gtk4::Align::Center)
        .build();
    b.append(&style::glyph("alp:warn", Tone::Warn, 15));
    b.append(&style::text(words, &["pick-red"], true));
    b
}

/// A numbered disc.
pub fn number(n: &str) -> gtk4::Label {
    gtk4::Label::builder()
        .label(n)
        .css_classes(["path-no"])
        .valign(gtk4::Align::Center)
        .build()
}

/// Two photos on a folder: what goes onto the archive's disk.
pub fn media(size: i32) -> gtk4::Image {
    let ink = Ink::card(style::dark());
    let (t, paper) = (ink.text, ink.paper);
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 -4 60 60\">\
         <path fill=\"{t}\" d=\"M3 10Q3 6 7 6H20Q22 6 24 8L28 12H43Q47 12 47 16V34Q47 38 43 38H7Q3 38 3 34Z\"/>\
         <path d=\"M3 17H47\" stroke=\"{paper}\" stroke-width=\"2\"/>\
         <g transform=\"translate(25 24)\"><rect x=\"-1\" y=\"-1\" width=\"34\" height=\"26\" rx=\"5\" fill=\"{t}\" \
         stroke=\"{paper}\" stroke-width=\"3\"/><circle cx=\"23\" cy=\"6.5\" r=\"3\" fill=\"{paper}\"/>\
         <path d=\"M3 20L12 8L19 16L23 12L29 20Z\" fill=\"{paper}\"/></g></svg>"
    );
    let i = gtk4::Image::builder()
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .build();
    style::paint_drawing(&i, &svg, size, t);
    i
}

/// This computer, as a place for ALP-OS or for the archive.
pub fn computer_front() -> &'static str {
    match style::motion::computer() {
        Computer::Laptop => "alp:laptop",
        Computer::Desktop => "alp:tower",
    }
}

/// The same with its keyboard, at the end of a line.
pub fn computer_top() -> &'static str {
    match style::motion::computer() {
        Computer::Laptop => "alp:laptoptop",
        Computer::Desktop => "alp:display",
    }
}

/// A word over a thin line with its point at the end; `now`: a dot runs
/// along it.
pub fn track(words: &str, now: bool) -> gtk4::Box {
    let w = style::text(words, &["path-word"], true);
    w.set_wrap(false);
    let line = gtk4::Box::builder()
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .margin_start(style::px(7))
        .css_classes(if now {
            vec!["path-arrow", "runs"]
        } else {
            vec!["path-arrow"]
        })
        .build();
    let point = style::icon("go-next-symbolic", 11);
    point.add_css_class("path-point");
    let arrow = gtk4::Box::builder().margin_top(style::px(2)).build();
    arrow.append(&line);
    arrow.append(&point);
    let track = column(0);
    track.set_valign(gtk4::Align::Center);
    track.set_hexpand(true);
    track.append(&w);
    track.append(&arrow);
    track
}

/// A picture in the colour of the words around it.
pub fn in_words(name: &str, size: i32) -> gtk4::Image {
    let i = style::glyph(name, Tone::Blue, size);
    i.add_css_class("in-words");
    i.set_valign(gtk4::Align::Center);
    i
}
