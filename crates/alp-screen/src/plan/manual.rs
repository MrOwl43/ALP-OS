// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Manual installation": the person picks both disks from two lists.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use alp_screen::drive_icons::with_system;
use alp_screen::i18n::Texts;
use alp_screen::plan_view::{ManualRow, Mark, Slot};
use gtk4::prelude::*;

use super::PlanUi;
use super::parts::act;
use super::parts::{self, Foot};
use crate::style::art::{Art, art};
use crate::style::{self, Tone};

/// The rows of both lists, and whether disks are still looked for.
type Drawn = (Vec<ManualRow>, Vec<ManualRow>, bool, bool);

pub struct Page {
    pub root: gtk4::Box,
    pub foot: Foot,
    refresh: gtk4::Button,
    lists: [gtk4::Box; 2],
    /// What the lists show: drawn again only when that changes.
    drawn: RefCell<Option<(f64, Drawn)>>,
    me: Weak<PlanUi>,
}

/// Reads the disks again, in the page's own words.
pub(super) fn refresh_button(t: &Texts, words: &str, me: &Weak<PlanUi>) -> gtk4::Button {
    let b = style::button("alp:restart", &t.t(words), &["flat", "plan-soft"]);
    b.set_width_request(style::px(210));
    let go = act(me, PlanUi::refresh);
    b.connect_clicked(move |_| go());
    b
}

fn head(n: &str, picture: &gtk4::Widget, words: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(10))
        .margin_bottom(style::px(8))
        .css_classes(["manual-head"])
        .build();
    let n = parts::number(n);
    n.set_css_classes(&["plan-no"]);
    b.append(&n);
    b.append(picture);
    b.append(&style::text(words, &["manual-name"], false));
    b
}

/// A mark of a row, or of a line of "Your setup".
pub(super) fn chip(words: &str, class: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(5))
        .valign(gtk4::Align::Center)
        .css_classes(["plan-chip", class])
        .build();
    if class == "bad" {
        b.append(&style::glyph("alp:warn", Tone::Warn, 14));
    }
    let l = style::text(words, &[], false);
    l.set_wrap(false);
    b.append(&l);
    b
}

/// "Windows stays as it is.": green, with a tick.
pub(super) fn ticked(words: &str) -> gtk4::Box {
    let b = chip(words, "ok");
    let i = style::glyph("alp:check", Tone::Ok, 14);
    b.prepend(&i);
    b
}

