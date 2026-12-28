// SPDX-License-Identifier: AGPL-3.0-or-later
//! "How do you want to set up ALP-OS and Archive?" as in demo 0.28: Find
//! the best option first, then three solid tiles, and two more under More
//! options. A tile only picks; what it means shows under the tiles, and
//! Continue goes on.

use std::rc::Rc;

use alp_screen::i18n::Texts;
use alp_screen::pictures::Computer;
use gtk4::glib;
use gtk4::prelude::*;

use super::Way;
use crate::style::{self, Tone};

/// One tile: the way, its answer (the pages read and set only this), its
/// colour, its icon and the words' key (`install.way.<key>`).
struct Kind {
    way: Way,
    class: &'static str,
    icon: &'static str,
    key: &'static str,
}

const FIRST: [Kind; 3] = [
    Kind {
        way: Way::Full,
        class: "way-full",
        icon: "alp:laptop",
        key: "full",
    },
    Kind {
        way: Way::Live,
        class: "way-live",
        icon: "alp:live",
        key: "live",
    },
    Kind {
        way: Way::Restore,
        class: "way-restore",
        icon: "alp:restore",
        key: "restore",
    },
];
const MORE: [Kind; 2] = [
    Kind {
        way: Way::Internal,
        class: "way-internal",
        icon: "alp:hddin",
        key: "internal",
    },
    Kind {
        way: Way::Portable,
        class: "way-portable",
        icon: "alp:folder",
        key: "portable",
    },
];

/// The page's body and its controls.
pub struct WayTiles {
    pub root: gtk4::Box,
    /// "Find the best option for me".
    pub best: gtk4::Button,
    /// The answers, one group; [`Way::Full`] first.
    pub checks: Vec<(Way, gtk4::CheckButton)>,
    /// "Use two hard disks", for running from the stick; shown when two
    /// disks that can be used are there.
    pub two: gtk4::CheckButton,
    /// Continue inside the open answer.
    pub go: gtk4::Button,
    /// The words that say "this laptop" on a laptop.
    lead: gtk4::Label,
    about: gtk4::Label,
    full: gtk4::Label,
}

impl WayTiles {
    pub fn check(&self, way: Way) -> gtk4::CheckButton {
        self.checks
            .iter()
            .find(|(w, _)| *w == way)
            .map(|(_, c)| c.clone())
            .unwrap_or_default()
    }

