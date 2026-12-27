// SPDX-License-Identifier: AGPL-3.0-or-later
//! The Import page (demo 0.28 `import`), drawn from the pure model
//! [`alp_screen::import_view`]. The copy itself runs in alpd; leaving the
//! page does not stop it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::import_view::{self, Folder, ImportView, Stage, Ticks, count};
use alp_screen::picker_view::{Mode, card_folders};
use alp_screen::set::Media;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::export_page::menu_row;
use crate::export_page::picker::{Picker, Start};
use crate::style::{self, Tone};

/// The page's name in the stack.
pub const PAGE: &str = "import3";

thread_local! {
    /// The page, for the gallery window's Upload (demo 0.36).
    static PAGE_UI: RefCell<std::rc::Weak<ImportUi>> = const { RefCell::new(std::rc::Weak::new()) };
}

/// The gallery window's Upload (demo 0.36): this page, for the archive
/// (never the Secret folder).
pub fn open_from_gallery() {
    if let Some(me) = PAGE_UI.with_borrow(std::rc::Weak::upgrade) {
        me.open(false);
    }
}

type Hook = Rc<dyn Fn()>;
type OpenFolder = Rc<dyn Fn(Vec<String>, bool)>;

pub struct ImportUi {
    ctx: Ctx,
    /// Everything between the title and the buttons.
    list: gtk4::Box,
    foot: gtk4::Box,
    note: style::Note,
    /// The line that changes while the import works.
    sub: RefCell<Option<adw::ActionRow>>,
    shown: RefCell<Option<ImportView>>,
    ticks: Rc<RefCell<Ticks>>,
    /// Asked alpd for something; its state does not show it yet.
    stopping: Cell<bool>,
    /// The import was asked for; alpd has not answered.
    starting: Rc<Cell<bool>>,
    on_back: Hook,
    /// The next look is for the Secret folder.
    secret: Cell<bool>,
    on_folder: OpenFolder,
    /// "Open in Finder": files chosen one by one.
    picker: Rc<Picker>,
}

/// A row as in the demo: icon, bold words, a line under it. Names of disks
/// and folders are never read as markup.
pub fn row(icon: &str, tone: Tone, title: &str, sub: &str) -> adw::ActionRow {
    let r = adw::ActionRow::builder()
        .use_markup(false)
        .title(title)
        .subtitle(sub)
        .title_lines(2)
        .subtitle_lines(3)
        .build();
    r.add_prefix(&style::chip(icon, tone, 20));
    r
}

pub fn boxed(rows: &[&gtk4::Widget]) -> gtk4::ListBox {
    let l = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for r in rows {
        l.append(*r);
    }
    l
}

