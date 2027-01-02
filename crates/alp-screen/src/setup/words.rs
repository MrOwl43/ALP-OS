// SPDX-License-Identifier: AGPL-3.0-or-later
//! The recovery words (demo 0.70): the 12 words, shown once; the page that
//! asks for three of them; and the sheet of fields for typing them, which
//! Settings uses too. The first two also open from Settings > Password,
//! where new words replace the old ones ([`SetupUi::is_standalone`]).

use std::cell::Cell;
use std::rc::{Rc, Weak};

use alp_screen::api::ApiError;
use alp_screen::i18n::Texts;
use alp_screen::model::setup;
use gtk4::prelude::*;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::page::{Head, band, error_text, password};
use super::{CHECK, SetupMsg, SetupUi, WORDS as WORDS_PAGE};
use crate::plan::parts::{self, Foot, act};
use crate::style::{self, Tone};

/// The words of a new recovery code (ADR 0013; 12 from 0.3, owner
/// decision 2026-12-21).
const WORDS: usize = 12;
/// How often the page looks whether the last word is on the screen.
const SEEN_EVERY: std::time::Duration = std::time::Duration::from_millis(100);
/// Words on a recovery paper made before 0.3; still typed to reopen.
const LEGACY_WORDS: usize = 15;

pub struct Pages {
    pub root: gtk4::Box,
    pub check: gtk4::Box,
    head: Head,
    foot: Foot,
    /// The ALP-OS Password, where the screen does not hold it any more.
    ask: gtk4::Box,
    password: gtk4::PasswordEntry,
    paper: gtk4::Box,
    words: Vec<gtk4::Label>,
    keep: gtk4::Box,
    note: style::Note,
    check_head: Head,
    labels: [gtk4::Label; 3],
    entries: [gtk4::Entry; 3],
    check_foot: Foot,
    check_note: style::Note,
    asked: Cell<[usize; 3]>,
    /// alpd holds the words of an archive on the installed disks.
    install: Cell<bool>,
    /// Opened from Settings, not in the setup.
    standalone: Cell<bool>,
    /// The next words come in place of those typed wrong too often.
    again: Cell<bool>,
}

