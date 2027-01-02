// SPDX-License-Identifier: AGPL-3.0-or-later
//! The finder on the screen (demo 0.70 `.f49`, ADR 0110): one component for
//! Files, its recycle bin and the Secret folder, for what Import and Export
//! take, and for a photo of one's own. What it shows, asks and says is
//! decided in `alp_screen::finder_view`; the files here only draw it and pass
//! on what the person does.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use alp_screen::api::ApiError;
use alp_screen::cable_view::Phone;
use alp_screen::drive_icons::Drive;
use alp_screen::files_view::FileType;
use alp_screen::finder_view::pick::{Count, Steps};
use alp_screen::finder_view::room::{Parts, Room, room};
use alp_screen::finder_view::rows::{self, Item, Rows};
use alp_screen::finder_view::side::{Menu, Offer};
use alp_screen::finder_view::{
    ALL, BEST, File, Folder, LARGEST, List, Look, SMALLEST, Source, State, Total, View, nothing,
};
use gtk4::glib;
use gtk4::prelude::*;
use serde_json::{Value, json};

use crate::dialogs::Ctx;
use crate::style;

mod asks;
mod cart;
mod cell;
#[cfg(test)]
pub(crate) mod checks;
mod choice;
mod chooser;
mod hands;
mod listing;
mod menu;
mod pane;
pub mod progress;
mod sheet;
mod side;
mod signs;
mod small;
mod tools;

/// The sign of a kind of file, where there is no picture of it.
pub fn kind_sign(k: FileType, size: i32) -> gtk4::Image {
    signs::sign(cell::icon_of(k), size)
}

use cell::{column_box, line, row_box};
use listing::{Listing, News, Question};
use sheet::Sheet;

/// Widths of the demo.
const SIDE_W: i32 = 206;
const DISKS_W: i32 = 238;
const PANE_W: i32 = 252;
const CART_W: i32 = 278;
/// Left and right of the window of Import and Export.
const AROUND: i32 = 28;
const COLUMN_W: i32 = 230;
const DAY_W: i32 = 150;
const KIND_W: i32 = 120;
const SIZE_W: i32 = 80;
/// At both sides of the files, and for the years beside a gallery.
const EDGE: i32 = 16;
const YEARS_W: i32 = 36;

/// While the list still grows it is asked for again this often.
const GROWS: Duration = Duration::from_secs(3);
/// A list that comes sooner than this needs no waiting sign.
const PATIENCE: Duration = Duration::from_millis(150);
/// Places whose row at the top is remembered.
const SPOTS: usize = 200;

/// What the finder asks of the page it stands on.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    /// Files: to these pages.
    Import,
    Export,
    Secret,
    EmptyBin,
    /// The choice for Export, as steps for alpd.
    ExportThese(Value),
    /// The choice, and its words, into the Secret folder.
    Hide(Value, Total),
    /// One file out of the Secret folder: its key and its name.
    Remove(Value, String),
    /// Import: another disk is to be read.
    Disk(String),
    /// Import: the photos of this phone go under this name.
    Whose(String),
    /// What is ticked, or what fits where, is another by now.
    Cart,
    /// The chooser: without a choice.
    Close,
}

/// A disk Import can read or Export can write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub id: String,
    pub name: String,
    pub drive: Drive,
    /// "Memory card · 64 GB", "612 GB free of 1 TB".
    pub sub: String,
    /// Bytes free, where it is written to.
    pub free: Option<u64>,
    /// A phone by cable.
    pub phone: bool,
}

/// Import: whose the phone is that is read now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub phone: Phone,
    pub name: String,
}

/// One list on the page: the open folder, or a column beside it.
struct Leaf {
    at: usize,
    sheet: Rc<Sheet>,
    /// What shows.
    now: RefCell<Option<Rc<Listing>>>,
    /// What was asked for and is not here yet.
    next: RefCell<Option<Rc<Listing>>>,
    root: gtk4::Widget,
}

/// The file or folder the person marked with one click.
#[derive(Clone, PartialEq)]
enum What {
    File(Box<File>),
    Folder(Vec<String>, Folder),
}

#[derive(Clone)]
struct Marked {
    at: usize,
    item: usize,
    what: What,
}

fn side_width(source: Source) -> i32 {
    match source {
        Source::Import => DISKS_W,
        _ => SIDE_W,
    }
}

thread_local! {
    static SMART: Cell<bool> = const { Cell::new(false) };
}

/// alpd's state says whether smart search is on: for a page whose list has
/// not come yet, or its field would change while the person looks at it.
pub fn smart_is(on: bool) {
    SMART.set(on);
}

/// What is done once the choice was counted.
type Then = Box<dyn FnOnce(&Rc<Finder>)>;

