// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Save log to USB" (demo 0.28 `notifications25`, `history24` and the
//! gallery's tile when it did not start): the messages as a text file on a
//! disk that is plugged in. With one disk it goes there at once; with more,
//! the person says which. alpd writes it and takes out what looks like a
//! password or a key.

use std::rc::Rc;

use alp_screen::export_view::disks;
use alp_screen::notes_view::log_lines;
use alp_screen::set::Media;
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::{self, Ctx};
use crate::style;
use crate::welcome::at;

fn name(ctx: &Ctx, m: &Media) -> String {
    m.label.clone().unwrap_or_else(|| ctx.t("import3.disk"))
}

/// The button, and the place under it for the question and the answer.
pub fn button(ctx: &Ctx) -> (gtk4::Button, gtk4::Box) {
    let b = gtk4::Button::builder()
        .label(ctx.t("notes3.save"))
        .css_classes(["pill"])
        .build();
    let place = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(8))
        .visible(false)
        .build();
    let me = Rc::new(Saver {
        ctx: ctx.clone(),
        button: b.downgrade(),
        place: place.downgrade(),
    });
    b.connect_clicked(move |_| me.press());
    (b, place)
}

struct Saver {
    ctx: Ctx,
    button: glib::WeakRef<gtk4::Button>,
    place: glib::WeakRef<gtk4::Box>,
}

impl Saver {
    fn show(&self, w: &[&gtk4::Widget]) {
        let Some(p) = self.place.upgrade() else {
            return;
        };
        while let Some(c) = p.first_child() {
            p.remove(&c);
        }
        for w in w {
            p.append(*w);
        }
        p.set_visible(!w.is_empty());
    }

    fn say(&self, kind: &str, words: &str) {
        self.show(&[style::Note::new(kind, words).root.upcast_ref()]);
    }

    fn free(&self, on: bool) {
        if let Some(b) = self.button.upgrade() {
            b.set_sensitive(on);
        }
    }

    /// Which disks are there now?
    fn press(self: &Rc<Self>) {
        self.free(false);
        self.show(&[]);
        let me = self.clone();
        self.ctx.run(
            |c| c.get("live/state"),
            move |r| {
                me.free(true);
                match r {
                    Err(e) => me.say("bad", &me.ctx.err_text(&e)),
                    Ok(s) => match &disks(&s)[..] {
                        [] => me.say("warn", &me.ctx.t("notes3.save.none")),
                        [one] => me.save(&s, one),
                        many => me.which(&s, many),
                    },
                }
            },
        );
    }

    fn which(self: &Rc<Self>, state: &Value, many: &[Media]) {
        let ask = style::text(&self.ctx.t("notes3.save.which"), &["heading"], false);
        let row = gtk4::FlowBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .column_spacing(style::px(8) as u32)
            .row_spacing(style::px(8) as u32)
            .max_children_per_line(4)
            .build();
        for m in many {
            let b = gtk4::Button::builder()
                .label(name(&self.ctx, m))
                .css_classes(["pill"])
                .build();
            let (me, m, s) = (self.clone(), m.clone(), state.clone());
            b.connect_clicked(move |_| me.save(&s, &m));
            row.insert(&b, -1);
        }
        self.show(&[ask.upcast_ref(), row.upcast_ref()]);
        if let Some(b) = row
            .child_at_index(0)
            .and_then(|c| c.child())
            .filter(|b| b.is_visible())
        {
            b.grab_focus();
        }
    }

    fn save(self: &Rc<Self>, state: &Value, m: &Media) {
        let t = &self.ctx;
        self.free(false);
        let disk = name(t, m);
        self.say("", &t.fill("notes3.save.busy", &[("disk", &disk)]));
        let zone = dialogs::zone_of(state);
        let when = |s: u64| {
            at(s as i64, zone.as_deref())
                .and_then(|d| d.format("%Y-%m-%d %H:%M").ok())
                .map(|w| w.to_string())
                .unwrap_or_default()
        };
        let head = format!(
            "ALP-OS {} · {}",
            state["version"].as_str().unwrap_or_default(),
            when(dialogs::now())
        );
        let list = t.errs.borrow().list.clone();
        let lines = log_lines(&list, &head, &when, &|c| t.t(c.label_key()));
        let body = json!({"media": m.id, "lines": lines});
        let me = self.clone();
        self.ctx.run(
            move |c| c.post_slow("live/log/save", &body),
            move |r| {
                me.free(true);
                match r {
                    Ok(v) => {
                        let file = v["file"].as_str().unwrap_or_default();
                        me.say(
                            "ok",
                            &me.ctx
                                .fill("notes3.save.done", &[("disk", &disk), ("file", file)]),
                        );
                    }
                    Err(e) => me.say("bad", &me.ctx.err_text(&e)),
                }
            },
        );
    }
}
