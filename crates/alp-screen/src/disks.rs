// SPDX-License-Identifier: AGPL-3.0-or-later
//! Advanced > Disks (0.2.7 `disks`, `formatDisk`, `formatDanger`,
//! `formatProgress`): every disk with its role and lock, the partition bar,
//! health, Eject and Check, and formatting an external disk: name and type,
//! the password, the warning with the slide, then the progress.
//!
//! The server refuses a locked disk again whatever this screen sends; the
//! format call names exactly the partitions that were shown and carries the
//! server's own `confirm` token (a changed disk gives `format.confirm_stale`).

// Used by main.rs once docs/plans/0.3-demo-match-main.patch is in; then this
// `allow` goes.
#[allow(dead_code)]
pub mod all;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::model::home::size;
use alp_screen::set::{self, DiskItem, Estimate};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::dialogs::{self, Confirm, Ctx, Danger};
use crate::setup::text;
use crate::style::{self, Tone};

/// What is open on the Disks page.
struct View {
    pane: gtk4::Box,
    note: style::Note,
    items: RefCell<Vec<DiskItem>>,
    /// The line under Check (follows the check job in the state).
    check: RefCell<Option<gtk4::Label>>,
}

/// The format progress page.
struct Run {
    disk: DiskItem,
    name: String,
    title: gtk4::Label,
    bar: gtk4::ProgressBar,
    line: gtk4::Label,
    left: gtk4::Label,
    stop: gtk4::Button,
    secure_note: gtk4::Label,
    end: gtk4::Box,
    fin: Cell<bool>,
}

pub struct DisksUi {
    ctx: Ctx,
    view: RefCell<Option<Rc<View>>>,
    run: RefCell<Option<Rc<Run>>>,
    state: RefCell<Value>,
    /// Where Back goes (the Advanced list).
    back: Box<dyn Fn()>,
    /// The disk whose details are shown, and the one checked last (ids).
    at: RefCell<String>,
    checked: RefCell<String>,
}

fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

/// The demo's drawing for a kind of disk.
fn kind_icon(d: &DiskItem) -> &'static str {
    match alp_screen::diskfacts::kind_key(d) {
        "disks.kind.internal" => "alp:disk",
        "disks.kind.stick" => "alp:usb",
        _ => "alp:exthdd",
    }
}

/// What the disk check says now; nothing once it ended without a word.
fn say_check(l: &gtk4::Label, j: &set::JobView) {
    if !j.message.is_empty() {
        l.set_label(&j.message);
    } else if j.state != "running" {
        l.set_visible(false);
    }
}

impl DisksUi {
    pub fn new(ctx: &Ctx, back: impl Fn() + 'static) -> Rc<Self> {
        Rc::new(DisksUi {
            ctx: ctx.clone(),
            view: RefCell::new(None),
            run: RefCell::new(None),
            state: RefCell::new(Value::Null),
            back: Box::new(back),
            at: RefCell::default(),
            checked: RefCell::default(),
        })
    }

    fn has(&self, f: &str) -> bool {
        set::has(&self.state.borrow(), f)
    }

    /// A format whose progress page has not reached its end yet.
    pub fn formatting(&self) -> bool {
        self.run.borrow().as_ref().is_some_and(|r| !r.fin.get())
    }

    /// Follows the state: the check line and the format progress.
    pub fn update(self: &Rc<Self>, w: &Value) {
        *self.state.borrow_mut() = w.clone();
        if let Some(v) = self.view.borrow().as_ref()
            && let Some(l) = v.check.borrow().as_ref()
            && let Some(j) = set::job(w, "disk.check")
        {
            say_check(l, &j);
        }
        let run = self.run.borrow().clone();
        if let Some(r) = run {
            self.follow(&r, w);
        }
    }

    /// Shows the Disks page (`select`: the disk to open first). Demo 0.28
    /// `diskmgr`: the disks on the left, the chosen one on the right.
    pub fn open(self: &Rc<Self>, select: Option<String>) {
        *self.run.borrow_mut() = None;
        let ctx = &self.ctx;
        let col = |space: i32| {
            gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .spacing(style::px(space))
                .build()
        };
        let list = gtk4::ListBox::builder()
            .css_classes(["disk-list"])
            .selection_mode(gtk4::SelectionMode::Single)
            .build();
        list.update_property(&[gtk4::accessible::Property::Label(&ctx.t("disks.title"))]);
        let side = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&list)
            .width_request(style::px(300))
            .build();
        style::no_bar(&side);
        let pane = col(12);
        pane.set_hexpand(true);
        pane.add_css_class("disk-pane");
        let pane_scroll = style::scroll(&pane);
        pane_scroll.set_hexpand(true);
        pane_scroll.add_css_class("disk-pane-card");
        let note = style::Note::new("bad", "");
        let both = gtk4::Box::builder()
            .spacing(style::px(16))
            .vexpand(true)
            .build();
        both.append(&side);
        both.append(&pane_scroll);
        let body = col(10);
        body.set_vexpand(true);
        let head = col(4);
        head.append(&style::text(&ctx.t("disks.title"), &["title-set"], false));
        head.append(&style::text(&ctx.t("disks.sub"), &["disk-sub"], false));
        body.append(&head);
        body.append(&style::with_messages(&both, &[note.root.upcast_ref()]));
        pane.append(&style::text(&ctx.t("disks.loading"), &["dim-label"], false));