impl Pages {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head = Head::new(&t.t("words.title"), &t.t("words.sub"))
            .over(&style::hero("alp:rcode", Tone::Teal));
        let (ask, entry) = password(&t.t("pw.label"), true);
        ask.set_margin_top(style::px(16));
        let (paper, words) = paper(t);
        paper.set_margin_top(style::px(14));
        let keep = band(Some("alp:warn"), &t.t("words.keep"), "warn");
        keep.add_css_class("small");
        keep.set_margin_top(style::px(12));
        let note = style::Note::new("", "");
        note.root.set_margin_top(style::px(12));
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&ask);
        inside.append(&paper);
        inside.append(&keep);
        inside.append(&note.root);
        let foot = Foot::ahead(t, &t.t("words.saved"));
        let go = act(me, |u| u.words_go());
        foot.go.connect_clicked(move |_| go());
        let back = act(me, |u| u.leave_standalone(true));
        foot.back.connect_clicked(move |_| back());
        let go = foot.go.clone();
        entry.connect_activate(move |_| style::press_main(&go));

        let check_head = Head::new(&t.t("check.title"), &t.t("check.sub"));
        let fields = parts::column(10);
        fields.set_margin_top(style::px(18));
        let labels = std::array::from_fn(|_| style::text("", &["field-label"], false));
        let entries: [gtk4::Entry; 3] = std::array::from_fn(|i| {
            let e = gtk4::Entry::builder()
                .input_hints(gtk4::InputHints::NO_SPELLCHECK | gtk4::InputHints::LOWERCASE)
                .build();
            let b = parts::column(5);
            b.append(&labels[i]);
            b.append(&e);
            fields.append(&b);
            e
        });
        let check_note = style::Note::new("", "");
        check_note.root.set_margin_top(style::px(12));
        let checked = parts::column(0);
        checked.append(&check_head.root);
        checked.append(&fields);
        checked.append(&check_note.root);
        let check_foot = Foot::new(t, &[]);
        style::set_button_text(&check_foot.go, &t.t("recovery.confirm.go"));
        let go = act(me, |u| u.commit_words());
        check_foot.go.connect_clicked(move |_| go());
        let back = act(me, |u| u.stack.set_visible_child_name(WORDS_PAGE));
        check_foot.back.connect_clicked(move |_| back());
        for (i, e) in entries.iter().enumerate() {
            let (all, go) = (entries.clone(), check_foot.go.clone());
            e.connect_changed({
                let (all, go) = (all.clone(), go.clone());
                move |_| go.set_sensitive(all.iter().all(|e| !e.text().trim().is_empty()))
            });
            e.connect_activate(move |_| match all.get(i + 1) {
                Some(next) => {
                    next.grab_focus();
                }
                None => style::press_main(&go),
            });
        }
        let p = Pages {
            root: parts::page(&inside, &foot, style::SETUP_W, false),
            check: parts::page(&checked, &check_foot, style::SETUP_W, false),
            head,
            foot,
            ask,
            password: entry,
            paper,
            words,
            keep,
            note,
            check_head,
            labels,
            entries,
            check_foot,
            check_note,
            asked: Cell::new([1, 2, 3]),
            install: Cell::default(),
            standalone: Cell::default(),
            again: Cell::default(),
        };
        p.wipe();
        p
    }

    fn shown(&self) -> bool {
        self.paper.get_visible()
    }

    /// Forget the words, from the screen too.
    fn wipe(&self) {
        for w in &self.words {
            w.set_label("");
        }
        self.paper.set_visible(false);
        self.keep.set_visible(false);
        for e in &self.entries {
            e.set_text("");
        }
    }

    /// The words on the page, and the three that are asked for.
    fn show(&self, t: &Texts, words: &[Value], asked: [usize; 3]) {
        self.asked.set(asked);
        for (i, l) in self.words.iter().enumerate() {
            l.set_label(words.get(i).and_then(Value::as_str).unwrap_or(""));
        }
        self.paper.set_visible(true);
        self.keep.set_visible(true);
        self.ask.set_visible(false);
        self.head.say_lead(&t.t("words.sub"));
        style::set_button_text(&self.foot.go, &t.t("words.saved"));
        self.foot.go.set_visible(true);
        match self.again.take() {
            true => self.note.say("warn", &t.t("words.again")),
            false => self.note.set(""),
        }
        self.open_when_seen();
    }

    /// "I have written them down" opens once the last word has been on the
    /// screen: with very large text a page can be taller than the screen.
    fn open_when_seen(&self) {
        let (Some(last), Some(view)) = (self.words.last(), style::scroller(&self.paper)) else {
            return;
        };
        let (last, view) = (last.downgrade(), view.downgrade());
        let (paper, go) = (self.paper.downgrade(), self.foot.go.downgrade());
        go.upgrade().inspect(|g| g.set_sensitive(false));
        gtk4::glib::timeout_add_local(SEEN_EVERY, move || {
            let (Some(last), Some(view)) = (last.upgrade(), view.upgrade()) else {
                return gtk4::glib::ControlFlow::Break;
            };
            let (Some(paper), Some(go)) = (paper.upgrade(), go.upgrade()) else {
                return gtk4::glib::ControlFlow::Break;
            };
            // Wiped, or asked for again: whoever did that set the button.
            if !paper.get_visible() {
                return gtk4::glib::ControlFlow::Break;
            }
            let Some(at) = last.compute_bounds(&view).filter(|_| last.is_mapped()) else {
                return gtk4::glib::ControlFlow::Continue;
            };
            if at.y() + at.height() > view.height() as f32 {
                // The keyboard scrolls the page.
                view.set_focusable(true);
                view.grab_focus();
                return gtk4::glib::ControlFlow::Continue;
            }
            go.set_sensitive(true);
            go.grab_focus();
            gtk4::glib::ControlFlow::Break
        });
    }

    /// No words yet: `ask` for the password, or only the button.
    fn ask(&self, t: &Texts, ask: bool) {
        self.ask.set_visible(ask);
        self.head.say_lead(&t.t("recovery.intro.password"));
        style::set_button_text(&self.foot.go, &t.t("recovery.show"));
        self.foot.go.set_visible(true);
        self.foot.go.set_sensitive(true);
    }

    fn focus(&self) {
        if self.ask.get_visible() {
            self.password.grab_focus();
        } else {
            self.foot.go.grab_focus();
        }
    }
}

