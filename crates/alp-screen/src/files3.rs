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
    self, FileItem, FileType, Layout, Place, Query, Shown, Sort, TileSize, crumbs, folder_key,
    folder_mark, folder_words,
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
use crate::export_page::picker::read_small;
use crate::import_page::ImportUi;
use crate::secret_page::{self, SecretUi};
use crate::style::{self, Tone};

mod keys;
mod place;
mod sorting;

/// The page's name in the stack.
pub const PAGE: &str = "files3";
/// Small pictures kept while the page is used: at most this many, and at
/// most this many bytes of them unpacked.
const SMALL_KEPT: usize = 600;
const SMALL_BYTES: usize = 256 << 20;
/// While the list still grows it is asked for again this often.
const GROWS: Duration = Duration::from_secs(3);

/// A row of the page.
#[derive(Clone)]
enum Row {
    /// Its name, the words shown for it, and its small mark.
    Folder(String, String, &'static str),
    File(FileItem),
}

impl Row {
    fn name(&self) -> &str {
        match self {
            Row::Folder(n, ..) => n,
            Row::File(f) => &f.name,
        }
    }
}

/// What a folder says under its name, on a phone's page (demo 0.42).
type Counts = Rc<RefCell<HashMap<String, String>>>;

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
    cols_btn: gtk4::ToggleButton,
    /// "Show info" / "Hide info": the preview pane.
    pane_btn: gtk4::Button,
    /// The person's choice of it (`None`: on in Columns only, demo 0.37).
    pane_pref: Cell<Option<bool>>,
    /// The side list's entries taken out with "Edit list", and whether it
    /// is being edited.
    hidden: RefCell<files_view::Hidden>,
    editing: Cell<bool>,
    /// "Hide text": the drop-down boxes show signs (demo 0.35).
    text_btn: gtk4::Button,
    text_off: Cell<bool>,
    /// The size of the pictures in Icons: its slider, and the row it is in.
    tiles: gtk4::Scale,
    size_row: gtk4::Box,
    /// The words of Icons, List and Columns (hidden with the text).
    seg_words: Vec<gtk4::Label>,
    /// The preview pane, in its scroller: beside the files, or at the end
    /// of the columns.
    pane: gtk4::Box,
    pane_scroll: gtk4::ScrolledWindow,
    split: gtk4::Box,
    cols_box: gtk4::Box,
    cols_frame: gtk4::Box,
    /// The last column: the open folder's rows.
    last_col: gtk4::ListView,
    /// The columns before the last, by the folder each shows.
    cols: RefCell<HashMap<String, Vec<Row>>>,
    /// The path the columns were drawn for.
    cols_path: RefCell<Vec<String>>,
    /// The path the rows were drawn for.
    drawn_path: RefCell<Vec<String>>,
    /// The question the shown files answer, and whether that was inside the
    /// Secret folder.
    /// The next question is the growing list's own.
    growing: Cell<bool>,
    drawn_query: RefCell<(bool, Query)>,
    /// Where the lists were left.
    places: place::Places,
    /// Their lists, and the column the keys are in.
    col_views: RefCell<Vec<gtk4::ListView>>,
    active: Cell<usize>,
    /// Right was pressed on a folder whose rows are still being read.
    go_in: Cell<bool>,
    /// The files were last used with the keys, not with a click.
    by_keys: Cell<bool>,
    /// A file or folder to choose once its folder shows.
    pending: RefCell<Option<String>>,
    sort: gtk4::DropDown,
    kind: gtk4::DropDown,
    format: gtk4::DropDown,
    search: gtk4::SearchEntry,
    /// The entry's text as the last list knew it: another text there was
    /// just typed.
    search_known: RefCell<String>,
    nothing: gtk4::Label,
    reading: gtk4::Label,
    more: gtk4::Button,
    note: style::Note,
    view: gtk4::Box,
    /// The recycle bin (demo 0.38): shown instead of the files, what is in
    /// it, how many, and what it hides of the page meanwhile.
    in_bin: Cell<bool>,
    bin: gtk4::Box,
    bin_count: Cell<Option<u64>>,
    bin_hides: Vec<gtk4::Widget>,
    /// Photos chosen to be moved or tagged (demo 0.42).
    marking: Rc<sorting::Marking>,
    bar: sorting::Bar,
    /// The folder and the question they were chosen in.
    marked_at: RefCell<Value>,
    counts: Counts,
    grid: gtk4::GridView,
    list: gtk4::ListView,
    /// "13 items" and Preview.
    status_row: gtk4::Box,
}

