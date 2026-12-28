// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Save log to USB" (demo 0.28 `notifications25`, `history24` and the
//! gallery's tile when it did not start): the messages as a text file on a
//! disk that is plugged in. With one disk it goes there at once; with more,
//! the person says which. The file holds only ALP-OS's own sentences and
//! codes, so a password cannot be in it.

use std::rc::Rc;

use alp_screen::export_view::disks;
use alp_screen::notes_view::log_messages;
use alp_screen::set::Media;
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::json;

use crate::dialogs::Ctx;
use crate::style;

fn name(ctx: &Ctx, m: &Media) -> String {
    m.label.clone().unwrap_or_else(|| ctx.t("import3.disk"))
}

/// The button, and the place under it for the question and the answer.
pub fn button(ctx: &Ctx) -> (gtk4::Button, gtk4::Box) {
    let b = style::button("alp:imp", &ctx.t("notes3.save"), &["pill"]);
    let place = saver(ctx, &b, false);
    (b, place)
}

/// The same for "Save report to USB" on `b`: the system's own log and the
/// diagnosis. It also goes to the ALP-REPORT drive of ALP-OS, so there is a
/// way without another disk.
pub fn report(ctx: &Ctx, b: &gtk4::Button) -> gtk4::Box {
    saver(ctx, b, true)
}

fn saver(ctx: &Ctx, b: &gtk4::Button, report: bool) -> gtk4::Box {
    let place = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(8))
        .visible(false)
        .build();
    let me = Rc::new(Saver {
        ctx: ctx.clone(),
        button: b.downgrade(),
        place: place.downgrade(),
        report,
    });
    b.connect_clicked(move |_| me.press());
    place
}

struct Saver {
    ctx: Ctx,
    button: glib::WeakRef<gtk4::Button>,
    place: glib::WeakRef<gtk4::Box>,
    /// The report, not the messages.
    report: bool,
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
                        [] if me.report => me.save_own(),
                        [] => me.say("warn", &me.ctx.t("notes3.save.none")),
                        [one] if !me.report => me.save(one),
                        many => me.which(many),
                    },
                }
            },
        );
    }

    fn which(self: &Rc<Self>, many: &[Media]) {
        let ask = style::text(
            &self.ctx.t(if self.report {
                "errs.save.which"
            } else {
                "notes3.save.which"
            }),
            &["heading"],
            false,
        );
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
            let (me, m) = (self.clone(), m.clone());
            b.connect_clicked(move |_| me.save(&m));
            row.insert(&b, -1);
        }
        if self.report {
            let b = gtk4::Button::builder()
                .label(self.ctx.t("errs.save.own"))
                .css_classes(["pill"])
                .build();
            let me = self.clone();
            b.connect_clicked(move |_| me.save_own());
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

    /// On ALP-OS's own report drive.
    fn save_own(self: &Rc<Self>) {
        self.free(false);
        self.say("", &self.ctx.t("errs.save.busy"));
        let me = self.clone();
        self.ctx.run(
            |c| c.post_slow("live/report/save", &json!({})),
            move |r| {
                me.free(true);
                match r {
                    Ok(_) => me.say("ok", &me.ctx.t("errs.saved")),
                    Err(e) if e.key == "log.no_drive" => {
                        me.say("warn", &me.ctx.t("errs.save.none"));
                    }
                    Err(e) => me.say("bad", &me.ctx.err_text(&e)),
                }
            },
        );
    }

    fn save(self: &Rc<Self>, m: &Media) {
        let t = &self.ctx;
        self.free(false);
        let disk = name(t, m);
        let (path, body, busy, done) = if self.report {
            (
                "live/report/save",
                json!({"media": m.id}),
                t.t("errs.save.busy"),
                "errs.save.done",
            )
        } else {
            let messages = log_messages(&t.errs.borrow().list, &|w| {
                t.texts.key_of(w).map(str::to_string)
            });
            (
                "live/log/save",
                json!({"media": m.id, "messages": messages}),
                t.fill("notes3.save.busy", &[("disk", &disk)]),
                "notes3.save.done",
            )
        };
        self.say("", &busy);
        let me = self.clone();
        self.ctx.run(
            move |c| c.post_slow(path, &body),
            move |r| {
                me.free(true);
                match r {
                    // Without a file's name nothing says it was written.
                    Ok(v) if v["file"].as_str().is_none_or(str::is_empty) => {
                        me.say("bad", &me.ctx.t("err.generic"));
                    }
                    Ok(v) => {
                        let file = v["file"].as_str().unwrap_or_default();
                        me.say("ok", &me.ctx.fill(done, &[("disk", &disk), ("file", file)]));
                    }
                    Err(e) => me.say("bad", &me.ctx.err_text(&e)),
                }
            },
        );
    }
}
