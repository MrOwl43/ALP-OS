// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Add a second hard disk?": one line per disk, and what the two are used
//! for.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use alp_screen::disk_cards::Card;
use alp_screen::drive_icons::{Drive, with_system};
use alp_screen::i18n::Texts;
use alp_screen::plan_view::{self, Ask, Loss};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita::prelude::*;

use super::PlanUi;
use super::manual::ticked;
use super::parts::{self, Foot, act};
use crate::style::{self, Tone};

type Row = (Card, libadwaita::ActionRow, gtk4::CheckButton);

pub struct Page {
    pub root: gtk4::Box,
    pub foot: Foot,
    hero: gtk4::Box,
    sub: gtk4::Label,
    list: gtk4::ListBox,
    none: gtk4::Label,
    ways: gtk4::Box,
    all_space: gtk4::ToggleButton,
    rows: RefCell<Vec<Row>>,
    /// The delete agreed to for the disk that is picked.
    agreed: RefCell<Option<Ask>>,
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<PlanUi>) -> Self {
        let hero = gtk4::Box::builder().halign(gtk4::Align::Center).build();
        let title = style::text(&t.t("install.two.title"), &["title-1"], true);
        title.set_margin_top(style::px(10));
        let sub = style::text("", &["dim-label"], true);
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list", "two-list"])
            .margin_top(style::px(14))
            .build();
        let none = style::text(&t.t("plan.two.none"), &["dim-label"], true);
        none.set_margin_top(style::px(14));
        let (ways, _, all_space) = ways(t);
        ways.set_margin_top(style::px(14));
        let page = parts::column(0);
        for w in [
            hero.upcast_ref::<gtk4::Widget>(),
            title.upcast_ref(),
            sub.upcast_ref(),
            list.upcast_ref(),
            none.upcast_ref(),
            ways.upcast_ref(),
        ] {
            page.append(w);
        }
        let inner = libadwaita::Clamp::builder()
            .maximum_size(640)
            .tightening_threshold(640)
            .child(&page)
            .build();
        let foot = Foot::new(t, &[]);
        let go = act(me, PlanUi::back);
        foot.back.connect_clicked(move |_| go());
        let go = act(me, |me| {
            let pick = me.second.picked();
            let agreed = me.second.agreed.borrow().clone();
            me.change(|f| f.second(pick, agreed.as_ref()));
        });
        foot.go.connect_clicked(move |_| go());
        Page {
            root: parts::page(&inner, &foot, 960, false),
            foot,
            hero,
            sub,
            list,
            none,
            ways,
            all_space,
            rows: RefCell::default(),
            agreed: RefCell::default(),
        }
    }

    /// The disk picked, and whether the space of both is used.
    fn picked(&self) -> Option<(String, bool)> {
        let rows = self.rows.borrow();
        let (c, ..) = rows.iter().find(|(_, _, check)| check.is_active())?;
        Some((c.disk.clone(), self.all_space.is_active()))
    }

    pub fn show(&self, me: &Rc<PlanUi>) {
        let t = &me.texts;
        let (cards, first, now) = {
            let f = me.flow.borrow();
            let Some(p) = f.plan() else { return };
            let mut cards = plan_view::second_cards(f.disks(), p);
            for c in &mut cards {
                plan_view::name_card(t, f.disks(), c);
            }
            let d = f.disks().iter().find(|d| d.name == p.archive);
            let first = d.map(|d| (plan_view::named(t, f.disks(), d).short, Drive::of_disk(d)));
            (cards, first, p.second.clone())
        };
        let Some((name, drive)) = first else { return };
        parts::clear(&self.hero);
        self.hero.append(&style::hero(drive.icon(), Tone::Blue));
        self.sub
            .set_label(&t.fill("install.two.sub", &[("name", &name)]));
        let same = self.rows.borrow().iter().map(|r| &r.0).eq(cards.iter());
        if !same {
            self.fill(me, cards, now);
        }
        let any = !self.rows.borrow().is_empty();
        self.list.set_visible(any);
        self.none.set_visible(!any);
        self.sync(t);
        match &me.failed() {
            Some(why) => self.foot.fail(why),
            None if me.looking.get() => self.foot.say(&t.t("plan.looking"), true),
            None => self.foot.say("", false),
        }
    }

    fn fill(&self, me: &Rc<PlanUi>, cards: Vec<Card>, now: Option<(String, bool)>) {
        while let Some(r) = self.list.first_child() {
            self.list.remove(&r);
        }
        self.agreed.take();
        let mut rows: Vec<Row> = Vec::new();
        for c in cards {
            let disk = c.disk.clone();
            let ask = act(&Rc::downgrade(me), move |me| me.ask_second(&disk));
            let (row, check) = disk_row(&me.texts, &c, ask);
            let me = Rc::downgrade(me);
            check.connect_toggled(move |b| {
                let Some(me) = me.upgrade() else { return };
                me.second.only(b);
                me.second.sync(&me.texts);
            });
            self.list.append(&row);
            if now.as_ref().is_some_and(|(d, _)| *d == c.disk) {
                // Agreed to when it was picked before.
                check.set_active(true);
            }
            rows.push((c, row, check));
        }
        self.all_space.set_active(now.is_some_and(|(_, all)| all));
        *self.rows.borrow_mut() = rows;
    }

    /// One disk at most.
    fn only(&self, b: &gtk4::CheckButton) {
        if !b.is_active() {
            return;
        }
        let others: Vec<gtk4::CheckButton> = self
            .rows
            .borrow()
            .iter()
            .map(|r| r.2.clone())
            .filter(|c| c != b)
            .collect();
        for c in others {
            c.set_active(false);
        }
    }

    fn sync(&self, t: &Texts) {
        let on = self.rows.borrow().iter().any(|r| r.2.is_active());
        if on && !self.ways.get_visible() {
            self.ways.set_visible(true);
            style::reveal(&self.ways);
        }
        self.ways.set_visible(on);
        style::set_button_text(
            &self.foot.go,
            &t.t(if on {
                "common.continue"
            } else {
                "install.two.one"
            }),
        );
    }

    fn agree(&self, ask: &Ask) {
        *self.agreed.borrow_mut() = Some(ask.clone());
        let check = {
            let rows = self.rows.borrow();
            let row = rows.iter().find(|r| r.0.disk == ask.card.disk);
            row.map(|r| r.2.clone())
        };
        if let Some(c) = check {
            // After the warning pages are gone.
            glib::idle_add_local_once(move || c.set_active(true));
        }
    }
}

