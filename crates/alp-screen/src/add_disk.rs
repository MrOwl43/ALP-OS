// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Backup Disk > "Add a hard disk" (ADR 0058, demo 0.28
//! `addStorage`), and "Replace a hard disk" on the same pages (ADR 0068): the disk cards, STOP and LAST CHANCE for a disk that is
//! not empty (`disk_page.rs`, `delete_page.rs`), then what comes of it with
//! the password, and the minute it takes. How far copying is stands on the
//! Backup Disk page itself ([`Row`]). The words come from
//! [`alp_screen::add_disk_view`]; alpd checks everything again.
//!
//! No word or password stays: the fields are emptied once sent and when the
//! page goes away (the screen locks).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::add_disk_view::{self as view, Checked, Look, Pick};
use alp_screen::delete_wizard::Wizard;
use alp_screen::disk_cards::Page;
use alp_screen::set;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::delete_page::DeletePage;
use crate::dialogs::{self, Ctx};
use crate::disk_page::DiskPage;
use crate::style::{self, Tone};

const PAGE: &str = "disk-add";
const PATH: &str = "live/archive/disk/add";
const JOB: &str = "disk.add";

/// The minute the disk needs to join: its page.
struct Run {
    title: gtk4::Label,
    bar: gtk4::ProgressBar,
    line: gtk4::Label,
    done: gtk4::Button,
    again: gtk4::Button,
    replacing: bool,
    /// Seen running: a job that ended before is not this one.
    seen: Cell<bool>,
    fin: Cell<bool>,
}

pub struct AddDisk {
    ctx: Ctx,
    /// The groups for the Backup Disk page.
    pub offer: adw::PreferencesGroup,
    pub joining: adw::PreferencesGroup,
    /// Why a broken disk cannot be replaced.
    pub refused: adw::PreferencesGroup,
    why: style::Note,
    offer_row: adw::ActionRow,
    add: gtk4::Button,
    /// "Go on with one hard disk": its row, and its button while a new disk
    /// that fails is being put in.
    alone_row: adw::ActionRow,
    alone: gtk4::Button,
    lost: RefCell<Option<(String, Value)>>,
    replaces: RefCell<Option<String>>,
    keep: gtk4::Label,
    choose: gtk4::Button,
    row: adw::ActionRow,
    line: gtk4::Label,
    bar: gtk4::ProgressBar,
    detail: gtk4::Label,
    leave: gtk4::Button,
    retry: gtk4::Button,
    names: RefCell<(String, String)>,
    last: RefCell<Option<view::Progress>>,
    run: RefCell<Option<Rc<Run>>>,
}

fn column(spacing: i32) -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(spacing))
        .build()
}

/// Back at the left end of the bottom bar, the others at the right one.
fn foot(back: &gtk4::Button, others: &[&gtk4::Button]) -> gtk4::Box {
    let row = gtk4::Box::builder().spacing(style::px(12)).build();
    row.append(back);
    row.append(&gtk4::Box::builder().hexpand(true).build());
    for b in others {
        row.append(*b);
    }
    row
}

fn esc(s: &str) -> String {
    gtk4::glib::markup_escape_text(s).to_string()
}

impl AddDisk {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let offer = adw::PreferencesGroup::new();
        let row = crate::icon_row(&ctx.t("add.row.t"), "alp:exthdd", Tone::Blue);
        row.set_subtitle(&ctx.t("add.row.d"));
        row.set_subtitle_lines(0);
        let add = style::button(
            "list-add-symbolic",
            &ctx.t("add.row"),
            &["suggested-action"],
        );
        add.set_valign(gtk4::Align::Center);
        row.add_suffix(&add);
        offer.add(&row);
        let alone_row = crate::icon_row(&ctx.t("alone.row.t"), "alp:exthdd", Tone::Blue);
        alone_row.set_subtitle(&ctx.t("alone.row.d"));
        alone_row.set_subtitle_lines(0);
        style::row_more(&alone_row);
        let go_alone = gtk4::Button::builder()
            .label(ctx.t("alone.go"))
            .valign(gtk4::Align::Center)
            .build();
        alone_row.add_suffix(&go_alone);
        alone_row.set_visible(false);
        offer.add(&alone_row);
        offer.set_visible(false);
        let refused = adw::PreferencesGroup::new();
        let why = style::Note::new("warn", "");
        refused.add(&why.root);
        refused.set_visible(false);