/// The logic of the two pages.
impl SetupUi {
    /// alpd holds the words (an archive made on the installed disks), or
    /// makes them with the password.
    pub(super) fn words_of_install(&self, on: bool) {
        self.words.install.set(on);
    }

    fn is_from_install(&self) -> bool {
        self.words.install.get() && !self.words.standalone.get()
    }

    /// Does the page ask for the password? Not when it was typed in this
    /// setup: it is still in memory then, never written anywhere.
    fn asks_password(&self) -> bool {
        !self.is_from_install() && (self.words.standalone.get() || self.setup_pw.borrow().is_none())
    }

    /// The words page of the setup; the words are made at once when nothing
    /// is to be typed for them.
    pub(super) fn words_page(&self) -> &'static str {
        let page = self.stack.visible_child_name();
        if page.as_deref() == Some(CHECK) {
            return CHECK;
        }
        if !self.words.shown() && !self.making_words.get() && !self.words_failed.get() {
            if self.asks_password() {
                self.words.ask(&self.texts, true);
            } else {
                self.make_words();
            }
        }
        if page.as_deref() != Some(WORDS_PAGE) {
            self.stack.set_visible_child_name(WORDS_PAGE);
            self.words.focus();
        }
        WORDS_PAGE
    }

    fn words_go(&self) {
        if self.words.shown() {
            self.ask_words();
        } else {
            self.make_words();
        }
    }

    /// "Making your recovery code...", and after 10 s why it takes longer.
    fn say_making(&self) {
        let making = self.texts.t("recovery.making");
        self.words.note.wait(&making);
        let (line, slow) = (
            self.words.note.label.clone(),
            self.texts.t("recovery.making.slow"),
        );
        gtk4::glib::timeout_add_seconds_local_once(10, move || {
            if line.label() == making {
                line.set_label(&slow);
            }
        });
    }

    fn make_words(&self) {
        let kept = match self.asks_password() {
            true => Zeroizing::new(self.words.password.text().to_string()),
            false => self.setup_pw.borrow().clone().unwrap_or_default(),
        };
        if kept.is_empty() && !self.is_from_install() {
            self.words.ask(&self.texts, true);
            self.words
                .note
                .say("bad", &self.texts.t("restore.pw.missing"));
            self.words.password.grab_focus();
            return;
        }
        self.words.password.set_text("");
        self.words.ask.set_visible(false);
        self.words.foot.go.set_visible(false);
        self.words_failed.set(false);
        self.making_words.set(true);
        self.say_making();
        if self.is_from_install() {
            self.call(|c| SetupMsg::WordsMade(c.post("live/install/words", &json!({}))));
        } else {
            self.call(move |c| {
                let mut body = json!({"password": kept.as_str()});
                let r = c.post_slow("live/recovery/create", &body);
                super::wipe_secrets(&mut body);
                SetupMsg::WordsMade(r)
            });
        }
    }

    pub(super) fn words_made(&self, r: Result<Value, ApiError>) {
        let t = &self.texts;
        self.making_words.set(false);
        // Words that arrive after the lock are not shown. Nothing was
        // replaced: the old ones work until new ones are typed back.
        if r.is_ok() && !self.open.get() {
            self.words.note.set("");
            self.words.ask(t, self.asks_password());
            return;
        }
        let why = match r {
            Ok(v) => match (setup::asked(&v), v["words"].as_array()) {
                (Some(ask), Some(words)) => return self.words.show(t, words, ask),
                _ => t.err("api.unreachable", ""),
            },
            Err(e) => error_text(t, &e),
        };
        self.words_failed.set(true);
        // The kept password did not do: ask for it after all.
        if !self.is_from_install() {
            self.setup_pw.take();
        }
        self.words.ask(t, self.asks_password());
        self.words.note.say("bad", &why);
        self.words.focus();
    }

    fn ask_words(&self) {
        let (t, w) = (&self.texts, &self.words);
        let n = w.asked.get().map(|n| n.to_string());
        w.check_head
            .say_lead(&t.fill("check.sub", &[("a", &n[0]), ("b", &n[1]), ("c", &n[2])]));
        for (i, n) in n.iter().enumerate() {
            let name = t.fill("recovery.confirm.n", &[("n", n)]);
            w.labels[i].set_label(&name);
            w.entries[i].update_property(&[gtk4::accessible::Property::Label(&name)]);
            w.entries[i].set_text("");
        }
        w.check_note.set("");
        w.check_foot.go.set_sensitive(false);
        self.stack.set_visible_child_name(CHECK);
        w.entries[0].grab_focus();
    }

    fn commit_words(&self) {
        let w = &self.words;
        let words: serde_json::Map<String, Value> = w
            .asked
            .get()
            .iter()
            .zip(&w.entries)
            .map(|(n, e)| (n.to_string(), e.text().trim().to_lowercase().into()))
            .collect();
        w.check_foot.go.set_sensitive(false);
        w.check_note.wait(&self.texts.t("recovery.confirming"));
        let body = json!({ "words": words });
        let path = match self.is_from_install() {
            true => "live/install/words/commit",
            false => "live/recovery/commit",
        };
        self.call(move |c| SetupMsg::Committed(c.post_slow(path, &body)));
    }

    pub(super) fn committed(&self, r: Result<Value, ApiError>) {
        let w = &self.words;
        w.check_foot.go.set_sensitive(true);
        let e = match r {
            // The state says what follows.
            Ok(_) if w.standalone.get() => return self.leave_standalone(false),
            Ok(_) => {
                w.wipe();
                w.check_note.set("");
                self.stack
                    .set_visible_child_name(match self.is_from_install() {
                        true => super::MAKING,
                        false => super::PHONE,
                    });
                let _ = self.tx.send(crate::Msg::Refresh);
                return;
            }
            Err(e) => e,
        };
        let why = error_text(&self.texts, &e);
        let gone = e.key == "recovery.commit_gone";
        if !gone && e.key != "recovery.expired" {
            w.check_note.say("bad", &why);
            return;
        }
        // These words are no longer good: new ones.
        w.wipe();
        self.stack.set_visible_child_name(WORDS_PAGE);
        if self.asks_password() {
            w.ask(&self.texts, true);
            w.note.say("bad", &why);
            w.focus();
        } else {
            w.again.set(true);
            self.make_words();
        }
    }

    /// Settings > Password: the words outside the setup. `answer`: words
    /// that Replace just made, shown at once.
    pub fn open_recovery(&self, answer: Option<Value>) {
        if !self.open.get() {
            return;
        }
        self.words.standalone.set(true);
        self.words.foot.back.set_visible(true);
        self.words.wipe();
        self.words.note.set("");
        self.words.ask(&self.texts, true);
        self.stack.set_visible_child_name(WORDS_PAGE);
        match answer {
            Some(v) => self.words_made(Ok(v)),
            None => self.words.focus(),
        }
    }

    /// Are these pages open from Settings (not in the setup)?
    pub fn is_standalone(&self) -> bool {
        self.words.standalone.get()
    }

    /// The screen locks: the pages opened from Settings close and their
    /// words are wiped (review S2, 2026-11-28).
    pub fn close_standalone(&self) {
        if self.words.standalone.get() {
            self.leave_standalone(true);
        }
    }

    /// Back to Settings; words not yet saved are discarded (the old ones
    /// keep working).
    fn leave_standalone(&self, discard: bool) {
        self.end_standalone();
        self.wipe_words();
        if discard {
            self.call(|c| SetupMsg::Saved(c.post("live/recovery/discard", &json!({}))));
        }
        let done = self.on_standalone_done.borrow().clone();
        if let Some(f) = done {
            f();
        }
    }

    pub(super) fn end_standalone(&self) {
        self.words.standalone.set(false);
        self.words.foot.back.set_visible(false);
    }

    /// Forget the words shown (also from the screen).
    pub fn wipe_words(&self) {
        self.words.wipe();
        self.words.password.set_text("");
        self.words.note.set("");
        self.words_failed.set(false);
    }

    pub(super) fn words_say(&self, why: &str) {
        self.words.note.say("bad", why);
    }
}