impl PlanUi {
    /// The warnings of a disk that is not empty come before it is picked.
    fn ask_second(self: &Rc<Self>, disk: &str) {
        let ask = self.flow.borrow().second_ask(disk);
        if let Some(a) = ask {
            self.ask(a, |me, a| me.second.agree(a));
        }
    }
}

/// One disk that could be the second one. Click it to pick it, again to
/// take it away; the check button holds the answer and is not drawn. One
/// that is not empty says what is on it, and a click asks (`ask`) first.
fn disk_row(
    t: &Texts,
    c: &Card,
    ask: impl Fn() + 'static,
) -> (libadwaita::ActionRow, gtk4::CheckButton) {
    let loss = c.buttons.first().and_then(|b| Loss::of(&b.action));
    let mut line = vec![plan_view::kind_and_size(c)];
    if let Some(loss) = loss {
        line.extend(loss.holds(t));
        line.push(t.t("install.two.deletes"));
    }
    line.retain(|w| !w.is_empty());
    let row = libadwaita::ActionRow::builder()
        .title(&c.title)
        .use_markup(false)
        .subtitle(line.join(" \u{b7} "))
        .activatable(true)
        .css_classes(["pick-row"])
        .build();
    let deletes = loss.is_some();
    let tone = if deletes { Tone::Warn } else { Tone::Blue };
    let icon = with_system(c.drive, c.system, style::motion::computer());
    row.add_prefix(&style::chip(icon, tone, 20));
    let chip = ticked(&t.t("install.two.selected"));
    chip.set_visible(false);
    row.add_suffix(&chip);
    let check = gtk4::CheckButton::new();
    row.connect_activated(glib::clone!(
        #[weak]
        check,
        move |_| {
            if deletes && !check.is_active() {
                ask();
            } else {
                check.set_active(!check.is_active());
            }
        }
    ));
    check.connect_toggled(glib::clone!(
        #[weak]
        row,
        move |b| {
            let on = b.is_active();
            chip.set_visible(on);
            if on {
                row.add_css_class("sel");
            } else {
                row.remove_css_class("sel");
            }
            row.upcast_ref::<gtk4::ListBoxRow>()
                .update_state(&[gtk4::accessible::State::Selected(Some(on))]);
        }
    ));
    (row, check)
}

/// The two ways side by side: a second copy (the default), or all the
/// space.
fn ways(t: &Texts) -> (gtk4::Box, gtk4::ToggleButton, gtk4::ToggleButton) {
    let mirror = way(
        Tone::Ok,
        &t.t("install.two.mirror"),
        &t.t("install.two.mirror.d"),
    );
    let all = way(
        Tone::Blue,
        &t.t("install.two.all"),
        &t.t("install.two.all.d"),
    );
    all.set_group(Some(&mirror));
    mirror.set_active(true);
    // The "?" cannot be inside the button: it lies on its corner.
    let help = style::Help::new("", &t.t("install.two.all.help"));
    help.button.set_halign(gtk4::Align::End);
    help.button.set_valign(gtk4::Align::Start);
    help.button.set_margin_top(style::px(12));
    help.button.set_margin_end(style::px(12));
    let over = gtk4::Overlay::builder().child(&all).build();
    over.add_overlay(&help.button);
    let b = gtk4::Box::builder()
        .spacing(style::px(14))
        .homogeneous(true)
        .build();
    b.append(&mirror);
    b.append(&over);
    (b, mirror, all)
}

fn way(tone: Tone, title: &str, line: &str) -> gtk4::ToggleButton {
    let b = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(6))
        .build();
    let i = style::glyph("alp:hdd", tone, 40);
    i.set_halign(gtk4::Align::Center);
    b.append(&i);
    b.append(&style::text(title, &["heading"], true));
    b.append(&style::text(line, &["dim-label"], true));
    let c = gtk4::ToggleButton::builder()
        .child(&b)
        .css_classes(["opt"])
        .build();
    c.update_property(&[
        gtk4::accessible::Property::Label(title),
        gtk4::accessible::Property::Description(line),
    ]);
    c
}
