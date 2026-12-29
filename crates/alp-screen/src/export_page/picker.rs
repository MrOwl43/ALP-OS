// SPDX-License-Identifier: AGPL-3.0-or-later
//! Choosing single files (demo 0.28 `picker24`), drawn from the pure model
//! [`alp_screen::picker_view`]: Finder and Gallery of Export, "Open in
//! Finder" of Import. A grid with ticks, filters above it, and beside it the
//! list of what is chosen. A drag with the mouse chooses what it touches.
//!
//! For archives of any size: alpd answers in pages, the next one is asked
//! for near the end of the grid, and small pictures are read only for cells
//! in view, a few at a time.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use alp_screen::api::Client;
use alp_screen::files_view::FileType;
use alp_screen::import_view::size;
use alp_screen::picker_view::{
    self, Chosen, Filters, Folder, Item, Mode, Page, archive_folders, go_words,
};
use gtk4::prelude::*;
use gtk4::{gdk, gdk_pixbuf, gio, glib};
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style::{self, Tone};

/// Small pictures read at one time.
const READERS: usize = 4;
/// A small picture is read up to this many bytes.
const SMALL_MAX: usize = 4 << 20;
/// Small pictures kept.
const KEPT: usize = 300;
/// Typing goes on: only the last words are looked for.
const TYPED: Duration = Duration::from_millis(400);

/// What to choose from, and where the choice goes.
#[derive(Clone)]
pub struct Start {
    pub mode: Mode,
    /// The look the files are of (Import).
    pub look: Option<u64>,
    /// The disk's name (Import).
    pub source: Option<String>,
    /// The disk to read from (Import).
    pub from: Option<String>,
    /// The card's folders (Import; the archive's come from alpd).
    pub folders: Vec<Folder>,
    /// The disk to copy to (Export).
    pub to: Option<String>,
}

/// A disk to copy to: its id and the words for it.
pub type Disk = (String, String);

/// What the list beside the grid shows.
#[derive(Clone)]
enum Entry {
    Group(usize),
    File(Item),
}

/// A cell in view.
struct Shown {
    item: gtk4::ListItem,
    cell: gtk4::Box,
    tick: gtk4::Image,
    picture: gtk4::Picture,
}

pub struct Picker {
    ctx: Ctx,
    page: &'static str,
    start: RefCell<Start>,
    filters: RefCell<Filters>,
    chosen: RefCell<Chosen>,
    all: Cell<u64>,
    more: Cell<bool>,
    next: Cell<u64>,
    loading: Cell<bool>,
    /// Bumped on every new question: a late answer is dropped.
    seq: Cell<u32>,
    sum_seq: Cell<u32>,
    /// Files chosen; `None` while alpd counts.
    count: Cell<Option<u64>>,
    /// The count is only so far (the list of photos is still read).
    partial: Cell<bool>,
    /// The last count failed: its line goes with the next good one.
    uncounted: Cell<bool>,
    filling: Cell<bool>,
    going: Cell<bool>,
    /// Counts the openings: an answer to an earlier one changes nothing.
    opening: Cell<u32>,
    rows: gio::ListStore,
    side: gio::ListStore,
    cells: RefCell<HashMap<String, Shown>>,
    pictures: RefCell<Pictures>,
    // The page.
    title: gtk4::Label,
    source: gtk4::Label,
    to_box: gtk4::Box,
    to: gtk4::DropDown,
    disks: RefCell<Vec<Disk>>,
    device: gtk4::DropDown,
    folder: gtk4::DropDown,
    folders: RefCell<Vec<Folder>>,
    format: gtk4::DropDown,
    search: gtk4::SearchEntry,
    grid: gtk4::GridView,
    scroll: gtk4::ScrolledWindow,
    looks: gtk4::Stack,
    deep: gtk4::Label,
    selected: gtk4::Label,
    all_button: gtk4::Button,
    aside: gtk4::Box,
    side_looks: gtk4::Stack,
    side_list: gtk4::ListView,
    note: style::Note,
    go: gtk4::Button,
    frame: gtk4::Box,
    on_cancel: Rc<dyn Fn()>,
    on_done: Rc<dyn Fn()>,
}

/// Small pictures: what is there, and what waits.
#[derive(Default)]
struct Pictures {
    /// `None`: there is none.
    kept: HashMap<String, Option<gdk::Texture>>,
    order: VecDeque<String>,
    waiting: Vec<Item>,
    /// Being read now.
    active: HashSet<String>,
    readers: usize,
}

impl Pictures {
    fn keep(&mut self, id: String, t: Option<gdk::Texture>) {
        if self.kept.insert(id.clone(), t).is_none() {
            self.order.push_back(id);
        }
        while self.order.len() > KEPT {
            if let Some(old) = self.order.pop_front() {
                self.kept.remove(&old);
            }
        }
    }
}

/// Reads a small picture and makes it as small as its cell: it fits a box
/// of `px` by `px`. On a worker. `Some(None)`: it has none; `None`: alpd did
/// not answer, so nobody knows yet.
pub(crate) fn read_small(
    c: &Client,
    from: Option<&str>,
    key: &Value,
    px: i32,
) -> Option<Option<gdk::Texture>> {
    match c.view_small(from, key, SMALL_MAX) {
        Ok((kind, bytes)) => Some(small_picture(&kind, bytes, px)),
        Err(e) if e.status == 0 => None,
        Err(_) => Some(None),
    }
}

