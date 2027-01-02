// SPDX-License-Identifier: AGPL-3.0-or-later
//! A phone asks to connect: the code both show and the slide that lets it
//! in, and after that the password of that one phone.

use std::rc::Rc;

use alp_screen::i18n::Texts;
use alp_screen::model::pairing::Pending;
use gtk4::prelude::*;

use crate::plan::parts::Foot;
use crate::style::{self, Tone};

/// "Connect this phone?"
pub struct Approve {
    pub root: gtk4::Box,
    title: gtk4::Label,
    code: gtk4::Label,
    pub slide: Rc<crate::dialogs::Slide>,
    pub note: gtk4::Label,
    /// "This phone was paired before" (ADR 0033 §16).
    before: style::Note,
    pub refuse: gtk4::Button,
}

/// A code in large letters on paper.
fn code_card(code: &gtk4::Label) -> gtk4::Box {
    code.set_wrap(false);
    let b = gtk4::Box::builder()
        .css_classes(["paper"])
        .halign(gtk4::Align::Center)
        .build();
    b.append(code);
    b
}

impl Approve {
    /// `yes`: the slide went all the way (a tap never approves).
    pub fn new(t: &Texts, yes: impl Fn() + 'static) -> Self {
        let title = style::text("", &["title-1"], true);
        let code = style::text("", &["monospace", "word", "code-big"], true);
        let slide = crate::dialogs::Slide::with_texts(t, &t.t("pair.approve.slide"), yes);
        // Red is for deleting.
        slide.root.add_css_class("says-yes");
        // A large Cancel: not connecting this phone (owner 2026-12-12).
        let refuse = style::button(
            "window-close-symbolic",
            &t.t("common.cancel"),
            &["pill", "cancel-big"],
        );
        refuse.set_halign(gtk4::Align::Center);
        let note = style::text("", &["error"], true);
        let before = style::Note::new("", "");
        // Cancel stands in the card; the bar has the name and the version.
        let foot = Foot::new(t, &[]);
        foot.back.set_visible(false);
        foot.go.set_visible(false);
        let phone = style::hero("alp:phone", Tone::Blue);
        phone.set_css_classes(&["hero-badge", "small", "plain", "in-blue"]);
        let root = style::panel_pinned(
            &[
                phone.upcast_ref(),
                title.upcast_ref(),
                style::text(&t.t("pair.approve.sub"), &["lead"], true).upcast_ref(),
                code_card(&code).upcast_ref(),
                before.root.upcast_ref(),
                slide.root.upcast_ref(),
                note.upcast_ref(),
                refuse.upcast_ref(),
            ],
            foot.bar.upcast_ref(),
            560,
        );
        Self {
            root,
            title,
            code,
            slide,
            note,
            before,
            refuse,
        }
    }

    pub fn show(&self, t: &Texts, p: &Pending) {
        let name = match p.name.is_empty() {
            true => t.t("dev.unknown"),
            false => p.name.clone(),
        };
        self.title
            .set_label(&t.fill("pair.approve.title", &[("name", &name)]));
        self.code.set_label(&p.code);
        self.note.set_label("");
        self.before.set(&match p.again {
            true => t.t("pair.approve.again"),
            false => String::new(),
        });
        self.slide.rearm();
    }
}

/// "Phone connected": this phone's own password for the app (never the
/// ALP-OS Password), behind a "?": only an older app asks for it (owner,
/// 2026-12-30).
pub struct Connected {
    pub root: gtk4::Box,
    title: gtk4::Label,
    /// Why the photo service cannot give a password yet.
    wait: gtk4::Label,
    pub ask: gtk4::Button,
    pub more: gtk4::Box,
    pub code: gtk4::Label,
    pub done: gtk4::Button,
}

impl Connected {
    pub fn new(t: &Texts) -> Self {
        let code = style::text("", &["word", "code-big"], true);
        code.set_selectable(true);
        let foot = Foot::new(t, &[]);
        foot.back.set_visible(false);
        let done = foot.go.clone();
        style::set_button_text(&done, &t.t("common.done"));
        let title = style::text("", &["title-1"], true);
        let wait = style::text("", &["lead"], true);
        let ask = gtk4::Button::builder()
            .label("?")
            .valign(gtk4::Align::Center)
            .css_classes(["help-btn"])
            .build();
        style::name(&ask, &t.t("pair.pw.help"));
        let more = crate::plan::parts::column(12);
        more.append(&style::text(&t.t("pair.pw.sub"), &["lead"], true));
        more.append(&code_card(&code));
        {
            let more = more.clone();
            ask.connect_clicked(move |_| more.set_visible(!more.is_visible()));
        }
        let head = gtk4::Box::builder()
            .spacing(style::px(10))
            .halign(gtk4::Align::Center)
            .build();
        head.append(&title);
        head.append(&ask);
        let root = style::panel_pinned(
            &[
                style::hero("object-select-symbolic", Tone::Ok).upcast_ref(),
                head.upcast_ref(),
                wait.upcast_ref(),
                more.upcast_ref(),
            ],
            foot.bar.upcast_ref(),
            560,
        );
        Self {
            root,
            title,
            wait,
            ask,
            more,
            code,
            done,
        }
    }

    /// The phone's password, or why there is none yet: the page says so,
    /// never a silent return to the phone step (owner's 0.2.92 test).
    pub fn show(&self, t: &Texts, password: Result<&str, &str>) {
        let ok = password.is_ok();
        self.code.set_label(password.unwrap_or_default());
        self.title.set_label(&t.t(match ok {
            true => "pair.pw.title",
            false => "pair.pw.wait.title",
        }));
        if let Err(why) = password {
            self.wait
                .set_label(&t.fill("pair.pw.wait.sub", &[("why", why)]));
        }
        self.wait.set_visible(!ok);
        self.ask.set_visible(ok);
        self.more.set_visible(false);
    }
}
