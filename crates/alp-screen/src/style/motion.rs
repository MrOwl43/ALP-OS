// SPDX-License-Identifier: AGPL-3.0-or-later
//! Puts the moving pictures of [`alp_screen::pictures`] on the screen, and
//! lets pages, rows and tiles come in as in demo 0.28.
//!
//! A person who asked for less motion ([`set_less`]) sees every picture
//! standing at the moment that says most, and pages that are simply there.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::pictures::{Computer, Ink, Part, Picture, Pose};
use gtk4::prelude::*;
use gtk4::{gdk, glib, graphene, gsk};
use libadwaita as adw;

use super::{dark, scale};

/// A picture is drawn this often while it moves (milliseconds).
const FRAME: i64 = 33_000;
/// Then it stands still: nobody looks at it any longer, and an old computer
/// has other work.
const ROUNDS: f64 = 12.0;

thread_local! {
    static COMPUTER: Cell<Computer> = const { Cell::new(Computer::Desktop) };
}

/// Less motion, for the whole screen: GTK leaves out its own too.
pub fn set_less(less: bool) {
    if let Some(s) = gtk4::Settings::default()
        && s.is_gtk_enable_animations() == less
    {
        s.set_gtk_enable_animations(!less);
    }
}

pub fn moves() -> bool {
    gtk4::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

/// What this computer looks like in the pictures: one with a battery is a
/// laptop.
pub fn set_computer(battery: bool) {
    COMPUTER.set(match battery {
        true => Computer::Laptop,
        false => Computer::Desktop,
    });
}

pub fn computer() -> Computer {
    COMPUTER.get()
}

/// What a picture stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    Page,
    Card,
    /// The delete screens' frame, dark in both looks.
    Frame,
    /// The panel of a question before them.
    Panel,
    /// The first question before a delete: a yellow disk.
    Alert,
}

impl On {
    fn ink(self) -> Ink {
        match self {
            On::Page => Ink::page(dark()),
            On::Card => Ink::card(dark()),
            On::Frame => Ink::FRAME,
            On::Panel => Ink::card(dark()),
            On::Alert => Ink::alert(dark()),
        }
    }
}

/// A picture on the screen. Its widgets keep it going, so only `root` has
/// to stay.
pub struct Stage {
    pub root: gtk4::Box,
    inner: Rc<Inner>,
}

struct Inner {
    fixed: gtk4::Fixed,
    room: gtk4::Box,
    words: gtk4::Label,
    on: On,
    now: RefCell<Option<Now>>,
    /// Drawn for this look and scale.
    drawn: Cell<(bool, f64)>,
    /// The frame clock's time when it began, and of the last picture.
    since: Cell<i64>,
    last: Cell<i64>,
    going: Cell<bool>,
    /// Smaller than the picture's own size (1.0).
    zoom: f64,
    /// Told of another look, scale or wish for less motion while it is seen.
    told: RefCell<Vec<(glib::Object, glib::SignalHandlerId)>>,
}

struct Now {
    picture: Picture,
    parts: Vec<Part>,
    shown: Vec<gtk4::Picture>,
}

impl Stage {
    pub fn new(on: On, zoom: f64) -> Self {
        let fixed = gtk4::Fixed::builder().can_target(false).build();
        // It gives the size: the parts are drawn finer than they are shown.
        let room = gtk4::Box::builder().build();
        let frame = gtk4::Overlay::builder()
            .child(&room)
            .halign(gtk4::Align::Center)
            .overflow(gtk4::Overflow::Hidden)
            .build();
        frame.add_overlay(&fixed);
        let words = gtk4::Label::builder()
            .css_classes(["stage-words"])
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .wrap(true)
            .justify(gtk4::Justification::Center)
            .visible(false)
            .build();
        let root = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .css_classes(["stage"])
            .accessible_role(gtk4::AccessibleRole::Img)
            .build();
        root.append(&frame);
        root.append(&words);
        let inner = Rc::new(Inner {
            fixed,
            room,
            words,
            on,
            now: RefCell::new(None),
            drawn: Cell::new((false, 0.0)),
            since: Cell::new(0),
            last: Cell::new(0),
            going: Cell::new(false),
            zoom,
            told: RefCell::new(Vec::new()),
        });
        let i = inner.clone();
        root.connect_map(move |_| i.seen());
        let i = inner.clone();
        root.connect_unmap(move |_| i.unseen());
        Self { root, inner }
    }

    /// Shows `p` from its beginning; the same one goes on.
    pub fn show(&self, p: Picture) {
        let i = &self.inner;
        if i.now.borrow().as_ref().is_some_and(|n| n.picture == p) {
            return;
        }
        let told = p.told();
        if !told.is_empty() {
            self.root
                .update_property(&[gtk4::accessible::Property::Label(&told)]);
        }
        i.words.set_visible(p.line(p.still()).is_some());
        *i.now.borrow_mut() = Some(Now {
            picture: p,
            parts: Vec::new(),
            shown: Vec::new(),
        });
        i.drawn.set((false, 0.0));
        if self.root.is_mapped() {
            i.begin();
        }
    }
}

impl Inner {
    fn seen(self: &Rc<Self>) {
        self.begin();
        let mut told = self.told.borrow_mut();
        for p in ["gtk-enable-animations", "gtk-xft-dpi"] {
            if let Some(s) = gtk4::Settings::default() {
                told.push((s.clone().upcast(), self.hears(&s, p)));
            }
        }
        let m = adw::StyleManager::default();
        told.push((m.clone().upcast(), self.hears(&m, "dark")));
    }

