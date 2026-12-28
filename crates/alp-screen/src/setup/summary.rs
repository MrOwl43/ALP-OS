// SPDX-License-Identifier: AGPL-3.0-or-later
//! The lines of "Ready to set up." as in demo 0.28: an icon in its own
//! colour, what it is, the answer, READY, and Change where that question
//! can be opened again. Pressing a line opens its question.

use alp_screen::i18n::Texts;
use gtk4::prelude::*;

use crate::style::{self, Tone};

/// The question a line opens again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Network,
    Zone,
    /// How ALP-OS is set up.
    Way,
    /// The ALP-OS disk.
    System,
    /// The archive's disk.
    Archive,
    Lock,
    Name,
    Password,
}

/// One line's words.
pub struct Line<'a> {
    pub icon: &'a str,
    pub tone: Tone,
    pub title: String,
    pub value: String,
    /// A chip before READY: its words and tone ("Will be deleted").
    pub tag: Option<(String, Tone)>,
    /// Answered (READY); a question that can wait shows none.
    pub ready: bool,
    /// Can be opened again.
    pub change: bool,
}

pub fn line(t: &Texts, l: &Line) -> gtk4::Button {
    let b = gtk4::Box::builder().spacing(style::px(12)).build();
    b.append(&style::chip(l.icon, l.tone, 22));
    let title = style::text(&l.title, &["heading"], false);
    title.set_width_request(style::px(180));
    title.set_valign(gtk4::Align::Center);
    b.append(&title);
    let value = style::text(&l.value, &["sum-value"], false);
    value.set_hexpand(true);
    value.set_valign(gtk4::Align::Center);
    b.append(&value);
    if let Some((words, tone)) = &l.tag {
        b.append(&chip(words, *tone));
    }
    if l.ready {
        b.append(&ready(t, 14));
    }
    if l.change {
        b.append(&chip(&t.t("common.change"), Tone::Blue));
    }
    let row = gtk4::Button::builder()
        .child(&b)
        .css_classes(["sum-row"])
        .build();
    row.set_can_target(l.change);
    row.set_focusable(l.change);
    let mut spoken = vec![l.title.clone(), l.value.clone()];
    spoken.extend(l.tag.iter().map(|(w, _)| w.clone()));
    if l.ready {
        spoken.push(t.t("summary.ready"));
    }
    if l.change {
        spoken.push(t.t("common.change"));
    }
    row.update_property(&[gtk4::accessible::Property::Label(&spoken.join(", "))]);
    row
}

/// READY with the demo's round tick.
pub fn ready(t: &Texts, tick: i32) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(5))
        .css_classes(["pill-chip", Tone::Ok.class()])
        .valign(gtk4::Align::Center)
        .build();
    b.append(&style::glyph("alp:check", Tone::Ok, tick));
    b.append(&gtk4::Label::new(Some(&t.t("summary.ready"))));
    // Its words are in the row's own name.
    b.set_accessible_role(gtk4::AccessibleRole::Presentation);
    b
}

pub fn chip(words: &str, tone: Tone) -> gtk4::Label {
    let c = gtk4::Label::builder()
        .label(words)
        .css_classes(["pill-chip", tone.class()])
        .valign(gtk4::Align::Center)
        .build();
    // Its words are in the row's own name.
    c.set_accessible_role(gtk4::AccessibleRole::Presentation);
    c
}