    pub fn new(t: &Rc<Texts>) -> Self {
        let root = column(14);
        let lead = style::text("", &["way-lead"], true);
        lead.set_margin_bottom(style::px(10));
        root.append(&lead);

        let best = gtk4::Button::builder().css_classes(["way-best"]).build();
        let words = column(4);
        words.set_hexpand(true);
        let head = gtk4::Box::builder().spacing(style::px(12)).build();
        let name = style::text(&t.t("install.best"), &["way-best-name"], false);
        name.set_wrap(false);
        head.append(&name);
        let rec = gtk4::Label::builder()
            .label(t.t("install.best.rec"))
            .css_classes(["pill-chip", "tone-ok"])
            .valign(gtk4::Align::Center)
            .build();
        head.append(&rec);
        words.append(&head);
        let about = style::text("", &["way-best-d"], false);
        about.set_use_markup(true);
        about.set_max_width_chars(-1);
        words.append(&about);
        words.set_valign(gtk4::Align::Center);
        let line = gtk4::Box::builder().spacing(style::px(18)).build();
        let pic = style::glyph("alp:search", Tone::Grey, 38);
        // White on its blue tile in both looks.
        pic.add_css_class("on-colour");
        style::set_icon(&pic, "alp:search");
        pic.add_css_class("way-best-icon");
        pic.set_valign(gtk4::Align::Center);
        line.append(&pic);
        line.append(&words);
        line.append(&style::icon("go-next-symbolic", 20));
        best.set_child(Some(&line));
        root.append(&best);

        let or = gtk4::Box::builder().spacing(style::px(12)).build();
        or.set_margin_top(style::px(7));
        for side in [true, false] {
            let l = gtk4::Separator::builder()
                .hexpand(true)
                .valign(gtk4::Align::Center)
                .build();
            or.append(&l);
            if side {
                let words = style::text(&t.t("install.how.or"), &["way-or"], true);
                words.set_wrap(false);
                or.append(&words);
            }
        }
        root.append(&or);

        let mut checks: Vec<(Way, gtk4::CheckButton)> = Vec::new();
        let details = column(8);
        details.add_css_class("way-details");
        details.set_visible(false);
        let grid = gtk4::Grid::builder()
            .column_homogeneous(true)
            .column_spacing(style::px(24))
            .row_spacing(style::px(12))
            .build();
        details.append(&grid);
        let go = gtk4::Button::builder()
            .label(t.t("common.continue"))
            .css_classes(["way-go"])
            .halign(gtk4::Align::End)
            .build();
        details.append(&go);
        let mut full = gtk4::Label::new(None);
        let mut row_of = |kinds: &[Kind]| {
            let row = gtk4::Box::builder()
                .spacing(style::px(14))
                .homogeneous(true)
                .build();
            for k in kinds {
                let c = gtk4::CheckButton::new();
                if let Some((_, first)) = checks.first() {
                    c.set_group(Some(first));
                }
                let (one, name) = tile(t, k, &c);
                if k.way == Way::Full {
                    full = name;
                }
                row.append(&one);
                let (t2, d, g, key, class) =
                    (t.clone(), details.clone(), grid.clone(), k.key, k.class);
                c.connect_toggled(move |c| {
                    if c.is_active() {
                        d.set_css_classes(&["way-details", class]);
                        d.set_widget_name(key);
                        show_details(&t2, &g, key);
                        d.set_visible(true);
                    } else if d.widget_name() == key {
                        d.set_visible(false);
                    }
                });
                checks.push((k.way, c));
            }
            row
        };
        root.append(&row_of(&FIRST));
        root.append(&details);

        let more = gtk4::Expander::builder()
            .label(t.t("install.way.more"))
            .css_classes(["way-more"])
            .build();
        let inside = row_of(&MORE);
        inside.set_margin_top(style::px(10));
        let two = gtk4::CheckButton::builder()
            .label(t.t("install.way.two"))
            .margin_start(style::px(4))
            .visible(false)
            .build();
        let hidden = column(12);
        hidden.append(&inside);
        hidden.append(&two);
        more.set_child(Some(&hidden));
        root.append(&more);
        // A way under More options that is set from elsewhere (Find the
        // best option) opens it.
        for (way, c) in &checks {
            if matches!(way, Way::Internal | Way::Portable) {
                let m = more.downgrade();
                c.connect_toggled(move |c| {
                    if let Some(m) = m.upgrade()
                        && c.is_active()
                    {
                        m.set_expanded(true);
                    }
                });
            }
        }
        WayTiles {
            root,
            best,
            checks,
            two,
            go,
            lead,
            about,
            full,
        }
    }

    /// The words name the computer as it is: a laptop is a laptop (demo).
    pub fn name_computer(&self, t: &Texts) {
        let say = |key: &str| pc_words(t, key);
        self.lead.set_label(&say("install.how.sub"));
        let quiet = glib::markup_escape_text(&say("install.best.d"));
        let safe = glib::markup_escape_text(&t.t("install.best.safe"));
        self.about
            .set_markup(&format!("<span alpha=\"73%\">{quiet}</span> <b>{safe}</b>"));
        self.full.set_label(&say("install.way.full"));
    }
}

fn column(gap: i32) -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(gap))
        .build()
}

