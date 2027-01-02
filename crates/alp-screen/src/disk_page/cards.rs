// SPDX-License-Identifier: AGPL-3.0-or-later
//! One disk on the page: its picture, name, size, marks and buttons.

use std::rc::Rc;

use alp_screen::disk_cards::{Button, Card, Chip, Tone};
use alp_screen::drive_icons::with_system;
use gtk4::prelude::*;

use super::DiskPage;
use crate::style;

impl DiskPage {
    /// Name and kind.
    fn names(c: &Card, class: &str) -> gtk4::Box {
        let names = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(3))
            .valign(gtk4::Align::Center)
            .build();
        let (name, kind) = c.names();
        let name = style::text(&style::disk_name(&name), &[class], false);
        name.set_max_width_chars(18);
        names.append(&name);
        if !kind.is_empty() {
            names.append(&style::text(&kind, &["dim-label", "disk-kind"], false));
        }
        names
    }

    /// The marks of a card: what is on the disk, and for an old archive
    /// whether it is locked.
    fn chips_of(&self, c: &Card, narrow: bool) -> gtk4::Box {
        let t = &self.texts;
        let chips = gtk4::Box::builder().valign(gtk4::Align::Center).build();
        style::wrap(&chips, 6);
        for ch in &c.chips {
            let (mark, more) = match ch.system_name() {
                // It can be used, once the system on it is deleted.
                Some(os) if c.locked.is_none() => {
                    let words = t.fill("disk.caution", &[("os", os)]);
                    let mark = pill(&words, "chip-red", Some(("alp:warn", style::Tone::Warn)));
                    // In a row's narrow column it stands on two lines.
                    if narrow && let Some(l) = mark.last_child().and_downcast::<gtk4::Label>() {
                        l.set_wrap(true);
                        l.set_hexpand(true);
                        l.set_max_width_chars(20);
                        // Its own width, not all there is.
                        mark.set_hexpand(false);
                    }
                    let more = match os {
                        "Windows" | "macOS" => "disk.caution.why",
                        _ => "disk.caution.other",
                    };
                    (mark, Some(t.fill(more, &[("os", os)])))
                }
                _ if *ch == Chip::FilesFound && c.locked.is_none() => {
                    (chip(*ch), Some(t.t("disk.files.more")))
                }
                _ => (chip(*ch), None),
            };
            match more {
                None => chips.append(&mark),
                Some(more) => {
                    let b = gtk4::Box::builder().spacing(style::px(6)).build();
                    b.append(&mark);
                    b.append(&style::Help::new(&more, &ch.text()).button);
                    chips.append(&b);
                }
            }
        }
        let Some(encrypted) = c.encrypted else {
            return chips;
        };
        // Under the first mark, as in the demo.
        let two = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .valign(gtk4::Align::Center)
            .build();
        two.append(&chips);
        two.append(&self.lock_mark(encrypted));
        two
    }

    /// "Encrypted" or "Not encrypted", which says more when it is pressed.
    fn lock_mark(&self, encrypted: bool) -> gtk4::Button {
        let t = &self.texts;
        let (key, more, class, icon, ink) = match encrypted {
            true => (
                "home3.chip.encrypted",
                "disk.old.locked",
                "chip-enc",
                "alp:lockC",
                "on-sky",
            ),
            false => (
                "home3.chip.open",
                "disk.old.open",
                "chip-open",
                "alp:lockO",
                "on-lime",
            ),
        };
        let words = t.t(key);
        let inside = gtk4::Box::builder().spacing(style::px(6)).build();
        // On a white card in both looks.
        let mark = |name: &str, size| {
            let i = style::glyph(name, style::Tone::Blue, size);
            i.add_css_class(ink);
            i
        };
        inside.append(&mark(icon, 16));
        inside.append(&gtk4::Label::new(Some(&words)));
        inside.append(&mark("alp:info", 15));
        let b = style::Help::new(&t.t(more), &words).button;
        b.set_child(Some(&inside));
        b.set_css_classes(&["flat", "lock-mark", class]);
        b.set_halign(gtk4::Align::Start);
        b
    }

    /// A card's button and its "?".
    fn button(self: &Rc<Self>, c: &Card, b: &Button) -> gtk4::Box {
        let (classes, icon) = match b.tone {
            Tone::Plain => (vec!["suggested-action"], "alp:check"),
            Tone::Delete => (vec!["destructive-action"], "alp:trash"),
            Tone::Restore => (vec!["restore-action"], "alp:recov"),
        };
        let btn = style::button(icon, &b.label, &classes);
        btn.add_css_class("disk-do");
        if b.tone == Tone::Restore
            && let Some(i) = btn.child().and_then(|c| c.first_child())
        {
            i.remove_css_class("in-words");
            i.add_css_class("on-yellow");
        }
        btn.set_valign(gtk4::Align::Center);
        btn.set_width_request(style::px(198));
        btn.set_hexpand(true);
        let (me, card, what) = (self.clone(), c.clone(), b.clone());
        btn.connect_clicked(move |_| me.press(&card, &what));
        let line = gtk4::Box::builder().spacing(style::px(9)).build();
        line.append(&btn);
        line.append(&style::Help::new(b.help, &b.label).button);
        line
    }

    /// Step 1's card: the picture and the name large, the button along the
    /// bottom.
    pub(super) fn big_card(self: &Rc<Self>, c: &Card, classes: &[&str]) -> gtk4::Box {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(16))
            .css_classes(classes.to_vec())
            .build();
        card.add_css_class("disk-card-big");
        self.mark(&card, c);
        let head = gtk4::Box::builder().spacing(style::px(10)).build();
        let art = drive_icon(c, 72);
        art.add_css_class("disk-art");
        head.append(&art);
        let names = Self::names(c, "disk-name");
        names.set_hexpand(true);
        head.append(&names);
        card.append(&head);
        card.append(&volume(c, true));
        card.append(&self.chips_of(c, false));
        let foot = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(14))
            .vexpand(true)
            .valign(gtk4::Align::End)
            .build();
        foot.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
        for b in &c.buttons {
            foot.append(&self.button(c, b));
        }
        card.append(&foot);
        card
    }

    pub(super) fn card(self: &Rc<Self>, c: &Card, classes: &[&str]) -> gtk4::Box {
        let card = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(classes.to_vec())
            .build();
        self.mark(&card, c);
        let row = gtk4::Box::builder().spacing(style::px(14)).build();
        let art = drive_icon(c, 50);
        art.add_css_class("disk-art-row");
        row.append(&art);
        // With large text on a small screen the size and the marks go under
        // the name, so that the buttons stay in the window. Otherwise every
        // row keeps its columns.
        let stacks = style::narrow() || !style::roomy();
        let words = gtk4::Box::builder().hexpand(true).build();
        match stacks {
            true => style::wrap(&words, 14),
            false => words.set_spacing(style::px(14)),
        }
        let names = Self::names(c, "disk-name");
        names.set_width_request(style::px(226));
        words.append(&names);
        // The size and the marks stay together, so that on a narrow line
        // they go under the name as one, at its left edge, instead of
        // falling apart (QA 0.3 layout #2, 150% text and more).
        let facts = gtk4::Box::builder().valign(gtk4::Align::Center).build();
        match stacks {
            true => style::wrap(&facts, 14),
            false => facts.set_spacing(style::px(14)),
        }
        facts.set_hexpand(true);
        let size = volume(c, false);
        // One width on every card, so the marks line up.
        size.set_width_request(style::px(172));
        facts.append(&size);
        let chips = self.chips_of(c, true);
        if let Some(why) = &c.locked {
            chips.append(&style::text(
                &self.texts.t(&format!("install.reason.{why}")),
                &["disk-why"],
                false,
            ));
        }
        facts.append(&chips);
        words.append(&facts);
        row.append(&words);
        let buttons = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .valign(gtk4::Align::Center)
            .hexpand(false)
            .build();
        // Set, not only left out: the button inside asks for all the room.
        buttons.set_hexpand_set(true);
        // An archive that can be restored: to destroy it stands one step
        // further away.
        let restores = c.buttons.iter().any(|b| b.tone == Tone::Restore);
        let (away, here): (Vec<&Button>, Vec<&Button>) = c
            .buttons
            .iter()
            .partition(|b| restores && b.tone == Tone::Delete);
        for b in here {
            buttons.append(&self.button(c, b));
        }
        row.append(&buttons);
        card.append(&row);
        if !away.is_empty() {
            let more = self.details(c, &away);
            row.append(&more_button(
                &self.texts.fill("disk.more", &[("name", &c.names().0)]),
                &more,
            ));
            card.append(&more);
        }
        card
    }

    /// What is behind "⋯" of an old archive.
    fn details(self: &Rc<Self>, c: &Card, away: &[&Button]) -> gtk4::Box {
        let b = gtk4::Box::builder()
            .spacing(style::px(14))
            .css_classes(["disk-details"])
            .visible(false)
            .build();
        let words = style::text(&self.texts.t("disk.first"), &["dim-label"], false);
        words.set_hexpand(true);
        b.append(&words);
        for a in away {
            let line = self.button(c, a);
            line.set_hexpand(false);
            line.set_hexpand_set(true);
            b.append(&line);
        }
        b
    }

    /// A disk with a system on it has the warning edge, the chosen one a
    /// frame. A click anywhere on a card is its button's, and the small map
    /// shows the disk the pointer or the keyboard is on.
    fn mark(self: &Rc<Self>, card: &gtk4::Box, c: &Card) {
        if c.chips.iter().any(|ch| ch.system()) {
            card.add_css_class("disk-card-system");
        }
        if c.chips.contains(&Chip::YourChoice) {
            card.add_css_class("disk-card-chosen");
        }
        let Some(first) = c.buttons.first().filter(|_| c.locked.is_none()) else {
            return;
        };
        let click = gtk4::GestureClick::new();
        let (me, of, what) = (Rc::downgrade(self), c.clone(), first.clone());
        click.connect_released(move |_, _, _, _| {
            if let Some(me) = me.upgrade() {
                me.press(&of, &what);
            }
        });
        card.add_controller(click);
        let icon = c.drive.icon();
        let show = {
            let me = Rc::downgrade(self);
            move || {
                let about = me.upgrade().and_then(|me| me.about.borrow().clone());
                if let Some(i) = about {
                    style::set_icon(&i, icon);
                }
            }
        };
        let over = gtk4::EventControllerMotion::new();
        let now = show.clone();
        over.connect_enter(move |_, _, _| now());
        card.add_controller(over);
        let keys = gtk4::EventControllerFocus::new();
        keys.connect_enter(move |_| show());
        card.add_controller(keys);
    }
}

