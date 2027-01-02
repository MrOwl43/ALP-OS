// SPDX-License-Identifier: AGPL-3.0-or-later
//! The top of the page: which step this is, the question and the small map.

use alp_screen::disk_cards::{Card, Cards, Page};
use alp_screen::i18n::Texts;
use gtk4::prelude::*;

use super::DiskPage;
use crate::plan::parts::{self, in_words};
use crate::style;

impl DiskPage {
    /// The page's words: step line, title, lead.
    fn heading(page: Page) -> (&'static str, &'static str, &'static str) {
        match page {
            Page::FullSystem => ("disk.step.os", "disk.title.os", "disk.lead.os"),
            Page::Restore => (
                "disk.step.archive",
                "disk.title.restore",
                "disk.lead.restore",
            ),
            Page::LiveArchive => ("disk.step.archive", "disk.title.archive", "disk.lead.live"),
            _ => (
                "disk.step.archive",
                "disk.title.archive",
                "disk.lead.archive",
            ),
        }
    }

    /// The page's words, and the small map beside them.
    pub(super) fn head(&self, page: Page, cards: &Cards, holds_os: Option<&Card>) -> gtk4::Box {
        let t = &self.texts;
        let (step, title, lead) = Self::heading(page);
        let words = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        // The archive that is open comes along: one disk is asked for, not
        // the first of two.
        let only = page == Page::FullSystem && cards.keeps_archive();
        if !only {
            words.append(&step_line(&t.t(step), page != Page::FullSystem));
        }
        let name = gtk4::Box::builder().spacing(style::px(10)).build();
        if page != Page::FullSystem {
            name.append(&style::glyph("alp:pics", style::Tone::Blue, 30));
        }
        let title = style::text(&t.t(title), &["disk-title"], false);
        title.set_max_width_chars(-1);
        name.append(&title);
        words.append(&name);
        let about = gtk4::Box::builder().spacing(style::px(7)).build();
        // Nothing is asked where there is nothing to choose.
        let lead = match () {
            () if only && cards.only_locked() && cards.keeps_archive_inside() => "disk.lead.kept",
            () if only && cards.only_locked() => "disk.lead.kept_out",
            () => lead,
        };
        let lead = style::text(&t.t(lead), &["dim-label"], false);
        lead.set_max_width_chars(-1);
        about.append(&lead);
        if matches!(page, Page::FullArchive | Page::LiveArchive) {
            let tip = t.t("disk.tip");
            about.append(&style::Help::new(&tip, title.label().as_str()).button);
        }
        words.append(&about);
        let first = match page {
            Page::Restore => cards.old_archives.first(),
            _ => cards.disks.first(),
        };
        // With no disk to choose: the kind this page is for.
        let none = match page {
            Page::FullSystem => "alp:ssd",
            _ => "alp:exthdd",
        };
        let (map, about) = path_map(
            t,
            page,
            holds_os.map_or("alp:ssd", |c| c.drive.icon()),
            first.map_or(none, |c| c.drive.icon()),
        );
        self.about.replace(Some(about));
        let head = gtk4::Box::builder()
            .spacing(style::px(20))
            .margin_bottom(style::px(5))
            .build();
        head.append(&words);
        if !only {
            head.append(&map);
        }
        head
    }
}

/// The small map beside the title: ALP-OS from the stick (or onto the
/// computer), and the photos onto the archive's disk, or back from it. The
/// part this page is not about stands back; a finished first part has a
/// tick. The second part is the picture of the disk it is about, `disk` at
/// first and then the one the pointer or the keyboard is on.
fn path_map(t: &Texts, page: Page, os: &str, disk: &str) -> (gtk4::Box, gtk4::Image) {
    let map = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .valign(gtk4::Align::Center)
        .css_classes(["path-map"])
        .build();
    let on_os = page == Page::FullSystem;
    let full = matches!(page, Page::FullSystem | Page::FullArchive);
    let computer = || in_words(parts::computer_top(), 45);
    let about = in_words(disk, 43);
    let first = match (on_os, full) {
        (true, _) => about.clone(),
        (_, true) => in_words(os, 41),
        _ => in_words("alp:usbr", 43),
    };
    let (from, to) = match page {
        Page::Restore => (about.clone(), computer()),
        Page::FullSystem => (parts::media(54), in_words("alp:exthdd", 43)),
        _ => (parts::media(54), about.clone()),
    };
    let os_words = t.t(if page == Page::LiveArchive {
        "disk.map.live"
    } else {
        "disk.map.os"
    });
    let lines = [
        ("1", first, os_words, computer(), on_os),
        ("2", from, t.t("disk.map.archive"), to, !on_os),
    ];
    for (n, from, words, to, now) in lines {
        let l = gtk4::Box::builder()
            .spacing(style::px(7))
            .css_classes(["path-line"])
            .build();
        let num = gtk4::Overlay::builder().child(&parts::number(n)).build();
        num.set_valign(gtk4::Align::Center);
        if !on_os && n == "1" {
            num.add_overlay(
                &gtk4::Label::builder()
                    .label("\u{2713}")
                    .css_classes(["path-done"])
                    .halign(gtk4::Align::End)
                    .valign(gtk4::Align::End)
                    .build(),
            );
        }
        l.append(&num);
        from.set_width_request(style::px(54));
        to.set_width_request(style::px(54));
        l.append(&from);
        l.append(&parts::track(&words, now));
        l.append(&to);
        if !now {
            l.set_opacity(if on_os { 0.68 } else { 0.55 });
        }
        map.append(&l);
    }
    // Set, not only left out: the arrows inside ask for all the room.
    map.set_hexpand(false);
    (map, about)
}

/// Two short bars before "Step 1: ALP-OS": which of the two disks this is.
fn step_line(step: &str, second: bool) -> gtk4::Box {
    let b = gtk4::Box::builder().spacing(style::px(10)).build();
    let bars = gtk4::Box::builder()
        .spacing(style::px(4))
        .valign(gtk4::Align::Center)
        .build();
    let of = if second {
        ["was", "now"]
    } else {
        ["now", "later"]
    };
    for class in of {
        let bar = gtk4::Box::builder().css_classes(["pair-bar", class]);
        bars.append(&bar.build());
    }
    b.append(&bars);
    let words = style::text(step, &["disk-step"], false);
    words.set_wrap(false);
    b.append(&words);
    b
}
