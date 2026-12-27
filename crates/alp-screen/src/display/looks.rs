// SPDX-License-Identifier: AGPL-3.0-or-later
//! Settings > Display (demo 0.28): the colour of buttons and switches, the
//! colours of Home and the lock screen, and the person's own photo or
//! folder of photos behind Home.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::colours::{Behind, Colours, Kind, swatch};
use alp_screen::picker_view::{Mode, Page, archive_folders, with_parents};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::export_page::picker::{Picker, Start};
use crate::style::{self, Tone};

/// The page of the picker for the photo.
const PAGE: &str = "home-photo";

pub struct Looks {
    ctx: Ctx,
    rows: Vec<gtk4::Widget>,
    swatches: Vec<(Kind, Vec<gtk4::ToggleButton>)>,
    behind_row: adw::ActionRow,
    colour_btn: gtk4::Button,
    behind: Cell<Behind>,
    /// Buttons are being set from the state, not by the person.
    quiet: Cell<bool>,
    picker: RefCell<Option<Rc<Picker>>>,
}

fn suffix() -> gtk4::Box {
    gtk4::Box::builder()
        .spacing(style::px(8))
        .valign(gtk4::Align::Center)
        .build()
}

impl Looks {
    pub fn new(ctx: &Ctx) -> Rc<Self> {
        let mut rows = Vec::new();
        let mut swatches = Vec::new();
        for k in Kind::ALL {
            let title = ctx.t(k.title());
            let row = crate::icon_row(&title, "alp:sparkle", Tone::Violet);
            if k == Kind::Accent {
                row.set_subtitle(&ctx.t("look.accent.d"));
            }
            let all = suffix();
            let mut buttons: Vec<gtk4::ToggleButton> = Vec::new();
            for (n, name) in k.names().into_iter().enumerate() {
                let b = gtk4::ToggleButton::builder()
                    .css_classes(if k == Kind::Accent {
                        vec!["swatch".to_string(), swatch(k, n)]
                    } else {
                        vec!["swatch".to_string(), "paper".to_string(), swatch(k, n)]
                    })
                    .valign(gtk4::Align::Center)
                    .build();
                if let Some(first) = buttons.first() {
                    b.set_group(Some(first));
                }
                let word = ctx.t(&k.name_key(name));
                style::name(&b, &format!("{title}: {word}"));
                b.set_tooltip_text(Some(&word));
                all.append(&b);
                buttons.push(b);
            }
            row.add_suffix(&all);
            rows.push(row.upcast());
            swatches.push((k, buttons));
        }
        let behind_row = crate::icon_row(&ctx.t("look.behind"), "alp:pics", Tone::Blue);
        let button = |key: &str| {
            gtk4::Button::builder()
                .label(ctx.t(key))
                .valign(gtk4::Align::Center)
                .build()
        };
        let photo = button("look.behind.photo");
        let folder = button("look.behind.folder");
        let colour_btn = button("look.behind.use");
        let all = suffix();
        for b in [&photo, &folder, &colour_btn] {
            all.append(b);
        }
        behind_row.add_suffix(&all);
        rows.push(behind_row.clone().upcast());

        let me = Rc::new(Looks {
            ctx: ctx.clone(),
            rows,
            swatches,
            behind_row,
            colour_btn: colour_btn.clone(),
            behind: Cell::default(),
            quiet: Cell::new(false),
            picker: RefCell::default(),
        });
        for (k, buttons) in &me.swatches {
            for (n, b) in buttons.iter().enumerate() {
                let (w, k) = (Rc::downgrade(&me), *k);
                b.connect_toggled(move |b| {
                    if let Some(me) = w.upgrade()
                        && b.is_active()
                        && !me.quiet.get()
                    {
                        me.choose(k, n);
                    }
                });
            }
        }
        for (b, f) in [
            (&photo, Self::choose_photo as fn(&Rc<Self>)),
            (&folder, Self::choose_folder),
            (&colour_btn, |me| me.set_behind(json!({}), None)),
        ] {
            let w = Rc::downgrade(&me);
            b.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    f(&me);
                }
            });
        }
        me.draw(Colours::DEFAULT, Behind::Colour);
        me
    }

    pub fn rows(&self) -> &[gtk4::Widget] {
        &self.rows
    }

    pub fn update(&self, w: &Value) {
        let has = |f: &str| {
            w["features"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == f))
        };
        for r in &self.rows[..Kind::ALL.len()] {
            r.set_visible(has("colors"));
        }
        self.behind_row
            .set_visible(has("home_photos") && w["archive"]["state"] == "open");
        self.draw(Colours::from_state(w), Behind::from_state(w));
    }

    fn draw(&self, c: Colours, b: Behind) {
        self.quiet.set(true);
        for (k, buttons) in &self.swatches {
            if let Some(x) = buttons.get(c.of(*k)) {
                x.set_active(true);
            }
        }
        self.quiet.set(false);
        self.behind.set(b);
        self.colour_btn.set_visible(b != Behind::Colour);
        self.behind_row.set_subtitle(&match b {
            Behind::Colour => self.ctx.t("look.behind.colour"),
            Behind::Folder { photos, .. } if photos > 1 => self
                .ctx
                .fill("look.behind.many", &[("n", &photos.to_string())]),
            _ => self.ctx.t("look.behind.one"),
        });
    }

    /// At once on the screen, then kept by alpd; if it cannot keep it, the
    /// colour goes back.
    fn choose(self: &Rc<Self>, k: Kind, n: usize) {
        let old = style::colours();
        style::set_colours(old.with(k, n));
        let me = self.clone();
        let mut ask = json!({});
        ask[k.pref()] = k.names()[n].into();
        self.ctx.post("live/prefs", ask, move |r| match r {
            Ok(_) => {
                me.ctx.note.set("");
                // A colour for Home takes the photo away, as in the demo.
                if k == Kind::Home && me.behind.get() != Behind::Colour {
                    me.set_behind(json!({}), None);
                } else {
                    me.ctx.refresh();
                }
            }
            Err(e) => {
                // Only this one, and not when another was chosen since.
                let now = style::colours();
                if now.of(k) == n {
                    let back = now.with(k, old.of(k));
                    style::set_colours(back);
                    me.draw(back, me.behind.get());
                }
                me.ctx.fail(&e);
            }
        });
    }

    /// `dialog`: closed when it worked, and the place for an error.
    fn set_behind(self: &Rc<Self>, ask: Value, dialog: Option<(adw::Dialog, Rc<style::Note>)>) {
        let me = self.clone();
        self.ctx
            .post("live/home/background", ask, move |r| match (r, dialog) {
                (Ok(_), d) => {
                    if let Some((d, _)) = d {
                        d.close();
                    }
                    me.ctx.note.set("");
                    me.ctx.refresh();
                }
                (Err(e), Some((_, note))) => note.say("bad", &me.ctx.err_text(&e)),
                (Err(e), None) => me.ctx.fail(&e),
            });
    }

    fn choose_photo(self: &Rc<Self>) {
        let picker = self
            .picker
            .borrow_mut()
            .get_or_insert_with(|| {
                let (a, b) = (self.ctx.clone(), self.ctx.clone());
                Picker::new(
                    &self.ctx,
                    PAGE,
                    move || a.back_to("display"),
                    move || b.back_to("display"),
                )
            })
            .clone();
        picker.open(Start {
            look: None,
            mode: Mode::Photo,
            source: None,
            from: None,
            folders: Vec::new(),
            to: None,
        });
    }

    /// A window with the archive's folders of photos. alpd names at most
    /// 300, whatever the archive's size.
    fn choose_folder(self: &Rc<Self>) {
        let t = &self.ctx;
        let list = gtk4::ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list"])
            .valign(gtk4::Align::Start)
            .build();
        style::name(&list, &t.t("look.folder.title"));
        let search = gtk4::SearchEntry::builder()
            .placeholder_text(t.t("look.folder.search"))
            .build();
        style::name(&search, &t.t("look.folder.search"));
        let none = style::text(&t.t("look.folder.none"), &["dim-label"], true);
        let wait = gtk4::Spinner::builder().spinning(true).build();
        let looks = gtk4::Stack::builder().vexpand(true).build();
        looks.add_named(&wait, Some("wait"));
        looks.add_named(&none, Some("none"));
        looks.add_named(&style::scroll(&list), Some("list"));
        let note = Rc::new(style::Note::new("bad", ""));
        let inside = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(12))
            .margin_top(style::px(6))
            .margin_bottom(style::px(20))
            .margin_start(style::px(20))
            .margin_end(style::px(20))
            .build();
        inside.append(&style::text(
            &t.t("look.folder.d"),
            &["dim-label", "body"],
            false,
        ));
        inside.append(&search);
        inside.append(&note.root);
        inside.append(&looks);
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&inside));
        let dialog = adw::Dialog::builder()
            .title(t.t("look.folder.title"))
            .content_width(style::px(520))
            .content_height(style::px(560))
            .child(&view)
            .build();
        dialog.add_css_class("alp");
        {
            // Weak: the list and the entry are in one window.
            let s = search.downgrade();
            list.set_filter_func(move |r| {
                let q = s
                    .upgrade()
                    .map(|s| s.text().to_lowercase())
                    .unwrap_or_default();
                let words = r
                    .downcast_ref::<adw::ActionRow>()
                    .map(|r| r.title().to_lowercase())
                    .unwrap_or_default();
                q.split_whitespace().all(|w| words.contains(w))
            });
            let l = list.downgrade();
            search.connect_search_changed(move |_| {
                if let Some(l) = l.upgrade() {
                    l.invalidate_filter();
                }
            });
        }
        let me = self.clone();
        let (d, n, l) = (dialog.clone(), note.clone(), looks.clone());
        let ask = json!({"flat": true, "kind": "photo", "pictures": true, "dirs": true});
        self.ctx.post("live/files/list", ask, move |r| match r {
            Ok(v) => {
                let folders = archive_folders(&with_parents(&Page::read(&v).dirs), &me.ctx.texts);
                l.set_visible_child_name(if folders.is_empty() { "none" } else { "list" });
                for f in folders {
                    let row = crate::icon_row("", "alp:folder", Tone::Warn);
                    // A name is never markup.
                    row.set_use_markup(false);
                    row.set_title(&f.words);
                    row.set_activatable(true);
                    let (me, d, n) = (me.clone(), d.downgrade(), n.clone());
                    row.connect_activated(move |_| {
                        if let Some(d) = d.upgrade() {
                            me.set_behind(json!({"folder": f.path}), Some((d, n.clone())));
                        }
                    });
                    list.append(&row);
                }
            }
            Err(e) => {
                l.set_visible_child_name("none");
                n.say("bad", &me.ctx.err_text(&e));
            }
        });
        dialog.present(Some(&self.behind_row));
        search.grab_focus();
    }
}