fn chip(c: Chip) -> gtk4::Box {
    let (class, icon) = match c {
        Chip::Recommended | Chip::YourChoice => ("chip-ok", Some(("alp:check", style::Tone::Ok))),
        Chip::Empty | Chip::NotAvailable => ("chip-plain", None),
        Chip::FilesFound => ("chip-warn", Some(("alp:folder", style::Tone::Warn))),
        Chip::Encrypted | Chip::Has(_) | Chip::HasAlpOs => ("chip-warn", None),
        Chip::OldArchive => ("chip-ok", None),
    };
    pill(&c.text(), class, icon)
}

/// A small rounded label, with an icon before its words.
fn pill(words: &str, class: &str, icon: Option<(&str, style::Tone)>) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(5))
        .valign(gtk4::Align::Center)
        .css_classes(["disk-chip", class])
        .build();
    if let Some((name, tone)) = icon {
        b.append(&style::glyph(name, tone, 16));
    }
    let l = style::text(words, &[], false);
    l.set_wrap(false);
    b.append(&l);
    b
}

/// The disk, or the computer with the logo of the system on it.
fn drive_icon(c: &Card, size: i32) -> gtk4::Image {
    let name = with_system(c.drive, c.system, style::motion::computer());
    let i = style::glyph(name, style::Tone::Blue, size);
    i.add_css_class("disk-blue");
    i.set_valign(gtk4::Align::Center);
    i
}

