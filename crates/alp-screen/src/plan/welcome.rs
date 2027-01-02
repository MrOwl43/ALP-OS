// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Welcome to ALP-OS": what should happen to this computer.

use std::rc::Weak;

use alp_screen::i18n::Texts;
use alp_screen::pictures::Computer;
use alp_screen::plan_view::Use;
use alp_screen::plan_view::flow::At;
use alp_screen::start;
use gtk4::prelude::*;

use super::PlanUi;
use super::parts::act;
use super::parts::{self, Choice, Foot};
use crate::style::art::{Art, art};
use crate::style::{self, Tone};

pub struct Page {
    pub root: gtk4::Box,
    pub foot: Foot,
    what: gtk4::Label,
    keep: Choice,
    archive: Choice,
    /// What the second card says under its name.
    line: gtk4::Box,
    too_old: gtk4::Box,
    links: [gtk4::Button; 3],
    clock: gtk4::Label,
    options: gtk4::Button,
}

/// A rounded button of the bottom bar.
fn pill(icon: Option<(&str, &str)>, words: &str) -> (gtk4::Button, gtk4::Label) {
    let b = gtk4::Box::builder().spacing(style::px(7)).build();
    if let Some((name, ink)) = icon {
        let i = style::glyph(name, Tone::Blue, 16);
        i.add_css_class(ink);
        b.append(&i);
    }
    let l = style::text(words, &[], false);
    l.set_natural_wrap_mode(gtk4::NaturalWrapMode::None);
    // On two lines where the bar is full, never in the middle of a word.
    l.set_wrap_mode(gtk4::pango::WrapMode::Word);
    b.append(&l);
    let button = gtk4::Button::builder()
        .child(&b)
        .css_classes(["flat", "foot-pill"])
        .valign(gtk4::Align::Center)
        .build();
    (button, l)
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<PlanUi>) -> Self {
        let keep = Choice::new(t, &t.t("plan.keep"));
        keep.picture("alp:usbr");
        keep.help.set(&t.t("plan.keep.help"), &t.t("plan.keep"));
        keep.lines
            .append(&style::text(&t.t("plan.keep.d"), &[], true));
        let archive = Choice::new(t, &t.t("plan.archive"));
        let line = gtk4::Box::builder()
            .halign(gtk4::Align::Center)
            .height_request(style::px(18))
            .build();
        archive.lines.append(&line);
        for (c, u) in [(&keep, Use::Keep), (&archive, Use::Archive)] {
            let go = act(me, move |me| me.change(|f| f.pick_use(u)));
            c.button.connect_clicked(move |_| go());
        }

        let inside = parts::column(0);
        inside.append(&art(Art::House, 94));
        inside.append(&style::text(
            &t.t("plan.welcome.title"),
            &["title-1", "plan-title"],
            true,
        ));
        let what = style::text("", &["plan-sub"], true);
        what.set_margin_bottom(style::px(18));
        inside.append(&what);
        inside.append(&parts::pair(&keep, &archive));
        let too_old = gtk4::Box::builder()
            .halign(gtk4::Align::Center)
            .margin_top(style::px(22))
            .spacing(style::px(6))
            .css_classes(["plan-chip", "warn"])
            .build();
        too_old.append(&style::glyph("alp:warn", Tone::Warn, 15));
        too_old.append(&style::text(&t.t("plan.tooold"), &[], true));
        inside.append(&too_old);

        let best = parts::link("alp:search", &t.t("plan.best"), "best", "on-colour");
        let manual = parts::link("alp:hdd", &t.t("plan.manual"), "plain", "in-pine");
        let restore = parts::link("alp:recov", &t.t("plan.restore"), "restore", "on-yellow");
        let row = gtk4::Box::builder()
            .halign(gtk4::Align::Center)
            .spacing(style::px(14))
            .margin_top(style::px(40))
            .margin_bottom(style::px(12))
            .build();
        row.append(&best);
        row.append(&manual);
        inside.append(&row);
        restore.set_halign(gtk4::Align::Center);
        inside.append(&restore);
        let go = act(me, |me| me.open_assistant());
        best.connect_clicked(move |_| go());
        let go = act(me, |me| me.change(|f| f.open(At::Manual)));
        manual.connect_clicked(move |_| go());
        let go = act(me, |me| me.change(|f| f.open(At::Restore)));
        restore.connect_clicked(move |_| go());

        let (time, clock) = pill(Some(("alp:globe", "in-words")), "");
        let (options, _) = pill(Some(("alp:sliders", "in-words")), &t.t("plan.more"));
        let (skip, _) = pill(None, &t.t("plan.skip"));
        let go = act(me, |me| me.hook(|h| (h.time)()));
        time.connect_clicked(move |_| go());
        let go = act(me, |me| me.hook(|h| (h.options)()));
        options.connect_clicked(move |_| go());
        let go = act(me, |me| me.hook(|h| (h.skip)()));
        skip.connect_clicked(move |_| go());
        let foot = Foot::new(
            t,
            &[time.upcast_ref(), options.upcast_ref(), skip.upcast_ref()],
        );
        let go = act(me, PlanUi::back);
        foot.back.connect_clicked(move |_| go());
        foot.back.set_visible(false);
        let go = act(me, |me| {
            // The disks could not be read: once more.
            let read = me.flow.borrow().read() && !me.is_unread();
            match read {
                true => me.change(|f| f.go_on()),
                false => me.refresh(),
            }
        });
        foot.go.connect_clicked(move |_| go());

        Page {
            root: parts::page(&inside, &foot, 820, true),
            foot,
            what,
            keep,
            archive,
            line,
            too_old,
            links: [best, manual, restore],
            clock,
            options,
        }
    }

    pub fn show(&self, me: &PlanUi) {
        let t = &me.texts;
        let f = me.flow.borrow();
        let w = me.state.borrow();
        let laptop = style::motion::computer() == Computer::Laptop;
        self.what.set_label(&t.t(if laptop {
            "plan.welcome.laptop"
        } else {
            "plan.welcome.desktop"
        }));
        let (fits, read) = (f.fits(), f.read());
        let what = read.then(|| f.what());
        let best = read.then(|| fits.recommended());
        self.keep
            .show(what == Some(Use::Keep), best == Some(Use::Keep));
        self.archive
            .show(what == Some(Use::Archive), best == Some(Use::Archive));
        self.archive.picture(parts::computer_front());
        self.archive.button.set_sensitive(!read || fits.inside);
        let help = match fits.os {
            Some(os) => t.fill("plan.archive.help.os", &[("os", os)]),
            None => t.t("plan.archive.help"),
        };
        self.archive.help.set(&help, &t.t("plan.archive"));
        parts::clear(&self.line);
        if read {
            match fits.os {
                Some(os) => self
                    .line
                    .append(&parts::red(&t.fill("plan.archive.os", &[("os", os)]))),
                None => {
                    let key = match fits.inside {
                        true => "plan.archive.plain",
                        false => "plan.archive.none",
                    };
                    self.line.append(&style::text(&t.t(key), &[], true));
                }
            }
        }
        let (checks, _) = start::checks(&w);
        let small = start::too_small(&checks);
        self.too_old
            .set_visible(start::rating(&w).is_some_and(|r| r.not_recommended || r.score < 3));
        self.clock.set_label(&match crate::welcome::now() {
            Ok(n) => format!(
                "{} \u{b7} {}",
                t.t("plan.language"),
                n.format("%H:%M").map(|s| s.to_string()).unwrap_or_default()
            ),
            Err(_) => t.t("plan.language"),
        });
        self.show_options(t, start::needs_net(&w), small);
        for b in &self.links {
            b.set_sensitive(!small);
        }
        self.foot.back.set_visible(f.has_back());
        // Back needs the room of the small icons where the bar is full.
        let icons = !(style::narrow() && f.has_back());
        let option = self.options.child().and_then(|c| c.first_child());
        for i in [self.clock.prev_sibling(), option].into_iter().flatten() {
            i.set_visible(icons);
        }
        let looking = me.looking.get() && !read;
        self.foot.go.set_sensitive(!looking && !small);
        let go = match me.is_unread() {
            true => "common.tryagain",
            false => "common.continue",
        };
        style::set_button_text(&self.foot.go, &t.t(go));
        match &me.failed() {
            Some(why) => self.foot.fail(why),
            None if small => self.foot.fail(&t.t("welcome.toosmall.title")),
            None if looking => self.foot.say(&t.t("plan.looking"), true),
            None => self.foot.say("", false),
        }
    }

    /// "More options", yellow while something there needs the person.
    fn show_options(&self, t: &Texts, net: bool, small: bool) {
        let bad = net || small;
        let icon = if bad { "alp:warn" } else { "alp:sliders" };
        let (b, _) = pill(
            Some((icon, "in-words")),
            &t.t(if net { "plan.more.net" } else { "plan.more" }),
        );
        let words = b.child();
        b.set_child(None::<&gtk4::Widget>);
        self.options.set_child(words.as_ref());
        if bad {
            self.options.add_css_class("bad");
        } else {
            self.options.remove_css_class("bad");
        }
    }
}
