// SPDX-License-Identifier: AGPL-3.0-or-later
//! The rows of the finder on the screen: a list as long as the archive of
//! which only what is in view is made of widgets. A gallery, icons, lines and
//! every column are such a sheet; `finder_view::rows` says what stands where.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::{Rc, Weak};

use alp_screen::finder_view::rows::{Row, Rows};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gio, glib};

mod imp {
    use super::*;

    /// Only the number of rows; each item is its own number.
    #[derive(Default)]
    pub struct Count(pub Cell<u32>);

    #[glib::object_subclass]
    impl ObjectSubclass for Count {
        const NAME: &'static str = "AlpFinderRows";
        type Type = super::Count;
        type Interfaces = (gio::ListModel,);
    }

    impl ObjectImpl for Count {}

    impl ListModelImpl for Count {
        fn item_type(&self) -> glib::Type {
            glib::BoxedAnyObject::static_type()
        }
        fn n_items(&self) -> u32 {
            self.0.get()
        }
        fn item(&self, n: u32) -> Option<glib::Object> {
            (n < self.0.get()).then(|| glib::BoxedAnyObject::new(n).upcast())
        }
    }
}

glib::wrapper! {
    pub struct Count(ObjectSubclass<imp::Count>) @implements gio::ListModel;
}

/// Makes the widget of an item in a row: its item, width and height.
type Cell1 = Box<dyn Fn(&Rc<Sheet>, &Row) -> gtk4::Widget>;
/// Another width, or another row at the top.
type Told = RefCell<Option<Box<dyn Fn()>>>;

pub struct Sheet {
    pub scroll: gtk4::ScrolledWindow,
    pub list: gtk4::ListView,
    count: Count,
    pub rows: RefCell<Rc<Rows>>,
    /// The rows in view, by their number.
    bound: RefCell<BTreeMap<u32, glib::WeakRef<gtk4::Box>>>,
    draw: Cell1,
    on_width: Told,
    /// The width the rows were laid out for.
    width: Cell<i32>,
}

/// The name of an item's widget, for what is under the pointer.
pub fn name_of(item: usize) -> String {
    format!("i{item}")
}

fn number(w: &gtk4::Widget, letter: char) -> Option<usize> {
    w.widget_name().strip_prefix(letter)?.parse().ok()
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub item: usize,
    /// On its tick.
    pub tick: bool,
}