        let joining = adw::PreferencesGroup::new();
        let run_row = crate::icon_row("", "alp:exthdd", Tone::Blue);
        run_row.set_title_lines(0);
        // One card, like the disk's own above it.
        let head = gtk4::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk4::SelectionMode::None)
            .build();
        head.append(&run_row);
        let line = style::text("", &[], false);
        let bar = gtk4::ProgressBar::new();
        bar.set_accessible_role(gtk4::AccessibleRole::Img);
        let detail = style::text("", &["dim-label"], false);
        let keep = style::text("", &[], false);
        let choose = gtk4::Button::builder()
            .label(ctx.t("replace.another"))
            .css_classes(["pill"])
            .build();
        let alone = gtk4::Button::builder()
            .label(ctx.t("alone.go"))
            .css_classes(["pill"])
            .build();
        let leave = gtk4::Button::builder()
            .label(ctx.t("add.leave"))
            .css_classes(["pill"])
            .build();
        let retry = style::button(
            "view-refresh-symbolic",
            &ctx.t("common.tryagain"),
            &["suggested-action", "pill"],
        );
        let buttons = gtk4::Box::builder().spacing(style::px(8)).build();
        buttons.append(&retry);
        buttons.append(&choose);
        buttons.append(&alone);
        buttons.append(&leave);
        let col = column(8);
        col.add_css_class("one-card");
        for w in [
            head.upcast_ref::<gtk4::Widget>(),
            style::with_more(&line).upcast_ref(),
            bar.upcast_ref(),
            detail.upcast_ref(),
            keep.upcast_ref(),
            buttons.upcast_ref(),
        ] {
            col.append(w);
        }
        joining.add(&col);
        joining.set_visible(false);

        let me = Rc::new(AddDisk {
            ctx: ctx.clone(),
            offer,
            joining,
            refused,
            why,
            offer_row: row,
            add: add.clone(),
            alone_row,
            alone: alone.clone(),
            lost: RefCell::new(None),
            replaces: RefCell::new(None),
            keep,
            choose: choose.clone(),
            row: run_row,
            line,
            bar,
            detail,
            leave: leave.clone(),
            retry: retry.clone(),
            names: RefCell::default(),
            last: RefCell::new(None),
            run: RefCell::new(None),
        });
        let m = me.clone();
        add.connect_clicked(move |_| m.open());
        let m = me.clone();
        choose.connect_clicked(move |_| m.open());
        let m = me.clone();
        leave.connect_clicked(move |b| m.go_back(b));
        for b in [go_alone, alone] {
            let m = me.clone();
            b.connect_clicked(move |b| m.go_alone(b));
        }
        let m = me.clone();
        retry.connect_clicked(move |b| {
            b.set_sensitive(false);
            let (c, b) = (m.ctx.clone(), b.clone());
            m.ctx
                .post("live/archive/disk/add/retry", json!({}), move |r| {
                    b.set_sensitive(true);
                    if let Err(e) = r {
                        c.fail(&e);
                    }
                    c.refresh();
                });
        });
        me
    }

    /// Follows alpd's state.
    pub fn update(self: &Rc<Self>, w: &Value) {
        let run = self.run.borrow().clone();
        if let Some(r) = run {
            self.follow(&r, w);
        }
        let shown = alp_screen::awaiting::REPLACE_DISK;
        let old = view::replaces(&w["archive"]);
        self.offer
            .set_visible(view::offered(w) && (shown || old.is_none()));
        // A second disk that was being added died with the newest photos:
        // going on without it is the only way out, so that one is shown.
        let only_way = !w["archive"]["adding"]["lose"].is_null();
        let shown = shown || only_way;
        let why = view::refusal_note(&self.ctx.texts, w).filter(|_| shown);
        self.refused.set_visible(why.is_some());
        self.why.set(&why.unwrap_or_default());
        self.name_offer(old);
        let lost = view::alone(&self.ctx.texts, w).filter(|_| shown);
        self.alone_row.set_visible(lost.is_some());
        self.alone.set_visible(lost.is_some());
        *self.lost.borrow_mut() = lost;
        let p = view::progress(&self.ctx.texts, w);
        if *self.last.borrow() == p {
            return;
        }
        self.joining.set_visible(p.is_some());
        if let Some(p) = &p {
            let a = &w["archive"]["adding"];
            let name = |k: &str| a[k].as_str().unwrap_or_default().to_string();
            *self.names.borrow_mut() = (name("disk"), name("first"));
            self.row.set_title(&esc(&p.title));
            self.line.set_label(&p.line);
            for c in ["error", "warning"] {
                self.line.remove_css_class(c);
            }
            match p.level {
                "bad" => self.line.add_css_class("error"),
                "warn" => self.line.add_css_class("warning"),
                _ => {}
            }
            self.bar.set_visible(p.percent.is_some());
            let part = f64::from(p.percent.unwrap_or(0)) / 100.0;
            self.bar.set_fraction(part);
            self.bar
                .update_property(&[gtk4::accessible::Property::Label(&p.detail)]);
            self.detail.set_label(&p.detail);
            self.detail.set_visible(!p.detail.is_empty());
            self.keep.set_label(&p.keep);
            self.keep.set_visible(!p.keep.is_empty());
            self.choose.set_visible(p.choose);
            self.leave.set_visible(p.can_leave);
            self.retry.set_visible(p.can_retry);
        }
        *self.last.borrow_mut() = p;
    }

    /// The row says "Add", or "Replace" with the broken disk's name.
    fn name_offer(&self, old: Option<String>) {
        if *self.replaces.borrow() == old {
            return;
        }
        let ctx = &self.ctx;
        let (title, about, go, icon) = match &old {
            Some(o) => (
                "replace.row.t",
                ctx.fill("replace.row.d", &[("old", o)]),
                "replace.go",
                "view-refresh-symbolic",
            ),
            None => (
                "add.row.t",
                ctx.t("add.row.d"),
                "add.row",
                "list-add-symbolic",
            ),
        };
        self.offer_row.set_title(&ctx.t(title));
        self.offer_row.set_subtitle(&esc(&about));
        if let Some(c) = self.add.child().and_downcast::<adw::ButtonContent>() {
            c.set_label(&ctx.t(go));
            c.set_icon_name(icon);
        }
        *self.replaces.borrow_mut() = old;
    }

    /// "Go back to one hard disk": what it means, then the password.
    fn go_back(self: &Rc<Self>, from: &gtk4::Button) {
        let (disk, first) = self.names.borrow().clone();
        let said = self
            .ctx
            .fill("add.leave.q", &[("first", &first), ("disk", &disk)]);
        self.ask(
            from,
            "add.leave",
            &said,
            "live/archive/disk/add/leave",
            json!({}),
        );
    }

    /// "Go on with one hard disk for now".
    fn go_alone(self: &Rc<Self>, from: &gtk4::Button) {
        let Some((said, body)) = self.lost.borrow().clone() else {
            return;
        };
        self.ask(from, "alone.go", &said, "live/archive/disk/alone", body);
    }

    /// What it means (`said`), then the password, then alpd. `go`: the key of
    /// the button; its question is `<go>.pw`.
    fn ask(
        self: &Rc<Self>,
        from: &gtk4::Button,
        go: &'static str,
        said: &str,
        path: &'static str,
        body: Value,
    ) {
        let ctx = &self.ctx;
        let d = adw::AlertDialog::new(Some(&ctx.t(&format!("{go}.pw"))), Some(said));
        d.add_response("cancel", &ctx.t("common.cancel"));
        d.add_response("go", &ctx.t(go));
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        let (me, parent) = (self.clone(), from.clone());
        d.connect_response(Some("go"), move |_, _| {
            let (c, body) = (me.ctx.clone(), body.clone());
            dialogs::ask_password(&me.ctx, &parent, go, move |pw| {
                let c2 = c.clone();
                let mut body = body.clone();
                body["password"] = json!(pw.as_str());
                c.post(path, body, move |r| {
                    if let Err(e) = r {
                        c2.fail(&e);
                    }
                    c2.refresh();
                });
            });
        });
        d.present(Some(from));
    }

    fn back(&self) -> gtk4::Button {
        let b = style::button(
            "go-previous-symbolic",
            &self.ctx.t("common.back"),
            &["pill"],
        );
        let c = self.ctx.clone();
        b.connect_clicked(move |_| c.back_to("disk"));
        b
    }

    /// The disk cards. alpd looks at every disk first, which takes a moment.
    pub fn open(self: &Rc<Self>) {
        *self.run.borrow_mut() = None;
        let ctx = &self.ctx;
        let wait = gtk4::Spinner::builder()
            .spinning(true)
            .width_request(style::px(40))
            .height_request(style::px(40))
            .halign(gtk4::Align::Center)
            .build();
        let page = style::panel_pinned(
            &[
                wait.upcast_ref(),
                style::text(&ctx.t("add.looking"), &["lead"], true).upcast_ref(),
            ],
            foot(&self.back(), &[]).upcast_ref(),
            560,
        );
        ctx.show_page(PAGE, &page);
        let me = self.clone();
        ctx.run(
            |c| c.get(PATH),
            move |r| {
                // Left meanwhile, or the screen is locked.
                if !page.is_mapped() {
                    return;
                }
                match r {
                    Ok(v) => me.cards(Look::read(&v)),
                    Err(e) => {
                        me.ctx.fail(&e);
                        me.ctx.back_to("disk");
                    }
                }
            },
        );
    }

    fn cards(self: &Rc<Self>, look: Look) {
        let ctx = &self.ctx;
        if let Some(why) = &look.refused {
            ctx.back_to("disk");
            ctx.note.say("warn", why);
            return;
        }
        let look = Rc::new(look);
        let cards = look.cards();
        let nothing = cards.disks.is_empty();
        let list = {
            let (me, look) = (self.clone(), look.clone());
            DiskPage::embedded(
                ctx.texts.clone(),
                Rc::new(move |disk: &str, action: &Value| {
                    if let Some(p) = look.picked(disk, action) {
                        me.check(&look, p);
                    }
                }),
            )
        };
        let warn = cards
            .disks
            .iter()
            .filter_map(|c| Some((c.disk.clone(), look.smaller(&ctx.texts, &c.disk)?)))
            .collect();
        list.for_one_use();
        list.set_warnings(warn);
        list.show_cards(cards, Page::SecondDisk);
        let refresh = style::button("view-refresh-symbolic", &ctx.t("add.refresh"), &["pill"]);
        let me = self.clone();
        refresh.connect_clicked(move |_| me.open());
        let col = column(12);
        let (title, lead) = match &look.replaces {
            Some(old) => (
                ctx.fill("replace.title", &[("old", old)]),
                ctx.fill("replace.lead", &[("old", old)]),
            ),
            None => (
                ctx.t("add.title"),
                ctx.fill("add.lead", &[("first", &look.first)]),
            ),
        };
        col.append(&style::text(&title, &["title-1"], false));
        col.append(&style::text(&lead, &["dim-label"], false));
        if nothing {
            let need = alp_screen::model::home::size(look.needed);
            let none = style::Note::new("warn", &ctx.fill("add.none", &[("needed", &need)]));
            col.append(&none.root);
        }
        col.append(&list.root);
        // As wide as the disk pages of the setup, their buttons below.
        let foot = foot(&self.back(), &[&refresh]);
        let page = style::panel_pinned(&[col.upcast_ref()], foot.upcast_ref(), 1144);
        // STOP and LAST CHANCE cover the whole page.
        let over = gtk4::Overlay::builder().child(&page).build();
        list.set_host(&over);
        ctx.show_page(PAGE, &over);
    }

    /// The disk was picked (and its deleting confirmed): alpd looks at it
    /// once more and says what comes of it.
    fn check(self: &Rc<Self>, look: &Rc<Look>, pick: Pick) {
        let (me, look) = (self.clone(), look.clone());
        self.ctx.post(
            "live/archive/disk/add/check",
            pick.check_body(),
            move |r| match r {
                Ok(v) => {
                    let c = Checked::read(&v);
                    match pick.wizard(&c) {
                        None => me.confirm(&look, pick, c),
                        Some(w) => me.delete_first(&look, pick.erased(&c), w),
                    }
                }
                Err(e) => {
                    me.ctx.fail(&e);
                    me.ctx.back_to("disk");
                }
            },
        );
    }

    /// STOP and LAST CHANCE for what only alpd saw; `pick`: as confirmed.
    fn delete_first(self: &Rc<Self>, look: &Rc<Look>, pick: Pick, w: Wizard) {
        let (me, look) = (self.clone(), look.clone());
        let page = DeletePage::new(w, self.ctx.texts.clone(), move |ok| {
            if ok {
                me.check(&look, pick.clone());
            } else {
                me.open();
            }
        });
        self.ctx.show_page(PAGE, &page.root);
    }

    /// What happens to the disk and the archive, the words and the password.
    fn confirm(self: &Rc<Self>, look: &Rc<Look>, pick: Pick, checked: Checked) {
        let ctx = &self.ctx;
        let hero = style::hero("alp:exthdd", Tone::Blue);
        let title = style::text(
            &match &checked.replaces {
                Some(old) => ctx.fill("replace.title", &[("old", old)]),
                None => ctx.fill(
                    "add.confirm.title",
                    &[("disk", &pick.title), ("size", &pick.size)],
                ),
            },
            &["title-1"],
            true,
        );
        let know = adw::PreferencesGroup::new();
        for l in checked.lines(&ctx.texts, &pick, &look.first, look.words) {
            let r = crate::icon_row(&esc(&l), "dialog-information-symbolic", Tone::Blue);
            r.set_title_lines(0);
            know.add(&r);
        }
        let smaller = checked
            .smaller(&ctx.texts)
            .map(|s| style::Note::new("warn", &s));
        let (sheet, words) = crate::setup::word_sheet(&ctx.texts);
        let words = Rc::new(words);
        let secret = |label: &str| {
            let e = gtk4::PasswordEntry::builder()
                .show_peek_icon(true)
                .hexpand(true)
                .build();
            style::name(&e, &ctx.t(label));
            e
        };
        let (pp, pw) = (secret("where.reopen.pp"), secret("add.pw"));
        let note = Rc::new(style::Note::new("bad", ""));
        let go = style::button(
            "list-add-symbolic",
            &ctx.t(if checked.replaces.is_some() {
                "replace.go"
            } else {
                "add.go"
            }),
            &["suggested-action", "pill"],
        );
        let words_line = style::text(&ctx.t("add.words"), &["heading"], true);
        let (pp_box, pw_box) = (
            style::field(&ctx.t("where.reopen.pp"), &pp),
            style::field(&ctx.t("add.pw"), &pw),
        );
        let back = self.back();
        let mut all: Vec<&gtk4::Widget> =
            vec![hero.upcast_ref(), title.upcast_ref(), know.upcast_ref()];
        all.extend(smaller.iter().map(|n| n.root.upcast_ref::<gtk4::Widget>()));
        if look.words {
            all.push(words_line.upcast_ref());
            all.push(sheet.upcast_ref());
            if look.passphrase {
                all.push(pp_box.upcast_ref());
            }
        }
        all.extend([pw_box.upcast_ref::<gtk4::Widget>(), note.root.upcast_ref()]);
        let foot = foot(&back, &[&go]);
        let page = style::panel_pinned(&all, foot.upcast_ref(), 680);
        {
            let (words, pp, pw) = (words.clone(), pp.clone(), pw.clone());
            page.connect_unmap(move |_| {
                for e in words.iter() {
                    e.set_text("");
                }
                pp.set_text("");
                pw.set_text("");
            });
        }
        {
            let go = go.clone();
            pw.connect_activate(move |_| style::press_main(&go));
        }
        let (me, look2, note2) = (self.clone(), look.clone(), note.clone());
        go.connect_clicked(move |b| {
            let typed: Vec<Zeroizing<String>> = words
                .iter()
                .filter(|e| gtk4::prelude::WidgetExt::is_visible(*e))
                .map(|e| Zeroizing::new(e.text().trim().to_lowercase()))
                .collect();
            if look2.words && typed.iter().any(|w| w.is_empty()) {
                note2.say("bad", &me.ctx.t("add.need.words"));
                return;
            }
            let pass = Zeroizing::new(pw.text().to_string());
            if pass.is_empty() {
                note2.say("bad", &me.ctx.t("add.need.pw"));
                pw.grab_focus();
                return;
            }
            let line = Zeroizing::new(if look2.words {
                let l: Vec<&str> = typed.iter().map(|w| w.as_str()).collect();
                l.join(" ")
            } else {
                String::new()
            });
            let extra = Zeroizing::new(pp.text().to_string());
            pw.set_text("");
            note2.set("");
            b.set_sensitive(false);
            me.start(&pick, pass, line, extra, &note2, b);
        });
        ctx.show_page(PAGE, &page);
    }

    /// alpd looks at the disk once more (its confirmation is good for five
    /// minutes, and twelve words take their time), then the start.
    fn start(
        self: &Rc<Self>,
        pick: &Pick,
        pass: Zeroizing<String>,
        words: Zeroizing<String>,
        extra: Zeroizing<String>,
        note: &Rc<style::Note>,
        go: &gtk4::Button,
    ) {
        let (me, pick) = (self.clone(), pick.clone());
        let (note, go) = (note.clone(), go.clone());
        let failed = {
            let me = self.clone();
            move |e: &alp_screen::api::ApiError| {
                // Another disk may have broken meanwhile: what the page says
                // is old, so choose again.
                if e.key == "format.confirm_stale" {
                    me.open();
                    me.ctx.note.say("warn", &me.ctx.err_text(e));
                    return;
                }
                note.say("bad", &me.ctx.err_text(e));
                go.set_sensitive(true);
            }
        };
        self.ctx.post(
            "live/archive/disk/add/check",
            pick.check_body(),
            move |r| match r {
                Ok(v) => {
                    let c = Checked::read(&v);
                    // Not the disk the page named, or not what the red pages
                    // said: ask again.
                    if c.replaces != pick.replaces || pick.wizard(&c).is_some() {
                        me.open();
                        return;
                    }
                    let body = pick.start_body(&c, &pass, &words, &extra);
                    let me2 = me.clone();
                    me.ctx.post(PATH, body, move |r| match r {
                        Ok(_) => me2.progress(&pick.title, pick.replaces.as_deref()),
                        Err(e) => failed(&e),
                    });
                }
                Err(e) => failed(&e),
            },
        );
    }

    fn progress(self: &Rc<Self>, disk: &str, replaces: Option<&str>) {
        let ctx = &self.ctx;
        let hero = style::hero("alp:exthdd", Tone::Blue);
        let (title, wait) = match replaces {
            Some(old) => (
                ctx.fill("replace.job.title", &[("old", old)]),
                ctx.t("replace.job.wait"),
            ),
            None => (
                ctx.fill("add.job.title", &[("disk", disk)]),
                ctx.t("add.job.wait"),
            ),
        };
        let title = style::text(&title, &["title-1"], true);
        let bar = gtk4::ProgressBar::builder().fraction(0.02).build();
        bar.set_accessible_role(gtk4::AccessibleRole::Img);
        let line = style::text(&wait, &["lead"], true);
        let done = style::button(
            "object-select-symbolic",
            &ctx.t("common.done"),
            &["suggested-action", "pill"],
        );
        let again = style::button(
            "view-refresh-symbolic",
            &ctx.t("common.tryagain"),
            &["pill"],
        );
        for b in [&done, &again] {
            b.set_visible(false);
        }
        let c = ctx.clone();
        done.connect_clicked(move |_| c.back_to("disk"));
        let me = self.clone();
        again.connect_clicked(move |_| me.open());
        let foot = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::End)
            .build();
        foot.append(&again);
        foot.append(&done);
        let page = style::panel_pinned(
            &[
                hero.upcast_ref(),
                title.upcast_ref(),
                bar.upcast_ref(),
                line.upcast_ref(),
            ],
            foot.upcast_ref(),
            620,
        );
        ctx.show_page(PAGE, &page);
        *self.run.borrow_mut() = Some(Rc::new(Run {
            title,
            bar,
            line,
            done,
            again,
            replacing: replaces.is_some(),
            seen: Cell::new(false),
            fin: Cell::new(false),
        }));
        ctx.refresh();
    }

    fn follow(&self, r: &Run, w: &Value) {
        let Some(j) = set::job(w, JOB) else { return };
        if r.fin.get() {
            return;
        }
        if matches!(j.state.as_str(), "running" | "cancelling") {
            r.seen.set(true);
            r.bar.set_fraction(j.percent.max(2) as f64 / 100.0);
            r.bar
                .update_property(&[gtk4::accessible::Property::Label(&j.message)]);
            if !j.message.is_empty() {
                r.line.set_label(&j.message);
            }
            return;
        }
        // Not seen running: it may be an older try's end, from a state read
        // before this one began. The next one is of this try.
        if !r.seen.replace(true) {
            return;
        }
        r.fin.set(true);
        r.bar.set_visible(false);
        r.done.set_visible(true);
        let error = w["archive"]["job"]["error"]["key"].as_str();
        let end = view::job_end(r.replacing, j.state == "done", error.unwrap_or_default());
        r.again.set_visible(end.again);
        r.title.set_label(&self.ctx.t(end.title));
        r.line.set_label(&match end.line {
            Some(k) => self.ctx.t(k),
            None => j.error.unwrap_or(j.message),
        });
    }
}