        let sel_now: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(select.clone()));
        let reload = style::button("view-refresh-symbolic", &ctx.t("disks.reload"), &["pill"]);
        {
            let (me, sel) = (self.clone(), sel_now.clone());
            reload.connect_clicked(move |_| me.open(sel.borrow().clone()));
        }
        let back = gtk4::Button::builder()
            .label(ctx.t("dm.back"))
            .css_classes(["suggested-action", "pill"])
            .build();
        {
            let me = self.clone();
            back.connect_clicked(move |_| (me.back)());
        }
        let foot = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::End)
            .build();
        for b in [&reload, &back] {
            b.set_valign(gtk4::Align::Center);
            foot.append(b);
        }
        let page = col(0);
        // Over the whole width: the right side's scroll bar is at the edge.
        let window = style::window(&body, 8000);
        window.set_margin_end(0);
        window.set_margin_top(style::px(18));
        window.set_margin_bottom(style::px(18));
        page.append(&window);
        page.append(&style::foot_bar(foot.upcast_ref()));
        ctx.show_page("disks", &page);

        let view = Rc::new(View {
            pane,
            note,
            items: RefCell::new(Vec::new()),
            check: RefCell::new(None),
        });
        *self.view.borrow_mut() = Some(view.clone());
        let ids: Rc<RefCell<Vec<(gtk4::ListBoxRow, String)>>> = Rc::default();
        {
            let (me, view, ids, sel) = (self.clone(), view.clone(), ids.clone(), sel_now.clone());
            list.connect_row_selected(move |_, row| {
                let Some(row) = row else { return };
                let id = ids
                    .borrow()
                    .iter()
                    .find(|(r, _)| r == row)
                    .map(|(_, i)| i.clone());
                let d = id.and_then(|id| view.items.borrow().iter().find(|d| d.id == id).cloned());
                if let Some(d) = d {
                    *sel.borrow_mut() = Some(d.id.clone());
                    me.draw_pane(&view, &d);
                }
            });
        }
        let me = self.clone();
        let v = view.clone();
        ctx.run(
            |c| c.get("live/disks"),
            move |r| match r {
                Err(e) => {
                    clear(&v.pane);
                    me.ctx.fail(&e);
                    v.note.say("bad", &me.ctx.err_text(&e));
                }
                Ok(j) => {
                    let all = set::disks(&j);
                    *v.items.borrow_mut() = all.clone();
                    clear(&v.pane);
                    if all.is_empty() {
                        v.pane
                            .append(&style::text(&me.ctx.t("disks.none"), &["dim-label"], false));
                        return;
                    }
                    let mut first: Option<gtk4::ListBoxRow> = None;
                    for d in all.iter().filter(|d| !d.offline()) {
                        let row = me.disk_row(d);
                        list.append(&row);
                        ids.borrow_mut().push((row.clone(), d.id.clone()));
                        let wanted = select.as_deref() == Some(d.id.as_str());
                        if wanted || (first.is_none() && d.lock.is_none()) {
                            first = Some(row.clone());
                        }
                    }
                    let pick = first.or_else(|| ids.borrow().first().map(|(r, _)| r.clone()));
                    match pick {
                        Some(r) => list.select_row(Some(&r)),
                        None => v.pane.append(&style::text(
                            &me.ctx.t("disks.none.open"),
                            &["dim-label"],
                            false,
                        )),
                    }
                }
            },
        );
    }

    /// "External disk · 4 TB".
    fn kind_and_size(&self, d: &DiskItem) -> String {
        let mut bits = vec![self.ctx.t(alp_screen::diskfacts::kind_key(d))];
        if d.size_bytes > 0 {
            bits.push(size(d.size_bytes));
        }
        bits.join(" · ")
    }

    fn disk_row(&self, d: &DiskItem) -> gtk4::ListBoxRow {
        let ctx = &self.ctx;
        let line = gtk4::Box::builder().spacing(style::px(10)).build();
        line.append(&style::glyph(kind_icon(d), Tone::Blue, 22));
        let names = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .build();
        names.append(
            &gtk4::Label::builder()
                .label(d.title())
                .xalign(0.0)
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .css_classes(["disk-name"])
                .build(),
        );
        let mut sub = self.kind_and_size(d);
        names.append(&style::text(&sub, &["disk-small"], false));
        line.append(&names);
        let mut end = Vec::new();
        if d.lock.is_some() {
            let words = ctx.t(if d.lock.as_deref() == Some("write_protected") {
                "dm.locked"
            } else {
                "dm.inuse"
            });
            end.push(style::pill("", &words, Tone::Blue));
        }
        if d.level.as_deref().is_some_and(|l| l != "ok") {
            end.push(style::pill("alp:warn", &ctx.t("dm.look"), Tone::Warn));
        }
        for p in end {
            sub = format!("{sub}, {}", p.label.label());
            line.append(&p.root);
        }
        let row = gtk4::ListBoxRow::builder().child(&line).build();
        row.update_property(&[gtk4::accessible::Property::Label(&format!(
            "{}, {sub}",
            d.title()
        ))]);
        row
    }

    fn draw_pane(self: &Rc<Self>, view: &Rc<View>, d: &DiskItem) {
        *self.at.borrow_mut() = d.id.clone();
        let ctx = &self.ctx;
        let t = &ctx.texts;
        let pane = &view.pane;
        clear(pane);
        *view.check.borrow_mut() = None;
        view.note.set("");
        let head = gtk4::Box::builder().spacing(style::px(10)).build();
        head.append(&style::glyph(kind_icon(d), Tone::Blue, 38));
        let names = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        names.append(&style::text(&d.title(), &["title-set"], false));
        names.append(&style::text(&self.kind_and_size(d), &["disk-sub"], false));
        head.append(&names);
        pane.append(&head);
        if d.lock.is_some() {
            let line = gtk4::Box::builder()
                .spacing(style::px(6))
                .css_classes(["disk-used"])
                .build();
            let i = style::glyph("alp:lockC", Tone::Blue, 14);
            i.set_valign(gtk4::Align::Start);
            line.append(&i);
            line.append(&style::text(&ctx.t(d.lock_hint_key()), &[], false));
            pane.append(&line);
        }
        pane.append(&block_bar(ctx, d));

        let table = gtk4::Grid::builder()
            .css_classes(["disk-table"])
            .row_spacing(style::px(8))
            .column_spacing(style::px(16))
            .build();
        let rows = Cell::new(0);
        let add = |name: &str, value: &gtk4::Widget| {
            let n = rows.replace(rows.get() + 1);
            table.attach(&style::text(name, &["disk-key"], false), 0, n, 1, 1);
            value.set_halign(gtk4::Align::End);
            value.set_hexpand(true);
            table.attach(value, 1, n, 1, 1);
        };
        let words = |s: &str| {
            let l = style::text(s, &["disk-value"], false);
            l.set_justify(gtk4::Justification::Right);
            l.set_selectable(false);
            l
        };
        add(
            &ctx.t("dm.contents"),
            words(&alp_screen::diskfacts::contents(t, d)).upcast_ref(),
        );
        let labels: Vec<&str> = d
            .parts
            .iter()
            .map(|p| p.label.as_str())
            .filter(|l| !l.is_empty())
            .collect();
        if !labels.is_empty() {
            add(&ctx.t("dm.name"), words(&labels.join(", ")).upcast_ref());
        }
        let mut fs: Vec<String> = Vec::new();
        for p in d.parts.iter().filter(|p| !p.fs.is_empty()) {
            let name = p.fs.to_uppercase();
            if !fs.contains(&name) {
                fs.push(name);
            }
        }
        if !fs.is_empty() {
            add(&ctx.t("disks.fs"), words(&fs.join(", ")).upcast_ref());
        }
        if let Some(room) = d.facts.free {
            add(&ctx.t("dm.room"), words(&size(room)).upcast_ref());
        }
        add(
            &ctx.t("dm.device"),
            words(&format!("/dev/{}", d.name)).upcast_ref(),
        );
        if let Some(h) = d.health.as_deref()
            && let Some(label) = t.get(&format!("disks.health.{h}"))
        {
            let (icon, tone) = match h {
                "healthy" => ("alp:check", Tone::Ok),
                "wear" => ("alp:warn", Tone::Warn),
                _ => ("alp:warn", Tone::Bad),
            };
            add(
                &ctx.t("disks.health"),
                style::pill(icon, &label, tone).root.upcast_ref(),
            );
        }
        for (name, value) in alp_screen::diskfacts::table(t, d) {
            add(&name, words(&value).upcast_ref());
        }
        if let Some(n) = alp_screen::diskfacts::note(t, d) {
            let name = if d.facts.asleep {
                "dh.sleeps"
            } else {
                "disks.health"
            };
            add(&ctx.t(name), words(&n).upcast_ref());
        }
        pane.append(&table);
        pane.append(&live_use(ctx, d));

        let acts = gtk4::Box::builder().spacing(style::px(6)).build();
        style::wrap(&acts, 6);
        let res = style::text("", &["dim-label"], false);
        res.set_visible(false);
        // Back on the disk that is being checked, or was.
        if *self.checked.borrow() == d.id
            && let Some(j) = set::job(&self.state.borrow(), "disk.check")
        {
            res.set_visible(true);
            say_check(&res, &j);
            *view.check.borrow_mut() = Some(res.clone());
        }
        // A disk in use keeps its buttons, grey; the line above says why.
        let erase = style::button(
            "alp:trash",
            &ctx.t(if d.alp_archive {
                "dm.destroy"
            } else {
                "dm.erase"
            }),
            &["destructive-action"],
        );
        erase.set_sensitive(d.can_format());
        let (me, d2) = (self.clone(), d.clone());
        erase.connect_clicked(move |_| me.format_start(&d2));
        acts.append(&erase);
        if self.has("disk_rename") {
            let b = style::button("alp:person", &ctx.t("dm.rename"), &[]);
            b.set_sensitive(d.rename_part().is_some());
            let (me, d2, r) = (self.clone(), d.clone(), res.clone());
            b.connect_clicked(move |b| me.rename(b, &d2, &r));
            acts.append(&b);
        }
        if self.has("disk_check") {
            let b = style::button("alp:check", &ctx.t("disks.check"), &[]);
            b.set_sensitive(d.kind == "external" && d.lock.is_none());
            // Weak: the view keeps the pane this button is on.
            let (me, d2, r, v, a) = (
                self.clone(),
                d.clone(),
                res.clone(),
                Rc::downgrade(view),
                acts.downgrade(),
            );
            b.connect_clicked(move |_| {
                if let (Some(v), Some(a)) = (v.upgrade(), a.upgrade()) {
                    me.check(&v, &d2, &r, a.upcast_ref());
                }
            });
            acts.append(&b);
        }
        if self.has("disk_eject") {
            let b = style::button("alp:exp", &ctx.t("disks.eject"), &[]);
            b.set_sensitive(d.can_eject());
            let (me, d2, r, v, a) = (
                self.clone(),
                d.clone(),
                res.clone(),
                Rc::downgrade(view),
                acts.downgrade(),
            );
            b.connect_clicked(move |_| {
                // The line is the ejecting's now.
                if let Some(v) = v.upgrade() {
                    *v.check.borrow_mut() = None;
                }
                me.checked.borrow_mut().clear();
                if let Some(a) = a.upgrade() {
                    me.eject(&d2, &r, a.upcast_ref());
                }
            });
            acts.append(&b);
        }
        pane.append(&acts);
        pane.append(&res);
    }

    /// "Rename": the new name, then the ALP-OS Password.
    fn rename(self: &Rc<Self>, from: &gtk4::Button, d: &DiskItem, res: &gtk4::Label) {
        let Some(part) = d.rename_part().cloned() else {
            return;
        };
        let ctx = &self.ctx;
        let entry = gtk4::Entry::builder()
            .max_length(set::name_longest(&part.fs).unwrap_or(11))
            .hexpand(true)
            .text(&part.label)
            .activates_default(true)
            .build();
        entry.set_direction(gtk4::TextDirection::Ltr);
        let go = style::button(
            "go-next-symbolic",
            &ctx.t("common.continue"),
            &["suggested-action"],
        );
        let cancel = gtk4::Button::builder()
            .label(ctx.t("common.cancel"))
            .css_classes(["flat"])
            .build();
        let buttons = gtk4::Box::builder()
            .spacing(style::px(8))
            .halign(gtk4::Align::End)
            .build();
        buttons.append(&cancel);
        buttons.append(&go);
        let title = ctx.fill("dm.rename.title", &[("name", &d.title())]);
        let col = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .margin_top(style::px(20))
            .margin_bottom(style::px(20))
            .margin_start(style::px(24))
            .margin_end(style::px(24))
            .build();
        col.append(&style::text(&title, &["title-3"], false));
        col.append(&style::text(&ctx.t("dm.rename.sub"), &[], false));
        col.append(&style::field(&ctx.t("dm.rename.label"), &entry));
        col.append(&buttons);
        let dialog = adw::Dialog::builder()
            .title(title)
            .content_width(style::px(460))
            .child(&col)
            .default_widget(&go)
            .build();
        let now = part.label.clone();
        let fs = part.fs.clone();
        let see = {
            let go = go.clone();
            move |e: &gtk4::Entry| {
                let text = e.text();
                go.set_sensitive(set::new_name_ok(&text, &fs) && text.trim() != now);
            }
        };
        see(&entry);
        entry.connect_changed(see);
        {
            // Weak: a dialog's own buttons must not keep it.
            let d = dialog.downgrade();
            cancel.connect_clicked(move |_| {
                if let Some(d) = d.upgrade() {
                    d.close();
                }
            });
        }
        let (me, d1, r, from1, dialog1, entry) = (
            self.clone(),
            d.clone(),
            res.clone(),
            from.clone(),
            dialog.downgrade(),
            entry.downgrade(),
        );
        go.connect_clicked(move |_| {
            let (Some(dialog1), Some(entry)) = (dialog1.upgrade(), entry.upgrade()) else {
                return;
            };
            let name = entry.text().trim().to_string();
            dialog1.close();
            let (me, d2, r, part) = (me.clone(), d1.clone(), r.clone(), part.clone());
            dialogs::ask_password(&me.ctx.clone(), &from1, "dm.rename.confirm", move |pw| {
                r.set_visible(true);
                r.set_label(&me.ctx.t("dm.rename.now"));
                let body = json!({
                    "disk_id": d2.id,
                    "partuuids": d2.part_ids(),
                    "partuuid": part.partuuid,
                    "name": name,
                    "password": pw.as_str(),
                });
                let (me, id, r) = (me.clone(), d2.id.clone(), r.clone());
                me.ctx
                    .clone()
                    .post("live/disks/rename", body, move |out| match out {
                        Ok(_) => me.open(Some(id)),
                        Err(e) => {
                            r.set_visible(false);
                            me.ctx.fail(&e);
                            let view = me.view.borrow().clone();
                            if let Some(v) = view {
                                v.note.say("bad", &me.ctx.err_text(&e));
                            }
                        }
                    });
            });
        });
        dialog.present(Some(from));
    }

    /// `acts`: the disk's buttons (or the one pressed), out of reach meanwhile, and for good once
    /// the disk may be unplugged.
    fn eject(self: &Rc<Self>, d: &DiskItem, res: &gtk4::Label, acts: &gtk4::Widget) {
        let acts = acts.clone();
        acts.set_sensitive(false);
        res.set_visible(true);
        res.set_label(&self.ctx.t("disks.ejecting"));
        let (me, r, name) = (self.clone(), res.clone(), d.title());
        self.ctx.post(
            "live/disks/eject",
            json!({"disk_id": d.id}),
            move |out| match out {
                Ok(_) => r.set_label(&me.ctx.fill("disks.ejected", &[("name", &name)])),
                Err(e) => {
                    acts.set_sensitive(true);
                    // The page's own note is not on screen here.
                    r.set_label(&me.ctx.err_text(&e));
                    me.ctx.fail(&e);
                }
            },
        );
    }

    fn check(
        self: &Rc<Self>,
        view: &Rc<View>,
        d: &DiskItem,
        res: &gtk4::Label,
        acts: &gtk4::Widget,
    ) {
        let acts = acts.clone();
        acts.set_sensitive(false);
        *self.checked.borrow_mut() = d.id.clone();
        res.set_visible(true);
        res.set_label(&self.ctx.t("disks.checking"));
        *view.check.borrow_mut() = Some(res.clone());
        let (me, r) = (self.clone(), res.clone());
        self.ctx
            .post("live/disks/check", json!({"disk_id": d.id}), move |out| {
                acts.set_sensitive(true);
                match out {
                    Ok(v) => {
                        let j = &v["job"];
                        if j["state"].as_str() == Some("done")
                            && let Some(m) = j["message"].as_str().filter(|m| !m.is_empty())
                        {
                            r.set_label(m);
                        }
                    }
                    Err(e) => {
                        me.checked.borrow_mut().clear();
                        // The page's own note is not on screen here.
                        r.set_label(&me.ctx.err_text(&e));
                        me.ctx.fail(&e);
                    }
                }
            });
    }

    // ------------------------------------------------------------ format

    /// Step 1: ask alpd what is on the disk, then the name and type page.
    pub fn format_start(self: &Rc<Self>, d: &DiskItem) {
        let (me, d2) = (self.clone(), d.clone());
        let body = json!({"disk_id": d.id, "partuuids": d.part_ids()});
        let here = |c: &Ctx| c.stack.visible_child_name();
        let from = here(&self.ctx);
        self.ctx.post("live/disks/format/estimate", body, move |r| {
            // The person went back, or on to another disk: not pulled
            // into this one's page.
            if here(&me.ctx) != from || *me.at.borrow() != d2.id {
                return;
            }
            match r {
                Ok(v) => me.format_form(&d2, set::estimate(&v)),
                Err(e) => {
                    me.ctx.fail(&e);
                    let m = me.clone();
                    let id = d2.id.clone();
                    dialogs::done_page(
                        &me.ctx,
                        &me.ctx.t("fmt.refused"),
                        None,
                        Some(&me.ctx.t("common.back")),
                        move || m.open(Some(id.clone())),
                    );
                }
            }
        });
    }

    fn format_form(self: &Rc<Self>, d: &DiskItem, est: Estimate) {
        let ctx = &self.ctx;
        let name = d.title();
        let total = if est.size_bytes > 0 {
            est.size_bytes
        } else {
            d.size_bytes
        };
        let entry = gtk4::Entry::builder()
            .max_length(11)
            .placeholder_text("USB")
            .text(d.start_label())
            .hexpand(true)
            .build();
        entry.set_direction(gtk4::TextDirection::Ltr);
        style::name(&entry, &ctx.t("fmt.label"));
        let exfat = gtk4::CheckButton::builder()
            .label(ctx.t("fmt.fs.exfat"))
            .active(true)
            .build();
        let ext4 = gtk4::CheckButton::builder()
            .label(ctx.t("fmt.fs.ext4"))
            .build();
        ext4.set_group(Some(&exfat));
        let secure = gtk4::CheckButton::builder()
            .label(ctx.t("fmt.secure"))
            .build();
        let mins = est.secure_minutes().to_string();
        // alpd's text says what it does, the time line follows; the
        // fallback text already ends with the time (never say it twice).
        let secure_line = match est.secure_text.clone() {
            Some(t) => format!(
                "{t} {}",
                ctx.fill(
                    if est.secure_about {
                        "fmt.time.about"
                    } else {
                        "fmt.time"
                    },
                    &[("n", &mins)]
                )
            ),
            None => ctx.fill("fmt.secure.d", &[("n", &mins)]),
        };
        let tech = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .build();
        if self.has("disks") {
            tech.append(&ext4);
            tech.append(&style::text(
                &ctx.t("fmt.fs.ext4.d"),
                &["caption", "dim-label"],
                false,
            ));
        }
        tech.append(&secure);
        tech.append(&style::text(&secure_line, &["caption", "dim-label"], false));
        let more = gtk4::Expander::builder()
            .label(text(&ctx.texts, "common.tech", "Technical details"))
            .child(&tech)
            .build();
        let note = style::Note::new("warn", "");
        let go = style::button(
            "go-next-symbolic",
            &ctx.t("common.continue"),
            &["suggested-action", "pill"],
        );
        go.set_halign(gtk4::Align::Center);
        let cancel = gtk4::Button::builder()
            .label(ctx.t("common.cancel"))
            .css_classes(["flat", "pill"])
            .halign(gtk4::Align::Start)
            .build();
        let hero = style::hero("drive-harddisk-symbolic", Tone::Blue);
        let title = style::text(
            &ctx.fill("fmt.title.name", &[("name", &name)]),
            &["title-1"],
            true,
        );
        let sub = style::text(&size(total), &["lead"], true);
        let label_field = style::field(&ctx.t("fmt.label"), &entry);
        let fs_box = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(4))
            .build();
        fs_box.append(&exfat);
        fs_box.append(&style::text(
            &ctx.t("fmt.fs.exfat.d"),
            &["caption", "dim-label"],
            false,
        ));
        // Cancel and Continue stay in view when the technical details
        // open on a 720 px screen.
        go.set_halign(gtk4::Align::End);
        go.set_hexpand(true);
        let foot = gtk4::Box::builder().spacing(style::px(12)).build();
        foot.append(&cancel);
        foot.append(&go);
        let page = style::panel_pinned(
            &[
                hero.upcast_ref(),
                title.upcast_ref(),
                sub.upcast_ref(),
                label_field.upcast_ref(),
                fs_box.upcast_ref(),
                more.upcast_ref(),
                note.root.upcast_ref(),
            ],
            foot.upcast_ref(),
            620,
        );
        ctx.show_page("format", &page);
        entry.grab_focus();
        {
            let (me, id) = (self.clone(), d.id.clone());
            cancel.connect_clicked(move |_| me.open(Some(id.clone())));
        }
        let (me, d2) = (self.clone(), d.clone());
        let parent = page.clone();
        go.connect_clicked(move |_| {
            let label = entry.text().trim().to_string();
            if !label.is_empty() && !set::label_ok(&label) {
                note.say("warn", &me.ctx.t("fmt.label.bad"));
                return;
            }
            note.set("");
            let mode = if secure.is_active() {
                "secure"
            } else {
                "quick"
            };
            let fs = if ext4.is_active() { "ext4" } else { "exfat" };
            let (me2, d3, est2) = (me.clone(), d2.clone(), est.clone());
            dialogs::ask_password(&me.ctx, &parent, "confirm.format", move |pw| {
                me2.format_danger(&d3, &est2, mode, fs, &label, pw);
            });
        });
    }

    fn format_danger(
        self: &Rc<Self>,
        d: &DiskItem,
        est: &Estimate,
        mode: &'static str,
        fs: &'static str,
        label: &str,
        pw: Zeroizing<String>,
    ) {
        let ctx = &self.ctx;
        let name = d.title();
        // A disk with Windows or another operating system: the same three
        // screens as the setup (popup, STOP!, LAST CHANCE!; owner
        // 2026-12-21, demo 0.28), then back to the disk list.
        if let Some(mut w) = alp_screen::delete_wizard::Wizard::for_settings(
            &est.warnings,
            est.photos_not_in_archive > 0,
            &name,
        ) {
            if d.kind == "external" {
                w.icon = "alp:exthdd";
            }
            self.format_wizard(w, d, est, mode, fs, label, pw);
            return;
        }
        let mut lose = vec![match est.files {
            Some(n) => ctx.fill(
                "fmt.lose.counted",
                &[
                    ("name", &name),
                    ("n", &n.to_string()),
                    ("size", &size(est.bytes_used)),
                ],
            ),
            None => ctx.fill("fmt.lose.disk", &[("name", &name)]),
        }];
        if est.photos_not_in_archive > 0 {
            lose.push(ctx.fill(
                "fmt.lose.photos",
                &[("n", &est.photos_not_in_archive.to_string())],
            ));
        }
        for w in &est.warnings {
            let k = format!("fmt.warn.{w}");
            let t = ctx.t(&k);
            lose.push(if t == k { w.clone() } else { t });
        }
        let keep = vec![
            ctx.t("fmt.keep.archive"),
            ctx.t("fmt.keep.phones"),
            ctx.t("fmt.keep.computer"),
        ];
        let lead = if mode == "secure" {
            est.secure_text.clone()
        } else {
            est.quick_text.clone()
        }
        .unwrap_or_default();
        let pw = Rc::new(pw);
        let (me, d1, est1, label1) = (self.clone(), d.clone(), est.clone(), label.to_string());
        let (me_c, id) = (self.clone(), d.id.clone());
        dialogs::danger(
            ctx,
            Danger {
                step: None,
                title: ctx.fill("fmt.danger.title", &[("name", &name)]),
                lead,
                lose,
                keep,
                warn: Some(ctx.t("danger.cannot")),
                confirm: Confirm::Slide(ctx.t("fmt.slide")),
                working: Some(ctx.t("fmt.working")),
                on_cancel: Rc::new(move || me_c.open(Some(id.clone()))),
                on_confirm: Rc::new(move |h| {
                    let body = set::format_body(&d1, mode, &pw, &label1, fs, &est1);
                    let (me, d2, name) = (me.clone(), d1.clone(), label1.clone());
                    me.ctx
                        .clone()
                        .post("live/disks/format", body, move |r| match r {
                            Ok(_) => {
                                let shown = if name.is_empty() { d2.title() } else { name };
                                me.progress(&d2, &shown, mode == "secure");
                            }
                            Err(e) if e.key == "format.confirm_stale" => {
                                let t = text(&me.ctx.texts, "fmt.stale", "The disk changed.");
                                me.ctx.note.say("warn", &t);
                                me.format_start(&d2);
                            }
                            Err(e) => h.fail(&e),
                        });
                }),
                extra: None,
            },
        );
    }

    /// The delete wizard for a disk that holds an operating system; the
    /// format is sent only once LAST CHANCE! is confirmed (alpd still
    /// checks the password, the confirm token and `os_erase`).
    #[allow(clippy::too_many_arguments)]
    fn format_wizard(
        self: &Rc<Self>,
        w: alp_screen::delete_wizard::Wizard,
        d: &DiskItem,
        est: &Estimate,
        mode: &'static str,
        fs: &'static str,
        label: &str,
        pw: Zeroizing<String>,
    ) {
        let shade = gtk4::Box::builder().hexpand(true).vexpand(true).build();
        let (me, d1, est1, label1) = (self.clone(), d.clone(), est.clone(), label.to_string());
        let pw = Rc::new(pw);
        let shade2 = shade.clone();
        let page = crate::delete_page::DeletePage::new(w, self.ctx.texts.clone(), move |ok| {
            // Sent once; nothing on the page works while alpd answers.
            shade2.set_sensitive(false);
            if !ok {
                me.open(Some(d1.id.clone()));
                return;
            }
            let body = set::format_body(&d1, mode, &pw, &label1, fs, &est1);
            let (me2, d2, name) = (me.clone(), d1.clone(), label1.clone());
            me.ctx
                .clone()
                .post("live/disks/format", body, move |r| match r {
                    Ok(_) => {
                        let shown = if name.is_empty() { d2.title() } else { name };
                        me2.progress(&d2, &shown, mode == "secure");
                    }
                    Err(e) => {
                        let t = if e.key == "format.confirm_stale" {
                            text(&me2.ctx.texts, "fmt.stale", "The disk changed.")
                        } else {
                            me2.ctx.texts.err(&e.key, &e.message)
                        };
                        me2.ctx.note.say("warn", &t);
                        me2.open(Some(d2.id.clone()));
                    }
                });
        });
        page.root.set_hexpand(true);
        shade.append(&page.root);
        // "danger": the page's action holds the password, so the screen lock
        // removes it (`lockdown::FORGOTTEN_PAGES`).
        self.ctx.show_page("danger", &shade);
    }

    fn progress(self: &Rc<Self>, d: &DiskItem, name: &str, secure: bool) {
        let ctx = &self.ctx;
        let hero = style::hero("drive-harddisk-symbolic", Tone::Blue);
        let title = style::text(
            &ctx.fill("fmt.run.title", &[("name", name)]),
            &["title-1"],
            true,
        );
        let bar = gtk4::ProgressBar::builder().fraction(0.02).build();
        bar.set_accessible_role(gtk4::AccessibleRole::Img);
        let line = style::text(&ctx.t("fmt.working"), &["lead"], true);
        let left = style::text("", &["dim-label"], true);
        let secure_note = style::text(&ctx.t("fmt.stop.note"), &["caption", "dim-label"], true);
        secure_note.set_visible(secure);
        let stop = style::button("process-stop-symbolic", &ctx.t("fmt.stop"), &["pill"]);
        stop.set_halign(gtk4::Align::Center);
        stop.set_visible(false);
        let end = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .build();
        let page = style::scroll(&style::panel(
            &[
                hero.upcast_ref(),
                title.upcast_ref(),
                bar.upcast_ref(),
                line.upcast_ref(),
                left.upcast_ref(),
                secure_note.upcast_ref(),
                stop.upcast_ref(),
                end.upcast_ref(),
            ],
            620,
        ));
        {
            let (me, parent) = (self.clone(), page.clone());
            // `follow` takes it away at the end.
            let note = Rc::new(style::Note::new("bad", ""));
            end.append(&note.root);
            stop.connect_clicked(move |b| {
                let (me, b, note) = (me.clone(), b.clone(), note.clone());
                dialogs::ask_password(&me.ctx.clone(), &parent, "fmt.stop.confirm", move |_| {
                    b.set_sensitive(false);
                    let (me, b, note) = (me.clone(), b.clone(), note.clone());
                    me.ctx
                        .clone()
                        .post("live/archive/cancel", json!({}), move |r| {
                            if let Err(e) = r {
                                b.set_sensitive(true);
                                note.say("bad", &me.ctx.err_text(&e));
                                me.ctx.fail(&e);
                            }
                        });
                });
            });
        }
        ctx.show_page("format", &page);
        *self.run.borrow_mut() = Some(Rc::new(Run {
            disk: d.clone(),
            name: name.to_string(),
            title,
            bar,
            line,
            left,
            stop,
            secure_note,
            end,
            fin: Cell::new(false),
        }));
        ctx.refresh();
    }

    fn follow(self: &Rc<Self>, r: &Rc<Run>, w: &Value) {
        let ctx = &self.ctx;
        let Some(j) = set::job(w, "disk.format") else {
            return;
        };
        if r.fin.get() {
            return;
        }
        let p = j.percent.max(2);
        r.bar.set_fraction(p as f64 / 100.0);
        r.bar
            .update_property(&[gtk4::accessible::Property::Label(&format!("{p} %"))]);
        let said = if j.message.is_empty() {
            ctx.t("fmt.working")
        } else {
            j.message.clone()
        };
        r.line.set_label(&said);
        r.left.set_label(&match (j.state.as_str(), j.seconds_left) {
            ("running", Some(s)) => {
                ctx.fill("fmt.left", &[("n", &s.div_ceil(60).max(1).to_string())])
            }
            _ => String::new(),
        });
        r.stop.set_visible(j.can_stop);
        if !matches!(j.state.as_str(), "done" | "failed" | "cancelled") {
            return;
        }
        r.fin.set(true);
        while let Some(old) = r.end.first_child() {
            r.end.remove(&old);
        }
        r.line.set_visible(false);
        r.left.set_visible(false);
        r.stop.set_visible(false);
        r.secure_note.set_visible(false);
        r.bar.set_visible(false);
        let ok = j.state == "done";
        let msg = if ok {
            ctx.fill("fmt.ready", &[("name", &r.name)])
        } else {
            j.error
                .clone()
                .filter(|e| !e.is_empty())
                .unwrap_or(j.message.clone())
        };
        if ok {
            r.title.set_label(&msg);
        }
        if !ok {
            let kind = if j.state == "failed" { "bad" } else { "warn" };
            r.end.append(&style::Note::new(kind, &msg).root);
        }
        let res = style::text("", &["dim-label"], true);
        res.set_visible(false);
        let acts = gtk4::Box::builder()
            .spacing(style::px(8))
            .halign(gtk4::Align::Center)
            .build();
        if ok && self.has("disk_eject") && r.disk.can_eject() {
            let b = style::button("media-eject-symbolic", &ctx.t("disks.eject"), &["pill"]);
            let (me, d, rs) = (self.clone(), r.disk.clone(), res.clone());
            b.connect_clicked(move |b| me.eject(&d, &rs, b.upcast_ref()));
            acts.append(&b);
        }
        let done = style::button(
            "object-select-symbolic",
            &ctx.t("common.done"),
            &["suggested-action", "pill"],
        );
        let (me, id) = (self.clone(), r.disk.id.clone());
        done.connect_clicked(move |_| me.open(Some(id.clone())));
        acts.append(&done);
        r.end.append(&acts);
        r.end.append(&res);
        done.grab_focus();
    }
}

