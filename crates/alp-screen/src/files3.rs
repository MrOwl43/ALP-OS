// SPDX-License-Identifier: AGPL-3.0-or-later
//! The 0.3 Files page (S16, demo 0.28 `files`), drawn from the pure model
//! [`alp_screen::files_view`]: the side list, the tool row, the crumbs and
//! the files as icons or as a list. alpd answers in pages; the rows are
//! drawn only while they are in view, so a folder of thousands scrolls
//! like a short one.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use alp_screen::files_view::{
    self, FileItem, FileType, Layout, Place, Query, Shown, Sort, crumbs, folder_key, folder_mark,
};
use alp_screen::import_view::{count, size};
use alp_screen::secret_view::{Moving, Phase, SecretView};
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::export_page::ExportUi;
use crate::import_page::ImportUi;
use crate::secret_page::{self, SecretUi};
use crate::style::{self, Tone};

/// The page's name in the stack.
pub const PAGE: &str = "files3";
/// A picture is read up to this many bytes.
/// A small picture for the grid is read up to this many bytes.
const SMALL_MAX: usize = 4 * 1024 * 1024;
/// Small pictures kept while the page is used.
const SMALL_KEPT: usize = 600;
/// While the list still grows it is asked for again this often.
const GROWS: Duration = Duration::from_secs(3);

/// A row of the page.
#[derive(Clone)]
enum Row {
    /// Its name, the words shown for it, and its small mark.
    Folder(String, String, &'static str),
    File(FileItem),
}

pub struct FilesUi {
    ctx: Ctx,
    import: Rc<ImportUi>,
    export: Rc<ExportUi>,
    secret: Rc<SecretUi>,
    /// The gallery's own button opened the Secret folder's page: its Back
    /// leads to the gallery again (QA 0.3.0 Immich #21).
    from_gallery: Cell<bool>,
    on_gallery: RefCell<Option<Rc<dyn Fn()>>>,
    /// The page shows what is in the open Secret folder.
    inside: Cell<bool>,
    /// What to move into it once it is open: the question for alpd, and
    /// its name for the person.
    to_move: RefCell<Option<(Value, String, bool)>>,
    /// The question that is on the screen.
    asking: RefCell<Option<glib::WeakRef<adw::AlertDialog>>>,
    /// The Secret folder's band, its lines, and "Move this folder".
    band: gtk4::Box,
    band_lines: gtk4::Box,
    band_change: gtk4::Button,
    /// What the page shows and the gallery does not.
    about: gtk4::Box,
    move_folder: gtk4::Button,
    title: gtk4::Label,
    query: RefCell<Query>,
    layout: Cell<Layout>,
    shown: RefCell<Shown>,
    /// Bumped on every new question: a late answer is dropped.
    seq: Cell<u32>,
    /// The menus are being filled, not used.
    filling: Cell<bool>,
    rows: gio::ListStore,
    /// The chosen file (demo 0.29), the line under the files, Preview.
    picked: gtk4::SingleSelection,
    status: gtk4::Label,
    preview: gtk4::Button,
    side: gtk4::Box,
    crumbs: gtk4::Box,
    /// The files, "nothing here", or one file opened.
    main: gtk4::Stack,
    looks: gtk4::Stack,
    icons_btn: gtk4::ToggleButton,
    list_btn: gtk4::ToggleButton,
    sort: gtk4::DropDown,
    kind: gtk4::DropDown,
    format: gtk4::DropDown,
    search: gtk4::SearchEntry,
    nothing: gtk4::Label,
    reading: gtk4::Label,
    more: gtk4::Button,
    note: style::Note,
    view: gtk4::Box,
}

thread_local! {
    /// The grid's small pictures by file key; `None`: there is none.
    static SMALL: RefCell<HashMap<String, Option<gdk::Texture>>> = RefCell::default();
    /// Off inside the Secret folder: its photos are never asked for here.
    static SMALL_ON: Cell<bool> = const { Cell::new(true) };
}

/// The tile's picture for a photo or video (demo 0.28: Files shows the
/// photos, not a sign for them): the drawn sign at once, then the photo's
/// small picture from alpd when it comes.
fn tile_picture(
    ctx: &Ctx,
    key: &Value,
    kind: FileType,
    sign: gtk4::Widget,
    (w, h): (i32, i32),
) -> gtk4::Widget {
    let (w, h) = (style::px(w), style::px(h));
    let frame = gtk4::Box::builder()
        .width_request(w)
        .height_request(h)
        .css_classes(["files-th"])
        .overflow(gtk4::Overflow::Hidden)
        .halign(gtk4::Align::Center)
        .valign(gtk4::Align::Center)
        .build();
    sign.set_hexpand(true);
    sign.set_valign(gtk4::Align::Center);
    frame.append(&sign);
    if !matches!(kind, FileType::Photo | FileType::Video) || key.is_null() || !SMALL_ON.get() {
        return frame.upcast();
    }
    let id = key.to_string();
    let show = move |frame: &gtk4::Box, t: &gdk::Texture| {
        while let Some(c) = frame.first_child() {
            frame.remove(&c);
        }
        let p = gtk4::Picture::for_paintable(t);
        p.set_content_fit(gtk4::ContentFit::Cover);
        p.set_size_request(w, h);
        p.add_css_class("files-thumb");
        p.set_overflow(gtk4::Overflow::Hidden);
        p.set_halign(gtk4::Align::Center);
        p.set_hexpand(true);
        p.set_accessible_role(gtk4::AccessibleRole::Presentation);
        frame.append(&p);
    };
    match SMALL.with_borrow(|m| m.get(&id).cloned()) {
        Some(Some(t)) => show(&frame, &t),
        Some(None) => {}
        None => {
            let (k, f) = (key.clone(), frame.clone());
            ctx.run(
                move |c| c.view_small(None, &k, SMALL_MAX).ok().map(|(_, b)| b),
                move |bytes| {
                    let t = bytes
                        .and_then(|b| gdk::Texture::from_bytes(&glib::Bytes::from_owned(b)).ok());
                    if !SMALL_ON.get() {
                        return;
                    }
                    SMALL.with_borrow_mut(|m| {
                        if m.len() >= SMALL_KEPT {
                            m.clear();
                        }
                        m.insert(id, t.clone());
                    });
                    // Shown only while the tile is still on the page.
                    if let Some(t) = t
                        && f.root().is_some()
                    {
                        show(&f, &t);
                    }
                },
            );
        }
    }
    frame.upcast()
}

pub(crate) fn icon_of(kind: FileType) -> (&'static str, Tone) {
    match kind {
        FileType::Photo => ("pics", Tone::Blue),
        FileType::Video => ("film", Tone::Blue),
        FileType::Document => ("doc", Tone::Blue),
        FileType::Other => ("tag", Tone::Violet),
    }
}

fn place_icon(p: &Place) -> (&'static str, Tone) {
    if !p.label_is_key {
        let l = p.label.to_lowercase();
        let phone = ["iphone", "pixel", "galaxy", "phone", "samsung", "xiaomi"];
        return if phone.iter().any(|w| l.contains(w)) {
            ("phone", Tone::Bad)
        } else {
            ("pics", Tone::Blue)
        };
    }
    match FileType::ALL.iter().find(|k| k.label_key() == p.label) {
        Some(k) => icon_of(*k),
        None => ("folder", Tone::Warn),
    }
}

fn clear(b: &gtk4::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn col(space: i32) -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(space))
        .build()
}