fn small_picture(kind: &str, bytes: Vec<u8>, px: i32) -> Option<gdk::Texture> {
    /// Unpacked one at a time: a screenful of whole previews at once would
    /// take the screen's memory.
    static UNPACK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = UNPACK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let s = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(bytes));
    let p =
        gdk_pixbuf::Pixbuf::from_stream_at_scale(&s, px, px, true, gio::Cancellable::NONE).ok()?;
    // Alpd says how a camera's own small picture has to be turned; a whole
    // photo says it itself.
    use gdk_pixbuf::PixbufRotation as R;
    let p = match kind.split_once("turn=").map(|(_, t)| t) {
        Some("90") => p.rotate_simple(R::Clockwise),
        Some("180") => p.rotate_simple(R::Upsidedown),
        Some("270") => p.rotate_simple(R::Counterclockwise),
        _ => p.apply_embedded_orientation(),
    }?;
    Some(gdk::Texture::for_pixbuf(&p))
}

fn icon_of(kind: FileType) -> (&'static str, Tone) {
    match kind {
        FileType::Photo => ("alp:pics", Tone::Blue),
        FileType::Video => ("alp:film", Tone::Teal),
        FileType::Document => ("alp:doc", Tone::Blue),
        FileType::Other => ("alp:tag", Tone::Violet),
    }
}

fn column(space: i32) -> gtk4::Box {
    gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(style::px(space))
        .build()
}

fn row(space: i32) -> gtk4::Box {
    gtk4::Box::builder().spacing(style::px(space)).build()
}

/// One line of plain text that never makes its place wider.
fn line(words: &str, classes: &[&str]) -> gtk4::Label {
    gtk4::Label::builder()
        .label(words)
        .css_classes(classes.to_vec())
        .xalign(0.0)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build()
}

fn menu(ctx: &Ctx, name: &str) -> gtk4::DropDown {
    let d = gtk4::DropDown::from_strings(&[]);
    // A long menu can be searched.
    d.set_expression(Some(gtk4::PropertyExpression::new(
        gtk4::StringObject::static_type(),
        gtk4::Expression::NONE,
        "string",
    )));
    d.set_search_match_mode(gtk4::StringFilterMatchMode::Substring);
    style::name(&d, &ctx.t(name));
    d.set_valign(gtk4::Align::Center);
    d
}

fn fill(d: &gtk4::DropDown, words: &[String], on: usize) {
    let same = d.model().is_some_and(|m| {
        m.n_items() as usize == words.len()
            && words.iter().enumerate().all(|(n, w)| {
                m.item(n as u32)
                    .and_downcast::<gtk4::StringObject>()
                    .is_some_and(|o| o.string() == w.as_str())
            })
    });
    if !same {
        let w: Vec<&str> = words.iter().map(String::as_str).collect();
        d.set_model(Some(&gtk4::StringList::new(&w)));
        d.set_enable_search(words.len() > 12);
    }
    d.set_selected(on as u32);
}

/// Space ticks, as on every other tick; the lists know only Enter.
fn space_presses(list: &impl IsA<gtk4::Widget>) {
    let k = gtk4::EventControllerKey::new();
    k.set_propagation_phase(gtk4::PropagationPhase::Capture);
    k.connect_key_pressed(|k, key, _, _| {
        if key != gdk::Key::space {
            return glib::Propagation::Proceed;
        }
        if let Some(f) = k.widget().and_then(|w| w.root()).and_then(|r| r.focus()) {
            f.activate();
        }
        glib::Propagation::Stop
    });
    list.add_controller(k);
}

fn boxed<T: Clone + 'static>(o: Option<glib::Object>) -> Option<T> {
    let b = o.and_downcast::<glib::BoxedAnyObject>()?;
    Some(b.borrow::<T>().clone())
}