fn clear(b: &gtk4::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

/// The same page, only the numbers moved on.
fn same_page(a: &ImportView, b: &ImportView) -> bool {
    a.disks == b.disks
        && matches!(
            (&a.stage, &b.stage),
            (Stage::Looking { .. }, Stage::Looking { .. })
                | (Stage::Copying { .. }, Stage::Copying { .. })
        )
}

impl ImportUi {
    pub fn new(
        ctx: &Ctx,
        on_back: impl Fn() + 'static,
        on_folder: impl Fn(Vec<String>, bool) + 'static,
    ) -> Rc<Self> {
        let list = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(8))
            .build();
        let foot = gtk4::Box::builder()
            .spacing(style::px(12))
            .halign(gtk4::Align::End)
            .build();
        let me = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| ImportUi {
            picker: {
                let back = || {
                    let w = weak.clone();
                    move || {
                        if let Some(me) = w.upgrade() {
                            me.ctx.go(PAGE);
                        }
                    }
                };
                Picker::new(ctx, "import3-picker", back(), back())
            },
            ctx: ctx.clone(),
            list,
            foot,
            note: style::Note::new("bad", ""),
            sub: RefCell::new(None),
            shown: RefCell::new(None),
            ticks: Rc::default(),
            stopping: Cell::new(false),
            starting: Rc::default(),
            on_back: Rc::new(on_back),
            secret: Cell::new(false),
            on_folder: Rc::new(on_folder),
        });
        let page = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .build();
        page.append(&style::panel_pinned(
            &[
                {
                    let h = style::hero("alp:imp", Tone::Ok);
                    h.add_css_class("grass");
                    h
                }
                .upcast_ref(),
                style::text(&ctx.t("import3.title"), &["title-1"], true).upcast_ref(),
                style::text(&ctx.t("import3.sub"), &["lead"], true).upcast_ref(),
                me.note.root.upcast_ref(),
                me.list.upcast_ref(),
            ],
            me.foot.upcast_ref(),
            760,
        ));
        ctx.stack.add_named(&page, Some(PAGE));
        PAGE_UI.set(Rc::downgrade(&me));
        me
    }

    /// Shows the page. With one disk plugged in, it is looked through at
    /// once, as the demo does; reading changes nothing on it. `secret`: the
    /// files go into the open Secret folder.
    pub fn open(self: &Rc<Self>, secret: bool) {
        self.note.set("");
        let v = self.shown.borrow().clone();
        if self.secret.replace(secret) != secret
            && let Some(v) = &v
        {
            // "Save in" says where the files really go.
            self.draw(v);
        }
        self.ctx.go(PAGE);
        if let Some(v) = v
            && (matches!(v.stage, Stage::Choose | Stage::Done { .. })
                || (matches!(v.stage, Stage::Found { .. }) && v.secret != secret))
            && let [only] = &v.disks[..]
        {
            self.look(&only.id);
        }
    }

    /// alpd's state changed (every few seconds).
    pub fn update(self: &Rc<Self>, state: &Value) {
        let v = import_view::import_view(state, &self.ctx.texts);
        let old = self.shown.replace(Some(v.clone()));
        if old.as_ref() == Some(&v) {
            return;
        }
        if old.as_ref().is_some_and(|o| same_page(o, &v)) {
            let r = self.sub.borrow().clone();
            if let Some(r) = r {
                r.set_subtitle(&self.moving(&v.stage));
            }
            return;
        }
        // Another card, or looked through again: every folder is ticked.
        let folders = |v: &ImportView| match &v.stage {
            Stage::Found { .. } => Some((v.look, v.using.clone())),
            _ => None,
        };
        let another = folders(&v) != old.as_ref().and_then(folders);
        if another {
            *self.ticks.borrow_mut() = Ticks::default();
        }
        self.stopping.set(false);
        self.starting.set(false);
        self.draw(&v);
        // The card is gone, or something else is done with it now: there is
        // nothing left to choose from.
        if self.picker.on_screen() && (another || !matches!(v.stage, Stage::Found { .. })) {
            self.ctx.go(PAGE);
        }
    }

    fn moving(&self, s: &Stage) -> String {
        let t = &self.ctx.texts;
        match s {
            Stage::Looking { files } => count(t, "import3.files", *files),
            Stage::Copying { .. } if self.stopping.get() => t.t("import3.stopping"),
            Stage::Copying {
                files,
                all,
                seconds_left,
            } => {
                let of = t.fill(
                    "import3.of",
                    &[("n", &files.to_string()), ("all", &all.to_string())],
                );
                match import_view::left(t, *seconds_left) {
                    Some(l) => format!("{of} · {l}"),
                    None => of,
                }
            }
            _ => String::new(),
        }
    }

    /// `b`, which was made grey by the press, can be pressed again when the
    /// answer is no: the page is only drawn anew at the next step, and that
    /// may be hours away.
    fn ask_from(self: &Rc<Self>, path: &'static str, body: Value, b: Option<gtk4::Button>) {
        self.note.set("");
        let me = self.clone();
        self.ctx.post(path, body, move |r| {
            if let Err(e) = r {
                me.stopping.set(false);
                me.starting.set(false);
                if let Some(b) = b {
                    b.set_sensitive(true);
                }
                me.note.say("bad", &me.ctx.err_text(&e));
            }
            me.ctx.refresh();
        });
    }

    fn look(self: &Rc<Self>, media: &str) {
        let into = self.secret.get().then_some("secret");
        self.note.set("");
        // The buttons are the old card's until alpd has answered.
        self.foot.set_sensitive(false);
        let me = self.clone();
        self.ctx.post(
            "live/media/import/look",
            json!({"media": media, "into": into}),
            move |r| {
                me.foot.set_sensitive(true);
                if let Err(e) = r {
                    me.note.say("bad", &me.ctx.err_text(&e));
                }
                me.ctx.refresh();
            },
        );
    }

    /// A button of the footer or a row.
    fn button(&self, words: &str, main: bool, f: impl Fn() + 'static) -> gtk4::Button {
        let b = if main {
            style::button("go-next-symbolic", words, &["suggested-action", "pill"])
        } else {
            style::button("", words, &["pill"])
        };
        b.set_valign(gtk4::Align::Center);
        b.connect_clicked(move |_| f());
        b
    }

    fn disk_row(&self, m: &Media, sum: Option<(u64, u64)>) -> adw::ActionRow {
        let t = &self.ctx.texts;
        let name = m.label.clone().unwrap_or_else(|| t.t("import3.disk"));
        let sub = match sum {
            Some((files, bytes)) => format!(
                "{} · {}",
                count(t, "import3.files", files),
                import_view::size(bytes)
            ),
            None => m
                .size_bytes
                .filter(|b| *b > 0)
                .map(import_view::size)
                .unwrap_or_default(),
        };
        row("media-removable-symbolic", Tone::Violet, &name, &sub)
    }

    fn draw(self: &Rc<Self>, v: &ImportView) {
        let t = self.ctx.texts.clone();
        clear(&self.list);
        clear(&self.foot);
        *self.sub.borrow_mut() = None;
        let back = self.on_back.clone();
        self.foot
            .append(&self.button(&t.t("import3.back"), false, move || back()));
        let using = v.disks.iter().find(|m| Some(&m.id) == v.using.as_ref());
        let add = |w: &gtk4::Widget| self.list.append(w);
        let copied = {
            // Bold first words; the texts are ours, not a file's.
            let n = gtk4::Box::builder()
                .spacing(style::px(10))
                .css_classes(["files-note", "large"])
                .build();
            n.append(&style::glyph("alp:info", Tone::Grey, 20));
            let words = style::text("", &[], false);
            words.set_markup(&format!(
                "<b>{}</b> {}",
                gtk4::glib::markup_escape_text(&t.t("import3.copied")),
                gtk4::glib::markup_escape_text(&t.t("import3.copied.sub"))
            ));
            n.append(&words);
            n
        };
        let sorts = boxed(&[row(
            "folder-symbolic",
            Tone::Warn,
            &t.t("import3.sorts"),
            &t.t("import3.sorts.sub"),
        )
        .upcast_ref()]);
        let work = |title: &str| {
            let r = row("view-refresh-symbolic", Tone::Blue, title, "");
            r.set_subtitle(&self.moving(&v.stage));
            r.add_suffix(&gtk4::Spinner::builder().spinning(true).build());
            *self.sub.borrow_mut() = Some(r.clone());
            r
        };
        match &v.stage {
            Stage::Nothing => add(boxed(&[row(
                "media-removable-symbolic",
                Tone::Grey,
                &t.t("import3.nothing"),
                &t.t("import3.nothing.sub"),
            )
            .upcast_ref()])
            .upcast_ref()),
            Stage::Choose => {
                add(self.choices(&v.disks).upcast_ref());
                if let Some(r) = self.save_in(v, None) {
                    add(boxed(&[r.upcast_ref()]).upcast_ref());
                }
                add(copied.upcast_ref());
                add(sorts.upcast_ref());
            }
            Stage::Looking { .. } => {
                if let Some(m) = using {
                    add(boxed(&[self.disk_row(m, None).upcast_ref()]).upcast_ref());
                }
                add(boxed(&[work(&t.t("import3.looking")).upcast_ref()]).upcast_ref());
            }
            Stage::Found {
                folders,
                known,
                left,
            } => {
                if let Some(m) = using {
                    let mut disks = vec![self.disk_row(m, v.sum)];
                    if let Some(r) = disks.first()
                        && !folders.is_empty()
                    {
                        let (me, m, f) = (self.clone(), m.clone(), folders.clone());
                        let look = v.look;
                        r.add_suffix(&self.button(&t.t("picker.open"), false, move || {
                            me.picker.open(Start {
                                look,
                                mode: Mode::Import,
                                source: Some(
                                    m.label.clone().unwrap_or_else(|| me.ctx.t("import3.disk")),
                                ),
                                from: Some(m.id.clone()),
                                folders: card_folders(&f),
                                to: None,
                            });
                        }));
                    }
                    disks.extend(self.other_disks(&v.disks, &m.id));
                    disks.extend(self.save_in(v, Some(&m.id)));
                    let rows: Vec<&gtk4::Widget> = disks.iter().map(|r| r.upcast_ref()).collect();
                    add(boxed(&rows).upcast_ref());
                }
                add(copied.upcast_ref());
                if folders.is_empty() {
                    add(style::text(&t.t("import3.nonew"), &[], false).upcast_ref());
                }
                if *known > 0 {
                    add(
                        style::text(&count(&t, "import3.known", *known), &["dim-label"], false)
                            .upcast_ref(),
                    );
                }
                if *left > 0 {
                    add(
                        style::text(&count(&t, "import3.left_out", *left), &["dim-label"], false)
                            .upcast_ref(),
                    );
                }
                if !folders.is_empty() {
                    let go = self.button("", true, || {});
                    self.folders(folders, &go);
                    add(sorts.upcast_ref());
                    let (me, f, seen) = (self.clone(), folders.clone(), v.look);
                    go.connect_clicked(move |b| {
                        b.set_sensitive(false);
                        me.starting.set(true);
                        let (picked, _) = me.ticks.borrow().picked(&f);
                        me.ask_from(
                            "live/media/import/start",
                            json!({"folders": picked, "look": seen}),
                            Some(b.clone()),
                        );
                    });
                    self.foot.append(&go);
                }
            }
            Stage::Copying { .. } => {
                if let Some(m) = using {
                    let r = self.disk_row(m, None);
                    add(boxed(&[r.upcast_ref()]).upcast_ref());
                }
                add(copied.upcast_ref());
                let r = work(&t.t("import3.copying"));
                add(boxed(&[r.upcast_ref()]).upcast_ref());
                add(style::text(&t.t("import3.leave"), &["dim-label"], false).upcast_ref());
                let me = self.clone();
                let stop = self.button(&t.t("import3.stop"), false, || {});
                stop.connect_clicked(move |b| {
                    b.set_sensitive(false);
                    me.stopping.set(true);
                    let r = me.sub.borrow().clone();
                    if let Some(r) = r {
                        r.set_subtitle(&me.ctx.t("import3.stopping"));
                    }
                    me.ask_from("live/media/import/stop", json!({}), Some(b.clone()));
                });
                self.foot.append(&stop);
            }
            Stage::Done {
                files,
                same,
                failed,
                folder,
                folders,
                left,
            } => {
                let title = if *files == 0 {
                    t.t("import3.done.none")
                } else {
                    count(&t, "import3.done", *files)
                };
                let mut sub = Vec::new();
                match folder {
                    Some(f) => sub.push(t.fill("import3.into", &[("folder", &f.join(" / "))])),
                    None if *folders > 1 => {
                        sub.push(t.fill("import3.into.many", &[("n", &folders.to_string())]));
                    }
                    None => {}
                }
                if *same > 0 {
                    let key = if v.secret {
                        "secret.same"
                    } else {
                        "import3.same"
                    };
                    sub.push(count(&t, key, *same));
                }
                if *failed > 0 {
                    sub.push(count(&t, "import3.failed", *failed));
                }
                if *left > 0 {
                    sub.push(count(&t, "import3.left_out", *left));
                }
                let tone = if *failed > 0 { Tone::Warn } else { Tone::Ok };
                let r = row("object-select-symbolic", tone, &title, &sub.join(" "));
                if *folders > 0 {
                    let (go, at) = (
                        self.on_folder.clone(),
                        folder
                            .clone()
                            .unwrap_or_else(|| vec!["Imported".to_string()]),
                    );
                    let secret = v.secret;
                    // A closed Secret folder opens on its own page.
                    r.add_suffix(
                        &self.button(&t.t("import3.open"), false, move || go(at.clone(), secret)),
                    );
                }
                add(boxed(&[r.upcast_ref()]).upcast_ref());
                self.look_again(v, using, &t.t("import3.more"));
            }
            Stage::Stopped { key, why, files } => {
                let mut sub = vec![t.err(key, why)];
                if *files > 0 {
                    sub.push(count(&t, "import3.done", *files) + ".");
                }
                add(boxed(&[row(
                    "dialog-warning-symbolic",
                    Tone::Warn,
                    &t.t("import3.stopped"),
                    &sub.join(" "),
                )
                .upcast_ref()])
                .upcast_ref());
                self.look_again(v, using, &t.t("import3.again"));
            }
        }
        // The keyboard starts on the last button, the one that goes on; but
        // never on Stop, where a second press of Enter would land.
        let first = matches!(v.stage, Stage::Copying { .. });
        if self.ctx.stack.visible_child_name().as_deref() == Some(PAGE)
            && let Some(b) = if first {
                self.foot.first_child()
            } else {
                self.foot.last_child()
            }
        {
            b.grab_focus();
        }
    }

    /// "Save in", while the Secret folder is open. Another place means
    /// another look: what is new depends on it, and the notes of the look
    /// are kept where the files go.
    fn save_in(self: &Rc<Self>, v: &ImportView, media: Option<&str>) -> Option<adw::ActionRow> {
        if !v.secret_open {
            return None;
        }
        let t = &self.ctx.texts;
        let (r, d) = menu_row(
            &t.t("secret.into"),
            "",
            &[t.t("secret.into.archive"), t.t("secret.into.secret")],
            u32::from(self.secret.get()),
        );
        let (me, media) = (self.clone(), media.map(str::to_string));
        d.connect_selected_notify(move |d| {
            me.secret.set(d.selected() == 1);
            if let Some(m) = &media {
                me.look(m);
            }
        });
        Some(r)
    }

    /// A button that looks through the same disk again; without that disk,
    /// the others to choose from.
    fn look_again(self: &Rc<Self>, v: &ImportView, using: Option<&Media>, words: &str) {
        match using {
            Some(m) => {
                let (me, id) = (self.clone(), m.id.clone());
                self.foot
                    .append(&self.button(words, true, move || me.look(&id)));
            }
            None if !v.disks.is_empty() => self.list.append(&self.choices(&v.disks)),
            None => {}
        }
    }

    fn choices(self: &Rc<Self>, disks: &[Media]) -> gtk4::ListBox {
        let rows = self.other_disks(disks, "");
        boxed(
            &rows
                .iter()
                .map(|r| r.upcast_ref::<gtk4::Widget>())
                .collect::<Vec<_>>(),
        )
    }

    /// Rows with "Choose" for every disk but `not`.
    fn other_disks(self: &Rc<Self>, disks: &[Media], not: &str) -> Vec<adw::ActionRow> {
        disks
            .iter()
            .filter(|m| m.id != not)
            .map(|m| {
                let r = self.disk_row(m, None);
                let (me, id) = (self.clone(), m.id.clone());
                let b = self.button(&self.ctx.t("import3.choose"), false, move || me.look(&id));
                r.add_suffix(&b);
                r.set_activatable_widget(Some(&b));
                r
            })
            .collect()
    }

    /// The folders with their ticks, a search and "Select all / none".
    fn folders(self: &Rc<Self>, folders: &[Folder], go: &gtk4::Button) {
        let t = self.ctx.texts.clone();
        let tools = gtk4::Box::builder().spacing(style::px(8)).build();
        let search = gtk4::SearchEntry::builder()
            .placeholder_text(t.t("import3.search"))
            .width_request(style::px(220))
            .text(self.ticks.borrow().search.as_str())
            .build();
        style::name(&search, &t.t("import3.search"));
        tools.append(&search);
        let list = boxed(&[]);
        let nomatch = style::text(&t.t("import3.nomatch"), &["dim-label"], false);
        let mut checks = Vec::new();
        for f in folders {
            let r = adw::ActionRow::builder()
                .use_markup(false)
                .title(f.name.as_str())
                .subtitle(f.what.as_str())
                .build();
            let c = gtk4::CheckButton::builder()
                .active(self.ticks.borrow().on(f))
                .valign(gtk4::Align::Center)
                .build();
            style::name(&c, &format!("{}, {}", f.name, f.what));
            r.add_prefix(&style::glyph("alp:folder", Tone::Warn, 20));
            r.add_prefix(&c);
            r.add_suffix(
                &gtk4::Label::builder()
                    .label(import_view::size(f.bytes))
                    .css_classes(["dim-label"])
                    .build(),
            );
            r.set_activatable_widget(Some(&c));
            list.append(&r);
            checks.push((r, c));
        }
        let checks = Rc::new(checks);
        let folders = Rc::new(folders.to_vec());
        // The main button says how many files that is.
        let say = {
            let starting = self.starting.clone();
            let (ticks, folders, go, t) = (
                self.ticks.clone(),
                folders.clone(),
                go.clone(),
                self.ctx.texts.clone(),
            );
            Rc::new(move || {
                let (_, n) = ticks.borrow().picked(&folders);
                style::set_button_text(&go, &count(&t, "import3.go", n));
                go.set_sensitive(n > 0 && !starting.get());
            })
        };
        say();
        // "All" and "None" count once, not for every folder.
        let all_at_once = Rc::new(Cell::new(false));
        for (f, (_, c)) in folders.iter().zip(checks.iter()) {
            let many = all_at_once.clone();
            let (ticks, say, n) = (self.ticks.clone(), say.clone(), f.n);
            c.connect_toggled(move |c| {
                if c.is_active() {
                    ticks.borrow_mut().off.remove(&n);
                } else {
                    ticks.borrow_mut().off.insert(n);
                }
                if !many.get() {
                    say();
                }
            });
        }
        for (key, on) in [("import3.all", true), ("import3.none", false)] {
            let (checks, many, say) = (checks.clone(), all_at_once.clone(), say.clone());
            tools.append(&self.button(&t.t(key), false, move || {
                many.set(true);
                for (_, c) in checks.iter() {
                    c.set_active(on);
                }
                many.set(false);
                say();
            }));
        }
        let see = {
            let (ticks, folders, checks, list, nomatch) = (
                self.ticks.clone(),
                folders,
                checks,
                list.clone(),
                nomatch.clone(),
            );
            move || {
                let ticks = ticks.borrow();
                let seen: std::collections::HashSet<usize> =
                    ticks.seen(&folders).iter().map(|f| f.n).collect();
                for (f, (r, _)) in folders.iter().zip(checks.iter()) {
                    r.set_visible(seen.contains(&f.n));
                }
                list.set_visible(!seen.is_empty());
                nomatch.set_visible(seen.is_empty());
            }
        };
        see();
        let ticks = self.ticks.clone();
        search.connect_search_changed(move |s| {
            ticks.borrow_mut().search = s.text().to_string();
            see();
        });
        let pack = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(6))
            .css_classes(["pack"])
            .build();
        pack.append(&tools);
        pack.append(&list);
        pack.append(&nomatch);
        self.list.append(&pack);
    }
}
