// SPDX-License-Identifier: AGPL-3.0-or-later
//! What the pages after the answers are made of: the head of a page, a
//! field with its key, a live tick, and a row that says one fact.

use alp_screen::i18n::Texts;
use gtk4::prelude::*;

use crate::plan::parts::column;
use crate::style::{self, Tone};

/// A picture, the title, and one line under it; a "?" stands after the last
/// of the two while there is more to say.
pub struct Head {
    pub root: gtk4::Box,
    pub title: gtk4::Label,
    pub lead: gtk4::Label,
    pub help: Option<style::Help>,
    top: gtk4::Box,
}

impl Head {
    pub fn new(title: &str, lead: &str) -> Self {
        let root = column(0);
        root.add_css_class("set-head");
        let line = |l: &gtk4::Label| {
            let b = gtk4::Box::builder()
                .spacing(style::px(7))
                .halign(gtk4::Align::Center)
                .build();
            b.append(l);
            b
        };
        let title = style::text(title, &["title-1"], true);
        let top = line(&title);
        root.append(&top);
        let words = style::text(lead, &["set-lead"], true);
        root.append(&line(&words));
        words.set_visible(!lead.is_empty());
        Self {
            root,
            title,
            lead: words,
            help: None,
            top,
        }
    }

    /// The picture over the title.
    pub fn over(self, picture: &impl IsA<gtk4::Widget>) -> Self {
        picture.set_margin_bottom(style::px(12));
        self.root.prepend(picture);
        self
    }

    /// The picture before the title.
    pub fn before(self, picture: &impl IsA<gtk4::Widget>) -> Self {
        picture.set_valign(gtk4::Align::Center);
        picture.set_margin_end(style::px(7));
        self.top.prepend(picture);
        self
    }

    /// A "?" with `words`; `spoken` is its name for a screen reader.
    pub fn more(mut self, words: &str, spoken: &str) -> Self {
        let help = style::Help::new(words, spoken);
        match self.lead.parent().and_downcast::<gtk4::Box>() {
            Some(b) if self.lead.get_visible() => b.append(&help.button),
            _ => self.top.append(&help.button),
        }
        self.help = Some(help);
        self
    }

    pub fn say_lead(&self, words: &str) {
        self.lead.set_label(words);
        self.lead.set_visible(!words.is_empty());
    }
}

/// The key of the ALP-OS Password on its gold disc, `whole` px wide.
pub fn gold(icon: &str, size: i32, whole: i32) -> gtk4::Box {
    let i = style::glyph(icon, Tone::Warn, size);
    i.add_css_class("gold");
    i.set_halign(gtk4::Align::Center);
    i.set_hexpand(true);
    let disc = gtk4::Box::builder()
        .css_classes(["gold-disc"])
        .width_request(style::px(whole))
        .height_request(style::px(whole))
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    disc.append(&i);
    disc
}

/// A password field under its name; `key`: the small gold key before it.
pub fn password(name: &str, key: bool) -> (gtk4::Box, gtk4::PasswordEntry) {
    let entry = gtk4::PasswordEntry::builder().hexpand(true).build();
    let field = style::field(name, &entry);
    if key && let Some(l) = field.first_child() {
        let line = gtk4::Box::builder().spacing(style::px(7)).build();
        let key = gold("alp:pwd", 13, 22);
        key.set_hexpand_set(true);
        line.append(&key);
        field.remove(&l);
        line.append(&l);
        field.prepend(&line);
    }
    (field, entry)
}

/// One line of a live tick list: a ring until the rule is met, then a tick.
#[derive(Clone)]
pub struct Tick {
    pub root: gtk4::Box,
    marks: gtk4::Stack,
}

impl Tick {
    pub fn new(s: &str) -> Self {
        let root = gtk4::Box::builder()
            .spacing(style::px(6))
            .css_classes(["tick"])
            .build();
        let marks = gtk4::Stack::new();
        let ring = style::icon("radio-symbolic", 13);
        ring.add_css_class("dim-label");
        marks.add_named(&ring, Some("open"));
        let met = style::glyph("alp:check", Tone::Ok, 16);
        met.add_css_class("sum-tick");
        marks.add_named(&met, Some("met"));
        root.append(&marks);
        root.append(&style::text(s, &["dim-label"], false));
        Tick { root, marks }
    }

    pub fn set(&self, met: bool) {
        self.marks
            .set_visible_child_name(if met { "met" } else { "open" });
        match met {
            true => self.root.add_css_class("met"),
            false => self.root.remove_css_class("met"),
        }
    }
}

/// A fact on a card of its own: an icon tile, its name and a sentence.
pub struct Fact {
    pub root: gtk4::Box,
    pub line: gtk4::Label,
}

impl Fact {
    pub fn new(icon: &str, title: &str, line: &str) -> Self {
        let root = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["fact-row"])
            .build();
        root.append(&style::chip(icon, Tone::Teal, 20));
        let words = column(2);
        words.set_valign(gtk4::Align::Center);
        words.set_hexpand(true);
        words.append(&style::text(title, &["heading"], false));
        let line = style::text(line, &["row-line"], false);
        words.append(&line);
        root.append(&words);
        Self { root, line }
    }
}

/// A coloured line in the middle of a page; `kind`: "warn" or "bad".
pub fn band(icon: Option<&str>, words: &str, kind: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(9))
        .halign(gtk4::Align::Center)
        .css_classes(["set-band", kind])
        .build();
    if let Some(i) = icon {
        b.append(&style::glyph(i, Tone::Warn, 18));
    }
    b.append(&style::text(words, &[], true));
    b
}

/// What the button under it deletes, in red.
pub struct Deletes {
    pub root: gtk4::Box,
    words: gtk4::Label,
}

impl Deletes {
    pub fn new() -> Self {
        let words = style::text("", &[], true);
        words.set_hexpand(true);
        let root = gtk4::Box::builder()
            .spacing(style::px(10))
            .margin_top(style::px(10))
            .css_classes(["ready-deletes"])
            .visible(false)
            .build();
        root.append(&style::glyph("alp:warn", Tone::Warn, 20));
        root.append(&words);
        Self { root, words }
    }

    /// `markup`: [`alp_screen::ready_view::warning`].
    pub fn show(&self, markup: Option<String>) {
        self.root.set_visible(markup.is_some());
        self.words.set_markup(markup.as_deref().unwrap_or_default());
    }
}

/// An error of alpd in the person's words.
pub fn error_text(t: &Texts, e: &alp_screen::api::ApiError) -> String {
    t.err(&e.key, &e.message)
}