impl Picker {
    pub fn new(
        ctx: &Ctx,
        page: &'static str,
        on_cancel: impl Fn() + 'static,
        on_done: impl Fn() + 'static,
    ) -> Rc<Self> {
        Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let act = |f: fn(&Rc<Self>)| {
                let w = weak.clone();
                move || {
                    if let Some(me) = w.upgrade() {
                        f(&me);
                    }
                }
            };
            let title = style::text("", &["title-2"], false);
            let source = line("", &["dim-label"]);
            source.set_hexpand(true);
            let to = menu(ctx, "export3.to");
            to.set_width_request(style::px(220));
            let to_box = row(8);
            to_box.add_css_class("files-tools");
            to_box.append(&gtk4::Label::new(Some(&ctx.t("export3.to"))));
            to_box.append(&to);
            let head = row(12);
            head.append(&title);
            head.append(&source);
            head.append(&to_box);

            let device = menu(ctx, "picker.device");
            let folder = menu(ctx, "picker.folder");
            let format = menu(ctx, "files3.formats");
            let search = gtk4::SearchEntry::builder()
                .placeholder_text(ctx.t("picker.search"))
                .hexpand(true)
                .valign(gtk4::Align::Center)
                .build();
            style::name(&search, &ctx.t("picker.search"));
            let all = gtk4::Button::builder()
                .label(ctx.t("picker.all"))
                .css_classes(["flat", "files-tool"])
                .valign(gtk4::Align::Center)
                .build();
            let f = act(|me| me.all());
            all.connect_clicked(move |_| f());
            let tools = row(8);
            tools.add_css_class("files-tools");
            for w in [
                device.upcast_ref::<gtk4::Widget>(),
                folder.upcast_ref(),
                format.upcast_ref(),
                search.upcast_ref(),
                all.upcast_ref(),
            ] {
                tools.append(w);
            }

            // The grid.
            let rows = gio::ListStore::new::<glib::BoxedAnyObject>();
            let f = gtk4::SignalListItemFactory::new();
            let w = weak.clone();
            f.connect_bind(move |_, i| {
                if let Some(me) = w.upgrade()
                    && let Some(i) = i.downcast_ref::<gtk4::ListItem>()
                {
                    me.bind(i);
                }
            });
            let w = weak.clone();
            f.connect_unbind(move |_, i| {
                let Some(i) = i.downcast_ref::<gtk4::ListItem>() else {
                    return;
                };
                if let (Some(me), Some(x)) = (w.upgrade(), boxed::<Item>(i.item())) {
                    let mine = me.cells.borrow().get(&x.id).is_some_and(|s| s.item == *i);
                    if mine {
                        me.cells.borrow_mut().remove(&x.id);
                    }
                }
                i.set_child(None::<&gtk4::Widget>);
            });
            let grid = gtk4::GridView::builder()
                .model(&gtk4::NoSelection::new(Some(rows.clone())))
                .factory(&f)
                .min_columns(2)
                .max_columns(12)
                .single_click_activate(true)
                .tab_behavior(gtk4::ListTabBehavior::Item)
                .css_classes(["pick-grid"])
                .build();
            style::name(&grid, &ctx.t("picker.hint"));
            let w = weak.clone();
            grid.connect_activate(move |_, n| {
                if let Some(me) = w.upgrade() {
                    me.press(n);
                }
            });
            space_presses(&grid);
            let scroll = style::scroll(&grid);
            let w = weak.clone();
            scroll.vadjustment().connect_value_changed(move |a| {
                if a.value() + 2.0 * a.page_size() > a.upper()
                    && let Some(me) = w.upgrade()
                {
                    me.go_on();
                }
            });
            let frame = gtk4::Box::builder()
                .css_classes(["pick-frame"])
                .halign(gtk4::Align::Start)
                .valign(gtk4::Align::Start)
                .can_target(false)
                .visible(false)
                .build();
            let over = gtk4::Overlay::builder()
                .child(&scroll)
                .overflow(gtk4::Overflow::Hidden)
                .build();
            over.add_overlay(&frame);
            let none = style::text(&ctx.t("picker.none"), &["dim-label"], true);
            none.set_vexpand(true);
            let wait = gtk4::Spinner::builder()
                .spinning(true)
                .vexpand(true)
                .build();
            let looks = gtk4::Stack::builder().vexpand(true).hexpand(true).build();
            looks.add_named(&over, Some("grid"));
            looks.add_named(&none, Some("none"));
            looks.add_named(&wait, Some("wait"));
            let deep = style::text(&ctx.t("picker.deep"), &["caption", "dim-label"], false);
            deep.set_visible(false);
            let deep_box = style::with_more(&deep);
            let left = column(8);
            left.append(&looks);
            left.append(&deep_box);

            // What is chosen.
            let selected = line("", &["heading"]);
            selected.set_hexpand(true);
            let clear = gtk4::Button::builder()
                .label(ctx.t("picker.clear"))
                .css_classes(["flat", "files-tool"])
                .build();
            let f = act(|me| me.clear());
            clear.connect_clicked(move |_| f());
            let top = row(8);
            top.append(&selected);
            top.append(&clear);
            let side = gio::ListStore::new::<glib::BoxedAnyObject>();
            let f = gtk4::SignalListItemFactory::new();
            let w = weak.clone();
            f.connect_bind(move |_, i| {
                if let (Some(me), Some(i)) = (w.upgrade(), i.downcast_ref::<gtk4::ListItem>()) {
                    me.bind_side(i);
                }
            });
            let side_list = gtk4::ListView::builder()
                .model(&gtk4::NoSelection::new(Some(side.clone())))
                .factory(&f)
                .single_click_activate(true)
                .tab_behavior(gtk4::ListTabBehavior::Item)
                .build();
            style::name(&side_list, &ctx.t("picker.hint"));
            let w = weak.clone();
            side_list.connect_activate(move |_, n| {
                if let Some(me) = w.upgrade() {
                    me.take_side(n);
                }
            });
            space_presses(&side_list);
            let hint = style::text(&ctx.t("picker.hint"), &["dim-label"], false);
            hint.set_valign(gtk4::Align::Start);
            let side_looks = gtk4::Stack::builder().vexpand(true).build();
            side_looks.add_named(&hint, Some("hint"));
            side_looks.add_named(&style::scroll(&side_list), Some("list"));
            let aside = column(12);
            aside.add_css_class("pick-side");
            aside.set_size_request(style::px(260), -1);
            aside.set_hexpand(false);
            aside.append(&top);
            aside.append(&side_looks);

            let both = row(16);
            both.set_vexpand(true);
            both.append(&left);
            both.append(&aside);
            let note = style::Note::new("warn", "");
            let inside = column(13);
            for s in [
                gtk4::prelude::WidgetExt::set_margin_top,
                gtk4::prelude::WidgetExt::set_margin_bottom,
                gtk4::prelude::WidgetExt::set_margin_start,
                gtk4::prelude::WidgetExt::set_margin_end,
            ] {
                s(&inside, style::px(18));
            }
            inside.append(&head);
            inside.append(&tools);
            inside.append(&note.root);
            inside.append(&both);

            let cancel = gtk4::Button::builder()
                .label(ctx.t("picker.cancel"))
                .css_classes(["pill"])
                .build();
            let f = act(|me| (me.on_cancel)());
            cancel.connect_clicked(move |_| f());
            let go = gtk4::Button::builder()
                .css_classes(["suggested-action", "pill"])
                .build();
            let f = act(|me| me.start_copy());
            go.connect_clicked(move |_| f());
            let foot = row(12);
            foot.append(&cancel);
            foot.append(&gtk4::Box::builder().hexpand(true).build());
            foot.append(&go);
            let whole = column(0);
            // Over the whole width: the scroll bar is at the right edge.
            let window = style::window(&inside, 8000);
            window.set_margin_end(0);
            whole.append(&window);
            whole.append(&style::foot_bar(foot.upcast_ref()));
            ctx.stack.add_named(&whole, Some(page));

            for d in [&device, &folder, &format] {
                let f = act(|me| me.menus_changed());
                d.connect_selected_notify(move |_| f());
            }
            let f = act(|me| me.say_go());
            to.connect_selected_notify(move |_| f());
            let w = weak.clone();
            search.set_search_delay(TYPED.as_millis() as u32);
            search.connect_search_changed(move |s| {
                if let Some(me) = w.upgrade()
                    && !me.filling.get()
                    && me.filters.borrow().search != s.text().as_str()
                {
                    me.filters.borrow_mut().search = s.text().to_string();
                    me.load(true);
                }
            });
            drag(weak, &over);

            Picker {
                ctx: ctx.clone(),
                page,
                start: RefCell::new(Start {
                    look: None,
                    mode: Mode::Finder,
                    source: None,
                    from: None,
                    folders: Vec::new(),
                    to: None,
                }),
                filters: RefCell::default(),
                chosen: RefCell::default(),
                all: Cell::new(0),
                more: Cell::new(false),
                next: Cell::new(0),
                loading: Cell::new(false),
                seq: Cell::new(0),
                sum_seq: Cell::new(0),
                count: Cell::new(Some(0)),
                partial: Cell::new(false),
                uncounted: Cell::new(false),
                filling: Cell::new(false),
                going: Cell::new(false),
                opening: Cell::new(0),
                rows,
                side,
                cells: RefCell::default(),
                pictures: RefCell::default(),
                title,
                source,
                to_box,
                to,
                disks: RefCell::default(),
                device,
                folder,
                folders: RefCell::default(),
                format,
                search,
                grid,
                scroll,
                looks,
                deep,
                selected,
                all_button: all,
                aside,
                side_looks,
                side_list,
                note,
                go,
                frame,
                on_cancel: Rc::new(on_cancel),
                on_done: Rc::new(on_done),
            }
        })
    }

    /// Opens the page with nothing chosen.
    pub fn open(self: &Rc<Self>, s: Start) {
        let t = &self.ctx;
        self.title.set_label(&t.t(match s.mode {
            Mode::Gallery => "picker.gallery",
            Mode::Photo => "picker.photo",
            Mode::Finder | Mode::Import => "picker.finder",
        }));
        style::name(
            &self.grid,
            &t.t(if s.mode == Mode::Photo {
                "picker.photo"
            } else {
                "picker.hint"
            }),
        );
        // One photo needs no list of what is chosen.
        self.aside.set_visible(s.mode != Mode::Photo);
        self.all_button.set_visible(s.mode != Mode::Photo);
        let name = s.source.clone();
        self.source
            .set_label(&name.unwrap_or_else(|| t.t("picker.archive")));
        self.to_box
            .set_visible(matches!(s.mode, Mode::Finder | Mode::Gallery));
        self.device
            .set_visible(matches!(s.mode, Mode::Gallery | Mode::Photo));
        self.filling.set(true);
        self.search.set_text("");
        *self.folders.borrow_mut() = s.folders.clone();
        let words = |first: &str, more: &[Folder]| -> Vec<String> {
            let mut w = vec![t.t(first)];
            w.extend(more.iter().map(|f| f.words.clone()));
            w
        };
        fill(&self.folder, &words("picker.folders", &s.folders), 0);
        fill(&self.device, &[t.t("picker.devices")], 0);
        fill(&self.format, &[t.t("files3.formats.all")], 0);
        self.filling.set(false);
        *self.filters.borrow_mut() = Filters::default();
        *self.chosen.borrow_mut() = Chosen::default();
        {
            let mut p = self.pictures.borrow_mut();
            *p = Pictures {
                readers: p.readers,
                ..Pictures::default()
            };
        }
        *self.start.borrow_mut() = s;
        self.going.set(false);
        self.opening.set(self.opening.get().wrapping_add(1));
        self.note.set("");
        self.draw_disks();
        self.changed();
        self.ctx.go(self.page);
        self.load(true);
        self.search.grab_focus();
    }

    /// The person is on this page.
    pub fn on_screen(&self) -> bool {
        self.ctx.stack.visible_child_name().as_deref() == Some(self.page)
    }

    /// The disks an export can write to.
    pub fn set_disks(&self, disks: Vec<Disk>) {
        if *self.disks.borrow() != disks {
            let on = self.disk();
            *self.disks.borrow_mut() = disks;
            if on.is_some() {
                self.start.borrow_mut().to = on;
            }
            self.draw_disks();
        }
    }

    fn draw_disks(&self) {
        let disks = self.disks.borrow().clone();
        let on = self.start.borrow().to.clone();
        let words = if disks.is_empty() {
            vec![self.ctx.t("export3.to.none")]
        } else {
            disks.iter().map(|d| d.1.clone()).collect()
        };
        // The first one only when none was chosen yet: when the chosen disk
        // is unplugged, a copy never goes to a disk nobody chose.
        let at = disks.iter().position(|d| Some(&d.0) == on.as_ref());
        fill(&self.to, &words, at.unwrap_or(0));
        if at.is_none() && on.is_some() && !disks.is_empty() {
            self.to.set_selected(gtk4::INVALID_LIST_POSITION);
        }
        self.to.set_sensitive(!disks.is_empty());
        self.say_go();
    }

    /// The disk to copy to.
    pub fn disk(&self) -> Option<String> {
        self.disks
            .borrow()
            .get(self.to.selected() as usize)
            .map(|d| d.0.clone())
    }

    fn mode(&self) -> Mode {
        self.start.borrow().mode
    }

    fn menus_changed(self: &Rc<Self>) {
        if self.filling.get() {
            return;
        }
        let after = |d: &gtk4::DropDown| (d.selected() as usize).checked_sub(1);
        let words = |d: &gtk4::DropDown| {
            after(d)?;
            let o = d.selected_item().and_downcast::<gtk4::StringObject>()?;
            Some(o.string().to_string())
        };
        {
            let mut f = self.filters.borrow_mut();
            let device = words(&self.device);
            let folders = self.folders.borrow();
            f.folder = after(&self.folder).and_then(|n| folders.get(n).cloned());
            if f.device != device
                && let Some(d) = &device
                && f.folder
                    .as_ref()
                    .is_some_and(|x| x.path.get(1).is_some_and(|y| y != d))
            {
                // As the demo: a folder of another device is no folder here.
                f.folder = None;
            }
            f.device = device;
            f.format = words(&self.format).map(|x| x.to_lowercase());
        }
        self.load(true);
    }

    /// The items of the grid, changed by `f`.
    fn with_items<T>(&self, f: impl FnOnce(&mut [Item]) -> T) -> T {
        let boxes: Vec<glib::BoxedAnyObject> = (0..self.rows.n_items())
            .filter_map(|n| self.rows.item(n).and_downcast())
            .collect();
        let mut items: Vec<Item> = boxes.iter().map(|b| b.borrow::<Item>().clone()).collect();
        let r = f(&mut items);
        for (b, i) in boxes.iter().zip(items) {
            b.replace(i);
        }
        r
    }

    fn go_on(self: &Rc<Self>) {
        if self.more.get() && !self.loading.get() {
            self.load(false);
        }
    }

    /// Ask alpd: from the start, or the next files.
    fn load(self: &Rc<Self>, from_start: bool) {
        let my = self.seq.get() + 1;
        self.seq.set(my);
        self.loading.set(true);
        let mode = self.mode();
        let mut ask = self.filters.borrow().ask(mode);
        ask["offset"] = json!(if from_start { 0 } else { self.next.get() });
        ask["dirs"] = json!(from_start && mode != Mode::Import);
        ask["look"] = json!(self.start.borrow().look);
        ask["groups"] = self.chosen.borrow().group_asks();
        if from_start && self.rows.n_items() == 0 {
            self.looks.set_visible_child_name("wait");
        }
        let me = self.clone();
        self.ctx.post(picker_view::list_path(mode), ask, move |r| {
            if me.seq.get() != my {
                return;
            }
            me.loading.set(false);
            match r {
                Ok(v) => me.show(Page::read(&v), from_start),
                Err(e) => {
                    // The next scroll asks again: one page that failed is
                    // not the end of the list.
                    if from_start {
                        me.more.set(false);
                    }
                    if me.rows.n_items() == 0 {
                        me.looks.set_visible_child_name("none");
                    }
                    me.note.say("bad", &me.ctx.err_text(&e));
                }
            }
        });
    }

    fn show(self: &Rc<Self>, p: Page, from_start: bool) {
        self.all.set(p.all);
        self.more.set(p.more);
        self.next.set(p.next);
        if from_start {
            self.draw_menus(&p);
            self.rows.remove_all();
            self.scroll.vadjustment().set_value(0.0);
        }
        let new: Vec<glib::BoxedAnyObject> =
            p.items.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.rows.extend_from_slice(&new);
        let there = u64::from(self.rows.n_items());
        self.looks
            .set_visible_child_name(if there == 0 { "none" } else { "grid" });
        self.deep.set_visible(!p.more && there < p.all);
        // A page that does not fill the window has no end to scroll to.
        let w = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(me) = w.upgrade() {
                let a = me.scroll.vadjustment();
                if a.upper() <= a.page_size() * 1.5 && me.on_screen() {
                    me.go_on();
                }
            }
        });
    }

    fn draw_menus(&self, p: &Page) {
        let t = &self.ctx;
        let f = self.filters.borrow().clone();
        self.filling.set(true);
        let list = |first: &str, more: &[String], on: Option<&String>, up: bool| {
            let mut w = vec![t.t(first)];
            w.extend(
                more.iter()
                    .map(|x| if up { x.to_uppercase() } else { x.clone() }),
            );
            let at = more.iter().position(|x| Some(x) == on);
            (w, at.map_or(0, |n| n + 1))
        };
        let (w, on) = list("files3.formats.all", &p.formats, f.format.as_ref(), true);
        fill(&self.format, &w, on);
        if self.mode() != Mode::Import {
            let (w, on) = list("picker.devices", &p.devices, f.device.as_ref(), false);
            fill(&self.device, &w, on);
            let mut dirs = archive_folders(&p.dirs, &t.texts);
            // The menu can get shorter names with time; the open one stays.
            if let Some(x) = &f.folder
                && !dirs.iter().any(|d| d.path == x.path)
            {
                dirs.push(x.clone());
            }
            let words: Vec<String> = dirs.iter().map(|d| d.words.clone()).collect();
            let at = f.folder.as_ref().map(|x| &x.path);
            let on = dirs.iter().position(|d| Some(&d.path) == at);
            let (w, _) = list("picker.folders", &words, None, false);
            *self.folders.borrow_mut() = dirs;
            fill(&self.folder, &w, on.map_or(0, |n| n + 1));
        }
        self.filling.set(false);
    }

    /// Draws one cell.
    fn bind(self: &Rc<Self>, i: &gtk4::ListItem) {
        let Some(x) = boxed::<Item>(i.item()) else {
            return;
        };
        let cell = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(style::px(5))
            .css_classes(["pick-cell"])
            .width_request(style::px(152))
            .build();
        let over = gtk4::Overlay::builder()
            .css_classes(["pick-picture"])
            .overflow(gtk4::Overflow::Hidden)
            .height_request(style::px(72))
            .build();
        let (id, tone) = icon_of(x.kind);
        let icon = style::glyph(id, tone, 34);
        icon.set_halign(gtk4::Align::Center);
        icon.set_valign(gtk4::Align::Center);
        over.set_child(Some(&icon));
        let picture = gtk4::Picture::builder()
            .content_fit(gtk4::ContentFit::Cover)
            .can_shrink(true)
            .visible(false)
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .build();
        over.add_overlay(&picture);
        if x.kind == FileType::Video {
            let play = gtk4::Image::from_icon_name("media-playback-start-symbolic");
            play.set_pixel_size(style::px(14));
            play.set_hexpand(true);
            let b = gtk4::Box::builder()
                .css_classes(["pick-play"])
                .halign(gtk4::Align::Center)
                .valign(gtk4::Align::Center)
                .build();
            b.append(&play);
            over.add_overlay(&b);
        }
        let tick = gtk4::Image::from_icon_name("object-select-symbolic");
        tick.set_pixel_size(style::px(12));
        tick.set_hexpand(true);
        let round = gtk4::Box::builder()
            .css_classes(["pick-tick"])
            .halign(gtk4::Align::End)
            .valign(gtk4::Align::Start)
            .build();
        round.append(&tick);
        over.add_overlay(&round);
        cell.append(&over);
        cell.append(&line(&x.name, &[]));
        let facts: Vec<String> = [x.day.clone(), size(x.bytes)]
            .into_iter()
            .filter(|w| !w.is_empty())
            .collect();
        cell.append(&line(&facts.join(" · "), &["caption", "dim-label"]));
        cell.set_tooltip_text(Some(&format!("{}\n{}", x.name, x.folder)));
        i.set_child(Some(&cell));
        let s = Shown {
            item: i.clone(),
            cell,
            tick,
            picture,
        };
        self.draw_tick(&s, &x);
        self.cells.borrow_mut().insert(x.id.clone(), s);
        self.want_picture(x);
    }

    fn draw_tick(&self, s: &Shown, x: &Item) {
        let on = self.chosen.borrow().has(x);
        if on {
            s.cell.add_css_class("on");
        } else {
            s.cell.remove_css_class("on");
        }
        s.tick.set_opacity(if on { 1.0 } else { 0.0 });
        let t = &self.ctx;
        let mut words = vec![x.name.clone(), t.t(x.kind.one_key()), x.day.clone()];
        if on {
            words.push(t.t("install.two.selected"));
        }
        s.item.set_accessible_label(&words.join(", "));
    }

    fn draw_ticks(&self) {
        for s in self.cells.borrow().values() {
            if let Some(x) = boxed::<Item>(s.item.item()) {
                self.draw_tick(s, &x);
            }
        }
    }

    // --- small pictures ---

    fn want_picture(self: &Rc<Self>, x: Item) {
        if x.small.is_null() || !matches!(x.kind, FileType::Photo | FileType::Video) {
            return;
        }
        let there = self.pictures.borrow().kept.get(&x.id).cloned();
        match there {
            Some(t) => self.put_picture(&x.id, t.as_ref()),
            None => {
                {
                    // Once each, the newest last.
                    let mut p = self.pictures.borrow_mut();
                    p.waiting.retain(|w| w.id != x.id);
                    if p.active.contains(&x.id) {
                        return;
                    }
                    p.waiting.push(x);
                }
                self.read_next();
            }
        }
    }

    fn put_picture(&self, id: &str, t: Option<&gdk::Texture>) {
        if let (Some(s), Some(t)) = (self.cells.borrow().get(id), t) {
            s.picture.set_paintable(Some(t));
            s.picture.set_visible(true);
        }
    }

    fn read_next(self: &Rc<Self>) {
        loop {
            let x = {
                let mut p = self.pictures.borrow_mut();
                if p.readers >= READERS {
                    return;
                }
                // The newest first: that is what is in view.
                let Some(x) = p.waiting.pop() else { return };
                if !self.cells.borrow().contains_key(&x.id) || p.kept.contains_key(&x.id) {
                    continue;
                }
                p.readers += 1;
                p.active.insert(x.id.clone());
                x
            };
            let (me, id) = (self.clone(), x.id.clone());
            let opening = self.opening.get();
            let from = self.start.borrow().from.clone();
            let px = style::px(190) * self.grid.scale_factor();
            self.ctx.run(
                move |c| read_small(c, from.as_deref(), &x.small, px),
                move |t| {
                    me.pictures.borrow_mut().readers -= 1;
                    // Not one of the page before, whose ids may be the same.
                    if me.opening.get() == opening {
                        me.pictures.borrow_mut().active.remove(&id);
                        // Not read this time: asked again when it is next
                        // in view.
                        if let Some(t) = t {
                            me.put_picture(&id, t.as_ref());
                            me.pictures.borrow_mut().keep(id, t);
                        }
                    }
                    me.read_next();
                },
            );
        }
    }

    // --- choosing ---

    fn press(self: &Rc<Self>, n: u32) {
        let Some(x) = boxed::<Item>(self.rows.item(n)) else {
            return;
        };
        if self.mode() == Mode::Photo {
            self.chosen.borrow_mut().only(&x);
        } else {
            let r = self.chosen.borrow_mut().toggle(&x);
            self.told(r);
        }
        self.changed();
    }

    fn told(&self, r: Result<(), picker_view::Full>) {
        match r {
            Ok(()) => self.note.set(""),
            Err(picker_view::Full) => self.note.say("warn", &self.ctx.t("picker.full")),
        }
    }

    fn all(self: &Rc<Self>) {
        if self.all.get() == 0 || self.loading.get() {
            return;
        }
        let (mode, f, all) = (self.mode(), self.filters.borrow().clone(), self.all.get());
        self.with_items(|items| self.chosen.borrow_mut().all(items, all, &f, mode));
        self.note.set("");
        self.changed();
    }

    fn clear(self: &Rc<Self>) {
        self.with_items(|items| self.chosen.borrow_mut().clear(items));
        self.note.set("");
        self.changed();
    }

    /// A row of the list beside the grid was pressed: it goes.
    fn take_side(self: &Rc<Self>, n: u32) {
        match boxed::<Entry>(self.side.item(n)) {
            Some(Entry::File(x)) => self.chosen.borrow_mut().remove(&x.id),
            Some(Entry::Group(g)) => {
                self.chosen.borrow_mut().remove_group(g);
                self.changed();
                self.load(true);
                return;
            }
            None => return,
        }
        self.changed();
    }

    fn bind_side(&self, i: &gtk4::ListItem) {
        let Some(e) = boxed::<Entry>(i.item()) else {
            return;
        };
        let (name, sub) = match &e {
            Entry::File(x) => (x.name.clone(), x.folder.clone()),
            Entry::Group(n) => {
                let c = self.chosen.borrow();
                let Some(g) = c.groups.get(*n) else { return };
                (
                    self.ctx
                        .fill("picker.group", &[("n", &g.files.to_string())]),
                    if g.words.is_empty() {
                        self.ctx.t("picker.group.any")
                    } else {
                        g.words.clone()
                    },
                )
            }
        };
        let words = column(0);
        words.set_hexpand(true);
        words.append(&line(&name, &[]));
        words.append(&line(&sub, &["caption", "dim-label"]));
        let b = row(8);
        b.append(&words);
        b.append(&gtk4::Image::from_icon_name("window-close-symbolic"));
        b.set_tooltip_text(Some(&sub));
        i.set_child(Some(&b));
        i.set_accessible_label(&self.ctx.fill("picker.remove", &[("name", &name)]));
    }

    /// The choice changed: ticks, the list beside, the number.
    fn changed(self: &Rc<Self>) {
        self.draw_ticks();
        let (entries, sum) = {
            let c = self.chosen.borrow();
            let mut v: Vec<glib::BoxedAnyObject> = (0..c.groups.len())
                .map(|n| glib::BoxedAnyObject::new(Entry::Group(n)))
                .collect();
            v.extend(
                c.files
                    .iter()
                    .map(|f| glib::BoxedAnyObject::new(Entry::File(f.clone()))),
            );
            (v, c.sum())
        };
        let (old, new) = (self.side.n_items(), entries.len() as u32);
        self.side.splice(0, old, &entries);
        self.side_looks
            .set_visible_child_name(if new == 0 { "hint" } else { "list" });
        if new > old {
            self.side_list
                .scroll_to(new - 1, gtk4::ListScrollFlags::NONE, None);
        }
        let my = self.sum_seq.get() + 1;
        self.sum_seq.set(my);
        self.count.set(sum.map(|(n, _)| n));
        self.partial.set(false);
        self.say_go();
        if sum.is_none() {
            // Groups can overlap: alpd counts, a moment after the last press.
            let me = self.clone();
            glib::timeout_add_local_once(Duration::from_millis(250), move || me.ask_sum(my));
        }
    }

    fn ask_sum(self: &Rc<Self>, my: u32) {
        if self.sum_seq.get() != my {
            return;
        }
        let ask =
            json!({"picked": self.chosen.borrow().picked(), "look": self.start.borrow().look});
        let me = self.clone();
        self.ctx
            .post(picker_view::sum_path(self.mode()), ask, move |r| {
                if me.sum_seq.get() != my {
                    return;
                }
                let n = r
                    .as_ref()
                    .ok()
                    .and_then(|v| v["chosen"].as_u64().or(v["files"].as_u64()));
                let r = r.and_then(|v| match n {
                    Some(_) => Ok(v),
                    None => Err(alp_screen::api::ApiError::unreachable()),
                });
                match r {
                    Ok(v) => {
                        if me.uncounted.replace(false) {
                            me.note.set("");
                        }
                        me.count.set(n);
                        me.partial.set(v["reading"] == true);
                        me.say_go();
                        // Again until the list of phone photos is whole.
                        if me.partial.get() {
                            glib::timeout_add_local_once(Duration::from_secs(3), move || {
                                me.ask_sum(my);
                            });
                        }
                    }
                    Err(e) => {
                        me.uncounted.set(true);
                        me.note.say("bad", &me.ctx.err_text(&e));
                        // "Finding" stays true: once more while someone waits.
                        glib::timeout_add_local_once(Duration::from_secs(5), move || {
                            if me.on_screen() {
                                me.ask_sum(my);
                            }
                        });
                    }
                }
            });
    }

    fn say_go(&self) {
        let t = &self.ctx.texts;
        let n = self.count.get();
        let words = n.map_or_else(|| "…".to_string(), |n| n.to_string());
        self.selected
            .set_label(&t.fill("picker.selected", &[("n", &words)]));
        let mode = self.mode();
        // The list of phone photos is still read: the number is not final,
        // and the copy waits for the whole list.
        let partial = self.partial.get() && n.is_some();
        if partial {
            self.selected
                .set_label(&t.fill("export3.reading.found", &[("n", &words)]));
        }
        self.go.set_label(&match n {
            _ if partial => t.t("export3.go"),
            Some(n) => go_words(t, mode, n),
            None => t.t("export3.finding"),
        });
        let to = matches!(mode, Mode::Import | Mode::Photo) || self.disk().is_some();
        self.go
            .set_sensitive(to && !self.going.get() && n.is_some_and(|n| n > 0 || partial));
    }

    fn start_copy(self: &Rc<Self>) {
        if self.going.replace(true) {
            return;
        }
        self.say_go();
        let picked = self.chosen.borrow().picked();
        let (path, ask) = match self.mode() {
            Mode::Import => (
                "live/media/import/start",
                json!({"picked": picked, "look": self.start.borrow().look}),
            ),
            Mode::Photo => {
                let key = self.chosen.borrow().files.first().map(|x| x.key.clone());
                ("live/home/background", json!({ "photo": key }))
            }
            _ => (
                "live/files/export/start",
                json!({"picked": picked, "media": self.disk()}),
            ),
        };
        let (me, my) = (self.clone(), self.opening.get());
        self.ctx.post(path, ask, move |r| {
            if me.opening.get() == my {
                me.going.set(false);
                me.say_go();
                match r {
                    // The person may be on another page by now.
                    Ok(_) if me.on_screen() => (me.on_done)(),
                    Ok(_) => {}
                    Err(e) => me.note.say("bad", &me.ctx.err_text(&e)),
                }
            }
            me.ctx.refresh();
        });
    }

    /// Chooses every cell in view that the frame touches (`a` and `b`: two
    /// corners in the grid's window).
    fn framed(self: &Rc<Self>, a: (f64, f64), b: (f64, f64)) {
        let mut hit: Vec<(u32, Item)> = Vec::new();
        for s in self.cells.borrow().values() {
            if let Some(r) = s.cell.compute_bounds(&self.scroll)
                && f64::from(r.x()) <= a.0.max(b.0)
                && f64::from(r.x() + r.width()) >= a.0.min(b.0)
                && f64::from(r.y()) <= a.1.max(b.1)
                && f64::from(r.y() + r.height()) >= a.1.min(b.1)
                && let Some(x) = boxed::<Item>(s.item.item())
                && !self.chosen.borrow().has(&x)
            {
                hit.push((s.item.position(), x));
            }
        }
        if hit.is_empty() {
            return;
        }
        hit.sort_by_key(|h| h.0);
        let r = hit
            .iter()
            .try_for_each(|(_, x)| self.chosen.borrow_mut().put(x));
        self.told(r);
        self.changed();
    }
}