/// Place `cells` (one per word) in two columns read downwards, as in the
/// demo: 12 words in columns of six, 15 in columns of eight. Cells past
/// `n` are hidden, with their entries.
fn lay_out_words(grid: &gtk4::Grid, cells: &[gtk4::Box], n: usize) {
    let rows = n.div_ceil(2).max(1);
    for (i, cell) in cells.iter().enumerate() {
        if cell.parent().is_some() {
            grid.remove(cell);
        }
        let shown = i < n;
        cell.set_visible(shown);
        if let Some(e) = cell.last_child() {
            e.set_visible(shown);
        }
        if shown {
            grid.attach(cell, (i / rows) as i32, (i % rows) as i32, 1, 1);
        }
    }
}

/// The sheet with the 12 words.
fn paper(t: &Texts) -> (gtk4::Box, Vec<gtk4::Label>) {
    let (sheet, grid) = sheet(t);
    let cells: Vec<(gtk4::Box, gtk4::Label)> = (0..WORDS)
        .map(|i| {
            let cell = word_cell(i);
            let w = gtk4::Label::builder()
                .css_classes(["word"])
                .xalign(0.0)
                .build();
            cell.append(&w);
            (cell, w)
        })
        .collect();
    let (cells, words): (Vec<_>, Vec<_>) = cells.into_iter().unzip();
    lay_out_words(&grid, &cells, WORDS);
    (sheet, words)
}