fn mark(m: &Mark) -> gtk4::Box {
    match m {
        Mark::Green(w) => chip(w, "ok"),
        Mark::Red(w) => chip(w, "bad"),
        Mark::Plain(w) | Mark::Off(w) => chip(w, "plain"),
    }
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<PlanUi>) -> Self {
        let refresh = refresh_button(t, "plan.refresh", me);
        refresh.set_halign(gtk4::Align::End);
        refresh.set_valign(gtk4::Align::Center);
        let title = style::text(&t.t("plan.manual"), &["title-1"], true);
        title.set_halign(gtk4::Align::Center);
        let top = gtk4::CenterBox::builder()
            .center_widget(&title)
            .end_widget(&refresh)
            .margin_bottom(style::px(10))
            .build();
        let lists = [parts::column(6), parts::column(6)];
        let two = gtk4::Box::builder()
            .homogeneous(true)
            .spacing(style::px(if style::narrow() { 12 } else { 26 }))
            .build();
        let computer = style::glyph(parts::computer_front(), Tone::Blue, 32);
        computer.add_css_class("in-words");
        computer.add_css_class("own-colours");
        let photos = art(Art::Gallery, 32);
        for (n, picture, key, list) in [
            (
                "1",
                computer.upcast_ref::<gtk4::Widget>(),
                "plan.manual.1",
                &lists[0],
            ),
            ("2", photos.upcast_ref(), "plan.manual.2", &lists[1]),
        ] {
            let side = parts::column(0);
            side.append(&head(n, picture, &t.t(key)));
            side.append(list);
            two.append(&side);
        }
        let page = parts::column(0);
        page.append(&top);
        page.append(&two);
        let foot = Foot::new(t, &[]);
        let go = act(me, PlanUi::back);
        foot.back.connect_clicked(move |_| go());
        let go = act(me, |me| me.change(|f| f.go_on()));
        foot.go.connect_clicked(move |_| go());
        let root = parts::page(&page, &foot, 1080, false);
        Page {
            root,
            foot,
            refresh,
            lists,
            drawn: RefCell::default(),
            me: me.clone(),
        }
    }

    fn row(&self, slot: Slot, r: &ManualRow) -> gtk4::Button {
        let gap = if style::narrow() { 7 } else { 12 };
        let b = gtk4::Box::builder().spacing(style::px(gap)).build();
        let radio = if r.on {
            let i = style::glyph("alp:done", Tone::Blue, 24);
            i.add_css_class("in-pine");
            i.upcast::<gtk4::Widget>()
        } else {
            gtk4::Box::builder()
                .css_classes(["pick-ring"])
                .valign(gtk4::Align::Center)
                .build()
                .upcast()
        };
        b.append(&radio);
        let icon = match r.disk {
            Some(_) => with_system(r.drive, r.system, style::motion::computer()),
            None => "alp:usbr",
        };
        let icon = parts::in_words(icon, 32);
        icon.set_width_request(style::px(44));
        b.append(&icon);
        let words = parts::column(0);
        words.set_hexpand(true);
        words.set_valign(gtk4::Align::Center);
        words.append(&style::text(
            &style::disk_name(&r.name),
            &["manual-disk"],
            false,
        ));
        words.append(&style::text(&r.line, &["manual-line"], false));
        let mark = mark(&r.mark);
        b.append(&words);
        if style::narrow() {
            // Beside a long name it would leave no room for the name.
            mark.set_halign(gtk4::Align::Start);
            words.append(&mark);
        } else {
            b.append(&mark);
        }
        let button = gtk4::Button::builder()
            .child(&b)
            .sensitive(r.enabled)
            .css_classes(["flat", "manual-row"])
            .accessible_role(gtk4::AccessibleRole::Radio)
            .build();
        parts::mark(&button, r.on);
        button.update_property(&[gtk4::accessible::Property::Label(&format!(
            "{}, {}",
            r.name, r.line
        ))]);
        button.update_state(&[gtk4::accessible::State::Checked(if r.on {
            gtk4::AccessibleTristate::True
        } else {
            gtk4::AccessibleTristate::False
        })]);
        let disk = r.disk.clone();
        let go = act(&self.me, move |me| {
            me.change(|f| f.pick_manual(slot, disk.as_deref()));
        });
        button.connect_clicked(move |_| go());
        button
    }

    pub fn show(&self, me: &Rc<PlanUi>) {
        let t = &me.texts;
        let f = me.flow.borrow();
        let (looking, unread) = (me.looking.get(), me.is_unread());
        let rows = |slot| f.manual().rows(t, f.disks(), slot);
        let now = (
            style::scale(),
            (rows(Slot::System), rows(Slot::Archive), looking, unread),
        );
        if self.drawn.borrow().as_ref() != Some(&now) {
            for (slot, list, rows) in [
                (Slot::System, &self.lists[0], &now.1.0),
                (Slot::Archive, &self.lists[1], &now.1.1),
            ] {
                self.fill(t, slot, list, rows, looking, unread);
            }
            *self.drawn.borrow_mut() = Some(now);
        }
        self.refresh.set_sensitive(!looking);
        let ready = f.manual().plan().is_some();
        self.foot.go.set_sensitive(ready && !looking);
        match &me.failed() {
            Some(why) => self.foot.fail(why),
            None if looking => self.foot.say(&t.t("plan.looking"), true),
            None if ready => self.foot.say("", false),
            None => self.foot.say(&t.t("plan.manual.why"), false),
        }
    }

    fn fill(
        &self,
        t: &Texts,
        slot: Slot,
        list: &gtk4::Box,
        rows: &[ManualRow],
        looking: bool,
        unread: bool,
    ) {
        // The keyboard stays on the row that was pressed.
        let mut at = list.focus_child();
        let mut focus = at.is_some().then_some(0);
        while let Some(w) = at.and_then(|w| w.prev_sibling()) {
            focus = focus.map(|n: usize| n + 1);
            at = Some(w);
        }
        parts::clear(list);
        for (i, r) in rows.iter().enumerate() {
            let b = self.row(slot, r);
            b.set_sensitive(r.enabled && !looking);
            list.append(&b);
            if focus == Some(i) {
                b.grab_focus();
            }
        }
        // Only the stick: no disk was found (yet).
        if rows.len() < 2 && !unread {
            let b = gtk4::Box::builder()
                .spacing(style::px(10))
                .margin_top(style::px(10))
                .margin_start(style::px(14))
                .build();
            if looking {
                b.append(&gtk4::Spinner::builder().spinning(true).build());
            }
            let key = match looking {
                true => "plan.looking.disks",
                false => "plan.manual.none",
            };
            b.append(&style::text(&t.t(key), &["dim-label"], false));
            list.append(&b);
        }
    }
}