pub struct Finder {
    ctx: Ctx,
    pub root: gtk4::Overlay,
    frame: gtk4::Box,
    /// The files, and what is over and under them.
    mid: gtk4::Box,
    state: RefCell<State>,
    menu: RefCell<Menu>,
    offer: RefCell<Offer>,
    side: side::Side,
    tools: tools::Tools,
    pane: pane::Pane,
    /// The files, the waiting sign, or words on an empty page.
    main: gtk4::Stack,
    empty: gtk4::Box,
    wait_words: gtk4::Label,
    /// Import: what the person does on a phone first.
    allow: gtk4::Box,
    owner: RefCell<Option<Owner>>,
    /// The head of the list look, and the years beside the gallery.
    head: gtk4::Box,
    years: gtk4::Box,
    /// The lists beside each other; the first one is the open folder.
    holder: gtk4::Box,
    leaves: RefCell<Vec<Rc<Leaf>>>,
    columns: gtk4::ScrolledWindow,
    note: style::Note,
    /// A change that alpd is at, and the words while it lasts.
    working: Cell<bool>,
    work_no: Cell<u32>,
    work: style::Note,
    /// The line under the files and the slider, for the page's foot.
    pub status: gtk4::Box,
    status_words: gtk4::Label,
    status_clear: gtk4::Button,
    /// The list beside the files is hidden: its button stands here.
    status_hold: gtk4::Box,
    slider: gtk4::Box,
    scale: gtk4::Scale,
    said: gtk4::Box,
    /// The frame drawn with the mouse.
    band: gtk4::Box,
    said_no: Cell<u32>,
    /// Select is on.
    picking: Cell<bool>,
    /// What was ticked before the last click, for the chooser: the second
    /// click of two takes the first one back.
    before: RefCell<Steps>,
    /// The choice; in Import one for each disk.
    steps: RefCell<BTreeMap<String, Steps>>,
    counts: RefCell<BTreeMap<String, Count>>,
    counting: Cell<u32>,
    /// The count is of what is chosen now.
    counted: Cell<bool>,
    then: RefCell<Option<Then>>,
    marked: RefCell<Option<Marked>>,
    /// Copied with Ctrl+C: steps for alpd, and how many files.
    copied: RefCell<Option<(Value, u64)>>,
    cursor: Cell<Option<(usize, usize)>>,
    /// Where Shift begins.
    anchor: Cell<Option<(usize, usize)>>,
    words: Cell<bool>,
    /// The person showed or hid what stands beside the files.
    pane_on: Cell<Option<bool>>,
    /// The screen and the text size that the page was laid out for.
    fitted: Cell<(i32, f64)>,
    /// The list said whether smart search is on; `None` before the first.
    can_smart: Cell<Option<bool>>,
    look_only: Cell<bool>,
    disks: RefCell<Vec<Disk>>,
    /// Export: where to.
    target: RefCell<Option<String>>,
    /// The look at the disk that is open now (`state.import.look`).
    look: RefCell<Value>,
    hints: RefCell<Vec<String>>,
    help: RefCell<String>,
    /// The top item of each place the person was at.
    tops: RefCell<HashMap<String, usize>>,
    /// Back and Forward return to where the page was.
    returning: Cell<bool>,
    /// What the rows were drawn for.
    drawn: RefCell<String>,
    /// A file or folder to mark once its folder shows.
    seek: RefCell<Option<String>>,
    /// The place that was pressed last, when, and how it showed before.
    tapped: RefCell<Option<(String, Instant, View)>>,
    /// Bumped with every question.
    seq: Cell<u32>,
    out: Box<dyn Fn(Out)>,
}

/// What stands in the middle: the files, the waiting sign, or words.
struct Pages {
    main: gtk4::Stack,
    head: gtk4::Box,
    years: gtk4::Box,
    holder: gtk4::Box,
    columns: gtk4::ScrolledWindow,
    wait_words: gtk4::Label,
    allow: gtk4::Box,
    empty: gtk4::Box,
}

impl Pages {
    fn new(ctx: &Ctx) -> Self {
        let holder = row_box(0, &["fi-columns"]);
        let columns = gtk4::ScrolledWindow::builder()
            .vscrollbar_policy(gtk4::PolicyType::Never)
            .child(&holder)
            .vexpand(true)
            .build();
        let head = row_box(10, &["fi-lh"]);
        let years = column_box(2, &["fi-years"]);
        years.set_halign(gtk4::Align::End);
        years.set_valign(gtk4::Align::Center);
        let files = column_box(0, &[]);
        files.append(&head);
        files.append(&columns);
        let over = gtk4::Overlay::builder().child(&files).build();
        over.add_overlay(&years);

        let (wait, wait_words) = waiting();
        let allow = column_box(0, &["fi-allow"]);
        allow.set_valign(gtk4::Align::Center);
        allow.set_halign(gtk4::Align::Center);
        let empty = column_box(8, &["fi-empty"]);
        empty.set_valign(gtk4::Align::Center);
        let main = gtk4::Stack::builder()
            .vhomogeneous(false)
            .vexpand(true)
            .css_classes(["fi-main"])
            .focusable(true)
            .build();
        main.add_named(&over, Some("files"));
        main.add_named(&wait, Some("wait"));
        main.add_named(&style::scroll(&empty), Some("empty"));
        main.add_named(&style::scroll(&allow), Some("allow"));
        style::say(&main, &ctx.t("files3.title"));
        Pages {
            main,
            head,
            years,
            holder,
            columns,
            wait_words,
            allow,
            empty,
        }
    }
}

/// The line under the files, and the slider for their size.
struct Foot {
    status: gtk4::Box,
    words: gtk4::Label,
    clear: gtk4::Button,
    hold: gtk4::Box,
    slider: gtk4::Box,
    scale: gtk4::Scale,
}

impl Foot {
    fn new(ctx: &Ctx, size: i32) -> Self {
        let status = row_box(10, &["fi-status"]);
        let words = line("", &[]);
        let clear = gtk4::Button::builder()
            .label(ctx.t("files3.sort.clear"))
            .css_classes(["fi-link", "tile-btn"])
            .valign(gtk4::Align::Center)
            .build();
        let hold = row_box(0, &["fi-status-hold"]);
        status.append(&words);
        status.append(&clear);
        status.append(&hold);
        let scale = gtk4::Scale::with_range(
            gtk4::Orientation::Horizontal,
            f64::from(SMALLEST),
            f64::from(LARGEST),
            10.0,
        );
        scale.set_width_request(style::px(110));
        scale.set_draw_value(false);
        scale.set_focus_on_click(false);
        scale.set_value(f64::from(size));
        style::name(&scale, &ctx.t("files3.size"));
        let slider = row_box(6, &["fi-size"]);
        slider.append(&signs::sign("picture", 13));
        slider.append(&scale);
        slider.append(&signs::sign("picture", 20));
        Foot {
            status,
            words,
            clear,
            hold,
            slider,
            scale,
        }
    }
}

/// Over everything: what was done, and the frame drawn with the mouse.
fn layers(frame: &gtk4::Box) -> (gtk4::Overlay, gtk4::Box, gtk4::Box) {
    let root = gtk4::Overlay::builder().child(frame).vexpand(true).build();
    let said = row_box(12, &["fi-said"]);
    said.set_halign(gtk4::Align::Center);
    said.set_valign(gtk4::Align::End);
    said.set_visible(false);
    said.set_accessible_role(gtk4::AccessibleRole::Status);
    root.add_overlay(&said);
    let band = gtk4::Box::builder()
        .css_classes(["fi-band"])
        .halign(gtk4::Align::Start)
        .valign(gtk4::Align::Start)
        .can_target(false)
        .visible(false)
        .build();
    root.add_overlay(&band);
    (root, said, band)
}

fn waiting() -> (gtk4::Box, gtk4::Label) {
    let b = column_box(8, &["fi-empty"]);
    b.set_valign(gtk4::Align::Center);
    let s = gtk4::Spinner::builder()
        .spinning(true)
        .width_request(style::px(42))
        .height_request(style::px(42))
        .halign(gtk4::Align::Center)
        .build();
    b.append(&s);
    let l = style::text("", &["fi-empty-title"], true);
    b.append(&l);
    (b, l)
}