/// "Live use" (demo 0.36): what the disk reads and writes a second and how
/// busy it is, with the last minute's graph, every second. The kernel's own
/// counters (`/proc/diskstats`), read by the screen as for Home's graphs;
/// only for a disk ALP-OS uses.
fn live_use(ctx: &Ctx, d: &DiskItem) -> gtk4::Box {
    use crate::activity::live::{self, What};
    let root = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(6))
        .css_classes(["disk-live"])
        .build();
    let head = gtk4::Box::builder().spacing(style::px(8)).build();
    head.append(&style::glyph(kind_icon(d), Tone::Grey, 18));
    head.append(&style::text(&ctx.t("dm.live"), &["heading"], false));
    root.append(&head);
    if d.role == "other" || d.name.is_empty() {
        root.append(&style::text(&ctx.t("dm.live.idle"), &["dim-label"], false));
        return root;
    }
    let disks = vec![d.name.clone()];
    let nums = gtk4::Box::builder().spacing(style::px(26)).build();
    for (key, what, pct) in [
        ("dm.live.read", What::Reading(disks.clone()), false),
        ("dm.live.write", What::Writing(disks.clone()), false),
        ("dm.live.busy", What::Busy(disks.clone()), true),
    ] {
        let one = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        one.append(&style::text(&ctx.t(key), &["dim-label", "caption"], false));
        let value = live::words(
            what,
            move |n| {
                if pct { format!("{n}%") } else { n.to_string() }
            },
        );
        value.add_css_class("disk-live-num");
        value.set_xalign(0.0);
        one.append(&value);
        nums.append(&one);
    }
    root.append(&nums);
    let graph = live::disk_use(disks, 56);
    style::say(&graph, &ctx.t("dm.live.graph"));
    root.append(&graph);
    root.append(&style::text(
        &ctx.t("dm.live.legend"),
        &["dim-label", "caption"],
        false,
    ));
    root
}