/// The ring, the free space and the bar of an empty disk; the size alone
/// for a disk whose free space nobody knows before it is opened.
fn volume(c: &Card, big: bool) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(12))
        .valign(gtk4::Align::Center)
        .css_classes(["disk-volume"])
        .build();
    if c.size.is_empty() {
        return b;
    }
    if !c.chips.contains(&Chip::Empty) {
        let size = style::text(&c.size, &["heading"], false);
        size.set_wrap(false);
        b.append(&size);
        return b;
    }
    let part = |class: &str| {
        gtk4::Box::builder()
            .css_classes(if big { vec![class, "big"] } else { vec![class] })
            .valign(gtk4::Align::Center)
            .build()
    };
    b.append(&part("disk-ring"));
    let words = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(6))
        .hexpand(big)
        .valign(gtk4::Align::Center)
        .build();
    let size = gtk4::glib::markup_escape_text(&c.size);
    let l = style::text("", &["disk-free"], false);
    l.set_markup(&format!(
        "<b>{size}</b> <span alpha=\"73%\">free of {size}</span>"
    ));
    l.set_wrap(false);
    words.append(&l);
    let bar = part("disk-bar");
    bar.set_width_request(style::px(if big { 145 } else { 125 }));
    words.append(&bar);
    b.append(&words);
    b
}

/// "⋯", which opens and closes `inside`.
fn more_button(name: &str, inside: &gtk4::Box) -> gtk4::ToggleButton {
    let b = gtk4::ToggleButton::builder()
        .child(&style::icon("view-more-horizontal-symbolic", 20))
        .css_classes(["flat", "disk-more"])
        .valign(gtk4::Align::Center)
        .build();
    b.update_property(&[gtk4::accessible::Property::Label(name)]);
    b.update_state(&[gtk4::accessible::State::Expanded(Some(false))]);
    let inside = inside.clone();
    b.connect_toggled(move |b| {
        let open = b.is_active();
        inside.set_visible(open);
        b.update_state(&[gtk4::accessible::State::Expanded(Some(open))]);
    });
    b
}