/// A row's icon. Drawn once for all rows: thousands go by while scrolling.
pub(crate) fn drawn(id: &'static str, px: i32, tone: Tone) -> gtk4::Image {
    type Drawn = HashMap<(&'static str, i32, bool), Option<gdk::Paintable>>;
    thread_local! {
        static DRAWN: RefCell<Drawn> = RefCell::default();
    }
    let size = style::px(px);
    let p = DRAWN.with(|d| {
        d.borrow_mut()
            .entry((id, size, style::look() == style::Look::Dark))
            .or_insert_with(|| style::glyph(&format!("alp:{id}"), tone, px).paintable())
            .clone()
    });
    let i = gtk4::Image::builder()
        .pixel_size(size)
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .build();
    i.set_paintable(p.as_ref());
    i
}

/// A folder with the small mark of what it holds, as in the demo: a light
/// folder with a dark mark on dark, the other way round on light.
fn folder(mark: &'static str, px: i32) -> gtk4::Widget {
    type Marks = HashMap<(&'static str, i32, bool), Option<gdk::Texture>>;
    thread_local! {
        static MARKS: RefCell<Marks> = RefCell::default();
    }
    let dark = style::look() == style::Look::Dark;
    let (paper, ink) = if dark {
        ("#ffffff", "#000000")
    } else {
        ("#000000", "#ffffff")
    };
    let icon = |id: &'static str, px: i32, ink: &str, paper: &str| {
        let size = style::px(px);
        let p = MARKS.with(|m| {
            m.borrow_mut()
                .entry((id, size, dark))
                .or_insert_with(|| style::two_colour_icon(id, px, ink, paper))
                .clone()
        });
        let i = gtk4::Image::builder()
            .pixel_size(size)
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Center)
            .build();
        i.set_paintable(p.as_ref());
        i
    };
    let small = icon(mark, px * 46 / 100, ink, paper);
    small.set_margin_top(style::px(px) * 22 / 100);
    let o = gtk4::Overlay::new();
    o.set_child(Some(&icon("folder", px, paper, ink)));
    o.add_overlay(&small);
    o.set_halign(gtk4::Align::Center);
    o.upcast()
}

/// One line of text that never makes the page wider.
fn line(words: &str, classes: &[&str], width: i32) -> gtk4::Label {
    gtk4::Label::builder()
        .label(words)
        .css_classes(classes.to_vec())
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .width_request(style::px(width))
        .build()
}

fn row_of(item: &glib::Object) -> Option<Row> {
    let i = item.downcast_ref::<gtk4::ListItem>()?.item()?;
    let b = i.downcast_ref::<glib::BoxedAnyObject>()?;
    Some(b.borrow::<Row>().clone())
}

fn set_child(item: &glib::Object, w: Option<&gtk4::Widget>, words: &str) {
    if let Some(i) = item.downcast_ref::<gtk4::ListItem>() {
        i.set_child(w);
        i.set_accessible_label(words);
    }
}

fn menu(t: &Ctx, name: &str, words: &[String]) -> gtk4::DropDown {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let d = gtk4::DropDown::from_strings(&words);
    style::name(&d, &t.t(name));
    d
}

