// SPDX-License-Identifier: AGPL-3.0-or-later
//! The lists of disks: for ALP-OS, for the archive, and the old archives
//! that can be restored. A card's own button is the answer.

use std::rc::{Rc, Weak};

use alp_screen::disk_cards::Page as List;
use alp_screen::i18n::Texts;
use alp_screen::plan_view::flow::At;
use alp_screen::plan_view::{self, Os};
use gtk4::prelude::*;

use super::PlanUi;
use super::manual::refresh_button;
use super::parts::act;
use super::parts::{self, Foot};
use crate::disk_page::DiskPage;
use crate::style::{self, Tone};

pub struct Page {
    pub root: gtk4::Box,
    /// Also draws the warning pages of every page here.
    pub disks: Rc<DiskPage>,
    pub foot: Foot,
    refresh: gtk4::Button,
    without: gtk4::Button,
    empty: gtk4::Box,
    wait: gtk4::Spinner,
    warn: gtk4::Image,
    again: gtk4::Button,
    words: gtk4::Label,
}

impl Page {
    pub fn new(t: &Rc<Texts>, me: &Weak<PlanUi>) -> Self {
        let pick = me.clone();
        let disks = DiskPage::embedded(
            t.clone(),
            Rc::new(move |disk, action| {
                if let Some(me) = pick.upgrade() {
                    me.card_picked(disk, action);
                }
            }),
        );
        let page = parts::column(0);
        page.append(&disks.root);
        // Before the list came, and when it is empty.
        let empty = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::Center)
            .margin_top(style::px(14))
            .css_classes(["plan-none"])
            .build();
        let wait = gtk4::Spinner::builder()
            .spinning(true)
            .valign(gtk4::Align::Center)
            .build();
        let warn = style::glyph("alp:warn", Tone::Warn, 20);
        let words = style::text("", &[], false);
        words.set_wrap(false);
        let again = gtk4::Button::builder()
            .label(t.t("net.cable.again"))
            .css_classes(["flat", "plan-soft"])
            .valign(gtk4::Align::Center)
            .build();
        let go = act(me, PlanUi::refresh);
        again.connect_clicked(move |_| go());
        for w in [
            wait.upcast_ref::<gtk4::Widget>(),
            warn.upcast_ref(),
            words.upcast_ref(),
            again.upcast_ref(),
        ] {
            empty.append(w);
        }
        page.append(&empty);
        let without = gtk4::Button::builder()
            .label(t.t("restore.without"))
            .css_classes(["pill"])
            .visible(false)
            .build();
        let go = act(me, PlanUi::open_without);
        without.connect_clicked(move |_| go());
        let refresh = refresh_button(t, "plan.best.refresh", me);
        let foot = Foot::new(t, &[]);
        foot.bar.append(&without);
        foot.bar.append(&refresh);
        foot.go.set_visible(false);
        for b in [&without, &refresh] {
            b.set_valign(gtk4::Align::Center);
        }
        let go = act(me, PlanUi::back);
        foot.back.connect_clicked(move |_| go());
        Page {
            root: {
                let p = parts::page(&page, &foot, 1120, false);
                p.add_css_class("pg-disks");
                p
            },
            disks,
            foot,
            refresh,
            without,
            empty,
            wait,
            warn,
            again,
            words,
        }
    }

    pub fn show(&self, me: &Rc<PlanUi>) {
        let t = &me.texts;
        let f = me.flow.borrow();
        let looking = me.looking.get();
        let (mut cards, page) = f.cards();
        for c in cards.all_mut() {
            plan_view::name_card(t, f.disks(), c);
        }
        let none = cards.nothing(f.at() == At::Restore);
        let chosen = f.plan().map(|p| match page {
            List::FullSystem => match &p.os {
                Os::Disk(d) => d.clone(),
                Os::Stick => String::new(),
            },
            _ => p.archive.clone(),
        });
        drop(f);
        if let Some(disk) = chosen {
            cards.choose(&disk);
        }
        let only_locked = cards.only_locked();
        self.disks.show_cards(cards, page);
        self.disks.root.set_sensitive(!me.busy());
        self.empty.set_visible(none);
        self.wait.set_visible(looking);
        self.warn.set_visible(!looking);
        self.again.set_visible(!looking);
        match looking {
            true => self.empty.remove_css_class("plan-none"),
            false => self.empty.add_css_class("plan-none"),
        }
        let unread = none.then(|| me.unread.borrow().clone()).flatten();
        let said = unread.is_some();
        self.words.set_label(&unread.unwrap_or_else(|| {
            t.t(match looking {
                true => "plan.looking.disks",
                false if me.flow.borrow().at() == At::Restore => "plan.restore.none",
                false => "plan.none",
            })
        }));
        self.refresh.set_sensitive(!looking);
        // "Check again" stands beside the words.
        self.refresh.set_visible(!none);
        self.without.set_visible(me.lost.borrow().is_some());
        self.foot.back.set_visible(me.flow.borrow().has_back());
        match &me.failed() {
            Some(_) if said => self.foot.say("", false),
            Some(why) => self.foot.fail(why),
            None if looking => self.foot.say(&t.t("plan.looking"), true),
            None if me.busy() => self.foot.say(&t.t("plan.checking"), true),
            None if none || page == List::Restore => self.foot.say("", false),
            None if only_locked => self.foot.say(&t.t("plan.none"), false),
            None => self.foot.say(&t.t("plan.click"), false),
        }
    }
}