fn clear(b: &gtk4::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

/// The bar of what is on the disk, words inside a block that has room for
/// them, and the colours under it.
fn block_bar(ctx: &Ctx, d: &DiskItem) -> gtk4::Box {
    let blocks = alp_screen::diskfacts::blocks(&ctx.texts, d);
    let total = blocks.iter().map(|b| b.weight).sum::<u64>().max(1) as f64;
    let col = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(12))
        .build();
    // A hundred equal columns: a block takes as many as its share.
    let area = gtk4::Grid::builder()
        .column_homogeneous(true)
        .hexpand(true)
        .overflow(gtk4::Overflow::Hidden)
        .css_classes(["disk-bar"])
        .accessible_role(gtk4::AccessibleRole::Img)
        .build();
    let mut at = 0;
    let wide = alp_screen::diskfacts::columns(&blocks);
    for (i, (b, wide)) in blocks.iter().zip(wide).enumerate() {
        let last = i + 1 == blocks.len();
        let share = b.weight as f64 / total;
        let l = gtk4::Label::builder()
            .label(if share > 0.12 { &b.words } else { "" })
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .height_request(style::px(34))
            .hexpand(true)
            .css_classes([format!("on-{}", &b.color[1..])])
            .build();
        if !last {
            l.set_margin_end(style::px(2));
        }
        area.attach(&l, at, 0, wide, 1);
        at += wide;
    }
    let spoken: Vec<String> = blocks
        .iter()
        .map(|b| format!("{} {}%", b.words, (b.weight as f64 * 100.0 / total).round()))
        .collect();
    area.update_property(&[gtk4::accessible::Property::Label(&spoken.join(", "))]);
    col.append(&area);
    let keys = gtk4::Box::builder().spacing(style::px(14)).build();
    style::wrap(&keys, 6);
    for b in &blocks {
        keys.append(
            &gtk4::Label::builder()
                .use_markup(true)
                .label(format!(
                    "<span foreground=\"{}\">\u{25A0}</span> {}",
                    b.color,
                    esc(&b.words)
                ))
                .css_classes(["disk-small"])
                .build(),
        );
    }
    col.append(&keys);
    col
}