impl Sheet {
    pub fn new(draw: impl Fn(&Rc<Self>, &Row) -> gtk4::Widget + 'static) -> Rc<Self> {
        let count: Count = glib::Object::new();
        let f = gtk4::SignalListItemFactory::new();
        let list = gtk4::ListView::builder()
            .model(&gtk4::NoSelection::new(Some(count.clone())))
            .factory(&f)
            .css_classes(["fi-rows"])
            .focusable(false)
            .build();
        list.set_tab_behavior(gtk4::ListTabBehavior::Item);
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&list)
            .vexpand(true)
            .hexpand(true)
            .focusable(false)
            .build();
        let me = Rc::new(Sheet {
            scroll,
            list,
            count,
            rows: RefCell::default(),
            bound: RefCell::default(),
            draw: Box::new(draw),
            on_width: RefCell::default(),
            width: Cell::new(0),
        });
        me.wire(&f);
        me
    }

    fn wire(self: &Rc<Self>, f: &gtk4::SignalListItemFactory) {
        f.connect_setup(|_, i| {
            if let Some(i) = i.downcast_ref::<gtk4::ListItem>() {
                i.set_activatable(false);
                i.set_focusable(false);
                i.set_selectable(false);
                i.set_child(Some(&gtk4::Box::new(gtk4::Orientation::Vertical, 0)));
            }
        });
        let at = |i: &glib::Object| {
            let i = i.downcast_ref::<gtk4::ListItem>()?;
            Some((i.position(), i.child().and_downcast::<gtk4::Box>()?))
        };
        let w = Rc::downgrade(self);
        f.connect_bind(move |_, i| {
            if let (Some(me), Some((n, b))) = (w.upgrade(), at(i)) {
                b.set_widget_name(&format!("r{n}"));
                me.fill(n, &b);
                me.bound.borrow_mut().insert(n, b.downgrade());
            }
        });
        let w = Rc::downgrade(self);
        f.connect_unbind(move |_, i| {
            if let (Some(me), Some((n, b))) = (w.upgrade(), at(i)) {
                empty(&b);
                let mut bound = me.bound.borrow_mut();
                // Another row may have this number by now.
                if bound.get(&n).and_then(glib::WeakRef::upgrade).as_ref() == Some(&b) {
                    bound.remove(&n);
                }
            }
        });
        let w = Rc::downgrade(self);
        self.scroll
            .hadjustment()
            .connect_page_size_notify(move |a| {
                let now = a.page_size() as i32;
                let Some(me) = w.upgrade().filter(|me| me.width.get() != now && now > 0) else {
                    return;
                };
                me.width.set(now);
                // Not while GTK lays the page out.
                let w = Rc::downgrade(&me);
                glib::idle_add_local_once(move || tell(&w, |me| &me.on_width));
            });
    }

    pub fn on_width(&self, f: impl Fn() + 'static) {
        self.on_width.replace(Some(Box::new(f)));
    }

    /// The room for a row, without the margins at its sides.
    pub fn room(&self) -> i32 {
        self.width.get()
    }

    fn fill(self: &Rc<Self>, n: u32, b: &gtk4::Box) {
        empty(b);
        let rows = self.rows.borrow().clone();
        if let Some(r) = rows.rows.get(n as usize) {
            b.append(&(self.draw)(self, r));
        }
    }

    /// Other rows. They are drawn from the first one on.
    pub fn show(&self, rows: Rows) {
        let old = self.count.n_items();
        let new = u32::try_from(rows.rows.len()).unwrap_or(u32::MAX);
        self.rows.replace(Rc::new(rows));
        self.count.imp().0.set(new);
        self.count.items_changed(0, old, new);
    }

    /// Draws the rows in view again that hold some of these items.
    pub fn again(self: &Rc<Self>, items: &Range<usize>) {
        let rows = self.rows.borrow().clone();
        for (n, b) in self.in_view() {
            let has = (rows.rows.get(n as usize))
                .map(Row::items)
                .is_some_and(|r| r.start < items.end && items.start < r.end);
            if has {
                self.fill(n, &b);
            }
        }
    }

    fn in_view(&self) -> Vec<(u32, gtk4::Box)> {
        (self.bound.borrow().iter())
            .filter_map(|(n, b)| Some((*n, b.upgrade()?)))
            .collect()
    }

    /// Every widget with an item, for what changes only its look.
    pub fn each(&self, f: &mut dyn FnMut(usize, &gtk4::Widget)) {
        for (_, b) in self.in_view() {
            walk(b.upcast_ref(), &mut |w| {
                if let Some(n) = number(w, 'i') {
                    f(n, w);
                }
            });
        }
    }

    /// Every widget in view named with `letter` and a number.
    pub fn named(&self, letter: char, f: &mut dyn FnMut(usize, &gtk4::Widget)) {
        for (_, b) in self.in_view() {
            walk(b.upcast_ref(), &mut |w| {
                if let Some(n) = number(w, letter) {
                    f(n, w);
                }
            });
        }
    }

    pub fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        let mut w = self.scroll.pick(x, y, gtk4::PickFlags::DEFAULT);
        let mut tick = false;
        while let Some(x) = w {
            if let Some(item) = number(&x, 'i') {
                return Some(Hit { item, tick });
            }
            tick |= x.has_css_class("fi-tk");
            w = x.parent();
        }
        None
    }

    /// The row at the top of the page.
    pub fn top(&self) -> Option<usize> {
        (self.in_view().iter())
            .filter(|(_, b)| b.is_mapped())
            .filter(|(_, b)| {
                b.compute_bounds(&self.scroll)
                    .is_some_and(|r| r.y() + r.height() > 1.0)
            })
            .map(|(n, _)| *n as usize)
            .min()
    }

    /// Brings an item into view.
    pub fn reveal(&self, item: usize) {
        let row = self.rows.borrow().row_of(item);
        if let Some(n) = row {
            self.to(n);
        }
    }

    fn to(&self, row: usize) {
        let n = u32::try_from(row).unwrap_or(u32::MAX);
        if n < self.count.n_items() {
            self.list.scroll_to(n, gtk4::ListScrollFlags::NONE, None);
        }
    }

    /// Puts a row at the top of the page.
    pub fn start_at(&self, row: usize) {
        // From below, GTK brings a row in at the upper edge.
        self.to((self.count.n_items() as usize).saturating_sub(1));
        self.to(row);
    }
}

fn tell(me: &Weak<Sheet>, which: impl Fn(&Sheet) -> &Told) {
    if let Some(me) = me.upgrade()
        && let Some(f) = which(&me).borrow().as_ref()
    {
        f();
    }
}

pub fn empty(b: &gtk4::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn walk(w: &gtk4::Widget, f: &mut dyn FnMut(&gtk4::Widget)) {
    f(w);
    let mut c = w.first_child();
    while let Some(x) = c {
        walk(&x, f);
        c = x.next_sibling();
    }
}
