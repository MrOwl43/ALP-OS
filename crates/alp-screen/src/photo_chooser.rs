// SPDX-License-Identifier: AGPL-3.0-or-later
//! Choosing photos and folders of photos for what the screen shows (demo
//! 0.70 "Choose photos"): the finder in a window over the page.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::api::ApiError;
use alp_screen::finder_view::{Source, count_photos};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::finder::{Finder, Out};
use crate::style;

/// The window's room: the demo's share of the screen.
const WIDTH: i32 = 1060;
const HEIGHT: i32 = 590;

struct Window {
    ctx: Ctx,
    dialog: adw::Dialog,
    finder: RefCell<Option<Rc<Finder>>>,
    words: gtk4::Label,
    clear: gtk4::Button,
    go: gtk4::Button,
}

impl Window {
    fn draw(&self) {
        let n = (self.finder.borrow().as_ref())
            .map(|f| f.picked_total().files)
            .filter(|n| *n > 0);
        let t = &self.ctx.texts;
        self.words.set_label(&match n {
            Some(n) => count_photos(t, "files3.choose.chosen", n),
            None => t.t("files3.choose.how"),
        });
        self.clear.set_visible(n.is_some());
        self.go.set_sensitive(n.is_some());
        self.go.set_label(&match n {
            Some(n) => count_photos(t, "files3.choose.use", n),
            None => t.t("files3.choose.use.none"),
        });
    }
}

/// Opens the window over `parent`. The choice becomes the background of the
/// home and lock screens.
pub fn open(ctx: &Ctx, parent: &impl IsA<gtk4::Widget>) {
    let small = |key: &str| {
        gtk4::Button::builder()
            .label(ctx.t(key))
            .valign(gtk4::Align::Center)
            .build()
    };
    let words = gtk4::Label::builder()
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    let (clear, cancel) = (small("files3.choose.clear"), small("common.cancel"));
    let go = gtk4::Button::builder()
        .css_classes(["suggested-action"])
        .valign(gtk4::Align::Center)
        .build();
    let foot = gtk4::Box::builder()
        .spacing(style::px(10))
        .css_classes(["fi-foot"])
        .build();
    foot.append(&words);
    foot.append(&clear);
    foot.append(&gtk4::Box::builder().hexpand(true).build());
    foot.append(&cancel);
    foot.append(&go);
    let note = Rc::new(style::Note::new("bad", ""));
    let dialog = adw::Dialog::builder()
        .title(ctx.t("files3.choose.title"))
        .content_width(style::px(WIDTH))
        .content_height(style::px(HEIGHT))
        .build();
    dialog.add_css_class("alp");
    dialog.add_css_class("fi-window");
    let me = Rc::new(Window {
        ctx: ctx.clone(),
        dialog,
        finder: RefCell::default(),
        words,
        clear: clear.clone(),
        go: go.clone(),
    });
    let w = Rc::downgrade(&me);
    let finder = Finder::new(ctx, Source::Photo, move |o| {
        let Some(me) = w.upgrade() else { return };
        match o {
            Out::Cart => me.draw(),
            Out::Close => {
                me.dialog.close();
            }
            _ => {}
        }
    });
    finder.add_foot(&note.root);
    finder.add_foot(&foot);
    me.dialog.set_child(Some(&finder.root));
    {
        let f = finder.clone();
        clear.connect_clicked(move |_| f.pick_none());
        let d = me.dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = d.upgrade() {
                d.close();
            }
        });
        let w = Rc::downgrade(&me);
        go.connect_clicked(move |go| {
            let Some(me) = w.upgrade() else { return };
            let picked = me.finder.borrow().as_ref().map(|f| f.picked_of(""));
            let Some(picked) = picked else { return };
            go.set_sensitive(false);
            let (me, note) = (me.clone(), note.clone());
            let ctx = me.ctx.clone();
            ctx.post(
                "live/home/background",
                json!({ "picked": picked }),
                move |r| match r {
                    Ok(_) => {
                        me.ctx.note.set("");
                        me.ctx.refresh();
                        me.dialog.close();
                    }
                    Err(e) => {
                        note.say("bad", &me.ctx.err_text(&e));
                        me.draw();
                    }
                },
            );
        });
    }
    me.finder.replace(Some(finder.clone()));
    me.draw();
    // The window holds what its buttons need; when it closes, all of it goes.
    let keep = RefCell::new(Some(me.clone()));
    me.dialog.connect_closed(move |_| {
        if let Some(me) = keep.take() {
            me.finder.take();
        }
    });
    me.dialog.present(Some(parent));
    finder.open();
    finder.grab_search();
    // What is behind Home now is ticked already.
    ctx.run(
        |c| c.get("live/home/background"),
        move |r: Result<Value, ApiError>| {
            if let Ok(v) = r
                && v["picked"].as_array().is_some_and(|p| !p.is_empty())
                && finder.picked_total().files == 0
            {
                finder.take_ticks(&v["picked"]);
                finder.load();
            }
        },
    );
}