impl Finder {
    pub fn new(ctx: &Ctx, source: Source, out: impl Fn(Out) + 'static) -> Rc<Self> {
        let me = Rc::new_cyclic(|w| Self::make(ctx, source, w, Box::new(out)));
        me.wire();
        me
    }

    fn make(ctx: &Ctx, source: Source, me: &Weak<Self>, out: Box<dyn Fn(Out)>) -> Self {
        let menu = Menu::load(&Menu::path(&alp_screen::set::prefs_path()));
        let mut state = State::new(source);
        if let Some(n) = menu.size {
            state.size = n;
        }
        if source == Source::Import {
            state.place.clear();
        }
        let side = side::Side::new(side_width(source));
        let tools = tools::Tools::new(me, &ctx.texts);
        let pane = pane::Pane::new(if source.cart() { CART_W } else { PANE_W });
        pane.root.set_visible(source != Source::Photo);
        let p = Pages::new(ctx);
        let foot = Foot::new(ctx, state.size);
        let (note, work) = (style::Note::new("bad", ""), style::Note::new("", ""));

        let mid = column_box(0, &["fi-mid"]);
        mid.set_hexpand(true);
        for w in [&tools.first, &tools.way, &tools.filters] {
            mid.append(w);
        }
        let with = [work.root.upcast_ref(), note.root.upcast_ref()];
        mid.append(&style::with_messages(&p.main, &with));
        if source == Source::Photo {
            // One line over the photos; the window has a foot of its own.
            tools.way.set_visible(false);
            tools.filters.set_visible(false);
        } else if source != Source::Files {
            // Files has them in the page's foot.
            mid.append(&foot.status);
            foot.status
                .append(&gtk4::Box::builder().hexpand(true).build());
            foot.status.append(&foot.slider);
        }

        let frame = row_box(0, &["fi"]);
        frame.append(&side.root);
        frame.append(&mid);
        frame.append(&pane.root);
        if source.cart() {
            frame.add_css_class("cart");
        } else if source == Source::Photo {
            // Everything has its tick from the start.
            frame.add_css_class("picking");
            frame.add_css_class("choose");
        }
        let (root, said, band) = layers(&frame);

        Finder {
            ctx: ctx.clone(),
            root,
            frame,
            mid,
            state: RefCell::new(state),
            menu: RefCell::new(menu),
            offer: RefCell::default(),
            side,
            tools,
            pane,
            main: p.main,
            empty: p.empty,
            wait_words: p.wait_words,
            allow: p.allow,
            owner: RefCell::default(),
            head: p.head,
            years: p.years,
            holder: p.holder,
            leaves: RefCell::default(),
            columns: p.columns,
            note,
            working: Cell::new(false),
            work_no: Cell::new(0),
            work,
            status: foot.status,
            status_words: foot.words,
            status_clear: foot.clear,
            status_hold: foot.hold,
            slider: foot.slider,
            scale: foot.scale,
            said,
            band,
            said_no: Cell::new(0),
            picking: Cell::new(source == Source::Photo),
            before: RefCell::default(),
            steps: RefCell::default(),
            counts: RefCell::default(),
            counting: Cell::new(0),
            counted: Cell::new(false),
            then: RefCell::default(),
            marked: RefCell::default(),
            copied: RefCell::default(),
            cursor: Cell::new(None),
            anchor: Cell::new(None),
            words: Cell::new(true),
            pane_on: Cell::new(None),
            fitted: Cell::new((0, 0.0)),
            can_smart: Cell::new(None),
            look_only: Cell::new(false),
            disks: RefCell::default(),
            target: RefCell::default(),
            look: RefCell::new(Value::Null),
            hints: RefCell::default(),
            help: RefCell::default(),
            tops: RefCell::default(),
            returning: Cell::new(false),
            drawn: RefCell::default(),
            seek: RefCell::default(),
            tapped: RefCell::default(),
            seq: Cell::new(0),
            out,
        }
    }