fn sheet(t: &Texts) -> (gtk4::Box, gtk4::Grid) {
    let sheet = parts::column(8);
    sheet.add_css_class("paper");
    sheet.update_property(&[gtk4::accessible::Property::Label(&t.t("recovery.key"))]);
    let grid = gtk4::Grid::builder()
        .column_homogeneous(true)
        .halign(gtk4::Align::Center)
        .build();
    sheet.append(&grid);
    (sheet, grid)
}

/// One word's card with its number on a disc.
fn word_cell(i: usize) -> gtk4::Box {
    let cell = gtk4::Box::builder()
        .spacing(style::px(10))
        .width_request(style::px(280))
        .css_classes(["word-cell"])
        .build();
    cell.append(
        &gtk4::Label::builder()
            .label((i + 1).to_string())
            .css_classes(["word-n"])
            .valign(gtk4::Align::Center)
            .build(),
    );
    cell
}

/// The entries for typing a recovery code, laid out like the sheet it was
/// written on: two columns read down, numbered. 12 words by default; a
/// link switches to the recovery words of a paper made before 0.3. Hidden
/// entries are not visible (`Entry::is_visible`), so callers read only the
/// shown ones. Pasting or typing the whole code into one entry spreads it
/// out.
pub(crate) fn word_sheet(t: &Texts) -> (gtk4::Box, Vec<gtk4::Entry>) {
    let (sheet, grid) = sheet(t);
    let mut entries = Vec::with_capacity(LEGACY_WORDS);
    let mut cells = Vec::with_capacity(LEGACY_WORDS);
    for i in 0..LEGACY_WORDS {
        let cell = word_cell(i);
        cell.add_css_class("typed");
        let e = gtk4::Entry::builder()
            .width_chars(11)
            .css_classes(["word-entry"])
            .input_hints(gtk4::InputHints::NO_SPELLCHECK | gtk4::InputHints::LOWERCASE)
            .build();
        // Its name for screen readers (no tooltip over the typing).
        e.update_property(&[gtk4::accessible::Property::Label(
            &t.fill("recovery.confirm.n", &[("n", &(i + 1).to_string())]),
        )]);
        e.set_hexpand(true);
        cell.append(&e);
        cells.push(cell);
        entries.push(e);
    }
    lay_out_words(&grid, &cells, WORDS);
    // "My paper has 15 words" (made before 0.3) and back.
    let switch = gtk4::Button::builder()
        .label(t.t("recovery.legacy.15"))
        .css_classes(["flat", "link"])
        .halign(gtk4::Align::Center)
        .build();
    let to12 = Rc::new(t.t("recovery.legacy.12"));
    let to15 = Rc::new(t.t("recovery.legacy.15"));
    let cells = Rc::new(cells);
    // Show `n` entries and name the other layout on the link.
    let set_count = {
        let (grid, cells, switch) = (grid.clone(), cells.clone(), switch.clone());
        let (to12, to15) = (to12.clone(), to15.clone());
        Rc::new(move |n: usize| {
            lay_out_words(&grid, &cells, n);
            switch.set_label(if n == LEGACY_WORDS { &to12 } else { &to15 });
        })
    };
    let shown = |all: &[gtk4::Entry]| {
        all.iter()
            .filter(|e| WidgetExt::is_visible(*e))
            .count()
            .max(1)
    };
    // Several words in one entry (pasted, or typed with spaces): one per
    // entry from here on. More words than shown (a 15-word paper pasted
    // into the 12-word sheet) switch to the 15-word layout first, so no
    // word lands in a hidden entry.
    for (i, e) in entries.iter().enumerate() {
        let all = entries.clone();
        let set_count = set_count.clone();
        e.connect_changed(move |e| {
            let text = e.text();
            let parts: Vec<&str> = text.split_whitespace().collect();
            if parts.len() < 2 && !text.ends_with(' ') {
                return;
            }
            let parts: Vec<Zeroizing<String>> = parts
                .iter()
                .map(|p| Zeroizing::new(p.to_string()))
                .collect();
            if i + parts.len() > shown(&all) && i + parts.len() <= LEGACY_WORDS {
                set_count(LEGACY_WORDS);
            }
            let visible = shown(&all);
            // The keyboard moves on at once (the next key lands in the next
            // word); the texts are set after this change is done (GTK
            // refuses edits inside it).
            let next = (i + parts.len()).min(visible - 1);
            if let Some(n) = all.get(next) {
                n.grab_focus();
            }
            let (e, all) = (e.clone(), all.clone());
            gtk4::glib::idle_add_local_once(move || {
                if parts.is_empty() {
                    e.set_text("");
                }
                for (k, w) in parts.iter().enumerate().take(visible.saturating_sub(i)) {
                    if let Some(target) = all.get(i + k) {
                        target.set_text(w);
                    }
                }
                if let Some(n) = all.get(next) {
                    n.set_position(-1);
                }
            });
        });
        // Enter goes to the next shown word.
        if let Some(n) = entries.get(i + 1).cloned() {
            e.connect_activate(move |_| {
                if WidgetExt::is_visible(&n) {
                    n.grab_focus();
                }
            });
        }
    }
    {
        let cells = cells.clone();
        switch.connect_clicked(move |_| {
            let legacy = cells.last().is_some_and(|c| !c.is_visible());
            set_count(if legacy { LEGACY_WORDS } else { WORDS });
        });
    }
    sheet.append(&switch);
    (sheet, entries)
}