    fn hears(self: &Rc<Self>, o: &impl IsA<glib::Object>, what: &str) -> glib::SignalHandlerId {
        let w = Rc::downgrade(self);
        o.connect_notify_local(Some(what), move |_, _| {
            // Once the change is done everywhere.
            let w = w.clone();
            glib::idle_add_local_once(move || {
                if let Some(i) = w.upgrade()
                    && i.fixed.is_mapped()
                {
                    i.begin();
                }
            });
        })
    }

    fn unseen(&self) {
        for (o, id) in self.told.borrow_mut().drain(..) {
            o.disconnect(id);
        }
    }

    /// From the start; or, for less motion, the one moment.
    fn begin(self: &Rc<Self>) {
        if self.drawn.get() != (dark(), scale()) {
            self.draw();
        }
        self.since.set(0);
        self.last.set(0);
        if !moves() {
            self.rest();
            return;
        }
        if self.going.replace(true) {
            return;
        }
        let w = Rc::downgrade(self);
        self.fixed.add_tick_callback(move |f, clock| {
            let Some(i) = w.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if f.is_mapped() && i.tick(clock.frame_time()) {
                return glib::ControlFlow::Continue;
            }
            i.going.set(false);
            glib::ControlFlow::Break
        });
    }

    fn rest(&self) {
        if let Some(now) = self.now.borrow().as_ref() {
            self.pose(now, now.picture.still());
        }
    }

    fn zoom(&self) -> f64 {
        scale() * self.zoom
    }

    /// Every part anew, for the look and the scale now.
    fn draw(&self) {
        let mut now = self.now.borrow_mut();
        let Some(now) = now.as_mut() else {
            return;
        };
        self.drawn.set((dark(), scale()));
        for p in now.shown.drain(..) {
            self.fixed.remove(&p);
        }
        let k = self.zoom();
        let (w, h) = now.picture.size();
        self.room
            .set_size_request((w * k).round() as i32, (h * k).round() as i32);
        now.parts = now.picture.parts(&self.on.ink());
        for p in &now.parts {
            let shown = gtk4::Picture::builder()
                .can_shrink(true)
                .content_fit(gtk4::ContentFit::Fill)
                .accessible_role(gtk4::AccessibleRole::Presentation)
                .build();
            // Twice as fine, so it stays sharp while it grows.
            let svg = p.svg.replacen(
                "<svg ",
                &format!(
                    r#"<svg width="{}" height="{}" "#,
                    (p.w * k * 2.0).ceil().max(1.0),
                    (p.h * k * 2.0).ceil().max(1.0)
                ),
                1,
            );
            match gdk::Texture::from_bytes(&glib::Bytes::from_owned(svg.into_bytes())) {
                Ok(t) => shown.set_paintable(Some(&t)),
                Err(e) => eprintln!("alp-screen: picture: {e}"),
            }
            shown.set_size_request((p.w * k).round() as i32, (p.h * k).round() as i32);
            self.fixed.put(&shown, 0.0, 0.0);
            now.shown.push(shown);
        }
    }

    fn pose(&self, now: &Now, t: f64) {
        let k = self.zoom();
        for ((p, w), q) in now.parts.iter().zip(&now.shown).zip(now.picture.poses(t)) {
            w.set_opacity(q.alpha);
            self.fixed.set_child_transform(w, Some(&place(p, &q, k)));
        }
        if let Some((line, alpha)) = now.picture.line(t) {
            if self.words.label() != line {
                self.words.set_label(line);
            }
            self.words.set_opacity(alpha);
        }
    }

    /// `false`: it stands still from now on.
    fn tick(&self, time: i64) -> bool {
        if time - self.last.get() < FRAME {
            return true;
        }
        self.last.set(time);
        if self.since.get() == 0 {
            self.since.set(time);
        }
        let now = self.now.borrow();
        let Some(now) = now.as_ref() else {
            return false;
        };
        let t = (time - self.since.get()) as f64 / 1_000_000.0;
        let round = now.picture.round();
        if !moves() || t > round * ROUNDS {
            self.pose(now, now.picture.still());
            return false;
        }
        self.pose(now, t % round);
        true
    }
}

fn place(p: &Part, q: &Pose, k: f64) -> gsk::Transform {
    let at = |x: f64, y: f64| graphene::Point::new((x * k) as f32, (y * k) as f32);
    // Around the pivot, as seen from the part's own corner.
    let (cx, cy) = q
        .pivot
        .map_or((p.w / 2.0, p.h / 2.0), |(x, y)| (x - p.x, y - p.y));
    gsk::Transform::new()
        .translate(&at(p.x + q.dx + cx, p.y + q.dy + cy))
        .rotate(q.turn as f32)
        .scale(q.grow.0 as f32, q.grow.1 as f32)
        .translate(&at(-cx, -cy))
}

/// The rows, tiles or cards in `w` come in one after the other each time it
/// is shown (the demo's `enterStep`).
pub fn comes_in(w: &impl IsA<gtk4::Widget>) {
    let seq = Rc::new(Cell::new(0u32));
    w.connect_map(move |w| {
        if !moves() {
            return;
        }
        let my = seq.get().wrapping_add(1);
        seq.set(my);
        w.add_css_class("comes-in");
        let (seq, w) = (seq.clone(), w.downgrade());
        // Longer than the last of them needs.
        glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || {
            if seq.get() == my
                && let Some(w) = w.upgrade()
            {
                w.remove_css_class("comes-in");
            }
        });
    });
}