/// A solid tile with its "?" in the corner. The tile follows its answer:
/// pressed look, "Chosen", greyed.
fn tile(t: &Texts, k: &Kind, check: &gtk4::CheckButton) -> (gtk4::Overlay, gtk4::Label) {
    let say = |part: &str| t.t(&format!("install.way.{}{part}", k.key));
    let words = column(0);
    words.set_hexpand(true);
    let kind = style::text(&say(".k"), &["way-kind"], false);
    kind.set_margin_end(style::px(28));
    words.append(&kind);
    let name = style::text(&say(""), &["way-name"], false);
    name.set_yalign(0.0);
    words.append(&name);
    // A name with a hyphen stays whole at the end of a line.
    let sub = say(".d").replace("ALP-", "ALP\u{2011}");
    words.append(&style::text(&sub, &["way-sub"], false));
    let chosen = gtk4::Label::builder()
        .label(format!("\u{2713} {}", t.t("install.way.chosen")))
        .css_classes(["way-chosen"])
        .halign(gtk4::Align::Start)
        .margin_top(style::px(6))
        .visible(false)
        .build();
    words.append(&chosen);
    let line = gtk4::Box::builder().spacing(style::px(11)).build();
    let pic = style::glyph(k.icon, Tone::Grey, 31);
    pic.add_css_class(if k.way == Way::Restore {
        "on-yellow"
    } else {
        "on-colour"
    });
    pic.add_css_class("way-pic");
    pic.set_valign(gtk4::Align::Start);
    line.append(&pic);
    line.append(&words);
    let b = gtk4::Button::builder()
        .child(&line)
        .css_classes(["way-tile", k.class])
        .accessible_role(gtk4::AccessibleRole::Radio)
        .build();
    b.update_property(&[gtk4::accessible::Property::Label(&format!(
        "{}. {}",
        say(""),
        say(".d")
    ))]);
    {
        // Weak: the answer's own handler below keeps the tile.
        let c = check.downgrade();
        b.connect_clicked(move |_| {
            if let Some(c) = c.upgrade() {
                c.set_active(true);
            }
        });
        let b2 = b.clone();
        let show = move |c: &gtk4::CheckButton| {
            chosen.set_visible(c.is_active());
            b2.update_state(&[gtk4::accessible::State::Checked(if c.is_active() {
                gtk4::AccessibleTristate::True
            } else {
                gtk4::AccessibleTristate::False
            })]);
            if c.is_active() {
                b2.add_css_class("sel");
            } else {
                b2.remove_css_class("sel");
            }
        };
        show(check);
        check.connect_toggled(show);
    }
    check
        .bind_property("sensitive", &b, "sensitive")
        .sync_create()
        .build();
    let over = gtk4::Overlay::builder().child(&b).build();
    let q = style::Help::new(&say(".q"), &say(""));
    q.button.set_halign(gtk4::Align::End);
    q.button.set_valign(gtk4::Align::Start);
    q.button.set_margin_top(style::px(10));
    q.button.set_margin_end(style::px(10));
    q.button.add_css_class("way-help");
    over.add_overlay(&q.button);
    // It opens what the way means.
    let down = gtk4::Label::builder()
        .label("\u{25be}")
        .css_classes(["way-down", k.class])
        .halign(gtk4::Align::End)
        .valign(gtk4::Align::End)
        .margin_end(style::px(15))
        .margin_bottom(style::px(12))
        .can_target(false)
        .build();
    over.add_overlay(&down);
    check.connect_toggled(move |c| {
        down.set_label(if c.is_active() {
            "\u{25b4}"
        } else {
            "\u{25be}"
        });
    });
    (over, name)
}

/// A text with the computer named as it is: "this laptop".
pub fn pc_words(t: &Texts, key: &str) -> String {
    let pc = match style::motion::computer() {
        Computer::Laptop => "pc.laptop",
        Computer::Desktop => "pc.computer",
    };
    t.fill(key, &[("pc", &t.t(pc))])
}

/// What the way means, in the demo's four points, two and two (the last
/// one of a full installation is the warning).
fn show_details(t: &Texts, g: &gtk4::Grid, key: &str) {
    while let Some(c) = g.first_child() {
        g.remove(&c);
    }
    for (n, icon) in icons(key).into_iter().enumerate() {
        let warn = matches!((key, n), ("full", 3) | ("portable", 2));
        let line = gtk4::Box::builder().spacing(style::px(10)).build();
        let i = style::glyph(icon, if warn { Tone::Warn } else { Tone::Blue }, 22);
        i.add_css_class("way-dot");
        if !warn {
            i.add_css_class(&format!("ink-{key}"));
        }
        i.set_valign(gtk4::Align::Center);
        line.append(&i);
        let words = style::text("", &["way-point"], false);
        if warn {
            words.add_css_class("warning");
        }
        style::set_strong(
            &words,
            &pc_words(t, &format!("install.way.{key}.{}", n + 1)),
        );
        words.set_hexpand(true);
        line.append(&words);
        g.attach(&line, (n % 2) as i32, (n / 2) as i32, 1, 1);
    }
}

fn icons(key: &str) -> [&'static str; 4] {
    let pc = match style::motion::computer() {
        Computer::Laptop => "alp:laptop",
        Computer::Desktop => "alp:display",
    };
    match key {
        "live" => ["alp:usbr", "alp:exthddl", pc, "alp:done"],
        "restore" => ["alp:exthddl", "alp:key", "alp:usbr", pc],
        "internal" => ["alp:usbr", "alp:ssdin", "alp:hazardb", "alp:done"],
        "portable" => ["alp:folder", "alp:calendar", "alp:error", "alp:done"],
        _ => ["alp:ssdin", "alp:exthddl", "alp:power", "alp:hazard"],
    }
}