    fn wire(self: &Rc<Self>) {
        let first = self.leaf(0);
        self.holder.append(&first.root);
        self.leaves.borrow_mut().push(first);
        let w = Rc::downgrade(self);
        self.status_clear.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.pick_none();
            }
        });
        let w = Rc::downgrade(self);
        self.scale.connect_value_changed(move |s| {
            if let Some(me) = w.upgrade() {
                me.resize(s.value() as i32);
            }
        });
        if self.source().cart() {
            self.status_hold.append(&self.hold_to_clear());
        }
        self.wire_hands();
        self.draw_side();
        self.draw_tools();
        self.draw_pane();
        self.draw_status();
        self.fit();
    }

    /// The slider for the size of the pictures, for the page's foot.
    pub fn slider(&self) -> &gtk4::Box {
        &self.slider
    }

    fn source(&self) -> Source {
        self.state.borrow().source
    }

    fn tell(&self, o: Out) {
        (self.out)(o);
    }

    /// The same finder in and out of the Secret folder: nothing of the one
    /// stays to be seen in the other.
    pub fn turn(self: &Rc<Self>, source: Source) {
        if self.source() == source {
            return;
        }
        self.wipe();
        let size = self.state.borrow().size;
        self.state.replace(State {
            size,
            ..State::new(source)
        });
        self.draw_side();
        self.draw_tools();
    }

    /// Nothing of what it showed stays.
    pub fn wipe(self: &Rc<Self>) {
        self.seq.set(self.seq.get() + 1);
        small::forget();
        self.close_columns(1);
        for l in self.leaves.borrow().iter() {
            l.now.take();
            l.next.take();
            l.sheet.show(Rows::default());
        }
        self.tops.take();
        self.drawn.take();
        self.seek.take();
        self.unmark();
        self.picking.set(false);
        self.steps.take();
        self.counts.take();
        self.copied.take();
        self.hush();
        self.note.set("");
        sheet::empty(&self.tools.way);
        sheet::empty(&self.tools.filters);
        self.tools.forget();
        self.draw_pane();
        self.draw_status();
    }

    /// The Secret folder can be read and nothing else.
    pub fn only_look(&self, on: bool) {
        self.look_only.set(on);
    }

    /// The disks: to read in Import, to write in Export.
    pub fn set_disks(self: &Rc<Self>, disks: Vec<Disk>) {
        if *self.disks.borrow() == disks {
            return;
        }
        let here = |id: &str| disks.iter().any(|d| d.id == id);
        if self.source() == Source::Import {
            self.steps.borrow_mut().retain(|k, _| here(k));
            self.counts.borrow_mut().retain(|k, _| here(k));
        } else {
            let keep = self.target.borrow().as_deref().is_some_and(here);
            if !keep {
                self.target.replace(disks.first().map(|d| d.id.clone()));
            }
        }
        self.disks.replace(disks);
        if self.source() == Source::Import {
            self.draw_side();
        }
        self.draw_pane();
        self.tell(Out::Cart);
    }

    fn disk(&self) -> Option<String> {
        let s = self.state.borrow();
        (s.source == Source::Import && !s.place.is_empty()).then(|| s.place.clone())
    }

    fn disk_name(&self) -> Option<String> {
        let id = self.disk()?;
        let d = self.disks.borrow();
        d.iter().find(|d| d.id == id).map(|d| d.name.clone())
    }

    /// Import: the disk `id` was read; `look` is the number of that look.
    pub fn show_disk(self: &Rc<Self>, id: &str, look: u64) {
        self.look.replace(json!({ "look": look }));
        if self.state.borrow().place != id {
            self.fresh_state(id);
        }
        self.draw_side();
        self.load();
    }

    /// Import: the disk `id` is being read, as `words` say; `None`: there is
    /// no disk to read.
    pub fn show_reading(self: &Rc<Self>, id: Option<&str>, words: &str) {
        self.seq.set(self.seq.get() + 1);
        self.drop_lists();
        self.hints.take();
        let place = id.unwrap_or_default();
        if self.state.borrow().place != place {
            self.fresh_state(place);
        }
        self.draw_side();
        if id.is_some() {
            self.wait_words.set_label(words);
            self.main.set_visible_child_name("wait");
        } else {
            self.draw_empty(None);
        }
        self.draw_tools();
        self.draw_status();
        self.draw_pane();
    }

    /// Import: the phone shows nothing until its owner allows it there.
    pub fn show_allow(self: &Rc<Self>, p: &Phone) {
        self.show_reading(Some(&p.id), "");
        let (b, t) = (&self.allow, &self.ctx.texts);
        sheet::empty(b);
        let (title, steps) = p.allow();
        let i = signs::sign("phone", 62);
        i.set_halign(gtk4::Align::Center);
        b.append(&i);
        b.append(&style::text(&t.t(title), &["fi-allow-title"], true));
        for (n, (key, word)) in steps.into_iter().enumerate() {
            let words = glib::markup_escape_text(&t.t(key)).to_string();
            let word = word.map(|w| glib::markup_escape_text(&t.t(w)).to_string());
            let l = gtk4::Label::builder()
                .css_classes(["fi-allow-step"])
                .xalign(0.0)
                .wrap(true)
                .build();
            let step = match word {
                Some(w) => words.replace("{word}", &format!("<b>{w}</b>")),
                None => words,
            };
            l.set_markup(&format!("{}. {step}", n + 1));
            b.append(&l);
        }
        let w = row_box(10, &["fi-allow-wait"]);
        w.set_halign(gtk4::Align::Center);
        w.append(&gtk4::Spinner::builder().spinning(true).build());
        w.append(&line(&t.t("import3.allow.wait"), &[]));
        b.append(&w);
        self.main.set_visible_child_name("allow");
    }

    /// Import: whose phone is read; `None`: it is a disk.
    pub fn set_owner(self: &Rc<Self>, o: Option<Owner>) {
        let new = o.is_some() && self.owner.borrow().is_none();
        if *self.owner.borrow() == o {
            return;
        }
        self.owner.replace(o);
        if new {
            self.load_places();
        }
        self.draw_filters();
    }

    /// Another disk: as if the page had just opened on it.
    fn fresh_state(&self, place: &str) {
        let mut s = self.state.borrow_mut();
        let size = s.size;
        *s = State {
            size,
            place: place.into(),
            ..State::new(s.source)
        };
    }

    /// Import: what is not shown of the disk, under its name.
    pub fn set_hints(&self, hints: Vec<String>) {
        self.hints.replace(hints);
    }

    /// Export: what to know before choosing where to.
    pub fn set_help(&self, words: &str) {
        self.help.replace(words.into());
    }

    pub fn place(&self) -> String {
        self.state.borrow().place.clone()
    }

    /// The page opens: what can be chosen in the side menu, and the files.
    pub fn open(self: &Rc<Self>) {
        self.fit();
        self.load();
        self.load_places();
    }

    /// To a folder of the archive, from another page.
    pub fn open_at(self: &Rc<Self>, place: &str, path: Vec<String>) {
        {
            let mut s = self.state.borrow_mut();
            s.visit(place);
            s.path = path;
            s.view = View::Folders;
        }
        self.pick_end();
        self.open();
    }

    /// Photos that suit a background.
    pub fn open_best(self: &Rc<Self>) {
        self.pick_end();
        self.state.borrow_mut().visit(BEST);
        self.open();
    }

    fn load_places(self: &Rc<Self>) {
        let wanted = match self.source() {
            Source::Files | Source::Export | Source::Photo => true,
            // The phones that Files knows, for "Whose phone?".
            Source::Import => self.owner.borrow().is_some(),
            _ => false,
        };
        if !wanted {
            return;
        }
        let w = Rc::downgrade(self);
        self.ctx.run(
            |c| c.get("live/files/places"),
            move |r: Result<Value, ApiError>| {
                // Without it the menu stays as it was; the list says what is
                // wrong.
                if let (Some(me), Ok(v)) = (w.upgrade(), r) {
                    let o = Offer::read(&v);
                    if *me.offer.borrow() != o {
                        me.offer.replace(o);
                        me.draw_side();
                        if me.owner.borrow().is_some() {
                            me.draw_filters();
                        }
                    }
                }
            },
        );
    }

    // ---- moving about ----

    /// Before another place shows: the choice was for this one.
    fn leave(self: &Rc<Self>) {
        self.unmark();
        if !self.source().keeps() {
            self.pick_end();
        }
    }

    pub(super) fn visit(self: &Rc<Self>, place: &str) {
        if self.source() == Source::Import {
            return self.tell(Out::Disk(place.into()));
        }
        self.leave();
        {
            let mut s = self.state.borrow_mut();
            // Pressed twice: between its folders and all its photos.
            let twice = self
                .tapped
                .take()
                .filter(|(p, at, _)| p == place && at.elapsed() < Duration::from_millis(450))
                .filter(|_| s.source != Source::Photo);
            if let Some((_, _, was)) = twice {
                s.view = match was {
                    View::Gallery => View::Folders,
                    View::Folders => View::Gallery,
                };
            } else {
                let now = Instant::now();
                self.tapped.replace(Some((place.into(), now, s.view)));
                s.visit(place);
                if place == ALL {
                    s.view = View::Folders;
                }
            }
        }
        self.load();
    }

    fn visit_as(self: &Rc<Self>, place: &str, v: View) {
        self.leave();
        {
            let mut s = self.state.borrow_mut();
            if s.place != place {
                s.visit(place);
            }
            s.view = v;
        }
        self.load();
    }

    fn open_path(self: &Rc<Self>, path: Vec<String>) {
        self.leave();
        self.state.borrow_mut().open(path);
        self.load();
    }

    fn go_back(self: &Rc<Self>, back: bool) {
        self.leave();
        let moved = {
            let mut s = self.state.borrow_mut();
            if back { s.back() } else { s.forward() }
        };
        if moved {
            self.returning.set(true);
            self.load();
        }
    }

    /// The folder above; the one that was open is marked there.
    fn go_up(self: &Rc<Self>) {
        let was = self.state.borrow().path.last().cloned();
        self.leave();
        let moved = self.state.borrow_mut().up();
        if moved {
            self.returning.set(true);
            self.seek.replace(was);
            self.load();
        }
    }

    fn show_as(self: &Rc<Self>, v: View) {
        if self.state.borrow().view != v {
            self.unmark();
            self.state.borrow_mut().view = v;
            self.load();
        }
    }

    fn look_as(self: &Rc<Self>, l: Look) {
        let was = {
            let mut s = self.state.borrow_mut();
            s.deep = None;
            std::mem::replace(&mut s.look, l)
        };
        if was != l {
            self.close_columns(1);
            self.draw_tools();
            self.lay(0);
            self.draw_frame();
            self.draw_status();
        }
    }

    fn resize(self: &Rc<Self>, n: i32) {
        let n = n.clamp(SMALLEST, LARGEST);
        if self.state.borrow().size == n {
            return;
        }
        self.state.borrow_mut().size = n;
        self.lay(0);
        let my = self.seq.get();
        let w = Rc::downgrade(self);
        // Kept once the person lets go, not for each step of the slider.
        glib::timeout_add_local_once(Duration::from_millis(600), move || {
            if let Some(me) = w.upgrade()
                && me.seq.get() == my
                && me.state.borrow().size == n
            {
                me.keep_menu(|m| m.size = Some(n));
            }
        });
    }

    fn toggle_words(self: &Rc<Self>) {
        self.words.set(!self.words.get());
        self.draw_tools();
    }

    fn toggle_pane(self: &Rc<Self>) {
        self.pane_on.set(Some(!self.shown().pane));
        self.lay_out();
    }

    /// What the page has room for.
    pub fn shown(&self) -> Room {
        let source = self.source();
        // Import and Export stand in a window with the screen around it.
        let around = if source.cart() { AROUND } else { 0 };
        let width = f64::from(style::screen_size().0) / style::scale();
        let parts = Parts {
            side: side_width(source),
            pane: if source.cart() { CART_W } else { PANE_W },
        };
        room(source, width as i32 - around, parts, self.pane_on.get())
    }

    /// The same page for another screen or text size.
    pub fn fit(self: &Rc<Self>) {
        let now = (style::screen_size().0, style::scale());
        if self.fitted.replace(now) != now && !self.chooser() {
            self.lay_out();
        }
    }

    fn lay_out(self: &Rc<Self>) {
        let r = self.shown();
        self.side.root.set_visible(r.side);
        self.pane.root.set_visible(r.pane);
        self.draw_tools();
        self.draw_pane();
        self.draw_status();
    }

    // ---- lists ----

    fn leaf(self: &Rc<Self>, at: usize) -> Rc<Leaf> {
        let w = Rc::downgrade(self);
        let sheet = Sheet::new(move |_, r| match w.upgrade() {
            Some(me) => {
                let c = me.draw_row(at, r);
                let edge = if me.state.borrow().columns() { 6 } else { EDGE };
                c.set_margin_start(style::px(edge));
                c.set_margin_end(style::px(edge));
                c
            }
            None => gtk4::Box::new(gtk4::Orientation::Vertical, 0).upcast(),
        });
        let w = Rc::downgrade(self);
        sheet.on_width(move || {
            if let Some(me) = w.upgrade()
                && !me.state.borrow().columns()
            {
                me.lay(at);
            }
        });
        self.wire_sheet(at, &sheet);
        let root = sheet.scroll.clone().upcast();
        Rc::new(Leaf {
            at,
            sheet,
            now: RefCell::default(),
            next: RefCell::default(),
            root,
        })
    }

    fn leaf_at(&self, at: usize) -> Option<Rc<Leaf>> {
        self.leaves.borrow().get(at).cloned()
    }

    /// The list of the open folder.
    fn front(&self) -> Option<Rc<Listing>> {
        self.list_at(0)
    }

    fn list_at(&self, at: usize) -> Option<Rc<Listing>> {
        self.leaf_at(at).and_then(|l| l.now.borrow().clone())
    }

    fn picked(&self) -> Value {
        (self.steps.borrow())
            .get(&self.cart_key())
            .map_or_else(|| json!([]), Steps::json)
    }

    /// Asks for the open folder; the columns below it are asked for after it.
    pub fn load(self: &Rc<Self>) {
        self.keep_top();
        self.seq.set(self.seq.get() + 1);
        let s = self.state.borrow().clone();
        if s.source == Source::Import && s.place.is_empty() {
            return self.show_reading(None, "");
        }
        self.draw_side();
        self.draw_tools();
        self.draw_slider();
        if !s.columns() {
            self.close_columns(1);
        }
        self.ask(0, s.path.clone());
        if s.whereabouts() != *self.drawn.borrow() {
            self.wait_soon();
        }
    }

    /// The list of this place takes longer: the waiting sign, never an empty
    /// page.
    fn wait_soon(self: &Rc<Self>) {
        let (w, my) = (Rc::downgrade(self), self.seq.get());
        glib::timeout_add_local_once(PATIENCE, move || {
            let Some(me) = w.upgrade().filter(|me| me.seq.get() == my) else {
                return;
            };
            let waits = me.leaf_at(0).is_some_and(|l| l.next.borrow().is_some());
            if waits {
                let key = if me.source() == Source::Import {
                    "import3.reading"
                } else if me.chooser() {
                    "files3.choose.loading"
                } else if me.state.borrow().place == BEST {
                    "files3.best.wait"
                } else {
                    "files3.loading"
                };
                me.wait_words.set_label(&me.ctx.t(key));
                me.main.set_visible_child_name("wait");
            }
        });
    }

    fn ask(self: &Rc<Self>, at: usize, path: Vec<String>) {
        let Some(leaf) = self.leaf_at(at) else {
            return;
        };
        let s = self.state.borrow();
        let q = Question {
            source: s.source,
            view: s.view,
            ask: s.ask(&path),
            path,
            with: self.with(),
            picked: self.picked(),
        };
        drop(s);
        let (w, my) = (Rc::downgrade(self), self.seq.get());
        let l = Listing::ask(&self.ctx, q, move |n| {
            if let Some(me) = w.upgrade() {
                me.news(at, my, n);
            }
        });
        leaf.next.replace(Some(l));
    }

    /// Said with everything about a list.
    fn with(&self) -> Value {
        match self.source() {
            Source::Import => self.look.borrow().clone(),
            Source::Files if self.state.borrow().in_bin() => json!({ "place": "bin" }),
            _ => json!({}),
        }
    }

    fn news(self: &Rc<Self>, at: usize, my: u32, n: News) {
        match n {
            News::Ready => self.arrived(at),
            News::Items(r) => {
                if let Some(l) = self.leaf_at(at) {
                    l.sheet.again(&r);
                    if at == 0 {
                        crate::quicklook::more();
                    }
                }
            }
            News::Changed => {
                // Once for all columns.
                if self.seq.get() == my {
                    self.load();
                }
            }
            News::Failed(e) => self.list_failed(at, &e),
            News::Missing(e) => self.failed(&e),
        }
    }

    fn arrived(self: &Rc<Self>, at: usize) {
        let Some(leaf) = self.leaf_at(at) else {
            return;
        };
        let next = leaf.next.take();
        let Some(list) = next else { return };
        leaf.now.replace(Some(list.clone()));
        if at == 0 {
            self.note.set("");
            let smart = list.list.borrow().smart;
            if self.can_smart.replace(Some(smart)) != Some(smart) {
                self.draw_tools();
            } else {
                self.draw_filters();
            }
        }
        self.find_marked(at);
        self.lay(at);
        if at == 0 {
            self.draw_frame();
            self.draw_pane();
            self.draw_status();
            self.draw_reading(list.list.borrow().reading);
            self.grows(&list);
            if self.source() == Source::Import {
                self.tell(Out::Cart);
            }
        }
        self.next_column(at);
        self.count_soon();
    }

    /// The list still grows: asked for again in a while.
    fn grows(self: &Rc<Self>, l: &Rc<Listing>) {
        if l.list.borrow().reading.is_none() {
            return;
        }
        let (w, my) = (Rc::downgrade(self), self.seq.get());
        glib::timeout_add_local_once(GROWS, move || {
            if let Some(me) = w.upgrade()
                && me.seq.get() == my
            {
                if me.root.is_mapped() {
                    me.load();
                } else if let Some(l) = me.front() {
                    me.grows(&l);
                }
            }
        });
    }

    fn draw_reading(&self, n: Option<u64>) {
        match n {
            Some(n) => self.note.say(
                "info",
                &(self.ctx).fill(
                    "files3.reading",
                    &[("n", &alp_screen::finder_view::number(n))],
                ),
            ),
            None => self.note.set(""),
        }
    }

    /// Something that was asked for did not work; the files stay as they are.
    pub fn failed(&self, e: &ApiError) {
        self.note.say("bad", &self.ctx.err_text(e));
    }

    /// A list did not come. What shows stays while it is of this place; the
    /// files of another place never stand under the name of this one, and no
    /// error looks like an empty archive.
    fn list_failed(self: &Rc<Self>, at: usize, e: &ApiError) {
        let Some(leaf) = self.leaf_at(at) else { return };
        leaf.next.take();
        let here = self.state.borrow().whereabouts() == *self.drawn.borrow();
        let front = self.front().filter(|_| here || at > 0);
        if let Some(l) = front {
            // It may still grow: asked for again in a while.
            self.grows(&l);
            return self.failed(e);
        }
        self.drop_lists();
        let w = Rc::downgrade(self);
        self.draw_trouble(&self.ctx.err_text(e), move || {
            if let Some(me) = w.upgrade() {
                me.load();
            }
        });
    }

    /// No list is left on the page.
    fn drop_lists(self: &Rc<Self>) {
        if let Some(l) = self.leaf_at(0) {
            l.now.take();
            l.next.take();
            l.sheet.show(Rows::default());
        }
        self.close_columns(1);
        self.drawn.take();
        self.unmark();
        self.note.set("");
        self.draw_status();
        self.draw_pane();
    }

    /// Import: the disk `id` could not be read, as `words` say.
    pub fn show_unread(self: &Rc<Self>, id: &str, words: &str) {
        self.show_reading(Some(id), "");
        let (w, id) = (Rc::downgrade(self), id.to_string());
        self.draw_trouble(words, move || {
            if let Some(me) = w.upgrade() {
                me.tell(Out::Disk(id.clone()));
            }
        });
    }

    /// A page that could not be shown: why, and "Try again".
    fn draw_trouble(&self, words: &str, again: impl Fn() + 'static) {
        let (b, t) = (&self.empty, &self.ctx.texts);
        sheet::empty(b);
        let i = signs::sign("info", 46);
        i.set_halign(gtk4::Align::Center);
        b.append(&i);
        b.append(&style::text(words, &["fi-empty-title"], true));
        let go = gtk4::Button::builder()
            .label(t.t("common.tryagain"))
            .halign(gtk4::Align::Center)
            .css_classes(["suggested-action"])
            .build();
        go.connect_clicked(move |_| again());
        b.append(&go);
        self.main.set_visible_child_name("empty");
    }

    /// Room for the rows of the first list.
    fn room(&self, sheet: &Sheet) -> i32 {
        let years = if self.years.is_visible() {
            YEARS_W
        } else {
            EDGE
        };
        sheet.room() - style::px(EDGE) - style::px(years.max(EDGE))
    }

    fn icon_width(&self) -> i32 {
        if self.chooser() {
            return style::px(chooser::CARD_W);
        }
        style::px(self.state.borrow().size * 86 / 100)
    }

    fn columns_of_icons(&self) -> usize {
        self.leaf_at(0)
            .map_or(1, |l| l.sheet.rows.borrow().columns())
    }

    /// The rows of a list for the width there is, from the place the person
    /// was at.
    fn lay(self: &Rc<Self>, at: usize) {
        let (Some(leaf), Some(list)) = (self.leaf_at(at), self.list_at(at)) else {
            return;
        };
        let s = self.state.borrow().clone();
        let l = list.list.borrow();
        if at == 0 {
            self.draw_years(&s, &l);
        }
        let room = self.room(&leaf.sheet);
        if room <= 0 && !s.columns() {
            // Laid out as soon as the page has a width.
            return;
        }
        let n = list.items();
        let made = match (s.view, s.look) {
            (_, Look::List) if self.chooser() => rows::lines_of(n),
            _ if self.chooser() => rows::icons(n, self.icon_width(), room),
            (View::Gallery, _) => rows::gallery(&l, style::px(s.size), room, !l.days.is_empty()),
            (View::Folders, Look::Icons) => rows::icons(n, self.icon_width(), room),
            (View::Folders, _) if s.columns() || s.look == Look::List => rows::lines_of(n),
            // A search in the columns has no tree: its files as icons.
            (View::Folders, _) => rows::icons(n, self.icon_width(), room),
        };
        drop(l);
        if at != 0 {
            return leaf.sheet.show(made);
        }
        let whereabouts = s.whereabouts();
        let same = *self.drawn.borrow() == whereabouts;
        if !same && leaf.next.borrow().is_some() {
            // Still the list of the place before: the new one is on its way.
            return;
        }
        let back = self.returning.take();
        let top = if same {
            // At the very top it stays there, with the name of the first day.
            self.top_item().filter(|_| leaf.sheet.top() != Some(0))
        } else if back {
            self.tops.borrow().get(&whereabouts).copied()
        } else {
            None
        };
        let to = top.and_then(|i| made.row_of(i));
        self.drawn.replace(whereabouts);
        leaf.sheet.show(made);
        if !same || to.is_some_and(|r| r > 0) {
            leaf.sheet.start_at(to.unwrap_or(0));
        }
        self.show_sought();
    }

    fn top_item(&self) -> Option<usize> {
        let l = self.leaf_at(0)?;
        let row = l.sheet.top()?;
        let rows = l.sheet.rows.borrow().clone();
        (rows.rows.get(row..)?.iter())
            .map(rows::Row::items)
            .find(|r| !r.is_empty())
            .map(|r| r.start)
    }

    /// Back and Forward find the page where it was left.
    fn keep_top(&self) {
        let at = self.drawn.borrow().clone();
        if let Some(i) = self.top_item().filter(|_| !at.is_empty()) {
            let mut t = self.tops.borrow_mut();
            if t.len() >= SPOTS {
                t.clear();
            }
            t.insert(at, i);
        }
    }

    /// Marks what was looked for (the folder one came out of).
    fn show_sought(self: &Rc<Self>) {
        let Some(name) = self.seek.take() else { return };
        let Some(l) = self.front() else { return };
        if name.is_empty() {
            // The keys went into a folder: on its first item.
            if l.items() > 0 {
                self.mark_one(0, 0);
            }
            return;
        }
        let at = l.place_of(&name).or_else(|| {
            let view = self.state.borrow().view;
            let first = l.list.borrow().all_folders;
            l.place_of_file(&name).map(|n| match view {
                View::Folders => first + n,
                View::Gallery => n,
            })
        });
        if let Some(item) = at {
            self.mark_one(0, item);
            self.reveal(0, item);
        }
    }

    fn reveal(&self, at: usize, item: usize) {
        if let Some(l) = self.leaf_at(at) {
            l.sheet.reveal(item);
        }
    }

    /// Files, or words where there are none; the head of the list.
    fn draw_frame(self: &Rc<Self>) {
        let s = self.state.borrow().clone();
        let Some(l) = self.front() else { return };
        let list = l.list.borrow();
        let chooser = self.chooser();
        let hidden = s.view == View::Gallery && list.total.files > 0 && !chooser;
        if l.items() == 0 && (!s.columns() || s.searching() || s.filtered()) {
            return self.draw_empty(hidden.then_some(list.total.files));
        }
        self.main.set_visible_child_name("files");
        let listed = s.view == View::Folders && s.look == Look::List && !chooser;
        self.head.set_visible(listed);
        if listed {
            self.draw_head(&s);
        }
        let w = if s.columns() { COLUMN_W } else { -1 };
        for l in self.leaves.borrow().iter() {
            l.root.set_hexpand(!s.columns());
            l.root.set_width_request(style::px(w.max(0)).max(w.min(0)));
            if s.columns() {
                l.root.add_css_class("fi-co");
            } else {
                l.root.remove_css_class("fi-co");
            }
        }
    }

    /// "Name", "Date", "Kind", "Size": the order of the list.
    fn draw_head(self: &Rc<Self>, s: &State) {
        sheet::empty(&self.head);
        let tick = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        tick.set_width_request(style::px(18));
        self.head.append(&tick);
        use alp_screen::finder_view::Order;
        for (o, key, w) in [
            (Order::Name, "files3.sort.name", 0),
            (
                Order::Date,
                if s.in_bin() {
                    "files3.deleted"
                } else {
                    "files3.sort.date"
                },
                DAY_W,
            ),
            (Order::Kind, "files3.sort.kind", KIND_W),
            (Order::Size, "files3.sort.size", SIZE_W),
        ] {
            let b = row_box(4, &[]);
            b.append(&line(&self.ctx.t(key), &[]));
            if s.order == o {
                b.append(&signs::sign(if s.down { "down" } else { "up" }, 13));
            }
            let b = gtk4::Button::builder()
                .child(&b)
                .css_classes(["tile-btn"])
                .build();
            b.set_hexpand(w == 0);
            b.set_width_request(style::px(w));
            if s.order == o {
                b.add_css_class("on");
            }
            let me = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.state.borrow_mut().order_by(o);
                    me.load();
                }
            });
            self.head.append(&b);
        }
    }

    /// The years of a long gallery: a press goes there.
    fn draw_years(self: &Rc<Self>, s: &State, l: &List) {
        sheet::empty(&self.years);
        let years = match s.view {
            View::Gallery if !self.chooser() => rows::years(l),
            _ => Vec::new(),
        };
        self.years.set_visible(!years.is_empty());
        for y in years {
            let b = gtk4::Button::builder()
                .label(&y)
                .css_classes(["tile-btn"])
                .build();
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                let Some(me) = w.upgrade() else { return };
                let (Some(leaf), Some(l)) = (me.leaf_at(0), me.front()) else {
                    return;
                };
                let row = leaf.sheet.rows.borrow().year(&l.list.borrow(), &y);
                if let Some(r) = row {
                    leaf.sheet.start_at(r);
                }
            });
            self.years.append(&b);
        }
    }

    /// An empty page; `hidden`: files the gallery does not show.
    fn draw_empty(self: &Rc<Self>, hidden: Option<u64>) {
        let b = &self.empty;
        sheet::empty(b);
        let s = self.state.borrow().clone();
        let t = &self.ctx.texts;
        let (icon, words, more) = nothing(&s, self.smart_there(), !self.disks.borrow().is_empty());
        if let Some(i) = chooser::empty_sign(icon) {
            b.append(&i);
        }
        b.append(&style::text(&t.t(words), &["fi-empty-title"], true));
        if !more.is_empty() {
            b.append(&style::text(&t.t(more), &[], true));
        }
        if (s.searching() || s.filtered()) && !self.chooser() {
            let c = gtk4::Button::builder()
                .label(t.t("files3.f.clear"))
                .halign(gtk4::Align::Center)
                .css_classes(["fi-rest", "tile-btn"])
                .build();
            let w = Rc::downgrade(self);
            c.connect_clicked(move |_| {
                if let Some(me) = w.upgrade() {
                    {
                        let mut s = me.state.borrow_mut();
                        s.search.clear();
                        s.filters = Default::default();
                    }
                    me.load();
                }
            });
            b.append(&c);
        }
        if let Some(n) = hidden {
            b.append(&self.rest(n));
        }
        self.main.set_visible_child_name("empty");
    }

    // ---- columns ----

    fn close_columns(&self, from: usize) {
        let gone: Vec<Rc<Leaf>> = {
            let mut l = self.leaves.borrow_mut();
            if l.len() <= from {
                return;
            }
            l.drain(from..).collect()
        };
        for l in gone {
            self.holder.remove(&l.root);
        }
    }

    /// The folder the columns go down to, from the open one on.
    fn deep(&self) -> Vec<String> {
        let s = self.state.borrow();
        s.deep.clone().unwrap_or_else(|| s.path.clone())
    }

    /// After a column came: the one right of it, when a folder in it is open.
    fn next_column(self: &Rc<Self>, at: usize) {
        if !self.state.borrow().columns() {
            return;
        }
        let (base, deep) = (self.state.borrow().path.len(), self.deep());
        let want = deep.len().saturating_sub(base);
        if at >= want {
            return;
        }
        let path = deep[..base + at + 1].to_vec();
        let has = self
            .leaf_at(at + 1)
            .and_then(|l| l.next.borrow().clone().or_else(|| l.now.borrow().clone()));
        // A new question for the whole page asks for every column again.
        if at > 0 && has.is_some_and(|l| l.path == path) {
            return;
        }
        if self.leaf_at(at + 1).is_none() {
            let l = self.leaf(at + 1);
            l.root.add_css_class("fi-co");
            l.root.set_hexpand(false);
            l.root.set_width_request(style::px(COLUMN_W));
            self.holder.append(&l.root);
            self.leaves.borrow_mut().push(l);
        }
        self.ask(at + 1, path);
        // The newest column in sight.
        let a = self.columns.hadjustment();
        glib::idle_add_local_once(move || a.set_value(a.upper()));
    }

    /// Opens the folder `name` of the column `at` right of it.
    fn open_column(self: &Rc<Self>, at: usize, name: &str) {
        let Some(l) = self.list_at(at) else { return };
        let mut path = l.path.clone();
        path.push(name.into());
        self.state.borrow_mut().deep = Some(path);
        self.close_columns(at + 2);
        // What the next column shows is another folder by now.
        if let Some(l) = self.leaf_at(at + 1) {
            l.now.take();
            l.next.take();
            l.sheet.show(Rows::default());
        }
        self.dress_all();
        self.next_column(at);
    }

    /// A file marked in the column `at`: nothing stands right of it.
    fn shut_columns(&self, at: usize) {
        if let Some(l) = self.list_at(at) {
            self.state.borrow_mut().deep = Some(l.path.clone());
        }
        self.close_columns(at + 1);
    }

    fn is_open(&self, at: usize, item: usize) -> bool {
        if !self.state.borrow().columns() {
            return false;
        }
        let Item::Folder(n) = self.item_at(at, item) else {
            return false;
        };
        let base = self.state.borrow().path.len();
        let open = self.deep().get(base + at).cloned();
        open.is_some() && self.folder_at(at, n).map(|f| f.name) == open
    }

    // ---- items ----

    fn item_at(&self, at: usize, item: usize) -> Item {
        self.list_at(at).map_or(Item::File(item), |l| l.item(item))
    }

    fn folder_at(&self, at: usize, n: usize) -> Option<Folder> {
        self.list_at(at)?.folder(n, &|| self.picked())
    }

    /// The file at place `n` of the pages.
    fn file_of(&self, at: usize, n: usize) -> Option<File> {
        self.list_at(at)?.file(n, &|| self.picked())
    }

    /// The file an item is; `None` for a folder too.
    fn file_at(&self, at: usize, item: usize) -> Option<File> {
        match self.item_at(at, item) {
            Item::File(n) => self.file_of(at, n),
            Item::Folder(_) => None,
        }
    }

    /// Draws everything in view again: the colours of the tags changed.
    fn redraw(self: &Rc<Self>) {
        self.draw_side();
        for l in self.leaves.borrow().iter() {
            l.sheet.again(&(0..usize::MAX));
        }
        self.draw_pane();
    }
}
