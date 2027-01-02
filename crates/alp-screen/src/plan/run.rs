// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Where should ALP-OS run?": from the USB stick, or from the disk inside.

use std::rc::Weak;

use alp_screen::i18n::Texts;
use alp_screen::plan_view::Run;
use alp_screen::plan_view::flow::At;
use gtk4::prelude::*;

use super::PlanUi;
use super::parts::act;
use super::parts::{self, Choice, Foot};
use crate::style;
use crate::style::art::{Art, art};

pub struct Page {
    pub root: gtk4::Box,
    pub foot: Foot,
    stick: Choice,
    inside: Choice,
}

/// "1 ALP-OS — USB stick" and "2 ALP-Archive — Disk inside".
fn places(t: &Texts, c: &Choice, system: &str, archive: &str) {
    c.button.add_css_class("short");
    c.lines.set_margin_top(style::px(4));
    for (n, what, place) in [
        ("1", "disk.map.os", system),
        ("2", "disk.map.archive", archive),
    ] {
        let line = gtk4::Box::builder().spacing(style::px(8)).build();
        let n = gtk4::Label::builder()
            .label(n)
            .css_classes(["pick-no"])
            .valign(gtk4::Align::Center)
            .build();
        line.append(&n);
        let what = style::text(&t.t(what), &[], false);
        what.set_hexpand(true);
        line.append(&what);
        let place = style::text(&t.t(place), &["pick-place"], false);
        place.set_wrap(false);
        line.append(&place);
        c.lines.append(&line);
    }
}

/// What is good and what is less good about an answer, for its "?".
fn for_and_against(t: &Texts, good: [&str; 2], bad: [&str; 2]) -> String {
    let list = |head: &str, lines: [&str; 2]| {
        let lines = lines.map(|l| format!("\u{2022} {}", t.t(l)));
        format!("<b>{}</b>\n{}", t.t(head), lines.join("\n"))
    };
    format!(
        "{}\n\n{}",
        list("plan.run.good", good),
        list("plan.run.bad", bad)
    )
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<PlanUi>) -> Self {
        let stick = Choice::new(t, &t.t("plan.run.stick"));
        stick.picture("alp:usbr");
        places(t, &stick, "plan.run.place.stick", "plan.run.place.inside");
        let inside = Choice::new(t, &t.t("plan.run.inside"));
        places(t, &inside, "plan.run.place.inside", "plan.run.place.other");
        inside.help.set_markup(&for_and_against(
            t,
            ["plan.run.inside.good1", "plan.run.inside.good2"],
            ["plan.run.inside.bad1", "plan.run.inside.bad2"],
        ));
        for (c, r) in [(&stick, Run::Stick), (&inside, Run::Inside)] {
            let go = act(me, move |me| me.change(|f| f.pick_run(r)));
            c.button.connect_clicked(move |_| go());
        }

        let page = parts::column(0);
        page.append(&art(Art::House, 62));
        let title = t.t("plan.run.title");
        page.append(&style::text(&title, &["title-1", "plan-title"], true));
        let sub = gtk4::Box::builder()
            .spacing(style::px(7))
            .halign(gtk4::Align::Center)
            .margin_top(style::px(6))
            .margin_bottom(style::px(22))
            .build();
        sub.append(&style::text(&t.t("plan.run.sub"), &["plan-ways"], true));
        sub.append(&style::Help::new(&t.t("plan.run.help"), &title).button);
        page.append(&sub);
        page.append(&parts::pair(&stick, &inside));
        let manual = parts::link("alp:hdd", &t.t("plan.manual"), "glassy", "in-pine");
        manual.set_halign(gtk4::Align::Center);
        manual.set_margin_top(style::px(34));
        let go = act(me, |me| me.change(|f| f.open(At::Manual)));
        manual.connect_clicked(move |_| go());
        page.append(&manual);

        let foot = Foot::new(t, &[]);
        let go = act(me, PlanUi::back);
        foot.back.connect_clicked(move |_| go());
        let go = act(me, |me| me.change(|f| f.go_on()));
        foot.go.connect_clicked(move |_| go());
        Page {
            root: parts::page(&page, &foot, 820, true),
            foot,
            stick,
            inside,
        }
    }

    pub fn show(&self, me: &PlanUi) {
        let f = me.flow.borrow();
        let fits = f.fits();
        let now = f.run();
        let best = fits.run();
        self.stick.show(now == Run::Stick, best == Run::Stick);
        self.inside.show(now == Run::Inside, best == Run::Inside);
        self.inside
            .picture(if fits.hdd { "alp:hdd" } else { "alp:ssd" });
        self.stick.help.set_markup(&for_and_against(
            &me.texts,
            [
                if fits.hdd {
                    "plan.run.stick.good1.hdd"
                } else {
                    "plan.run.stick.good1"
                },
                "plan.run.stick.good2",
            ],
            ["plan.run.stick.bad1", "plan.run.stick.bad2"],
        ));
        match &me.failed() {
            Some(why) => self.foot.fail(why),
            None => self.foot.say("", false),
        }
    }
}
