// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > All disks, as in demo 0.28: every disk connected, what it is
//! and what is on it. Nothing here changes a disk; the button opens the
//! Disks page (behind the password).

use std::cell::Cell;
use std::rc::Rc;

use alp_screen::diskfacts;
use alp_screen::model::home::size;
use alp_screen::set::{self, DiskItem};
use gtk4::prelude::*;
use libadwaita::prelude::*;

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

pub struct AllDisks {
    ctx: Ctx,
    pub root: gtk4::Box,
    list: gtk4::ListBox,
    note: style::Note,
    asked: Cell<bool>,
    again: Cell<bool>,
}

impl AllDisks {
    /// The list; read again each time the tab opens.
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let list = gtk4::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk4::SelectionMode::None)
            .build();
        let note = style::Note::new("", "");
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
            .build();
        root.append(&list);
        root.append(&note.root);
        let u = Rc::new(AllDisks {
            ctx: ctx.clone(),
            root,
            list,
            note,
            asked: Cell::new(false),
            again: Cell::new(false),
        });
        // The page keeps it: it lives as long as Settings.
        let v = u.clone();
        u.root.connect_map(move |_| v.load());
        u
    }

    fn load(self: &Rc<Self>) {
        // Opened again meanwhile: a disk may have come or gone.
        if self.asked.replace(true) {
            self.again.set(true);
            return;
        }
        let u = self.clone();
        self.ctx.run(
            |c| c.get("live/disks"),
            move |r| {
                u.asked.set(false);
                match r {
                    Ok(v) => u.show(&set::disks(&v)),
                    Err(e) => {
                        // No old list beside "it did not work".
                        u.show(&[]);
                        u.note.say("bad", &u.ctx.texts.err(&e.key, &e.message));
                    }
                }
                if u.again.take() {
                    u.load();
                }
            },
        );
    }

    fn show(&self, disks: &[DiskItem]) {
        while let Some(c) = self.list.first_child() {
            self.list.remove(&c);
        }
        self.note.set("");
        self.list.set_visible(!disks.is_empty());
        for d in disks {
            let row = crate::icon_row(
                &gtk4::glib::markup_escape_text(&d.title()),
                own_system_icon(d).unwrap_or_else(|| diskfacts::icon(d)),
                if diskfacts::icon(d) == "alp:usb" {
                    Tone::Violet
                } else {
                    Tone::Blue
                },
            );
            let mut line = format!(
                "{} · {}",
                self.ctx.t(diskfacts::kind_key(d)),
                size(d.size_bytes)
            );
            // Only of a disk that is open: ALP-OS opens none just to look.
            if let Some(room) = d.facts.room(&self.ctx.texts) {
                line = format!("{line} · {room}");
            }
            row.set_subtitle(&line);
            let (key, tone) = holds(d);
            if key == "alldisks.os" {
                row.add_suffix(&style::pill("alp:lockC", &self.ctx.t(key), tone).root);
                self.list.append(&row);
                continue;
            }
            if d.role == "backup" {
                // The archive stands out from every other disk (demo).
                let p = style::pill("alp:pics", &self.ctx.t(key), tone);
                p.root.set_css_classes(&["pill-chip", "archive-chip"]);
                if let Some(i) = p.root.first_child() {
                    i.add_css_class("on-colour");
                }
                row.add_suffix(&p.root);
                self.list.append(&row);
                continue;
            }
            row.add_suffix(
                &gtk4::Label::builder()
                    .label(self.ctx.t(key))
                    .css_classes(["pill-chip", tone.class()])
                    .valign(gtk4::Align::Center)
                    .build(),
            );
            self.list.append(&row);
        }
    }
}

/// The demo's computer with the Windows or macOS logo, for the disk this
/// computer's own system is on.
fn own_system_icon(d: &DiskItem) -> Option<&'static str> {
    let laptop = matches!(
        style::motion::computer(),
        alp_screen::pictures::Computer::Laptop
    );
    Some(match (d.os.as_deref()?, laptop) {
        ("windows", true) => "alp:laptopwin",
        ("windows", false) => "alp:displaywin",
        ("macos", true) => "alp:laptopmac",
        ("macos", false) => "alp:displaymac",
        _ => return None,
    })
}

/// What is on the disk, in the demo's words. An operating system of the
/// computer itself is named with a lock (owner, 2026-12-24). A partition is
/// no proof of files: a new stick has one too (owner, 0.3.65).
fn holds(d: &DiskItem) -> (&'static str, Tone) {
    match d.role.as_str() {
        "system" => ("alldisks.system", Tone::Blue),
        "backup" => ("alldisks.archive", Tone::Ok),
        _ if d.os.is_some() => ("alldisks.os", Tone::Blue),
        _ if d.parts.is_empty() || d.facts.empty == Some(true) => ("alldisks.empty", Tone::Grey),
        _ if d.facts.empty == Some(false) => ("alldisks.files", Tone::Grey),
        _ => ("alldisks.maybe", Tone::Grey),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_disk_says_what_is_on_it() {
        let v = json!({"disks": [
            {"id": "a", "name": "sda", "model": "Stick", "kind": "stick", "role": "system", "size_bytes": 1, "parts": []},
            {"id": "b", "name": "sdb", "model": "WD", "kind": "external", "role": "backup", "size_bytes": 1, "parts": []},
            {"id": "c", "name": "sdc", "model": "New", "kind": "external", "role": "other", "size_bytes": 1, "parts": []},
            {"id": "d", "name": "sdd", "model": "Old", "kind": "external", "role": "other", "size_bytes": 1,
             "parts": [{"partuuid": "p", "label": "X", "name": "sdd1", "fs": "ntfs", "size_bytes": 1}]},
            {"id": "e", "name": "nvme0n1", "model": "In", "kind": "internal", "role": "other", "size_bytes": 1, "os": "windows",
             "parts": [{"partuuid": "q", "label": "", "name": "nvme0n1p3", "fs": "ntfs", "size_bytes": 1}]}]});
        let mut keys: Vec<_> = set::disks(&v).iter().map(|d| holds(d).0).collect();
        let known = |empty: bool| {
            let mut d = set::disks(&v)
                .into_iter()
                .find(|d| d.name == "sdd")
                .unwrap();
            d.facts.empty = Some(empty);
            holds(&d).0
        };
        assert_eq!(
            (known(true), known(false)),
            ("alldisks.empty", "alldisks.files")
        );
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "alldisks.archive",
                "alldisks.empty",
                "alldisks.maybe",
                "alldisks.os",
                "alldisks.system"
            ]
        );
    }
}