thread_local! {
    /// The grid's small pictures by file key; `None`: there is none.
    static SMALL: RefCell<HashMap<String, Option<gdk::Texture>>> = RefCell::default();
    /// Off inside the Secret folder: its photos are never asked for here.
    static SMALL_ON: Cell<bool> = const { Cell::new(true) };
    /// "Hide text": no names under the pictures in Icons (demo 0.40).
    static NAMES_OFF: Cell<bool> = const { Cell::new(false) };
    /// How large the pictures are in Icons.
    static TILES: Cell<TileSize> = Cell::new(TileSize::load(&TileSize::path(
        &alp_screen::set::prefs_path(),
    )));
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
    frame.set_hexpand(false);
    sign.set_hexpand(true);
    sign.set_valign(gtk4::Align::Center);
    frame.append(&sign);
    if !matches!(kind, FileType::Photo | FileType::Video) || key.is_null() || !SMALL_ON.get() {
        return frame.upcast();
    }
    // A box that still fills the tile with an upright 3:4 photo, in the
    // display's own pixels.
    let px = w * 4 / 3 * ctx.stack.scale_factor();
    let id = format!("{px} {key}");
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
                move |c| read_small(c, None, &k, px),
                move |t| {
                    // Not read this time: asked again when it is next drawn.
                    let Some(t) = t.filter(|_| SMALL_ON.get()) else {
                        return;
                    };
                    SMALL.with_borrow_mut(|m| {
                        let bytes = |t: &gdk::Texture| (t.width() * t.height() * 4) as usize;
                        let held: usize = m.values().flatten().map(bytes).sum();
                        if m.len() >= SMALL_KEPT || held + t.as_ref().map_or(0, bytes) > SMALL_BYTES
                        {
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
    // The demo's sign for each kind of device.
    match p.kind.as_deref() {
        Some("phone") => return ("phone", Tone::Bad),
        Some("camera") => return ("pics", Tone::Blue),
        Some("action") => return ("film", Tone::Orange),
        Some("computer") => return ("pc", Tone::Ok),
        _ => {}
    }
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

/// The row of words inside a side button.
fn b_row(b: &gtk4::Button) -> Option<gtk4::Box> {
    b.child().and_downcast::<gtk4::Box>()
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
    d.set_factory(Some(&words_factory()));
    d.set_list_factory(Some(&words_factory()));
    style::name(&d, &t.t(name));
    d
}

/// The demo's signs for the drop-down boxes when their words are hidden.
// The demo 0.40 signs of Icons, List and Columns.
const ICONS_SIGN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><rect x="1.5" y="1.5" width="5.5" height="5.5" rx="1.2"/><rect x="9" y="1.5" width="5.5" height="5.5" rx="1.2"/><rect x="1.5" y="9" width="5.5" height="5.5" rx="1.2"/><rect x="9" y="9" width="5.5" height="5.5" rx="1.2"/></svg>"#;
const LIST_SIGN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><rect x="1.5" y="2.5" width="2" height="2" rx=".6"/><rect x="5.5" y="2.7" width="9" height="1.6" rx=".8"/><rect x="1.5" y="7" width="2" height="2" rx=".6"/><rect x="5.5" y="7.2" width="9" height="1.6" rx=".8"/><rect x="1.5" y="11.5" width="2" height="2" rx=".6"/><rect x="5.5" y="11.7" width="9" height="1.6" rx=".8"/></svg>"#;
const COLS_SIGN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="currentColor"><rect x="1.5" y="1.5" width="3.8" height="13" rx="1"/><rect x="6.1" y="1.5" width="3.8" height="13" rx="1"/><rect x="10.7" y="1.5" width="3.8" height="13" rx="1"/></svg>"#;
const SORT_SIGN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M7 4v16M3 16l4 4 4-4M17 20V4M13 8l4-4 4 4"/></svg>"#;
const TYPE_SIGN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M3 5h18l-7 8v6l-4-2v-4z"/></svg>"#;
const FORMAT_SIGN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M6 3h8l4 4v14H6zM14 3v4h4"/></svg>"#;

/// A drop-down's entries as words.
fn words_factory() -> gtk4::SignalListItemFactory {
    let f = gtk4::SignalListItemFactory::new();
    f.connect_setup(|_, i| {
        if let Some(i) = i.downcast_ref::<gtk4::ListItem>() {
            i.set_child(Some(&gtk4::Label::builder().xalign(0.0).build()));
        }
    });
    f.connect_bind(|_, i| {
        let Some(i) = i.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        if let (Some(l), Some(s)) = (
            i.child().and_downcast::<gtk4::Label>(),
            i.item().and_downcast::<gtk4::StringObject>(),
        ) {
            l.set_label(&s.string());
        }
    });
    f
}

/// The chosen order in the tool row, short: "Sort: Date".
fn sort_factory(t: &Ctx) -> gtk4::SignalListItemFactory {
    let f = gtk4::SignalListItemFactory::new();
    let words = Sort::ALL.map(|s| t.t(s.label_key()));
    f.connect_bind(move |_, i| {
        if let Some(i) = i.downcast_ref::<gtk4::ListItem>() {
            let w = words.get(i.position() as usize).map_or("", String::as_str);
            i.set_child(Some(&gtk4::Label::builder().xalign(0.0).label(w).build()));
        }
    });
    f
}

/// A drop-down's chosen entry as a sign only ("Hide text").
fn sign_factory(svg: &'static str) -> gtk4::SignalListItemFactory {
    let f = gtk4::SignalListItemFactory::new();
    f.connect_setup(move |_, i| {
        if let Some(i) = i.downcast_ref::<gtk4::ListItem>() {
            let img = gtk4::Image::builder()
                .accessible_role(gtk4::AccessibleRole::Presentation)
                .build();
            let ink = if style::dark() { "#e8e8e8" } else { "#2a2b2f" };
            style::paint_drawing(&img, svg, 20, ink);
            i.set_child(Some(&img));
        }
    });
    f
}

/// A column of Columns over `model` (demo 0.35 `fcol`): folders with a
/// "›", files with a small picture.
fn column_view(
    ctx: &Ctx,
    model: &gtk4::SingleSelection,
    marking: Option<Rc<sorting::Marking>>,
) -> gtk4::ListView {
    let f = gtk4::SignalListItemFactory::new();
    let t = ctx.texts.clone();
    let c = ctx.clone();
    f.connect_bind(move |_, i| {
        let Some(r) = row_of(i) else { return };
        let b = gtk4::Box::builder().spacing(style::px(8)).build();
        match &r {
            Row::Folder(_, words, mark) => {
                // The folder with the mark of what it holds (demo 0.37).
                b.append(&folder(mark, 22));
                let n = line(words, &[], 0);
                n.set_hexpand(true);
                b.append(&n);
                b.append(
                    &gtk4::Label::builder()
                        .label("›")
                        .css_classes(["files-ch"])
                        .build(),
                );
            }
            Row::File(x) => {
                let (id, color) = icon_of(x.kind);
                let sign = drawn(id, 16, color).upcast();
                if let Some(m) = marking.as_ref().filter(|m| m.is_on() && x.sortable()) {
                    let name = t.fill("files3.sort.mark", &[("name", &x.name)]);
                    b.append(&m.tick(&b, x, &name));
                }
                b.append(&tile_picture(&c, &x.key, x.kind, sign, (34, 24)));
                let n = line(&x.name, &[], 0);
                n.set_hexpand(true);
                b.append(&n);
                b.append(&drawn(id, 14, color));
            }
        }
        set_child(i, Some(b.upcast_ref()), &spoken(&t, &r));
    });
    f.connect_unbind(|_, i| set_child(i, None, ""));
    gtk4::ListView::builder()
        .model(model)
        .factory(&f)
        .single_click_activate(false)
        .tab_behavior(gtk4::ListTabBehavior::Item)
        .css_classes(["files-col"])
        .build()
}

impl FilesUi {
    pub fn new(ctx: &Ctx, on_back: impl Fn() + 'static) -> Rc<Self> {
        let me = Self::make(ctx, on_back);
        me.wire_sorting();
        me.wire_keys();
        me
    }

    /// A photo's tick has the focus: Space is its own.
    fn on_a_tick(&self) -> bool {
        self.ctx
            .stack
            .root()
            .and_then(|r| r.focus())
            .is_some_and(|w| w.has_css_class("files-ck"))
    }

    fn make(ctx: &Ctx, on_back: impl Fn() + 'static) -> Rc<Self> {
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

            // The control panel (demo 0.35 `fpanel`): the title and the
            // tools in one card.
            // Icons, List, Columns: one box of three, each with its sign
            // (demo 0.40, as in a Mac's Finder).
            let seg_words = Vec::new();
            let seg_words = RefCell::new(seg_words);
            let toggle = |key: &str, svg: &'static str| {
                let img = gtk4::Image::builder()
                    .accessible_role(gtk4::AccessibleRole::Presentation)
                    .build();
                let words = line(&ctx.t(key), &[], 0);
                let inner = gtk4::Box::builder().spacing(style::px(6)).build();
                inner.append(&img);
                inner.append(&words);
                let b = gtk4::ToggleButton::builder()
                    .child(&inner)
                    .tooltip_text(ctx.t(key))
                    .css_classes(["flat", "files-tool"])
                    .build();
                let paint = move |b: &gtk4::ToggleButton| {
                    let ink = if b.is_active() || style::dark() {
                        "#ffffff"
                    } else {
                        "#2a2b2f"
                    };
                    style::paint_drawing(&img, svg, 16, ink);
                };
                paint(&b);
                b.connect_toggled(paint);
                seg_words.borrow_mut().push(words);
                b
            };
            let icons_btn = toggle("files3.icons", ICONS_SIGN);
            let list_btn = toggle("files3.list", LIST_SIGN);
            let cols_btn = toggle("files3.columns", COLS_SIGN);
            list_btn.set_group(Some(&icons_btn));
            cols_btn.set_group(Some(&icons_btn));
            icons_btn.set_active(true);
            let seg = gtk4::Box::builder()
                .spacing(style::px(2))
                .css_classes(["files-seg"])
                .build();
            seg.update_property(&[gtk4::accessible::Property::Label(&ctx.t("files3.view"))]);
            for b in [&icons_btn, &list_btn, &cols_btn] {
                seg.append(b);
            }
            // "Show info" / "Hide info" (demo 0.37), always there.
            let pane_btn = gtk4::Button::builder()
                .label(ctx.t("files3.info.show"))
                .css_classes(["flat", "files-tool"])
                .build();
            let sort = menu(ctx, "files3.sort", &Sort::ALL.map(|s| ctx.t(s.line_key())));
            sort.set_factory(Some(&sort_factory(ctx)));
            let mut kinds = vec![ctx.t("files3.types.all")];
            kinds.extend(FileType::ALL.map(|k| ctx.t(k.label_key())));
            let kind = menu(ctx, "files3.types", &kinds);
            let format = menu(ctx, "files3.formats", &[ctx.t("files3.formats.all")]);
            let text_btn = gtk4::Button::builder()
                .label(ctx.t("files3.text.hide"))
                .tooltip_text(ctx.t("files3.text.tip"))
                .css_classes(["flat", "files-tool", "files-pill"])
                .halign(gtk4::Align::Center)
                .valign(gtk4::Align::Center)
                .build();
            let search = gtk4::SearchEntry::builder()
                .placeholder_text(ctx.t("files3.search"))
                .hexpand(true)
                .search_delay(400)
                .valign(gtk4::Align::Center)
                .build();
            style::name(&search, &ctx.t("files3.search"));
            let transfer = |icon: &str, key: &str| {
                let b = gtk4::Box::builder().spacing(style::px(6)).build();
                b.append(&style::glyph(&format!("alp:{icon}"), Tone::Grey, 16));
                b.append(&gtk4::Label::new(Some(&ctx.t(key))));
                gtk4::Button::builder()
                    .child(&b)
                    .css_classes(["flat", "files-tool"])
                    .valign(gtk4::Align::Center)
                    .build()
            };
            let get = transfer("imp", "files3.import");
            let put = transfer("up", "files3.export");
            let tools = gtk4::Box::builder()
                .spacing(style::px(6))
                .css_classes(["files-tools"])
                .build();
            style::wrap(&tools, 6);
            // One row (demo 0.37), going on in a second when narrow.
            search.set_width_request(style::px(170));
            // Its natural width is the least: the line breaks before the
            // tools, not because of its long hint.
            search.set_hexpand(true);
            // Held so that the line breaks by its least width, not by its
            // long hint (demo 0.40: one line when it fits).
            let search_box = gtk4::ScrolledWindow::builder()
                .hscrollbar_policy(gtk4::PolicyType::Never)
                .vscrollbar_policy(gtk4::PolicyType::Never)
                .propagate_natural_height(true)
                .hexpand(true)
                .child(&search)
                .build();
            // In a holder that can be wider than the box (see `head`).
            let seg_place = gtk4::Box::builder().build();
            seg_place.append(&seg);
            for w in [
                seg_place.upcast_ref::<gtk4::Widget>(),
                pane_btn.upcast_ref(),
                sort.upcast_ref(),
                kind.upcast_ref(),
                format.upcast_ref(),
                search_box.upcast_ref(),
                get.upcast_ref(),
                put.upcast_ref(),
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
            let marking: Rc<sorting::Marking> = Rc::default();
            let counts: Counts = Rc::default();
            let grid = {
                let f = gtk4::SignalListItemFactory::new();
                let t = ctx.texts.clone();
                let c = ctx.clone();
                let (m, counts) = (marking.clone(), counts.clone());
                f.connect_bind(move |_, i| {
                    let Some(r) = row_of(i) else { return };
                    let (wide, high) = TILES.get().tile(m.is_on());
                    let (icon, name) = match &r {
                        Row::Folder(_, words, mark) => {
                            let f = gtk4::Box::builder()
                                .width_request(style::px(wide))
                                .height_request(style::px(high))
                                .build();
                            let sign = folder(mark, high * 52 / 100);
                            sign.set_hexpand(true);
                            sign.set_valign(gtk4::Align::Center);
                            f.append(&sign);
                            (f.upcast(), words.clone())
                        }
                        Row::File(x) => {
                            let (id, color) = icon_of(x.kind);
                            let sign = drawn(id, high * 39 / 100, color).upcast();
                            let p = tile_picture(&c, &x.key, x.kind, sign, (wide, high));
                            (p, x.name.clone())
                        }
                    };
                    let b = col(6);
                    let file = match &r {
                        Row::File(x) if m.is_on() && x.sortable() => Some(x),
                        _ => None,
                    };
                    if let Some(x) = file {
                        let name = t.fill("files3.sort.mark", &[("name", &x.name)]);
                        let tick = m.tick(&b, x, &name);
                        tick.set_halign(gtk4::Align::Start);
                        tick.set_valign(gtk4::Align::Start);
                        tick.add_css_class("over");
                        let o = gtk4::Overlay::builder()
                            .child(&icon)
                            .halign(gtk4::Align::Center)
                            .build();
                        o.add_overlay(&tick);
                        b.append(&o);
                    } else {
                        b.append(&icon);
                    }
                    let l = gtk4::Label::builder()
                        .label(&name)
                        .wrap(true)
                        .wrap_mode(gtk4::pango::WrapMode::WordChar)
                        .lines(2)
                        .ellipsize(gtk4::pango::EllipsizeMode::End)
                        .justify(gtk4::Justification::Center)
                        .width_chars(12)
                        .max_width_chars(14)
                        .visible(!NAMES_OFF.get())
                        .build();
                    b.append(&l);
                    match &r {
                        Row::Folder(n, ..) => {
                            let words = counts.borrow().get(n).cloned();
                            if let Some(words) = words {
                                b.append(&style::text(&words, &["dim-label"], true));
                            }
                        }
                        Row::File(x) if !x.tags.is_empty() => {
                            b.append(&sorting::tag_pills(&x.tags));
                        }
                        Row::File(_) => {}
                    }
                    set_child(i, Some(b.upcast_ref()), &spoken(&t, &r));
                });
                f.connect_unbind(|_, i| set_child(i, None, ""));
                gtk4::GridView::builder()
                    .model(&picked)
                    .factory(&f)
                    .min_columns(1)
                    .max_columns(24)
                    .single_click_activate(false)
                    .tab_behavior(gtk4::ListTabBehavior::Item)
                    .css_classes(["files-grid"])
                    .build()
            };
            let list = {
                let f = gtk4::SignalListItemFactory::new();
                let t = ctx.texts.clone();
                let c = ctx.clone();
                let m = marking.clone();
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
                                x.kind_key(),
                                x.day.clone(),
                                bytes.unwrap_or_default(),
                            )
                        }
                    };
                    if let Row::File(x) = &r
                        && m.is_on()
                        && x.sortable()
                    {
                        let name = t.fill("files3.sort.mark", &[("name", &x.name)]);
                        b.append(&m.tick(&b, x, &name));
                    }
                    b.append(&icon);
                    let n = line(&name, &[], 120);
                    n.set_hexpand(true);
                    b.append(&n);
                    if let Row::File(x) = &r
                        && !x.tags.is_empty()
                    {
                        b.append(&sorting::tag_pills(&x.tags));
                    }
                    // The kind with its sign (demo 0.37).
                    let (sign, tone) = match &r {
                        Row::Folder(..) => ("folder", Tone::Warn),
                        Row::File(x) => icon_of(x.kind),
                    };
                    let k = gtk4::Box::builder().spacing(style::px(4)).build();
                    k.append(&drawn(sign, 15, tone));
                    k.append(&line(&t.t(kind), &["dim-label"], 100));
                    b.append(&k);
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
            // The last column of Columns: the same rows (demo 0.35).
            let last_col = column_view(ctx, &picked, Some(marking.clone()));
            let looks = gtk4::Stack::builder()
                .vhomogeneous(false)
                .hexpand(true)
                .build();
            for (view, name) in [
                (grid.upcast_ref::<gtk4::Widget>(), "icons"),
                (list.upcast_ref(), "list"),
            ] {
                // The files fill the window (demo 0.37).
                let s = style::scroll(view);
                looks.add_named(&s, Some(name));
            }
            // Columns side by side, the preview card at the right.
            let cols_box = gtk4::Box::builder().build();
            // A scroll bar under the columns, always in sight (demo 0.37).
            let cols_scroll = gtk4::ScrolledWindow::builder()
                .vscrollbar_policy(gtk4::PolicyType::Never)
                .hscrollbar_policy(gtk4::PolicyType::Always)
                .overlay_scrolling(false)
                .hexpand(true)
                .child(&cols_box)
                .build();
            let cols_frame = gtk4::Box::builder()
                .css_classes(["files-cols"])
                .margin_end(style::px(24))
                .vexpand(true)
                .overflow(gtk4::Overflow::Hidden)
                .build();
            cols_frame.append(&cols_scroll);
            looks.add_named(&cols_frame, Some("cols"));
            // The preview pane (demo 0.35 `fpane`).
            let pane = col(2);
            pane.add_css_class("files-pane");
            let pane_scroll = gtk4::ScrolledWindow::builder()
                .hscrollbar_policy(gtk4::PolicyType::Never)
                .propagate_natural_height(true)
                .width_request(style::px(254))
                .valign(gtk4::Align::Start)
                .child(&pane)
                .css_classes(["files-pane-box"])
                .visible(false)
                .build();
            let split = gtk4::Box::builder().spacing(style::px(12)).build();
            split.append(&looks);
            split.append(&pane_scroll);
            for (view, at) in [
                (grid.upcast_ref::<gtk4::Widget>(), "grid"),
                (list.upcast_ref::<gtk4::Widget>(), "list"),
                (last_col.upcast_ref::<gtk4::Widget>(), "list"),
            ] {
                let w = weak.clone();
                let press = move |n: u32| {
                    if let Some(me) = w.upgrade() {
                        me.press(n);
                    }
                };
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
            // "Hide text" stands in the status line (demo 0.37).
            let status_row = gtk4::Box::builder().spacing(style::px(10)).build();
            status_row.append(&status);
            status_row.append(&preview);
            let nothing = style::text("", &["dim-label"], true);
            let nothing_box = style::with_more(&nothing);
            nothing_box.set_vexpand(true);
            let view = col(10);
            let main = gtk4::Stack::builder()
                .vhomogeneous(false)
                .vexpand(true)
                .build();
            main.add_named(&split, Some("files"));
            main.add_named(&nothing_box, Some("nothing"));
            main.add_named(&style::scroll(&view), Some("view"));
            let bin = col(8);
            bin.set_vexpand(true);
            main.add_named(&bin, Some("bin"));
            main.set_vexpand(true);

            let bar = sorting::Bar::new(ctx);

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
            // Icons: how large the pictures are (owner, 2026-12-25).
            let tiles = gtk4::Scale::with_range(
                gtk4::Orientation::Horizontal,
                0.0,
                f64::from(TileSize::MOST),
                1.0,
            );
            tiles.set_width_request(style::px(110));
            tiles.set_focus_on_click(false);
            tiles.set_draw_value(false);
            tiles.set_round_digits(0);
            tiles.set_value(f64::from(TILES.get().step()));
            tiles.set_tooltip_text(Some(&ctx.t("files3.size")));
            style::name(&tiles, &ctx.t("files3.size"));
            let size_row = gtk4::Box::builder()
                .spacing(style::px(4))
                .css_classes(["files-size"])
                .halign(gtk4::Align::End)
                .build();
            size_row.append(&style::glyph("alp:pics", Tone::Grey, 13));
            size_row.append(&tiles);
            size_row.append(&style::glyph("alp:pics", Tone::Grey, 20));
            // The crumbs in a box of their own (demo 0.35).
            let crumb_row = gtk4::Box::builder()
                .spacing(style::px(8))
                .css_classes(["files-crumbs"])
                .build();
            crumbs.set_hexpand(true);
            crumb_row.append(&crumbs);
            crumb_row.append(&move_folder);
            crumb_row.append(&size_row);
            let panel = col(6);
            panel.add_css_class("files-panel");
            // "Hide text" in the title row (demo 0.40), always right above
            // "Show info" (owner, 2026-12-24): the title is as wide as the
            // box of three before "Show info", and the button's place is as
            // wide as "Show info". The space is that of `tools`.
            let head = gtk4::Box::builder().spacing(style::px(6)).build();
            let same_width = |a: &gtk4::Widget, b: &gtk4::Widget| {
                let g = gtk4::SizeGroup::new(gtk4::SizeGroupMode::Horizontal);
                g.add_widget(a);
                g.add_widget(b);
            };
            same_width(title.upcast_ref(), seg_place.upcast_ref());
            // Small and round, in the middle over "Show info" (owner,
            // 2026-12-24).
            let over_info = gtk4::Box::builder().hexpand(false).build();
            text_btn.set_hexpand(true);
            over_info.append(&text_btn);
            same_width(over_info.upcast_ref(), pane_btn.upcast_ref());
            head.append(&title);
            head.append(&over_info);
            panel.append(&head);
            panel.append(&tools);
            let about = gtk4::Box::builder()
                .spacing(style::px(6))
                .css_classes(["files-note"])
                .build();
            let words = style::text(&ctx.t("files3.note"), &[], false);
            words.set_hexpand(true);
            words.set_max_width_chars(-1);
            about.append(&words);
            // Smart search, for those who ask (demo 0.35 `SMARTTXT`).
            let smart = style::Help::new("", &ctx.t("files3.smart.spoken"));
            smart.set_markup(&ctx.t("files3.smart.help"));
            smart.button.set_valign(gtk4::Align::End);
            about.append(&smart.button);
            let about_w: gtk4::Widget = about.clone().upcast();
            let main_over =
                style::with_messages(&main, &[reading.upcast_ref(), note.root.upcast_ref()]);
            let right = col(8);
            right.set_hexpand(true);
            for w in [
                panel.upcast_ref::<gtk4::Widget>(),
                band.upcast_ref(),
                crumb_row.upcast_ref(),
                bar.info.upcast_ref(),
                main_over.upcast_ref(),
                more.upcast_ref(),
                bar.act.upcast_ref(),
                status_row.upcast_ref(),
                about.upcast_ref(),
            ] {
                right.append(w);
                // What scrolls has its bar at the right edge of the screen.
                if *w != *main_over.upcast_ref::<gtk4::Widget>() {
                    w.set_margin_end(style::px(24));
                }
            }
            let side = col(2);
            side.set_width_request(style::px(190));
            let side_scroll = style::scroll(&side);
            side_scroll.set_width_request(style::px(190));
            side_scroll.set_hexpand(false);
            style::no_bar(&side_scroll);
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
            // Files spreads over the whole window (demo 0.37).
            let window = style::window(&inside, 4000);
            window.set_margin_end(0);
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
                for (b, l) in [
                    (&icons_btn, Layout::Icons),
                    (&list_btn, Layout::List),
                    (&cols_btn, Layout::Columns),
                ] {
                    let w = weak.clone();
                    b.connect_toggled(move |b| {
                        if let Some(me) = w.upgrade()
                            && b.is_active()
                            && me.layout.get() != l
                        {
                            me.set_layout(l);
                        }
                    });
                }
                let f = go(|me| {
                    let on = me.pane_on();
                    me.pane_pref.set(Some(!on));
                    me.place_pane();
                });
                pane_btn.connect_clicked(move |_| f());
                let w = weak.clone();
                tiles.connect_value_changed(move |s| {
                    if let Some(me) = w.upgrade() {
                        me.set_tiles(TileSize::new(s.value().round() as u8));
                    }
                });
                let f = go(|me| me.toggle_text());
                text_btn.connect_clicked(move |_| f());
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
                    let Some(me) = w.upgrade() else { return };
                    *me.search_known.borrow_mut() = s.text().to_string();
                    if !me.filling.get() && me.query.borrow().search != s.text().as_str() {
                        me.query.borrow_mut().search = s.text().to_string();
                        me.load(true);
                    }
                });
                let f = go(|me| me.ask_move_folder());
                move_folder.connect_clicked(move |_| f());
                let f = go(|me| me.load(false));
                more.connect_clicked(move |_| f());
                let f = go(|me| {
                    me.preview_picked(true);
                });
                preview.connect_clicked(move |_| f());
                let w = weak.clone();
                picked.connect_selected_notify(move |_| {
                    if let Some(me) = w.upgrade() {
                        me.draw_status();
                        me.draw_pane();
                        me.column_picked();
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
                cols_btn,
                pane_btn,
                text_btn,
                text_off: Cell::new(false),
                seg_words: seg_words.into_inner(),
                pane_pref: Cell::new(None),
                hidden: RefCell::new(files_view::Hidden::load(&files_view::Hidden::path(
                    &alp_screen::set::prefs_path(),
                ))),
                editing: Cell::new(false),
                pane,
                pane_scroll,
                split,
                cols_box,
                cols_frame,
                last_col,
                cols: RefCell::default(),
                col_views: RefCell::default(),
                active: Cell::new(0),
                go_in: Cell::new(false),
                by_keys: Cell::new(false),
                grid,
                list,
                cols_path: RefCell::default(),
                drawn_path: RefCell::default(),
                growing: Cell::new(false),
                drawn_query: RefCell::default(),
                places: place::Places::default(),
                pending: RefCell::new(None),
                sort,
                kind,
                format,
                search,
                search_known: RefCell::default(),
                nothing,
                reading,
                more,
                note,
                view,
                in_bin: Cell::new(false),
                bin,
                bin_count: Cell::new(None),
                bin_hides: vec![
                    tools.upcast(),
                    crumb_row.upcast(),
                    status_row.clone().upcast(),
                    about_w,
                ],
                marking,
                bar,
                tiles,
                size_row,
                marked_at: RefCell::default(),
                counts,
                status_row,
            }
        })
    }

    /// The archive's files (Home, and Back from a page of ours).
    pub fn open(self: &Rc<Self>) {
        self.leave_secret();
        self.ctx.go(PAGE);
        self.load(true);
        self.load_bin_count();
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
        self.ctx.go(PAGE);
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
            // One of its pictures, in its window or in full screen.
            crate::quicklook::forget();
            self.wipe();
            self.dress();
        }
    }

    fn wipe(self: &Rc<Self>) {
        self.seq.set(self.seq.get() + 1);
        self.rows.remove_all();
        self.shown.replace(Shown::default());
        self.query.borrow_mut().open(&[]);
        // Columns, the pane and the line under the files name them too.
        self.cols.borrow_mut().clear();
        self.places.forget_inside();
        self.pending.replace(None);
        self.draw_columns();
        clear(&self.pane);
        self.draw_pane();
        self.draw_status();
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
            self.hide_sorting();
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
        self.ctx.go(PAGE);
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
            && !matches!(
                self.main.visible_child_name().as_deref(),
                Some("view" | "bin")
            )
    }

    fn set_layout(self: &Rc<Self>, l: Layout) {
        let was = self.layout.replace(l);
        self.looks.set_visible_child_name(match l {
            Layout::Icons => "icons",
            Layout::List => "list",
            Layout::Columns => "cols",
        });
        self.icons_btn.set_active(l == Layout::Icons);
        self.list_btn.set_active(l == Layout::List);
        self.cols_btn.set_active(l == Layout::Columns);
        self.size_row.set_visible(l == Layout::Icons);
        self.place_pane();
        // The top column also lists Files from devices.
        if (was == Layout::Columns) != (l == Layout::Columns) {
            self.cols_path.replace(vec!["\0".into()]);
            // Drawn again even when the folders are the same.
            self.rows.remove_all();
            self.load(true);
        } else if self.has_keys() {
            // From the button to the files: the next arrow key moves in them.
            self.hold_keys();
            self.focus_files_soon();
        }
    }

    /// The preview pane is shown: as the person chose, else in Columns.
    fn pane_on(&self) -> bool {
        self.pane_pref
            .get()
            .unwrap_or(self.layout.get() == Layout::Columns)
    }

    /// The preview pane beside the files, at the end of the columns, or
    /// not at all.
    fn place_pane(self: &Rc<Self>) {
        let on = self.pane_on();
        self.pane_btn.set_label(&self.ctx.t(if on {
            "files3.info.hide"
        } else {
            "files3.info.show"
        }));
        if on {
            self.pane_btn.add_css_class("on");
        } else {
            self.pane_btn.remove_css_class("on");
        }
        let cols = self.layout.get() == Layout::Columns;
        let to: &gtk4::Box = if cols { &self.cols_frame } else { &self.split };
        if self.pane_scroll.parent().as_ref() != Some(to.upcast_ref()) {
            if let Some(b) = self.pane_scroll.parent().and_downcast::<gtk4::Box>() {
                b.remove(&self.pane_scroll);
            }
            to.append(&self.pane_scroll);
        }
        self.pane_scroll.set_valign(if cols {
            gtk4::Align::Fill
        } else {
            gtk4::Align::Start
        });
        self.pane_scroll
            .set_margin_end(style::px(if cols { 0 } else { 24 }));
        self.pane_scroll.set_propagate_natural_height(!cols);
        // What is in it must not make it wider: the files keep their room.
        self.pane_scroll.set_hexpand(false);
        self.pane_scroll
            .set_width_request(style::px(if cols { 222 } else { 254 }));
        if cols {
            self.pane_scroll.add_css_class("in-cols");
        } else {
            self.pane_scroll.remove_css_class("in-cols");
        }
        self.pane_scroll.set_visible(on);
        self.draw_pane();
    }

    /// "Hide text": signs in the drop-down boxes instead of their words;
    /// "Show text" brings the words back (demo 0.35).
    fn toggle_text(&self) {
        let off = !self.text_off.get();
        self.text_off.set(off);
        self.text_btn.set_label(&self.ctx.t(if off {
            "files3.text.show"
        } else {
            "files3.text.hide"
        }));
        for (d, sign, name) in [
            (&self.sort, SORT_SIGN, "files3.sort"),
            (&self.kind, TYPE_SIGN, "files3.types"),
            (&self.format, FORMAT_SIGN, "files3.formats"),
        ] {
            d.set_factory(Some(&if off {
                sign_factory(sign)
            } else if sign == SORT_SIGN {
                sort_factory(&self.ctx)
            } else {
                words_factory()
            }));
            d.set_tooltip_text(off.then(|| self.ctx.t(name)).as_deref());
        }
        for w in &self.seg_words {
            w.set_visible(!off);
        }
        NAMES_OFF.set(off);
        self.tiles_again();
    }

    /// The size of the pictures in Icons, kept for the next time.
    fn set_tiles(&self, size: TileSize) {
        if TILES.replace(size) == size {
            return;
        }
        if let Err(e) = size.save(&TileSize::path(&alp_screen::set::prefs_path())) {
            eprintln!("alp-screen: picture size not saved: {}", e.kind());
        }
        self.tiles_again();
    }

    /// The tiles drawn again, the chosen file kept and in sight.
    fn tiles_again(&self) {
        let (n, at) = (self.rows.n_items(), self.picked.selected());
        let again: Vec<glib::BoxedAnyObject> = (0..n)
            .filter_map(|i| self.row(i))
            .map(glib::BoxedAnyObject::new)
            .collect();
        self.filling.set(true);
        self.rows.splice(0, n, &again);
        self.picked.set_selected(at);
        self.filling.set(false);
    }

    /// The preview pane (demo 0.35 `paneHtml`): the chosen file's picture
    /// and information, or what the folder holds.
    fn draw_pane(self: &Rc<Self>) {
        if !self.pane_scroll.is_visible() {
            return;
        }
        clear(&self.pane);
        let t = &self.ctx.texts;
        let file = match self.row(self.picked.selected()) {
            Some(Row::File(f)) => f,
            _ => {
                let q = self.query.borrow();
                let words = match q.path.last() {
                    Some(n) if q.path.len() == 1 && n == files_view::DEVICES => {
                        t.t("files3.from_devices")
                    }
                    Some(n) => folder_key(&Query::default(), n)
                        .filter(|_| q.path.len() == 1)
                        .map_or_else(
                            || folder_words(&q.path[..q.path.len() - 1], n).to_string(),
                            |k| t.t(k),
                        ),
                    None if self.inside.get() => t.t("secret.title"),
                    None => t.t("files3.all"),
                };
                let n = self.rows.n_items();
                self.pane
                    .append(&style::text(&words, &["files-pane-title"], false));
                self.pane.append(&style::text(
                    &if n == 1 {
                        t.t("files3.status.one")
                    } else {
                        t.fill("files3.status", &[("n", &n.to_string())])
                    },
                    &["files-pane-sub"],
                    false,
                ));
                self.pane.append(&style::text(
                    &t.t("files3.pane.pick"),
                    &["files-none"],
                    false,
                ));
                return;
            }
        };
        let (id, tone) = icon_of(file.kind);
        let pic = tile_picture(
            &self.ctx,
            &file.key,
            file.kind,
            drawn(id, 64, tone).upcast(),
            (230, 161),
        );
        let over = gtk4::Overlay::builder()
            .child(&pic)
            .css_classes(["files-pane-pic"])
            .build();
        let play = file.kind == FileType::Video && !self.inside.get();
        if play {
            let b = gtk4::Button::builder()
                .label("▶")
                .css_classes(["files-play"])
                .halign(gtk4::Align::Center)
                .valign(gtk4::Align::Center)
                .build();
            style::name(&b, &t.t("files3.play"));
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    me.preview_picked(true);
                }
            });
            over.add_overlay(&b);
        }
        let click = gtk4::GestureClick::new();
        let w = Rc::downgrade(self);
        click.connect_released(move |_, _, _, _| {
            if let Some(me) = w.upgrade() {
                me.preview_picked(true);
            }
        });
        over.add_controller(click);
        self.pane.append(&over);
        let name = style::text(&file.name, &["files-pane-title"], false);
        name.set_margin_top(style::px(8));
        self.pane.append(&name);
        let mut sub = t.t(file.kind_key());
        if file.size_bytes > 0 {
            sub = format!("{sub} · {}", size(file.size_bytes));
        }
        self.pane
            .append(&style::text(&sub, &["files-pane-sub"], false));
        let holder = col(2);
        let kind = self
            .shown
            .borrow()
            .device_kind(&file.device)
            .map(str::to_string);
        crate::quicklook::info_into(&self.ctx, &holder, &file, kind, self.inside.get());
        self.pane.append(&holder);
    }

    /// The folder `path` of Columns as a key of `cols`.
    fn col_key(&self, path: &[String]) -> String {
        let q = self.query.borrow();
        json!([
            path,
            q.sort.label_key(),
            q.kind.map(FileType::word),
            self.inside.get()
        ])
        .to_string()
    }

    /// The columns before the last (demo 0.35 `fbodyWrap`): each folder of
    /// the path with its own folder chosen; asked of alpd when not known.
    fn draw_columns(self: &Rc<Self>) {
        let here = self.has_keys();
        if here {
            self.hold_keys();
        }
        self.col_views.borrow_mut().clear();
        while let Some(c) = self.cols_box.first_child() {
            self.cols_box.remove(&c);
        }
        if let Some(p) = self
            .last_col
            .parent()
            .and_downcast::<gtk4::ScrolledWindow>()
        {
            p.set_child(None::<&gtk4::Widget>);
        }
        if self.layout.get() != Layout::Columns {
            return;
        }
        let q = self.query.borrow().clone();
        self.cols_path.replace(q.path.clone());
        // A search or a filter: the files found, in one column.
        let flat = q.flat();
        let mut views = Vec::new();
        let depth = if flat { 0 } else { q.path.len() };
        for k in 0..depth {
            let at = &q.path[..k];
            let key = self.col_key(at);
            let rows = self.cols.borrow().get(&key).cloned();
            let Some(rows) = rows else {
                self.ask_column(at.to_vec(), key);
                continue;
            };
            let store = gio::ListStore::new::<glib::BoxedAnyObject>();
            for r in &rows {
                store.append(&glib::BoxedAnyObject::new(r.clone()));
            }
            let sel = gtk4::SingleSelection::builder()
                .model(&store)
                .autoselect(false)
                .can_unselect(true)
                .build();
            if let Some(n) = rows
                .iter()
                .position(|r| matches!(r, Row::Folder(n, ..) if *n == q.path[k]))
            {
                sel.set_selected(n as u32);
            }
            let view = column_view(&self.ctx, &sel, None);
            view.add_css_class("up");
            let w = Rc::downgrade(self);
            sel.connect_selected_notify(move |s| {
                let Some(me) = w.upgrade() else { return };
                let Some(r) = s
                    .selected_item()
                    .and_downcast::<glib::BoxedAnyObject>()
                    .map(|b| b.borrow::<Row>().clone())
                else {
                    return;
                };
                // After the signal: the columns are drawn again.
                let my = me.seq.get();
                glib::idle_add_local_once(move || {
                    if me.seq.get() == my {
                        me.col_pick(k, r);
                    }
                });
            });
            views.push(view);
        }
        views.push(self.last_col.clone());
        for v in &views {
            let s = gtk4::ScrolledWindow::builder()
                .hscrollbar_policy(gtk4::PolicyType::Never)
                .width_request(style::px(230))
                .child(v)
                .css_classes(["files-col-box"])
                .build();
            self.cols_box.append(&s);
        }
        // The newest column in sight, and the keys where they were.
        views.pop();
        self.col_views.replace(views);
        self.columns_in_sight();
        if here {
            self.focus_files_soon();
        }
    }

    /// The rows of the folder `at` for a column.
    fn ask_column(self: &Rc<Self>, at: Vec<String>, key: String) {
        let mut q = self.query.borrow().clone();
        q.open(&at);
        q.sort = self.query.borrow().sort;
        q.kind = self.query.borrow().kind;
        let path = if self.inside.get() {
            "live/secret/list"
        } else {
            "live/files/list"
        };
        let (me, my) = (self.clone(), self.seq.get());
        self.ctx.post(path, q.ask(0), move |r| {
            let Ok(v) = r else { return };
            if me.seq.get() != my {
                return;
            }
            let s = Shown::read(&v);
            let rows = me.rows_of(&q, &s);
            me.cols.borrow_mut().insert(key, rows);
            me.draw_columns();
        });
    }

    /// The rows for the folder `q` from alpd's answer; the top folder of
    /// Columns also lists Files from devices (demo 0.35 `colItems`).
    fn rows_of(&self, q: &Query, s: &Shown) -> Vec<Row> {
        let t = &self.ctx.texts;
        let mut folders: Vec<(String, String, &'static str)> = s
            .folders
            .iter()
            .map(|f| {
                let words = folder_key(q, f)
                    .map_or_else(|| folder_words(&q.path, f).to_string(), |k| t.t(k));
                (f.clone(), words, folder_mark(&q.path, f))
            })
            .collect();
        if self.layout.get() == Layout::Columns
            && q.path.is_empty()
            && q.search.trim().is_empty()
            && q.format.is_none()
            && q.device.is_none()
            && !self.inside.get()
            && !s.devices.is_empty()
        {
            let words = t.t("files3.from_devices");
            let at = folders
                .iter()
                .position(|(_, w, _)| w.to_lowercase() > words.to_lowercase())
                .unwrap_or(folders.len());
            folders.insert(at, (files_view::DEVICES.to_string(), words, "phone"));
        }
        folders
            .into_iter()
            .map(|(n, w, m)| Row::Folder(n, w, m))
            .chain(s.files.iter().map(|f| Row::File(f.clone())))
            .collect()
    }

    /// A row chosen in column `k` (not the last): its folder opens, or its
    /// file is chosen in its own folder.
    fn col_pick(self: &Rc<Self>, k: usize, r: Row) {
        let mut path = self.query.borrow().path.clone();
        path.truncate(k);
        match r {
            Row::Folder(name, ..) => {
                if self.query.borrow().path.get(k) == Some(&name)
                    && self.query.borrow().path.len() == k + 1
                {
                    return;
                }
                path.push(name);
                self.pending.replace(None);
            }
            Row::File(f) => {
                self.pending.replace(Some(f.name));
            }
        }
        self.active.set(k);
        let mut q = self.query.borrow_mut();
        q.path = path;
        q.search.clear();
        q.device = None;
        drop(q);
        self.walk();
    }

    /// A folder chosen in the last column of Columns opens at once.
    fn column_picked(self: &Rc<Self>) {
        if self.layout.get() != Layout::Columns || self.filling.get() {
            return;
        }
        if let Some(Row::Folder(name, ..)) = self.row(self.picked.selected()) {
            let k = self.query.borrow().path.len();
            let (w, my) = (Rc::downgrade(self), self.seq.get());
            glib::idle_add_local_once(move || {
                if let Some(me) = w.upgrade()
                    && me.seq.get() == my
                {
                    me.active.set(k);
                    me.query.borrow_mut().enter(&name);
                    me.walk();
                }
            });
        }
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

    /// Ask alpd: the open folder from its start, or its next rows. From the
    /// start, the columns are asked for again too.
    fn load(self: &Rc<Self>, from_start: bool) {
        if from_start {
            self.cols.borrow_mut().clear();
        }
        self.ask_list(from_start);
    }

    /// [`Self::load`] for a step between folders: the columns already read
    /// stay, so they do not blink.
    fn walk(self: &Rc<Self>) {
        self.ask_list(true);
    }

    fn ask_list(self: &Rc<Self>, from_start: bool) {
        self.leave_bin();
        let growing = self.growing.take();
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
                    let mut page = Shown::read(&v);
                    if page.more && page.next <= offset {
                        // Never the same rows again.
                        page.more = false;
                    }
                    let old = me.shown.borrow().clone();
                    if growing {
                        page.keep_more_of(&old);
                    }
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
                Err(e) => {
                    me.note.say("bad", &me.ctx.err_text(&e));
                    // The files in view are still the earlier question's:
                    // that is where the person is.
                    let (inside, q) = me.drawn_query.borrow().clone();
                    if from_start && inside == me.inside.get() {
                        me.draw_menus(&q, &me.shown.borrow().clone());
                        me.draw_crumbs(&q);
                        me.query.replace(q);
                    }
                }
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
                me.load_grown();
            } else if let Some(me) = w.upgrade()
                && me.seq.get() == my
            {
                // Another page is in front: later, once this one is back.
                me.again(my);
            }
        });
    }

    /// [`Self::load`] while the list grows by itself: the rows "More"
    /// brought stay where nothing before them changed.
    fn load_grown(self: &Rc<Self>) {
        self.growing.set(true);
        self.load(true);
    }

    fn draw(self: &Rc<Self>, old: &Shown, from_start: bool) {
        let t = &self.ctx.texts;
        let q = self.query.borrow().clone();
        let s = self.shown.borrow().clone();
        let here = self.has_keys();
        if here {
            self.hold_keys();
        }
        self.draw_menus(&q, &s);
        self.draw_side(&q, &s);
        self.draw_crumbs(&q);
        let other_ticks = self.sorting_here(&q, &s);
        self.count_folders(&q, &s);
        // The same files again (while the list grows): nothing moves.
        let kept = if from_start { 0 } else { old.files.len() };
        if !from_start
            || s.folders != old.folders
            || s.files != old.files
            || s.folder_files != old.folder_files
            || other_ticks
            || self.rows.n_items() == 0
        {
            self.filling.set(true);
            let mut again = false;
            if from_start {
                self.leave_place(old, &q);
                // The same folder read again (the list grows): what was
                // chosen stays chosen.
                if *self.drawn_path.borrow() == q.path
                    && self.pending.borrow().is_none()
                    && let Some(r) = self.row(self.picked.selected())
                {
                    self.pending.replace(Some(r.name().to_string()));
                    again = true;
                }
                self.picked.set_selected(gtk4::INVALID_LIST_POSITION);
                self.rows.remove_all();
                let folders: Vec<glib::BoxedAnyObject> = self
                    .rows_of(
                        &q,
                        &Shown {
                            files: Vec::new(),
                            ..s.clone()
                        },
                    )
                    .into_iter()
                    .map(glib::BoxedAnyObject::new)
                    .collect();
                self.rows.extend_from_slice(&folders);
            }
            let new: Vec<glib::BoxedAnyObject> = s.files[kept.min(s.files.len())..]
                .iter()
                .map(|f| glib::BoxedAnyObject::new(Row::File(f.clone())))
                .collect();
            self.rows.extend_from_slice(&new);
            // A file chosen in an earlier column of Columns.
            let want = self.pending.take();
            if let Some(name) = want {
                let at = (0..self.rows.n_items())
                    .find(|i| self.row(*i).is_some_and(|r| r.name() == name));
                if let Some(at) = at {
                    self.picked.set_selected(at);
                    if !again {
                        self.active.set(q.path.len());
                    }
                }
            }
            self.filling.set(false);
            if from_start {
                self.draw_columns();
            }
        } else if from_start && *self.cols_path.borrow() != q.path {
            self.draw_columns();
        }
        self.drawn_path.replace(q.path.clone());
        self.drawn_query.replace((self.inside.get(), q.clone()));
        self.find_place(&s);
        if self.go_in.take() && self.layout.get() == Layout::Columns {
            self.active.set(q.path.len());
            self.first_of_last();
        }
        self.reading.set_visible(s.reading.is_some());
        if let Some(n) = s.reading {
            self.reading
                .set_label(&t.fill("files3.reading", &[("n", &n.to_string())]));
        }
        let left = s.all.saturating_sub(s.files.len() as u64);
        // alpd gives no more than so many of one question: never hidden.
        if s.reading.is_none() && !s.more && left > 0 {
            self.reading.set_visible(true);
            self.reading.set_label(&t.fill(
                "files3.cut",
                &[
                    (
                        "shown",
                        &alp_screen::model::home::number(s.files.len() as u64),
                    ),
                    ("n", &alp_screen::model::home::number(s.all)),
                ],
            ));
        }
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
        self.nothing
            .set_label(&t.t(if q.other_files() && q.search.trim().is_empty() {
                // Said at the top of the page.
                "files3.other.none"
            } else if asked {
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
        self.draw_pane();
        self.draw_sorting(&q, &s);
        if here {
            // Once the page stands: a list drawn just now has no rows yet.
            self.focus_files_soon();
        }
    }

    /// The folders of a phone say how much they hold (demo 0.42).
    fn count_folders(&self, q: &Query, s: &Shown) {
        let mut c = self.counts.borrow_mut();
        c.clear();
        if q.on_device().is_some() && !self.inside.get() {
            for f in &s.folders {
                let n = s.folder_count(f).unwrap_or(0);
                c.insert(f.clone(), count(&self.ctx.texts, "files3.n.files", n));
            }
        }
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
        let video = matches!(&chosen, Some(Row::File(f)) if f.kind == FileType::Video);
        self.preview.set_label(&t.t(if video && !self.inside.get() {
            "files3.play"
        } else {
            "files3.preview"
        }));
    }

    /// Space or Preview: the chosen file large; `play`: a video starts at
    /// once (Play video). `false`: none is chosen.
    fn preview_picked(self: &Rc<Self>, play: bool) -> bool {
        let n = self.picked.selected();
        match self.row(n) {
            Some(Row::File(_)) => {
                self.quick_look(n, play);
                true
            }
            _ => false,
        }
    }

    /// The large preview of row `n`, with the page's other files beside it.
    fn quick_look(self: &Rc<Self>, n: u32, play: bool) {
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
        let look = crate::quicklook::show(
            &self.ctx,
            &parent,
            files,
            at,
            crate::quicklook::Place {
                inside,
                act,
                play,
                kinds: {
                    let s = self.shown.borrow();
                    s.devices
                        .iter()
                        .cloned()
                        .zip(s.device_kinds.iter().cloned())
                        .collect()
                },
            },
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
        // The keys go on from the photo that was shown last.
        let w = Rc::downgrade(self);
        if let Some(l) = look {
            l.when_gone(move || {
                if let Some(me) = w.upgrade() {
                    me.focus_files_soon();
                }
            });
        }
    }

    fn draw_menus(&self, q: &Query, s: &Shown) {
        self.filling.set(true);
        // Letters typed since the question was asked stay: they are asked
        // for next (the entry waits 400 ms before it says so).
        let typed = self.search.text();
        if typed == self.search_known.borrow().as_str() && typed != q.search {
            self.search.set_text(&q.search);
        }
        *self.search_known.borrow_mut() = q.search.clone();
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
        let in_bin = self.in_bin.get();
        let mut v = if inside {
            files_view::side(&[], &[], &Query::default())
        } else {
            let (mut names, mut kinds) = (s.devices.clone(), s.device_kinds.clone());
            // The last photo of Other files was just moved: it stands in the
            // list as long as it is open.
            let other = files_view::OTHER_FILES;
            if q.other_files() && !names.iter().any(|n| n == other) {
                kinds.resize(names.len(), String::new());
                names.push(other.into());
                kinds.push("phone".into());
            }
            files_view::side(&names, &kinds, q)
        };
        if inside || in_bin {
            v.favorites.iter_mut().for_each(|p| p.on = false);
            v.devices.iter_mut().for_each(|p| p.on = false);
        }
        // Drawn again where it was scrolled to (the recycle bin is at its end).
        if let Some(sw) = self
            .side
            .ancestor(gtk4::ScrolledWindow::static_type())
            .and_downcast::<gtk4::ScrolledWindow>()
        {
            let at = sw.vadjustment().value();
            glib::idle_add_local_once(move || sw.vadjustment().set_value(at));
        }
        clear(&self.side);
        let heading = |key: &str| {
            let l = style::text(&t.t(key).to_uppercase(), &["files-side-head"], false);
            l.set_margin_top(style::px(10));
            l.set_margin_bottom(style::px(4));
            self.side.append(&l);
        };
        let editing = self.editing.get() && !inside;
        let place = |p: &Place, device: bool| {
            let off = self.hidden.borrow().has(p);
            // Taken out with "Edit list" (demo 0.37): only while editing,
            // with its box not ticked.
            if off && !editing {
                return;
            }
            let words = if p.label_is_key {
                t.t(&p.label)
            } else {
                p.label.clone()
            };
            let other = device && p.path.get(1).is_some_and(|n| n == files_view::OTHER_FILES);
            let (id, color) = if other {
                ("help", Tone::Orange)
            } else {
                place_icon(p)
            };
            let b = self.side_button(id, color, &words);
            if editing && files_view::Hidden::key(p).is_some() {
                let tick = gtk4::CheckButton::builder()
                    .active(!off)
                    .can_focus(false)
                    .can_target(false)
                    .build();
                if let Some(row) = b.child().and_downcast::<gtk4::Box>() {
                    row.prepend(&tick);
                }
                if off {
                    b.add_css_class("files-off");
                }
                let (me, p) = (self.clone(), p.clone());
                b.connect_clicked(move |_| {
                    me.hidden.borrow_mut().flip(&p);
                    let path = files_view::Hidden::path(&alp_screen::set::prefs_path());
                    let saved = me.hidden.borrow().save(&path);
                    if let Err(e) = saved {
                        eprintln!("alp-screen: files menu not saved: {}", e.kind());
                    }
                    let (q, s) = (me.query.borrow().clone(), me.shown.borrow().clone());
                    me.draw_side(&q, &s);
                });
                self.side.append(&b);
                return;
            }
            if p.on {
                b.add_css_class("on");
            }
            let (me, path) = (self.clone(), p.path.clone());
            if device {
                if !other {
                    b.set_tooltip_text(Some(&t.t("files3.device.tip")));
                }
                // Demo 0.30: the device's row stays marked, with a blue
                // "All files" pill while its files show in one list.
                let flat = !in_bin
                    && p.path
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
                } else if let (Some(row), Some(name)) = (b_row(&b), p.path.get(1)) {
                    let n = s.device_count(name).unwrap_or(0);
                    let l = style::text(&n.to_string(), &["dim-label", "files-bin-n"], false);
                    l.set_hexpand(true);
                    l.set_halign(gtk4::Align::End);
                    // Clear of the side list's scroll bar.
                    l.set_margin_end(style::px(12));
                    row.append(&l);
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
        if !inside {
            if editing {
                let n = style::text(&t.t("files3.edit.note"), &["files-note"], false);
                n.set_margin_top(style::px(4));
                self.side.append(&n);
            }
            let edit = gtk4::Button::builder()
                .label(t.t(if editing {
                    "files3.edit.done"
                } else {
                    "files3.edit"
                }))
                .tooltip_text(t.t("files3.edit.tip"))
                .css_classes(["flat", "files-tool", "files-edit"])
                .halign(gtk4::Align::Start)
                .margin_top(style::px(6))
                .build();
            let (me, q, s) = (self.clone(), q.clone(), s.clone());
            edit.connect_clicked(move |_| {
                me.editing.set(!me.editing.get());
                me.draw_side(&q, &s);
            });
            self.side.append(&edit);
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
        // The recycle bin, under the Secret folder (demo 0.38).
        let bin = self.side_button("trashw", Tone::Bad, &t.t("files3.bin"));
        if let (Some(row), Some(n)) = (b_row(&bin), self.bin_count.get()) {
            let l = style::text(&n.to_string(), &["dim-label", "files-bin-n"], false);
            l.set_hexpand(true);
            l.set_halign(gtk4::Align::End);
            // Clear of the side list's scroll bar.
            l.set_margin_end(style::px(12));
            row.append(&l);
        }
        if in_bin {
            bin.add_css_class("on");
        }
        let me = self.clone();
        bin.connect_clicked(move |_| me.open_bin());
        self.side.append(&bin);
    }

    /// How many files are in the recycle bin, for the side list.
    fn load_bin_count(self: &Rc<Self>) {
        let me = self.clone();
        self.ctx.run(
            |c| c.get("live/gallery/trash/count"),
            move |r| {
                me.bin_count.set(r.ok().and_then(|v| v["count"].as_u64()));
                let (q, s) = (me.query.borrow().clone(), me.shown.borrow().clone());
                me.draw_side(&q, &s);
            },
        );
    }

    /// The recycle bin instead of the files (demo 0.38): the tools, the
    /// path and the line under the files are hidden meanwhile.
    fn open_bin(self: &Rc<Self>) {
        // Also called by late answers: never over the lock page.
        if !self.ctx.open.get() {
            return;
        }
        self.leave_secret();
        self.seq.set(self.seq.get() + 1);
        self.in_bin.set(true);
        self.editing.set(false);
        self.ctx.stack.set_visible_child_name(PAGE);
        for w in &self.bin_hides {
            w.set_visible(false);
        }
        self.reading.set_visible(false);
        self.more.set_visible(false);
        self.move_folder.set_visible(false);
        self.hide_sorting();
        self.note.set("");
        clear(&self.bin);
        self.main.set_visible_child_name("bin");
        let (q, s) = (self.query.borrow().clone(), self.shown.borrow().clone());
        self.draw_side(&q, &s);
        let me = self.clone();
        let my = self.seq.get();
        self.ctx.run(
            |c| {
                (
                    c.get("live/gallery/trash/list"),
                    crate::advanced::trash_count(c),
                )
            },
            move |(r, total)| {
                if me.seq.get() != my || !me.in_bin.get() {
                    return;
                }
                match r {
                    Ok(v) => {
                        let items = files_view::BinItem::read(&v);
                        // The list is cut; the count says what is in the bin.
                        let total = match total {
                            Ok(n) => Some(n.max(items.len() as u64)),
                            Err(e) => {
                                me.note.say("bad", &me.ctx.err_text(&e));
                                None
                            }
                        };
                        me.bin_count.set(total);
                        me.draw_bin(&items, total);
                        let (q, s) = (me.query.borrow().clone(), me.shown.borrow().clone());
                        me.draw_side(&q, &s);
                    }
                    Err(e) => me.note.say("bad", &me.ctx.err_text(&e)),
                }
            },
        );
    }

    /// Back to the files: what the recycle bin hid shows again.
    fn leave_bin(&self) {
        if self.in_bin.replace(false) {
            for w in &self.bin_hides {
                w.set_visible(true);
            }
            clear(&self.bin);
        }
    }

    /// `total`: how many are in the bin; `None` when that cannot be read,
    /// and then nothing is offered that erases them all.
    fn draw_bin(self: &Rc<Self>, items: &[files_view::BinItem], total: Option<u64>) {
        let t = &self.ctx.texts;
        clear(&self.bin);
        let n = items.len() as u64;
        let head = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["files-bin-head"])
            .build();
        let sign = drawn("trashw", 28, Tone::Bad);
        sign.set_valign(gtk4::Align::Center);
        head.append(&sign);
        let words = col(2);
        words.set_hexpand(true);
        words.set_valign(gtk4::Align::Center);
        words.append(&line(&t.t("files3.bin"), &["files-bin-title"], 0));
        let sub = style::text(
            &t.t("files3.bin.sub"),
            &["dim-label", "files-bin-sub"],
            false,
        );
        sub.set_xalign(0.0);
        words.append(&style::with_more(&sub));
        head.append(&words);
        if total.is_some_and(|n| n > 0) {
            let empty = gtk4::Button::builder()
                .label(t.t("files3.bin.empty"))
                .css_classes(["destructive-action", "files-bin-empty"])
                .valign(gtk4::Align::Center)
                .build();
            let me = self.clone();
            empty.connect_clicked(move |_| me.empty_bin());
            head.append(&empty);
        }
        self.bin.append(&head);
        if n == 0 && total.unwrap_or(0) == 0 {
            let none = col(8);
            none.set_vexpand(true);
            none.set_valign(gtk4::Align::Center);
            none.add_css_class("files-bin-none");
            let sign = drawn("trashw", 54, Tone::Grey);
            sign.set_opacity(0.6);
            none.append(&sign);
            let b = style::text(&t.t("files3.bin.none"), &["files-bin-title"], false);
            b.set_halign(gtk4::Align::Center);
            none.append(&b);
            let l = style::text(&t.t("files3.bin.none.sub"), &["dim-label"], false);
            l.set_halign(gtk4::Align::Center);
            none.append(&l);
            self.bin.append(&none);
            return;
        }
        let list = col(6);
        for it in items {
            list.append(&self.bin_row(it));
        }
        let scroll = style::scroll(&list);
        scroll.set_vexpand(true);
        self.bin.append(&scroll);
        let Some(total) = total else { return };
        let words = if total > n {
            t.fill(
                "files3.bin.status.of",
                &[("shown", &n.to_string()), ("n", &total.to_string())],
            )
        } else {
            count(t, "files3.bin.status", total)
        };
        self.bin
            .append(&line(&words, &["dim-label", "files-status"], 0));
    }

    fn bin_row(self: &Rc<Self>, it: &files_view::BinItem) -> gtk4::Box {
        let t = &self.ctx.texts;
        let row = gtk4::Box::builder()
            .spacing(style::px(12))
            .css_classes(["files-bin-row"])
            .build();
        let thumb = gtk4::Box::builder()
            .width_request(style::px(44))
            .height_request(style::px(30))
            .css_classes(["files-bin-thumb"])
            .build();
        let (id, tone) = icon_of(it.kind);
        let sign = drawn(id, 22, tone);
        thumb.set_halign(gtk4::Align::Start);
        thumb.set_valign(gtk4::Align::Center);
        sign.set_size_request(style::px(44), style::px(30));
        thumb.append(&sign);
        row.append(&thumb);
        let name = line(&it.name, &[], 0);
        name.set_hexpand(true);
        row.append(&name);
        let device = if it.device.is_empty() {
            t.t("files3.bin.phone")
        } else {
            it.device.clone()
        };
        let kind = t.t(match it.kind {
            FileType::Video => "files3.kind.video",
            _ => "files3.kind.photo",
        });
        let meta = format!("{device} · {kind} · {}", size(it.size_bytes));
        row.append(&line(&meta, &["dim-label", "files-bin-meta"], 0));
        let left = line(
            &count(t, "files3.bin.left", it.days_left),
            &["dim-label", "files-bin-left"],
            0,
        );
        left.set_xalign(1.0);
        if it.days_left <= 14 {
            left.add_css_class("files-bin-low");
        }
        row.append(&left);
        let restore = gtk4::Button::builder()
            .label(t.t("files3.bin.restore"))
            .css_classes(["flat", "files-tool"])
            .build();
        let (me, id) = (self.clone(), it.id.clone());
        restore.connect_clicked(move |b| {
            b.set_sensitive(false);
            let me2 = me.clone();
            me.ctx.post(
                "live/gallery/trash/restore",
                json!({"ids": [id]}),
                move |r| {
                    // The person may be somewhere else by now. First: opening
                    // the bin clears the line.
                    if me2.in_bin.get() {
                        me2.open_bin();
                    }
                    match r {
                        Ok(_) => me2.ctx.note.say("ok", &me2.ctx.t("files3.bin.restored")),
                        Err(e) => me2.note.say("bad", &me2.ctx.err_text(&e)),
                    }
                },
            );
        });
        row.append(&restore);
        row
    }

    /// "Empty the recycle bin…": the same three warning screens and the
    /// ALP-OS Password as in Settings > Advanced, then back here.
    fn empty_bin(self: &Rc<Self>) {
        let (back, done) = (self.clone(), self.clone());
        crate::advanced::empty_bin(
            &self.ctx,
            self.bin.clone().upcast(),
            move || {
                back.ctx.stack.set_visible_child_name(PAGE);
                back.open_bin();
            },
            move |r| match r {
                Ok(()) => {
                    done.ctx.note.say("ok", &done.ctx.t("trash.emptied"));
                    done.open_bin();
                }
                Err(e) => done.ctx.fail(&e),
            },
        );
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
                // These rows are of a folder that is being left: the name
                // would go on to the new path.
                if self.drawn_query.borrow().1.path != self.query.borrow().path {
                    return;
                }
                self.query.borrow_mut().enter(&name);
                self.walk();
            }
            // A double click on a video plays it (demo 0.35).
            Some(Row::File(f)) => self.quick_look(n, f.kind == FileType::Video),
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

/// Run from the one test that has a display (lockdown.rs), against a
/// stand-in alpd on a socket.
#[cfg(test)]
pub(crate) mod checks {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    fn spin(done: impl Fn() -> bool) {
        let c = glib::MainContext::default();
        let start = std::time::Instant::now();
        while !done() && start.elapsed().as_secs() < 5 {
            c.iteration(false);
        }
    }

    /// `count`: what `trash/count` says; `None`: it fails.
    fn alpd(path: &std::path::Path, count: Arc<Mutex<Option<u64>>>) {
        let _ = std::fs::remove_file(path);
        let l = std::os::unix::net::UnixListener::bind(path).unwrap();
        let photo =
            gtk4::gdk_pixbuf::Pixbuf::new(gtk4::gdk_pixbuf::Colorspace::Rgb, false, 8, 1440, 1920)
                .unwrap();
        photo.fill(0x336699ff);
        let photo = photo.save_to_bufferv("png", &[]).unwrap();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let first = head.lines().next().unwrap_or_default();
                let (mut status, mut kind) = (200, "application/json");
                let body = if first.contains("small=1") {
                    kind = "image/png";
                    photo.clone()
                } else if first.contains("trash/list") {
                    json!({"items": [{"id": "a"}, {"id": "b"}]})
                        .to_string()
                        .into()
                } else if first.contains("trash/count") {
                    match *count.lock().unwrap() {
                        Some(n) => json!({"count": n}).to_string().into(),
                        None => {
                            status = 500;
                            b"{}".to_vec()
                        }
                    }
                } else if first.contains("files/list") {
                    // A long folder in two parts, and a short one in it.
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    let file = |i: u64| json!({"name": format!("{i}.jpg"), "kind": "photo", "id": i.to_string()});
                    if text.contains("\"Short\"") {
                        json!({"folders": [], "files": [file(1)], "all": 1})
                    } else if text.contains("\"offset\":0") {
                        json!({"folders": [{"name": "Short"}], "all": 600, "more": true, "next": 300,
                               "files": (0..300).map(file).collect::<Vec<_>>()})
                    } else {
                        json!({"folders": [], "all": 600, "more": false, "next": 600,
                               "files": (300..600).map(file).collect::<Vec<_>>()})
                    }
                    .to_string()
                    .into()
                } else {
                    json!({"folders": [{"name": "Hidden trip"}], "files": []})
                        .to_string()
                        .into()
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 {status} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(&body);
            }
        });
    }

    /// Any label under `w` that has `words`.
    fn says(w: &gtk4::Widget, words: &str) -> bool {
        w.downcast_ref::<gtk4::Label>()
            .is_some_and(|l| l.text().contains(words))
            || std::iter::successors(w.first_child(), |c| c.next_sibling()).any(|c| says(&c, words))
    }

    fn has_class(w: &gtk4::Widget, class: &str) -> bool {
        w.has_css_class(class)
            || std::iter::successors(w.first_child(), |c| c.next_sibling())
                .any(|c| has_class(&c, class))
    }

    pub fn run(base: &Ctx, win: &adw::ApplicationWindow) {
        let path = std::env::temp_dir().join(format!("alp-files3-{}.sock", std::process::id()));
        let count = Arc::new(Mutex::new(Some(3000)));
        alpd(&path, count.clone());
        let stack = gtk4::Stack::new();
        win.set_content(Some(&stack));
        let mut ctx = base.clone();
        ctx.texts = Rc::new(
            alp_screen::i18n::Texts::from_json(include_str!("../../../ui/live/i18n/en.json"))
                .unwrap(),
        );
        ctx.client = Arc::new(alp_screen::api::Client::unix(&path));
        ctx.stack = stack.clone();
        let me = FilesUi::new(&ctx, || {});

        // A small picture is kept at the tile's size, not the preview's.
        let _tile = tile_picture(
            &ctx,
            &json!({"gallery": "a"}),
            FileType::Photo,
            gtk4::Label::new(None).upcast(),
            (168, 112),
        );
        spin(|| SMALL.with_borrow(|m| !m.is_empty()));
        let side = SMALL.with_borrow(|m| {
            let t = m.values().next().unwrap().clone().unwrap();
            t.width().max(t.height())
        });
        let tile = style::px(168) * stack.scale_factor();
        assert!(side >= tile && side <= tile * 4 / 3, "kept {side} px");

        // Columns inside the Secret folder, then the lock while alpd is
        // still being asked.
        me.inside.set(true);
        me.set_layout(Layout::Columns);
        me.query.borrow_mut().enter("Hidden trip");
        me.load(true);
        spin(|| !me.cols.borrow().is_empty());
        assert!(!me.cols.borrow().is_empty(), "no column was read");
        me.load(false);
        let stale = me.col_key(&[]);
        me.cols.borrow_mut().insert("old".into(), Vec::new());
        me.load(true);
        assert!(!me.cols.borrow().contains_key("old"), "old list kept");
        me.cols.borrow_mut().insert(stale, Vec::new());
        me.ask_column(Vec::new(), "late".into());
        me.leave_secret();
        let until = std::time::Instant::now();
        spin(|| until.elapsed().as_millis() > 500);
        assert!(me.cols.borrow().is_empty(), "names kept after the lock");
        assert!(me.cols_path.borrow().is_empty());
        assert!(!says(stack.upcast_ref(), "Hidden trip"), "name on the page");

        // The recycle bin names how many it holds, not how many are listed.
        me.open_bin();
        spin(|| me.bin.first_child().is_some());
        let bin: &gtk4::Widget = me.bin.upcast_ref();
        assert!(says(bin, "2 of 3000"), "count of the cut list");
        assert!(has_class(bin, "files-bin-empty"));
        me.empty_bin();
        spin(|| stack.child_by_name("trash").is_some());
        let page = stack.child_by_name("trash").expect("warning page");
        assert!(says(&page, "3000"), "the warning's count");
        stack.remove(&page);

        // No count: no number, and nothing to empty blindly.
        *count.lock().unwrap() = None;
        me.empty_bin();
        let until = std::time::Instant::now();
        spin(|| until.elapsed().as_millis() > 500);
        assert!(
            stack.child_by_name("trash").is_none(),
            "warning without a count"
        );
        me.open_bin();
        spin(|| me.bin.first_child().is_some());
        assert!(!has_class(me.bin.upcast_ref(), "files-bin-empty"));
        assert!(me.bin_count.get().is_none());

        // Back in a long folder: where it was left, "More" too.
        me.leave_bin();
        for look in [Layout::Icons, Layout::List] {
            me.set_layout(look);
            me.query.borrow_mut().open(&[]);
            me.load(true);
            stack.set_visible_child_name(PAGE);
            win.present();
            spin(|| me.shown.borrow().files.len() == 300);
            me.load(false);
            spin(|| me.shown.borrow().files.len() == 600);
            let at = || {
                let w = me.looks.visible_child().unwrap();
                w.downcast::<gtk4::ScrolledWindow>().unwrap().vadjustment()
            };
            let want = 9000.0;
            spin(|| at().upper() - at().page_size() > want);
            at().set_value(want);
            assert_eq!(at().value(), want, "{look:?} is not long enough");
            me.query.borrow_mut().enter("Short");
            me.load(true);
            spin(|| me.shown.borrow().files.len() == 1);
            spin(|| at().value() < 1.0);
            assert!(at().value() < 1.0, "a folder opens at its start");
            me.query.borrow_mut().path.pop();
            me.load(true);
            let near = || (at().value() - want).abs() <= place::NEAR;
            spin(|| near() && me.places_found());
            assert_eq!(me.shown.borrow().files.len(), 600);
            assert!(near(), "{look:?}: back at {}", at().value());
        }

        win.set_content(None::<&gtk4::Widget>);
        let _ = std::fs::remove_file(&path);
    }
}
