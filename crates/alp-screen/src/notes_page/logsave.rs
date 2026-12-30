// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Save log to USB" (demo 0.28 `notifications25`, `history24` and the
//! gallery's tile when it did not start): the messages as a text file on a
//! USB disk. A small window asks which one, also when there is only one
//! (owner 2026-12-30), and the answer names the file. The log holds only
//! ALP-OS's own sentences and codes, so a password cannot be in it.

use std::cell::RefCell;
use std::rc::Rc;

use alp_screen::export_view::disks;
use alp_screen::import_view;
use alp_screen::notes_view::log_messages;
use alp_screen::set::Media;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style;

fn name(ctx: &Ctx, m: &Media) -> String {
    m.label.clone().unwrap_or_else(|| ctx.t("import3.disk"))
}

/// What can be saved to: the USB disks (alpd lists no other), and for the
/// report ALP-OS's own report drive while that is on a USB stick.
fn places(state: &Value, report: bool) -> (Vec<Media>, bool) {
    let own = report && state["hardware"]["on_stick"].as_bool() == Some(true);
    (disks(state), own)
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

/// "Save report to USB" where there is no place under a button (the dialog
/// of a gallery that did not start): the answer comes in a small window.
pub fn report_now(ctx: &Ctx, from: &impl IsA<gtk4::Widget>) {
    Rc::new(Saver {
        ctx: ctx.clone(),
        button: from.upcast_ref().downgrade(),
        place: None,
        report: true,
        busy: RefCell::default(),
    })
    .press();
}

fn saver(ctx: &Ctx, b: &gtk4::Button, report: bool) -> gtk4::Box {
    let place = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(8))
        .visible(false)
        .build();
    let me = Rc::new(Saver {
        ctx: ctx.clone(),
        button: b.upcast_ref::<gtk4::Widget>().downgrade(),
        place: Some(place.downgrade()),
        report,
        busy: RefCell::default(),
    });
    b.connect_clicked(move |_| me.press());
    place
}

struct Saver {
    ctx: Ctx,
    /// What was pressed: the windows open over it.
    button: glib::WeakRef<gtk4::Widget>,
    /// Where the answer goes; None: in a window of its own.
    place: Option<glib::WeakRef<gtk4::Box>>,
    /// The report, not the messages.
    report: bool,
    /// The window that says it is being saved, where there is no place.
    busy: RefCell<Option<adw::AlertDialog>>,
}

impl Saver {
    fn show(&self, w: &[&gtk4::Widget]) {
        let Some(p) = self.place.as_ref().and_then(glib::WeakRef::upgrade) else {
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
        if self.place.is_some() {
            self.show(&[style::Note::new(kind, words).root.upcast_ref()]);
            return;
        }
        if let Some(d) = self.busy.take() {
            d.force_close();
        }
        let d = adw::AlertDialog::new(Some(words), None);
        if kind.is_empty() {
            // Only the answer closes it.
            d.set_can_close(false);
            self.busy.replace(Some(d.clone()));
        } else {
            d.add_response("ok", &self.ctx.t("common.close"));
        }
        d.present(self.button.upgrade().as_ref());
    }

    fn free(&self, on: bool) {
        let b = self.button.upgrade();
        if let Some(b) = b.and_downcast::<gtk4::Button>() {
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
                    Ok(s) => match places(&s, me.report) {
                        (drives, false) if drives.is_empty() => me.say(
                            "warn",
                            &me.ctx.t(if me.report {
                                "errs.save.none"
                            } else {
                                "notes3.save.none"
                            }),
                        ),
                        (drives, own) => me.which(&drives, own),
                    },
                }
            },
        );
    }

    fn which(self: &Rc<Self>, drives: &[Media], own: bool) {
        let Some(from) = self.button.upgrade() else {
            return;
        };
        let ask = self.ctx.t(if self.report {
            "errs.save.which"
        } else {
            "notes3.save.which"
        });
        let d = adw::AlertDialog::new(Some(&ask), None);
        d.add_response("cancel", &self.ctx.t("common.cancel"));
        d.set_close_response("cancel");
        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .build();
        let entry = |words: &str, save: Box<dyn Fn()>| {
            let b = gtk4::Button::builder()
                .label(words)
                .css_classes(["pill"])
                .build();
            let d = d.downgrade();
            b.connect_clicked(move |_| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
                save();
            });
            col.append(&b);
        };
        for m in drives {
            let words = match m.size_bytes.filter(|b| *b > 0) {
                Some(b) => format!("{} · {}", name(&self.ctx, m), import_view::size(b)),
                None => name(&self.ctx, m),
            };
            let (me, m) = (self.clone(), m.clone());
            entry(&words, Box::new(move || me.save(&m)));
        }
        if own {
            let me = self.clone();
            entry(
                &self.ctx.t("errs.save.own"),
                Box::new(move || me.save_own()),
            );
        }
        d.set_extra_child(Some(&col));
        if let Some(first) = col.first_child() {
            d.set_focus(Some(&first));
        }
        d.present(Some(&from));
    }

    /// The answer names the file; without a name nothing says it was written.
    fn wrote(&self, v: &Value, done: &str, disk: &str) {
        match v["file"].as_str().filter(|f| !f.is_empty()) {
            None => self.say("bad", &self.ctx.t("err.generic")),
            Some(file) => self.say(
                "ok",
                &self.ctx.fill(done, &[("disk", disk), ("file", file)]),
            ),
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
                    Ok(v) => me.wrote(&v, "errs.saved", ""),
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
                    Ok(v) => me.wrote(&v, done, &disk),
                    Err(e) => me.say("bad", &me.ctx.err_text(&e)),
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_usb_disks_and_the_report_drive_of_a_stick() {
        let disk = json!({"id": "a", "fs_type": "exfat"});
        let stick = json!({"hardware": {"on_stick": true}, "media": [disk]});
        let installed = json!({"hardware": {"on_stick": false}, "media": []});
        let (d, own) = places(&stick, true);
        assert!(d.len() == 1 && own);
        assert!(!places(&stick, false).1);
        assert_eq!(places(&installed, true), (Vec::new(), false));
    }
}