/// A drag with the mouse chooses the files it touches, as in the demo: it
/// only adds, and scrolls at the edges.
fn drag(me: &std::rc::Weak<Picker>, over: &gtk4::Overlay) {
    #[derive(Clone, Copy)]
    struct Drag {
        /// Where it began, on the whole grid (not only what is in view).
        from: (f64, f64),
        now: (f64, f64),
        on: bool,
        /// Which drag this is: each has its own timer for the edges.
        run: u32,
    }
    let runs = Rc::new(Cell::new(0u32));
    let state: Rc<Cell<Option<Drag>>> = Rc::default();
    let g = gtk4::GestureDrag::builder()
        .button(gdk::BUTTON_PRIMARY)
        .propagation_phase(gtk4::PropagationPhase::Capture)
        .build();
    let draw = {
        let (me, state) = (me.clone(), state.clone());
        Rc::new(move || {
            let (Some(me), Some(d)) = (me.upgrade(), state.get()) else {
                return;
            };
            let up = me.scroll.vadjustment().value();
            let (w, h) = (f64::from(me.scroll.width()), f64::from(me.scroll.height()));
            let a = (d.from.0, d.from.1 - up);
            let b = (d.now.0.clamp(0.0, w), d.now.1.clamp(0.0, h));
            let (x, y) = (a.0.min(b.0).max(0.0), a.1.min(b.1).max(0.0));
            let (x2, y2) = (a.0.max(b.0).min(w), a.1.max(b.1).min(h));
            me.frame.set_margin_start(x as i32);
            me.frame.set_margin_top(y as i32);
            me.frame
                .set_size_request(((x2 - x) as i32).max(1), ((y2 - y) as i32).max(1));
            me.frame.set_visible(true);
            me.framed(a, b);
        })
    };
    {
        let (me, state) = (me.clone(), state.clone());
        g.connect_drag_begin(move |g, x, y| {
            state.set(None);
            let Some(me) = me.upgrade() else { return };
            // A finger scrolls; the bar at the side is for scrolling too.
            let finger = g
                .current_event_device()
                .is_some_and(|d| d.source() == gdk::InputSource::Touchscreen);
            if finger || me.mode() == Mode::Photo || x >= f64::from(me.grid.width()) {
                return;
            }
            let up = me.scroll.vadjustment().value();
            state.set(Some(Drag {
                from: (x, y + up),
                now: (x, y),
                on: false,
                run: {
                    runs.set(runs.get().wrapping_add(1));
                    runs.get()
                },
            }));
        });
    }
    {
        let (me, state, draw) = (me.clone(), state.clone(), draw.clone());
        g.connect_drag_update(move |g, dx, dy| {
            let Some(mut d) = state.get() else { return };
            let Some((x, y)) = g.start_point() else {
                return;
            };
            d.now = (x + dx, y + dy);
            if !d.on {
                if dx.hypot(dy) < 5.0 {
                    return;
                }
                d.on = true;
                g.set_state(gtk4::EventSequenceState::Claimed);
                // Scroll while the mouse is at an edge.
                let (me, state, draw) = (me.clone(), state.clone(), draw.clone());
                let run = d.run;
                glib::timeout_add_local(Duration::from_millis(16), move || {
                    let mine = state.get().filter(|d| d.run == run);
                    let (Some(me), Some(d)) = (me.upgrade(), mine) else {
                        return glib::ControlFlow::Break;
                    };
                    let a = me.scroll.vadjustment();
                    let step = if d.now.1 < 18.0 {
                        -10.0
                    } else if d.now.1 > f64::from(me.scroll.height()) - 18.0 {
                        10.0
                    } else {
                        return glib::ControlFlow::Continue;
                    };
                    let old = a.value();
                    a.set_value(old + step);
                    if a.value() != old {
                        draw();
                    }
                    glib::ControlFlow::Continue
                });
            }
            state.set(Some(d));
            draw();
        });
    }
    {
        let end = {
            let (me, state) = (me.clone(), state.clone());
            move || {
                state.set(None);
                if let Some(me) = me.upgrade() {
                    me.frame.set_visible(false);
                }
            }
        };
        let e = end.clone();
        g.connect_drag_end(move |_, _, _| e());
        g.connect_cancel(move |_, _| end());
    }
    over.add_controller(g);
}