impl FilesUi {
    pub fn new(ctx: &Ctx, on_back: impl Fn() + 'static) -> Rc<Self> {
        Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let go = |f: fn(&Rc<Self>)| {
                let w = weak.clone();
                move || {
                    if let Some(me) = w.upgrade() {
                        f(&me);
                    }
                }
            };
            let import = {
                let w = weak.clone();
                ImportUi::new(ctx, go(|me| me.back_here()), move |at, secret| {
                    if let Some(me) = w.upgrade() {
                        me.show_import(&at, secret);
                    }
                })
            };

            let export = ExportUi::new(ctx, go(|me| me.back_here()));
            let secret = SecretUi::new(
                ctx,
                go(|me| {
                    let to = me.on_gallery.borrow().clone();
                    match to {
                        Some(f) if me.from_gallery.replace(false) => f(),
                        _ => me.open(),
                    }
                }),
                go(|me| me.enter_secret()),
            );

            // The tool row.
            let toggle = |key: &str| {
                let b = gtk4::ToggleButton::builder().label(ctx.t(key)).build();
                b.add_css_class("flat");
                b.add_css_class("files-tool");
                b
            };
            let icons_btn = toggle("files3.icons");
            let list_btn = toggle("files3.list");
            list_btn.set_group(Some(&icons_btn));
            icons_btn.set_active(true);
            let sort = menu(ctx, "files3.sort", &Sort::ALL.map(|s| ctx.t(s.label_key())));
            let mut kinds = vec![ctx.t("files3.types.all")];
            kinds.extend(FileType::ALL.map(|k| ctx.t(k.label_key())));
            let kind = menu(ctx, "files3.types", &kinds);
            let format = menu(ctx, "files3.formats", &[ctx.t("files3.formats.all")]);
            let search = gtk4::SearchEntry::builder()
                .placeholder_text(ctx.t("files3.search"))
                .hexpand(true)
                .search_delay(400)
                .build();
            style::name(&search, &ctx.t("files3.search"));
            let transfer = |icon: &str, key: &str| {
                let b = gtk4::Box::builder().spacing(style::px(6)).build();
                b.append(&style::glyph(&format!("alp:{icon}"), Tone::Grey, 16));
                b.append(&gtk4::Label::new(Some(&ctx.t(key))));
                gtk4::Button::builder()
                    .child(&b)
                    .css_classes(["flat", "files-tool"])
                    .build()
            };
            let get = transfer("imp", "files3.import");
            let put = transfer("up", "files3.export");
            let tools = gtk4::Box::builder()
                .spacing(style::px(6))
                .css_classes(["files-tools"])
                .build();
            style::wrap(&tools, 6);
            let transfers = gtk4::Box::builder()
                .spacing(style::px(6))
                .halign(gtk4::Align::End)
                .build();
            transfers.append(&get);
            transfers.append(&put);
            for w in [
                icons_btn.upcast_ref::<gtk4::Widget>(),
                list_btn.upcast_ref(),
                sort.upcast_ref(),
                kind.upcast_ref(),
                format.upcast_ref(),
                search.upcast_ref(),
            ] {
                w.set_valign(gtk4::Align::Center);
                tools.append(w);
            }

            // The files, two looks over the same rows.
            let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
            // One file chosen at a time, kept between the two looks (demo
            // 0.29, as in a Mac's Finder): a click chooses, a double click
            // or Enter opens, Space shows the large preview.
            let picked = gtk4::SingleSelection::builder()
                .model(&rows)
                .autoselect(false)
                .can_unselect(true)
                .build();
            let grid = {
                let f = gtk4::SignalListItemFactory::new();
                let t = ctx.texts.clone();
                let c = ctx.clone();
                f.connect_bind(move |_, i| {
                    let Some(r) = row_of(i) else { return };
                    let (icon, name) = match &r {
                        Row::Folder(_, words, mark) => {
                            let f = gtk4::Box::builder()
                                .width_request(style::px(132))
                                .height_request(style::px(92))
                                .build();
                            let m = folder(mark, 58);
                            m.set_hexpand(true);
                            m.set_valign(gtk4::Align::Center);
                            f.append(&m);
                            (f.upcast(), words.clone())
                        }
                        Row::File(x) => {
                            let (id, color) = icon_of(x.kind);
                            let sign = drawn(id, 44, color).upcast();
                            let p = tile_picture(&c, &x.key, x.kind, sign, (132, 92));
                            (p, x.name.clone())
                        }
                    };
                    let b = col(6);
                    b.append(&icon);
                    let l = gtk4::Label::builder()
                        .label(&name)
                        .wrap(true)
                        .wrap_mode(gtk4::pango::WrapMode::WordChar)
                        .lines(2)
                        .ellipsize(gtk4::pango::EllipsizeMode::End)
                        .justify(gtk4::Justification::Center)
                        .width_chars(12)
                        .max_width_chars(14)
                        .build();
                    b.append(&l);
                    set_child(i, Some(b.upcast_ref()), &spoken(&t, &r));
                });
                f.connect_unbind(|_, i| set_child(i, None, ""));
                gtk4::GridView::builder()
                    .model(&picked)
                    .factory(&f)
                    .min_columns(3)
                    .max_columns(5)
                    .single_click_activate(false)
                    .tab_behavior(gtk4::ListTabBehavior::Item)
                    .css_classes(["files-grid"])
                    .build()
            };
            let list = {
                let f = gtk4::SignalListItemFactory::new();
                let t = ctx.texts.clone();
                let c = ctx.clone();
                f.connect_bind(move |_, i| {
                    let Some(r) = row_of(i) else { return };
                    let b = gtk4::Box::builder().spacing(style::px(10)).build();
                    let (icon, name, kind, day, bytes) = match &r {
                        Row::Folder(_, words, mark) => (
                            folder(mark, 28),
                            words.clone(),
                            "files3.kind.folder",
                            String::new(),
                            String::new(),
                        ),
                        Row::File(x) => {
                            let (id, color) = icon_of(x.kind);
                            let bytes = (x.size_bytes > 0).then(|| size(x.size_bytes));
                            let sign = drawn(id, 22, color).upcast();
                            (
                                tile_picture(&c, &x.key, x.kind, sign, (44, 30)),
                                x.name.clone(),
                                x.kind.one_key(),
                                x.day.clone(),
                                bytes.unwrap_or_default(),
                            )
                        }
                    };
                    b.append(&icon);
                    let n = line(&name, &[], 120);
                    n.set_hexpand(true);
                    b.append(&n);
                    b.append(&line(&t.t(kind), &["dim-label"], 90));
                    b.append(&line(&day, &["dim-label"], 100));
                    b.append(&line(&bytes, &["dim-label"], 80));
                    set_child(i, Some(b.upcast_ref()), &spoken(&t, &r));
                });
                f.connect_unbind(|_, i| set_child(i, None, ""));
                gtk4::ListView::builder()
                    .model(&picked)
                    .factory(&f)
                    .single_click_activate(false)
                    .tab_behavior(gtk4::ListTabBehavior::Item)
                    .show_separators(true)
                    .css_classes(["files-list"])
                    .build()
            };
            let looks = gtk4::Stack::builder().vhomogeneous(false).build();
            for (view, name) in [
                (grid.upcast_ref::<gtk4::Widget>(), "icons"),
                (list.upcast_ref(), "list"),
            ] {
                let s = style::scroll(view);
                // As high as the files need: the note stands right under
                // them, and at the bottom when they fill the page.
                s.set_propagate_natural_height(true);
                s.set_vexpand(false);
                looks.add_named(&s, Some(name));
            }
            for (view, at) in [
                (grid.upcast_ref::<gtk4::Widget>(), "grid"),
                (list.upcast_ref::<gtk4::Widget>(), "list"),
            ] {
                let w = weak.clone();
                let press = move |n: u32| {
                    if let Some(me) = w.upgrade() {
                        me.press(n);
                    }
                };
                let w = weak.clone();
                let keys = gtk4::EventControllerKey::new();
                keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
                keys.connect_key_pressed(move |_, key, _, mods| {
                    if key == gdk::Key::space
                        && mods.is_empty()
                        && let Some(me) = w.upgrade()
                        && me.preview_picked()
                    {
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                });
                view.add_controller(keys);
                match at {
                    "grid" => {
                        if let Some(g) = view.downcast_ref::<gtk4::GridView>() {
                            g.connect_activate(move |_, n| press(n));
                        }
                    }
                    _ => {
                        if let Some(l) = view.downcast_ref::<gtk4::ListView>() {
                            l.connect_activate(move |_, n| press(n));
                        }
                    }
                }
            }
            let status = gtk4::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk4::pango::EllipsizeMode::Middle)
                .css_classes(["dim-label", "files-status"])
                .build();
            let preview = gtk4::Button::builder()
                .label(ctx.t("files3.preview"))
                .tooltip_text(ctx.t("files3.preview.tip"))
                .css_classes(["flat", "files-tool"])
                .sensitive(false)
                .build();
            let status_row = gtk4::Box::builder().spacing(style::px(10)).build();
            status_row.append(&status);
            status_row.append(&preview);
            let nothing = style::text("", &["dim-label"], true);
            nothing.set_vexpand(true);
            let view = col(10);
            let main = gtk4::Stack::builder()
                .vhomogeneous(false)
                .vexpand(true)
                .build();
            main.add_named(&looks, Some("files"));
            main.add_named(&nothing, Some("nothing"));
            main.add_named(&style::scroll(&view), Some("view"));
            main.set_vexpand(false);
            main.connect_visible_child_name_notify(|m| {
                m.set_vexpand(m.visible_child_name().as_deref() != Some("files"));
            });

            let note = style::Note::new("bad", "");
            let reading = style::text("", &["dim-label"], false);
            reading.set_visible(false);
            let more = gtk4::Button::builder()
                .halign(gtk4::Align::Center)
                .css_classes(["flat", "files-tool"])
                .visible(false)
                .build();
            let crumbs = gtk4::Box::builder().spacing(style::px(2)).build();
            let title = style::text(&ctx.t("files3.title"), &["title-2"], false);
            // Only while the Secret folder shows.
            let band = col(8);
            band.add_css_class("secret-band");
            band.set_visible(false);
            band.append(&secret_page::tape());
            let band_row = gtk4::Box::builder().spacing(style::px(8)).build();
            let words = line(&ctx.t("secret.band"), &[], 0);
            words.set_hexpand(true);
            band_row.append(&words);
            let flat = |key: &str| {
                gtk4::Button::builder()
                    .label(ctx.t(key))
                    .css_classes(["flat", "files-tool"])
                    .valign(gtk4::Align::Center)
                    .build()
            };
            let band_change = flat("secret.change");
            let band_lock = flat("secret.lock");
            for b in [&band_change, &band_lock] {
                band_row.append(b);
            }
            band.append(&band_row);
            let band_lines = col(6);
            band.append(&band_lines);
            {
                let s = secret.clone();
                band_change.connect_clicked(move |_| s.open_change());
                let f = go(|me| me.lock_secret());
                band_lock.connect_clicked(move |_| f());
            }
            let move_folder = flat("secret.move.folder");
            move_folder.set_halign(gtk4::Align::End);
            move_folder.set_visible(false);
            let crumb_row = gtk4::Box::builder().spacing(style::px(8)).build();
            crumbs.set_hexpand(true);
            crumb_row.append(&crumbs);
            crumb_row.append(&move_folder);
            let about = gtk4::Box::builder().css_classes(["files-note"]).build();
            let words = style::text(&ctx.t("files3.note"), &[], false);
            words.set_hexpand(true);
            words.set_max_width_chars(-1);
            about.append(&words);
            let right = col(8);
            right.set_hexpand(true);
            for w in [
                title.upcast_ref::<gtk4::Widget>(),
                band.upcast_ref(),
                tools.upcast_ref(),
                transfers.upcast_ref(),
                crumb_row.upcast_ref(),
                note.root.upcast_ref(),
                reading.upcast_ref(),
                main.upcast_ref(),
                more.upcast_ref(),
                status_row.upcast_ref(),
                about.upcast_ref(),
            ] {
                right.append(w);
            }
            let side = col(2);
            side.set_width_request(style::px(190));
            let side_scroll = style::scroll(&side);
            side_scroll.set_width_request(style::px(190));
            side_scroll.set_hexpand(false);
            let both = gtk4::Box::builder()
                .spacing(style::px(14))
                .vexpand(true)
                .build();
            both.append(&side_scroll);
            both.append(&right);
            let done = style::button(
                "go-next-symbolic",
                &ctx.t("files3.done"),
                &["suggested-action", "pill"],
            );
            done.connect_clicked(move |_| on_back());
            let inside = col(12);
            inside.append(&both);
            let page = gtk4::Box::builder()
                .orientation(gtk4::Orientation::Vertical)
                .build();
            let window = style::window(&inside, 960);
            window.set_margin_top(style::px(18));
            window.set_margin_bottom(style::px(18));
            page.append(&window);
            page.append(&style::foot_bar(done.upcast_ref()));
            ctx.stack.add_named(&page, Some(PAGE));

            // What the tools do.
            {
                let f = go(|me| me.import.open(me.inside.get()));
                get.connect_clicked(move |_| f());
                let f = go(|me| {
                    let q = me.query.borrow().clone();
                    me.export.open(&q.path, q.kind, &q.search, me.inside.get());
                });
                put.connect_clicked(move |_| f());
                let w = weak.clone();
                icons_btn.connect_toggled(move |b| {
                    if let Some(me) = w.upgrade() {
                        me.set_layout(if b.is_active() {
                            Layout::Icons
                        } else {
                            Layout::List
                        });
                    }
                });
                for d in [&sort, &kind, &format] {
                    let w = weak.clone();
                    d.connect_selected_notify(move |_| {
                        if let Some(me) = w.upgrade() {
                            me.menus_changed();
                        }
                    });
                }
                let w = weak.clone();
                search.connect_search_changed(move |s| {
                    if let Some(me) = w.upgrade()
                        && !me.filling.get()
                        && me.query.borrow().search != s.text().as_str()
                    {
                        me.query.borrow_mut().search = s.text().to_string();
                        me.load(true);
                    }
                });
                let f = go(|me| me.ask_move_folder());
                move_folder.connect_clicked(move |_| f());
                let f = go(|me| me.load(false));
                more.connect_clicked(move |_| f());
                let f = go(|me| {
                    me.preview_picked();
                });
                preview.connect_clicked(move |_| f());
                let w = weak.clone();
                picked.connect_selected_notify(move |_| {
                    if let Some(me) = w.upgrade() {
                        me.draw_status();
                    }
                });
            }
            FilesUi {
                ctx: ctx.clone(),
                import,
                export,
                secret,
                from_gallery: Cell::new(false),
                on_gallery: RefCell::new(None),
                inside: Cell::new(false),
                to_move: RefCell::new(None),
                asking: RefCell::new(None),
                band,
                band_lines,
                band_change,
                about,
                move_folder,
                title,
                query: RefCell::default(),
                layout: Cell::default(),
                shown: RefCell::default(),
                seq: Cell::new(0),
                filling: Cell::new(false),
                rows,
                picked,
                status,
                preview,
                side,
                crumbs,
                main,
                looks,
                icons_btn,
                list_btn,
                sort,
                kind,
                format,
                search,
                nothing,
                reading,
                more,
                note,
                view,
            }
        })
    }

    /// The archive's files (Home, and Back from a page of ours).
    pub fn open(self: &Rc<Self>) {
        self.leave_secret();
        self.ctx.stack.set_visible_child_name(PAGE);
        self.load(true);
    }

    /// The Secret folder, from Files.
    pub fn open_secret(&self) {
        self.from_gallery.set(false);
        self.secret.set_back("import3.back");
        self.to_move.take();
        self.secret.open();
    }

    /// The Secret folder, from the gallery's own button: Back returns there.
    pub fn open_secret_from_gallery(&self) {
        self.open_secret();
        if self.on_gallery.borrow().is_some() {
            self.from_gallery.set(true);
            self.secret.set_back("secret.back.gallery");
        }
    }

    /// How to open the gallery again.
    pub fn set_on_gallery(&self, f: impl Fn() + 'static) {
        self.on_gallery.replace(Some(Rc::new(f)));
    }

    /// Back from Import or Export: to where the person came from.
    fn back_here(self: &Rc<Self>) {
        if self.inside.get() {
            self.enter_secret();
        } else {
            self.open();
        }
    }

    fn show_import(self: &Rc<Self>, at: &[String], secret: bool) {
        if !secret {
            self.leave_secret();
            return self.open_folder(at);
        }
        if self.secret.view().phase == Phase::Open {
            self.enter_secret();
            self.open_folder(at);
        } else {
            self.secret.open();
        }
    }

    /// The Secret folder is open: its files, or first the move that waited
    /// for it.
    fn enter_secret(self: &Rc<Self>) {
        self.ctx.stack.set_visible_child_name(PAGE);
        let waits = self.to_move.take();
        if let Some((ask, name, folder)) = waits {
            self.load(true);
            return self.ask_move(ask, &name, folder);
        }
        if !self.inside.replace(true) {
            SMALL_ON.set(false);
            self.wipe();
        }
        self.dress();
        self.load(true);
    }

    /// Nothing of the Secret folder stays on the page.
    fn leave_secret(self: &Rc<Self>) {
        if self.inside.replace(false) {
            SMALL_ON.set(true);
            // A question that names one of its files.
            let asking = self.asking.borrow_mut().take();
            if let Some(d) = asking.and_then(|d| d.upgrade()) {
                d.force_close();
            }
            self.wipe();
            self.dress();
        }
    }

    fn wipe(&self) {
        self.seq.set(self.seq.get() + 1);
        self.rows.remove_all();
        self.shown.replace(Shown::default());
        self.query.borrow_mut().open(&[]);
        clear(&self.view);
        clear(&self.crumbs);
        clear(&self.band_lines);
        self.note.set("");
    }

    /// The page's title and band for where it is.
    fn dress(self: &Rc<Self>) {
        let inside = self.inside.get();
        let v = self.secret.view();
        self.band.set_visible(inside);
        self.about.set_visible(!inside);
        self.title.set_label(&self.ctx.t(if inside {
            "secret.title"
        } else {
            "files3.title"
        }));
        if inside {
            self.draw_band(&v);
        }
    }

    fn lock_secret(self: &Rc<Self>) {
        self.leave_secret();
        let me = self.clone();
        self.ctx
            .post("live/secret/lock", json!({"stop": false}), move |r| {
                me.ctx.refresh();
                if let Err(e) = r {
                    me.note.say("bad", &me.ctx.err_text(&e));
                }
            });
        self.load(true);
    }

    /// The move and the photos that came back, in the band.
    fn draw_band(self: &Rc<Self>, v: &SecretView) {
        clear(&self.band_lines);
        self.band_change.set_visible(v.look_only.is_none());
        let add = |words: &str, act: Option<(&str, &'static str)>| {
            let b = gtk4::Box::builder().spacing(style::px(8)).build();
            let l = style::text(words, &[], false);
            l.set_hexpand(true);
            b.append(&l);
            if let Some((key, path)) = act {
                let go = gtk4::Button::builder()
                    .label(self.ctx.t(key))
                    .css_classes(["flat", "files-tool"])
                    .valign(gtk4::Align::Center)
                    .build();
                let me = self.clone();
                go.connect_clicked(move |b| {
                    let (me2, b) = (me.clone(), b.clone());
                    let send = move || {
                        b.set_sensitive(false);
                        let me3 = me2.clone();
                        me2.ctx.post(path, json!({}), move |r| {
                            me3.ctx.refresh();
                            if let Err(e) = r {
                                me3.note.say("bad", &me3.ctx.err_text(&e));
                            }
                        });
                    };
                    if path == "live/secret/returned/delete" {
                        let t = &me.ctx.texts;
                        me.confirm(
                            &t.t("secret.returned.ask"),
                            &t.t("secret.returned.sub"),
                            "secret.returned.go",
                            send,
                        );
                    } else {
                        send();
                    }
                });
                b.append(&go);
            }
            self.band_lines.append(&b);
        };
        if let Some(k) = v.look_only {
            add(&self.ctx.t(k), None);
        }
        if let Some(words) = v.move_line(&self.ctx.texts) {
            let act = match &v.moving {
                Some(Moving::Running { .. }) => Some(("import3.stop", "live/secret/move/stop")),
                // Stopped by the person: there is nothing to go on with.
                Some(Moving::Stopped { key, .. }) if key != "secret.move_stopped" => {
                    Some(("secret.move.again", "live/secret/move/go-on"))
                }
                _ => None,
            };
            add(&words, act);
        }
        if v.returned > 0 {
            add(
                &count(&self.ctx.texts, "secret.returned", v.returned),
                Some(("secret.returned.go", "live/secret/returned/delete")),
            );
        }
        self.band_lines
            .set_visible(self.band_lines.first_child().is_some());
    }

    fn ask_move_folder(self: &Rc<Self>) {
        let q = self.query.borrow().clone();
        let name = if q.search.trim().is_empty() {
            q.path
                .last()
                .cloned()
                .or_else(|| q.format.as_ref().map(|f| f.to_uppercase()))
                .or_else(|| q.kind.map(|k| self.ctx.t(k.label_key())))
                .unwrap_or_default()
        } else {
            q.search.trim().to_string()
        };
        self.want_move(q.ask(0), name, true);
    }

    /// Opens the Secret folder first when it is not open.
    fn want_move(self: &Rc<Self>, ask: Value, name: String, folder: bool) {
        if self.secret.view().phase == Phase::Open {
            self.ask_move(ask, &name, folder);
        } else {
            self.to_move.replace(Some((ask, name, folder)));
            self.secret.open();
        }
    }

    /// First how many files that are: more than the one that was chosen can
    /// belong to it.
    fn ask_move(self: &Rc<Self>, ask: Value, name: &str, folder: bool) {
        let (me, name) = (self.clone(), name.to_string());
        self.ctx
            .post("live/secret/move/find", ask.clone(), move |r| match r {
                Ok(v) => me.ask_move_of(ask, &name, folder, v["files"].as_u64().unwrap_or(0)),
                Err(e) => me.note.say("bad", &me.ctx.err_text(&e)),
            });
    }

    fn ask_move_of(self: &Rc<Self>, ask: Value, name: &str, folder: bool, files: u64) {
        let t = &self.ctx.texts;
        let title = t.fill(
            if folder {
                "secret.move.ask.folder"
            } else {
                "secret.move.ask"
            },
            &[("name", name)],
        );
        let mut body = t.t("secret.move.sub");
        if files > 1 {
            body = format!(
                "{} {body}",
                t.fill(
                    if folder {
                        "secret.move.count"
                    } else {
                        "secret.move.with"
                    },
                    &[("n", &files.to_string())]
                )
            );
        }
        if self.secret.view().encrypted {
            body = format!("{body}\n\n{}", t.t("secret.move.sub.lists"));
        } else {
            body = format!("{body}\n\n{}", t.t("secret.move.sub.plain"));
        }
        let me = self.clone();
        self.confirm(&title, &body, "secret.move.go", move || {
            let me2 = me.clone();
            me.ctx.post("live/secret/move", ask.clone(), move |r| {
                me2.ctx.refresh();
                match r {
                    Ok(_) => me2.enter_secret(),
                    Err(e) => me2.note.say("bad", &me2.ctx.err_text(&e)),
                }
            });
        });
    }

    /// A question that starts on "no".
    fn confirm(&self, title: &str, body: &str, yes: &str, go: impl Fn() + 'static) {
        let d = adw::AlertDialog::new(Some(title), Some(body));
        d.add_responses(&[
            ("cancel", &self.ctx.t("common.cancel")),
            ("go", &self.ctx.t(yes)),
        ]);
        d.set_response_appearance("go", adw::ResponseAppearance::Destructive);
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        d.connect_response(None, move |_, r| {
            if r == "go" {
                go();
            }
        });
        d.present(Some(&self.ctx.stack));
        self.asking.replace(Some(d.downgrade()));
    }

    fn open_folder(self: &Rc<Self>, path: &[String]) {
        self.query.borrow_mut().open(path);
        self.ctx.stack.set_visible_child_name(PAGE);
        self.load(true);
    }

    /// alpd's state changed (every few seconds).
    pub fn update(self: &Rc<Self>, state: &Value) {
        self.import.update(state);
        self.export.update(state);
        let old = self.secret.view();
        self.secret.update(state);
        let v = self.secret.view();
        if self.inside.get() && v.phase != Phase::Open {
            // Locked meanwhile: nothing of it stays to be seen.
            self.leave_secret();
            // Export names its devices too.
            if matches!(
                self.ctx.stack.visible_child_name().as_deref(),
                Some(PAGE | crate::export_page::PAGE)
            ) {
                self.secret.open();
            }
            return;
        }
        if self.inside.get() && v != old {
            self.dress();
            let moves = |v: &SecretView| matches!(v.moving, Some(Moving::Running { .. }));
            if moves(&old) && !moves(&v) && self.looking_at_files() {
                self.load(true);
            }
        }
    }

    /// The rows are what shows, not one file and not another page.
    fn looking_at_files(&self) -> bool {
        self.ctx.stack.visible_child_name().as_deref() == Some(PAGE)
            && self.main.visible_child_name().as_deref() != Some("view")
    }

    fn set_layout(&self, l: Layout) {
        self.layout.set(l);
        self.looks.set_visible_child_name(match l {
            Layout::Icons => "icons",
            Layout::List => "list",
        });
        self.icons_btn.set_active(l == Layout::Icons);
        self.list_btn.set_active(l == Layout::List);
    }

    fn menus_changed(self: &Rc<Self>) {
        if self.filling.get() {
            return;
        }
        {
            let mut q = self.query.borrow_mut();
            q.sort = Sort::ALL
                .get(self.sort.selected() as usize)
                .copied()
                .unwrap_or_default();
            let after = |d: &gtk4::DropDown| (d.selected() as usize).checked_sub(1);
            q.kind = after(&self.kind).and_then(|n| FileType::ALL.get(n).copied());
            q.format =
                after(&self.format).and_then(|n| self.shown.borrow().formats.get(n).cloned());
        }
        self.load(true);
    }

    /// Ask alpd: the open folder from its start, or its next rows.
    fn load(self: &Rc<Self>, from_start: bool) {
        let my = self.seq.get() + 1;
        self.seq.set(my);
        let offset = if from_start {
            0
        } else {
            self.shown.borrow().next
        };
        let ask = self.query.borrow().ask(offset);
        self.more.set_sensitive(false);
        let me = self.clone();
        let path = if self.inside.get() {
            "live/secret/list"
        } else {
            "live/files/list"
        };
        self.ctx.post(path, ask, move |r| {
            if me.seq.get() != my {
                return;
            }
            me.more.set_sensitive(true);
            match r {
                Ok(v) => {
                    me.note.set("");
                    let page = Shown::read(&v);
                    let old = me.shown.borrow().clone();
                    if from_start {
                        me.shown.replace(page);
                    } else {
                        me.shown.borrow_mut().add(page);
                    }
                    me.draw(&old, from_start);
                    if me.shown.borrow().reading.is_some() {
                        me.again(my);
                    }
                }
                Err(e) => me.note.say("bad", &me.ctx.err_text(&e)),
            }
        });
    }

    /// The list still grows: ask again in a while, if nothing else was.
    fn again(self: &Rc<Self>, my: u32) {
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(GROWS, move || {
            if let Some(me) = w.upgrade()
                && me.seq.get() == my
                && me.looking_at_files()
            {
                me.load(true);
            }
        });
    }

    fn draw(self: &Rc<Self>, old: &Shown, from_start: bool) {
        let t = &self.ctx.texts;
        let q = self.query.borrow().clone();
        let s = self.shown.borrow().clone();
        self.draw_menus(&q, &s);
        self.draw_side(&q, &s);
        self.draw_crumbs(&q);
        // The same files again (while the list grows): nothing moves.
        let kept = if from_start { 0 } else { old.files.len() };
        if !from_start
            || s.folders != old.folders
            || s.files != old.files
            || self.rows.n_items() == 0
        {
            if from_start {
                self.picked.set_selected(gtk4::INVALID_LIST_POSITION);
                self.rows.remove_all();
                for f in &s.folders {
                    let words = folder_key(&q, f).map_or_else(|| f.clone(), |k| t.t(k));
                    let mark = folder_mark(&q.path, f);
                    self.rows.append(&glib::BoxedAnyObject::new(Row::Folder(
                        f.clone(),
                        words,
                        mark,
                    )));
                }
            }
            let new: Vec<glib::BoxedAnyObject> = s.files[kept.min(s.files.len())..]
                .iter()
                .map(|f| glib::BoxedAnyObject::new(Row::File(f.clone())))
                .collect();
            self.rows.extend_from_slice(&new);
        }
        self.reading.set_visible(s.reading.is_some());
        if let Some(n) = s.reading {
            self.reading
                .set_label(&t.fill("files3.reading", &[("n", &n.to_string())]));
        }
        let left = s.all.saturating_sub(s.files.len() as u64);
        self.more.set_visible(s.more && left > 0);
        self.more
            .set_label(&t.fill("files3.more", &[("n", &left.to_string())]));
        let asked = !q.search.trim().is_empty()
            || q.kind.is_some()
            || q.format.is_some()
            || q.device.is_some();
        let part = !q.path.is_empty() || asked;
        self.move_folder
            .set_visible(!self.inside.get() && part && !s.empty());
        self.nothing.set_label(&t.t(if asked {
            "files3.nothing"
        } else if self.inside.get() {
            "secret.empty"
        } else {
            "files3.none"
        }));
        self.main
            .set_visible_child_name(if s.empty() { "nothing" } else { "files" });
        clear(&self.view);
        self.draw_status();
    }

    /// The row at `n`.
    fn row(&self, n: u32) -> Option<Row> {
        self.rows
            .item(n)
            .and_downcast::<glib::BoxedAnyObject>()
            .map(|b| b.borrow::<Row>().clone())
    }

    /// "13 items · DSC_8811.jpg selected · Press Space to preview".
    fn draw_status(&self) {
        let t = &self.ctx.texts;
        let n = self.rows.n_items();
        let mut words = if n == 1 {
            t.t("files3.status.one")
        } else {
            t.fill("files3.status", &[("n", &n.to_string())])
        };
        let chosen = self.row(self.picked.selected());
        let any_file = (0..n).any(|i| matches!(self.row(i), Some(Row::File(_))));
        match &chosen {
            Some(Row::File(f)) => {
                words.push_str(" · ");
                words.push_str(&t.fill("files3.status.sel", &[("name", &f.name)]));
            }
            Some(Row::Folder(_, name, _)) => {
                words.push_str(" · ");
                words.push_str(&t.fill("files3.status.folder", &[("name", name)]));
            }
            None if any_file => {
                words.push_str(" · ");
                words.push_str(&t.t("files3.status.pick"));
            }
            None => {}
        }
        self.status.set_label(&words);
        self.status.set_visible(n > 0);
        self.preview.set_visible(n > 0);
        self.preview
            .set_sensitive(matches!(chosen, Some(Row::File(_))));
    }

    /// Space or Preview: the chosen file large. `false`: none is chosen.
    fn preview_picked(self: &Rc<Self>) -> bool {
        let n = self.picked.selected();
        match self.row(n) {
            Some(Row::File(_)) => {
                self.quick_look(n);
                true
            }
            _ => false,
        }
    }

    /// The large preview of row `n`, with the page's other files beside it.
    fn quick_look(self: &Rc<Self>, n: u32) {
        let mut files = Vec::new();
        let mut at_row = Vec::new();
        let mut at = None;
        for i in 0..self.rows.n_items() {
            if let Some(Row::File(f)) = self.row(i) {
                if i == n {
                    at = Some(files.len());
                }
                files.push(f);
                at_row.push(i);
            }
        }
        let Some(at) = at else { return };
        self.picked.set_selected(n);
        let inside = self.inside.get();
        let act = if inside {
            (self.secret.view().look_only.is_none()).then_some("secret.remove")
        } else {
            Some("secret.move")
        };
        let parent: gtk4::Widget = self.looks.clone().upcast();
        let follow = {
            let w = Rc::downgrade(self);
            move |k: usize| {
                if let (Some(me), Some(r)) = (w.upgrade(), at_row.get(k)) {
                    me.picked.set_selected(*r);
                }
            }
        };
        let w = Rc::downgrade(self);
        crate::quicklook::show(
            &self.ctx,
            &parent,
            files,
            at,
            crate::quicklook::Place { inside, act },
            follow,
            move |f: &FileItem| {
                let Some(me) = w.upgrade() else { return };
                if me.inside.get() {
                    me.ask_remove(&f.key, &f.name);
                } else {
                    me.want_move(json!({"key": f.key}), f.name.clone(), false);
                }
            },
        );
    }

    fn draw_menus(&self, q: &Query, s: &Shown) {
        self.filling.set(true);
        if self.search.text() != q.search {
            self.search.set_text(&q.search);
        }
        let mut formats = vec![self.ctx.t("files3.formats.all")];
        formats.extend(s.formats.iter().map(|f| f.to_uppercase()));
        let now: Vec<String> = self
            .format
            .model()
            .into_iter()
            .flat_map(|m| {
                (0..m.n_items())
                    .filter_map(move |i| m.item(i).and_downcast::<gtk4::StringObject>())
                    .map(|o| o.string().to_string())
            })
            .collect();
        if now != formats {
            let words: Vec<&str> = formats.iter().map(String::as_str).collect();
            self.format.set_model(Some(&gtk4::StringList::new(&words)));
        }
        let place = |n: Option<usize>| n.map_or(0, |n| n as u32 + 1);
        self.format.set_selected(place(
            s.formats.iter().position(|f| Some(f) == q.format.as_ref()),
        ));
        self.kind
            .set_selected(place(FileType::ALL.iter().position(|k| Some(*k) == q.kind)));
        self.sort
            .set_selected(Sort::ALL.iter().position(|x| *x == q.sort).unwrap_or(0) as u32);
        self.filling.set(false);
    }

    fn draw_side(self: &Rc<Self>, q: &Query, s: &Shown) {
        let t = &self.ctx.texts;
        // The side list is the archive's; inside the Secret folder it names
        // no devices, and nothing is marked but the folder itself.
        let inside = self.inside.get();
        let v = if inside {
            let mut v = files_view::side(&[], &Query::default());
            v.favorites.iter_mut().for_each(|p| p.on = false);
            v
        } else {
            files_view::side(&s.devices, q)
        };
        clear(&self.side);
        let heading = |key: &str| {
            let l = style::text(&t.t(key).to_uppercase(), &["files-side-head"], false);
            l.set_margin_top(style::px(10));
            l.set_margin_bottom(style::px(4));
            self.side.append(&l);
        };
        let place = |p: &Place, device: bool| {
            let words = if p.label_is_key {
                t.t(&p.label)
            } else {
                p.label.clone()
            };
            let (id, color) = place_icon(p);
            let b = self.side_button(id, color, &words);
            if p.on {
                b.add_css_class("on");
            }
            let (me, path) = (self.clone(), p.path.clone());
            if device {
                b.set_tooltip_text(Some(&t.t("files3.device.tip")));
                // Demo 0.30: the device's row stays marked, with a blue
                // "All files" pill while its files show in one list.
                let flat = p
                    .path
                    .get(1)
                    .is_some_and(|n| q.device.as_deref() == Some(n.as_str()));
                if flat {
                    b.add_css_class("on");
                    if let Some(row) = b.child().and_downcast::<gtk4::Box>() {
                        let pill = style::text(&t.t("files3.device.all"), &["files-pill"], false);
                        pill.set_hexpand(true);
                        pill.set_halign(gtk4::Align::End);
                        row.append(&pill);
                    }
                }
            }
            b.connect_clicked(move |_| {
                me.leave_secret();
                match path.get(1) {
                    // Pressed again: all its files in one list, and back.
                    Some(name) if device => {
                        me.query.borrow_mut().toggle_device(name);
                        me.load(true);
                    }
                    _ => me.open_folder(&path),
                }
            });
            self.side.append(&b);
        };
        heading("files3.favorites");
        v.favorites.iter().for_each(|p| place(p, false));
        if !v.devices.is_empty() {
            let b = gtk4::Button::builder()
                .label(format!("{} ›", t.t("files3.from_devices").to_uppercase()))
                .css_classes(["flat", "files-side", "files-side-title"])
                .build();
            if let Some(l) = b.child().and_downcast::<gtk4::Label>() {
                l.set_xalign(0.0);
            }
            let me = self.clone();
            b.connect_clicked(move |_| me.open_folder(&[files_view::DEVICES.to_string()]));
            self.side.append(&b);
            v.devices.iter().for_each(|p| place(p, true));
        }
        heading("files3.private");
        let secret = self.side_button("lockC", Tone::Violet, &t.t("files3.secret"));
        secret.add_css_class("files-secret");
        let me = self.clone();
        secret.set_tooltip_text(Some(&t.t("files3.secret.ask")));
        if inside {
            secret.add_css_class("on");
        }
        secret.connect_clicked(move |_| me.open_secret());
        self.side.append(&secret);
    }

    fn side_button(&self, icon: &str, tone: Tone, words: &str) -> gtk4::Button {
        let b = gtk4::Box::builder().spacing(style::px(8)).build();
        b.append(&style::glyph(&format!("alp:{icon}"), tone, 18));
        b.append(&line(words, &[], 0));
        gtk4::Button::builder()
            .child(&b)
            .css_classes(["flat", "files-side"])
            .build()
    }

    fn draw_crumbs(self: &Rc<Self>, q: &Query) {
        let t = &self.ctx.texts;
        clear(&self.crumbs);
        let crumb = |words: &str, path: Vec<String>| {
            let b = gtk4::Button::builder()
                .label(words)
                .css_classes(["flat", "files-crumb"])
                .build();
            let me = self.clone();
            b.connect_clicked(move |_| me.open_folder(&path));
            self.crumbs.append(&b);
        };
        crumb(
            &t.t(if self.inside.get() {
                "secret.title"
            } else {
                "files3.title"
            }),
            Vec::new(),
        );
        for (i, (name, path)) in crumbs(q).into_iter().enumerate() {
            self.crumbs.append(&gtk4::Label::new(Some("›")));
            let words = match (i, name.as_str()) {
                (0, files_view::DEVICES) => t.t("files3.from_devices"),
                (0, n) => folder_key(&Query::default(), n).map_or(name.clone(), |k| t.t(k)),
                _ => name.clone(),
            };
            crumb(&words, path);
        }
        if let Some(d) = &q.device {
            self.crumbs.append(&gtk4::Label::new(Some("›")));
            crumb(
                &t.t("files3.from_devices"),
                vec![files_view::DEVICES.to_string()],
            );
            self.crumbs.append(&gtk4::Label::new(Some("›")));
            crumb(d, vec![files_view::DEVICES.to_string(), d.clone()]);
        }
        let s = q.search.trim();
        if !s.is_empty() {
            self.crumbs.append(&gtk4::Label::new(Some("›")));
            self.crumbs.append(&line(
                &t.fill("files3.search.crumb", &[("q", s)]),
                &["dim-label"],
                0,
            ));
        }
    }

    fn press(self: &Rc<Self>, n: u32) {
        let r = self
            .rows
            .item(n)
            .and_downcast::<glib::BoxedAnyObject>()
            .map(|b| b.borrow::<Row>().clone());
        match r {
            Some(Row::Folder(name, ..)) => {
                self.query.borrow_mut().enter(&name);
                self.load(true);
            }
            Some(Row::File(_)) => self.quick_look(n),
            None => {}
        }
    }

    fn ask_remove(self: &Rc<Self>, key: &Value, name: &str) {
        let title = self.ctx.fill("secret.remove.ask", &[("name", name)]);
        let (me, at) = (self.clone(), key["at"].clone());
        self.confirm(
            &title,
            &self.ctx.t("secret.remove.sub"),
            "secret.remove",
            move || {
                let me2 = me.clone();
                me.ctx
                    .post("live/secret/remove", json!({"at": at}), move |r| match r {
                        Ok(_) => me2.load(true),
                        Err(e) => me2.note.say("bad", &me2.ctx.err_text(&e)),
                    });
            },
        );
    }
}

/// A row as a screen reader says it.
fn spoken(t: &alp_screen::i18n::Texts, r: &Row) -> String {
    match r {
        Row::Folder(_, words, _) => format!("{words}, {}", t.t("files3.kind.folder")),
        Row::File(f) => [f.name.clone(), t.t(f.kind.one_key()), f.day.clone()]
            .into_iter()
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
    }
}
