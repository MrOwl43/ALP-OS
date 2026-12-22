// SPDX-License-Identifier: AGPL-3.0-or-later
//! "What should the second disk do?" (UX review 2026-12-22, proposal 6):
//! two pictures side by side, each with the answer to "one disk breaks?"
//! and the room it gives. A second copy is the default (owner 2026-12-21).
//! Pure drawing and one answer; install.rs asks and plans.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::disk_cards::{SecondDisk, best_second, two_disk_room};
use alp_screen::i18n::Texts;
use alp_screen::model::home;
use gtk4::prelude::*;

use crate::style;

pub struct SecondView {
    pub root: gtk4::Box,
    /// "Use one disk only" (install.rs plans without a second disk).
    pub one: gtk4::Button,
    texts: Rc<Texts>,
    keep: gtk4::ToggleButton,
    more: gtk4::ToggleButton,
    keep_room: gtk4::Label,
    more_room: gtk4::Label,
    lead: gtk4::Label,
    /// Which second disk, shown only when there is more than one.
    which: gtk4::Box,
    drop: gtk4::DropDown,
    disks: RefCell<(u64, Vec<SecondDisk>)>,
}

/// Two disks with four photos each: the same ones, or others.
fn picture(same: bool, names: [String; 2]) -> gtk4::Box {
    const A: [(f64, f64, f64); 4] = [
        (0.35, 0.66, 0.91),
        (0.96, 0.62, 0.32),
        (0.40, 0.62, 0.35),
        (0.83, 0.36, 0.47),
    ];
    const B: [(f64, f64, f64); 4] = [
        (0.60, 0.49, 0.85),
        (0.85, 0.74, 0.45),
        (0.25, 0.47, 0.62),
        (0.65, 0.43, 0.25),
    ];
    let row = gtk4::Box::builder()
        .spacing(style::px(16))
        .halign(gtk4::Align::Center)
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .build();
    for (i, name) in names.into_iter().enumerate() {
        let tiles = if i == 0 || same { A } else { B };
        let a = gtk4::DrawingArea::builder()
            .content_width(style::px(84))
            .content_height(style::px(56))
            .build();
        a.set_draw_func(move |_, c, w, h| {
            let (w, h) = (f64::from(w), f64::from(h));
            let gap = w * 0.05;
            let (tw, th) = ((w - gap) / 2.0, (h - gap) / 2.0);
            for (n, (r, g, b)) in tiles.iter().enumerate() {
                let x = (n % 2) as f64 * (tw + gap);
                let y = (n / 2) as f64 * (th + gap);
                c.set_source_rgb(*r, *g, *b);
                c.rectangle(x, y, tw, th);
                let _ = c.fill();
            }
        });
        let disk = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(4))
            .css_classes(["two-disk"])
            .build();
        disk.append(&a);
        disk.append(&style::text(&name, &["caption"], true));
        row.append(&disk);
    }
    row
}

impl SecondView {
    pub fn new(texts: Rc<Texts>) -> Self {
        let t = &texts;
        let names = || [t.t("install.two.disk1"), t.t("install.two.disk2")];
        let card = |same: bool, title: &str, breaks: &str, class: &str, chip: bool| {
            let col = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(8))
                .build();
            col.append(&picture(same, names()));
            col.append(&style::text(&t.t(title), &["title-3"], true));
            if chip {
                let c = style::chip_label(&t.t("install.best.rec"), "chip-ok");
                c.set_halign(gtk4::Align::Center);
                col.append(&c);
            }
            col.append(&style::text(
                &t.t("install.two.breaks"),
                &["heading", class],
                true,
            ));
            col.append(&style::text(&t.t(breaks), &[], true));
            let room = style::text("", &["dim-label"], true);
            room.set_valign(gtk4::Align::End);
            room.set_vexpand(true);
            col.append(&room);
            let b = gtk4::ToggleButton::builder()
                .child(&col)
                .css_classes(["choice-card"])
                .hexpand(true)
                .build();
            (b, room)
        };
        let (keep, keep_room) = card(
            true,
            "install.two.mirror",
            "install.two.mirror.breaks",
            "success",
            true,
        );
        let (more, more_room) = card(
            false,
            "install.two.all",
            "install.two.all.breaks",
            "warning",
            false,
        );
        more.set_group(Some(&keep));
        keep.set_active(true);
        let pair = gtk4::Box::builder()
            .spacing(style::px(14))
            .homogeneous(true)
            .build();
        pair.append(&keep);
        pair.append(&more);
        let lead = style::text("", &["dim-label"], false);
        let drop = gtk4::DropDown::from_strings(&[]);
        drop.set_hexpand(true);
        let which = gtk4::Box::builder().spacing(style::px(12)).build();
        let label = gtk4::Label::new(Some(&t.t("install.two.which")));
        label.set_mnemonic_widget(Some(&drop));
        which.append(&label);
        which.append(&drop);
        let one = gtk4::Button::builder()
            .label(t.t("install.two.one"))
            .css_classes(["flat", "pill"])
            .halign(gtk4::Align::Center)
            .build();
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(14))
            .build();
        root.append(&lead);
        root.append(&pair);
        root.append(&which);
        root.append(&one);
        SecondView {
            root,
            one,
            texts: texts.clone(),
            keep,
            more,
            keep_room,
            more_room,
            lead,
            which,
            drop,
            disks: RefCell::new((0, Vec::new())),
        }
    }

    /// Called when another second disk is picked (new room figures).
    pub fn connect(self: &Rc<Self>) {
        let me = Rc::downgrade(self);
        self.drop.connect_selected_notify(move |_| {
            if let Some(me) = me.upgrade() {
                me.sync_room();
            }
        });
    }

    /// The question for the first disk (`name`, exact size) and the disks
    /// that can join it. A second copy is the default each time.
    pub fn show(&self, name: &str, bytes: u64, disks: Vec<SecondDisk>) {
        self.lead
            .set_label(&self.texts.fill("install.two.sub", &[("name", name)]));
        let words: Vec<String> = disks
            .iter()
            .map(|d| format!("{}, {}", d.title, d.size))
            .collect();
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let best = best_second(bytes, &disks);
        self.which.set_visible(disks.len() > 1);
        *self.disks.borrow_mut() = (bytes, disks);
        self.drop.set_model(Some(&gtk4::StringList::new(&words)));
        self.drop
            .set_selected(best.map_or(gtk4::INVALID_LIST_POSITION, |i| i as u32));
        self.keep.set_active(true);
        self.sync_room();
    }

    fn sync_room(&self) {
        let d = self.disks.borrow();
        let room = |all: bool| {
            d.1.get(self.drop.selected() as usize)
                .and_then(|s| two_disk_room(d.0, s.size_bytes, all))
                .map(|b| {
                    self.texts
                        .fill("install.two.room", &[("size", &home::size(b))])
                })
                .unwrap_or_default()
        };
        self.keep_room.set_label(&room(false));
        self.more_room.set_label(&room(true));
    }

    /// The second disk picked, and whether both become one big space.
    pub fn picked(&self) -> Option<(String, bool)> {
        let d = self.disks.borrow();
        let s = d.1.get(self.drop.selected() as usize)?;
        Some((s.disk.clone(), self.more.is_active()))
    }
}
