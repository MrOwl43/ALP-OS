// SPDX-License-Identifier: AGPL-3.0-or-later
//! The steps of a long job as in demo 0.28 ("Setting up ALP-OS.",
//! "Restoring …"): a ring turns on the step at work, done steps are ticked,
//! the ones to come are quiet; a green bar under them while alpd knows how
//! far it is.

use gtk4::prelude::*;

use crate::style;

struct Row {
    root: gtk4::Box,
    dot: gtk4::Stack,
    spin: gtk4::Spinner,
    words: gtk4::Label,
}

/// How wide `l` is in the letters of the step at work.
fn heavy_width(l: &gtk4::Label) -> i32 {
    let p = l.create_pango_layout(Some(&l.text()));
    let mut d = p.context().font_description().unwrap_or_default();
    d.set_weight(gtk4::pango::Weight::Semibold);
    p.set_font_description(Some(&d));
    p.pixel_size().0 + 1
}

pub struct Milestones {
    pub root: gtk4::Box,
    rows: Vec<Row>,
    bar: gtk4::ProgressBar,
    percent: gtk4::Label,
}

impl Milestones {
    pub fn new(names: &[String]) -> Self {
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
            .halign(gtk4::Align::Center)
            .css_classes(["milestones"])
            .build();
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(10))
            .halign(gtk4::Align::Center)
            .width_request(style::px(460))
            .build();
        root.append(&list);
        let rows = names
            .iter()
            .map(|name| {
                let line = gtk4::Box::builder().spacing(style::px(12)).build();
                let dot = gtk4::Stack::builder()
                    .css_classes(["ms-dot"])
                    .valign(gtk4::Align::Center)
                    .build();
                dot.add_named(&gtk4::Box::builder().build(), Some("wait"));
                let spin = gtk4::Spinner::new();
                dot.add_named(&spin, Some("now"));
                dot.add_named(&style::icon("object-select-symbolic", 16), Some("done"));
                line.append(&dot);
                let words = style::text(name, &[], false);
                // The list stands in the middle by its longest line. The one
                // at work is heavier: room for that is kept, or every step
                // would push the list to the side.
                words.connect_map(|l| l.set_width_request(heavy_width(l)));
                line.append(&words);
                list.append(&line);
                Row {
                    root: line,
                    dot,
                    spin,
                    words,
                }
            })
            .collect();
        let bar = gtk4::ProgressBar::builder()
            .css_classes(["ms-bar"])
            .margin_top(style::px(8))
            .visible(false)
            .build();
        let percent = style::text("", &["heading"], true);
        percent.set_visible(false);
        root.append(&bar);
        root.append(&percent);
        let m = Milestones {
            root,
            rows,
            bar,
            percent,
        };
        m.at(Some(0));
        m
    }

    /// The steps before `now` ticked, `now` at work (`None`: stopped, no
    /// ring turns).
    pub fn at(&self, now: Option<usize>) {
        for (i, r) in self.rows.iter().enumerate() {
            let (name, class) = match now {
                Some(n) if i < n => ("done", "done"),
                Some(n) if i == n => ("now", "cur"),
                _ => ("wait", "wait"),
            };
            for c in ["done", "cur", "wait"] {
                r.root.remove_css_class(c);
            }
            r.root.add_css_class(class);
            r.dot.set_visible_child_name(name);
            r.spin.set_spinning(name == "now");
            r.words
                .update_state(&[gtk4::accessible::State::Busy(name == "now")]);
        }
    }

    /// Whether a step is part of this job.
    pub fn show_row(&self, i: usize, shown: bool) {
        if let Some(r) = self.rows.get(i) {
            r.root.set_visible(shown);
        }
    }

    /// How far it is (`None`: not known, no bar).
    pub fn percent(&self, p: Option<u8>) {
        self.bar.set_visible(p.is_some());
        self.percent.set_visible(p.is_some());
        if let Some(p) = p.map(|p| p.min(100)) {
            self.bar.set_fraction(f64::from(p) / 100.0);
            self.percent.set_label(&format!("{p}%"));
        }
    }
}
