// SPDX-License-Identifier: AGPL-3.0-or-later
//! "Ready to set up." (demo 0.70): the archive's name, typed right here,
//! every answer on a line that opens its question again, and what Continue
//! deletes. The lines are [`alp_screen::ready_view`]. The first time, the
//! rest of the window is dark until the person has seen the name.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use alp_screen::i18n::Texts;
use alp_screen::ready_view::{Change, Line, Tag};
use gtk4::gdk::Key;
use gtk4::prelude::*;
use gtk4::{glib, graphene};

use super::SetupUi;
use super::page::{Deletes, Head};
use crate::plan::parts::{self, Foot, act};
use crate::style::{self, Tone};

/// The longest name alpd keeps for an archive.
pub(crate) const NAME_MAX: i32 = 40;

pub struct Page {
    pub root: gtk4::Box,
    foot: Foot,
    name: gtk4::Entry,
    /// The name of the name's line.
    called: gtk4::Label,
    deletes: Deletes,
    rows: gtk4::Box,
    /// The lines, and the text size they were drawn for.
    drawn: RefCell<(f64, Vec<Line>)>,
    shade: Rc<Shade>,
    me: Weak<SetupUi>,
}

/// The dark around the name's line.
struct Shade {
    area: gtk4::DrawingArea,
    on: Cell<bool>,
    light: gtk4::Box,
}

impl Shade {
    fn new(light: &gtk4::Box) -> Rc<Self> {
        let area = gtk4::DrawingArea::builder()
            .visible(false)
            .can_target(false)
            .css_classes(["ready-shade"])
            .build();
        let row = light.downgrade();
        area.set_draw_func(move |a, cr, w, h| {
            let hole = row.upgrade().and_then(|r| r.compute_bounds(a));
            draw_shade(a, cr, (w, h), hole);
        });
        Rc::new(Shade {
            area,
            on: Cell::new(true),
            light: light.clone(),
        })
    }

    fn shown(&self) -> bool {
        self.area.get_visible()
    }

    /// The whole page from now on.
    fn off(&self) {
        self.on.set(false);
        self.area.set_visible(false);
    }

    /// Over the whole window. The first press or key only lights the page,
    /// so nothing is pressed that could not be seen.
    fn attach(self: &Rc<Self>, over: &gtk4::Overlay) {
        over.add_overlay(&self.area);
        let press = gtk4::GestureClick::builder()
            .button(0)
            .propagation_phase(gtk4::PropagationPhase::Capture)
            .build();
        let me = self.clone();
        press.connect_pressed(move |g, _, x, y| {
            if !me.shown() {
                return;
            }
            me.off();
            let on_name = g
                .widget()
                .and_then(|w| me.light.compute_bounds(&w))
                .is_some_and(|b| b.contains_point(&graphene::Point::new(x as f32, y as f32)));
            if !on_name {
                g.set_state(gtk4::EventSequenceState::Claimed);
            }
        });
        over.add_controller(press);
        let keys = gtk4::EventControllerKey::builder()
            .propagation_phase(gtk4::PropagationPhase::Capture)
            .build();
        let me = self.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if !me.shown() {
                return glib::Propagation::Proceed;
            }
            match key {
                Key::Tab | Key::ISO_Left_Tab => {
                    me.off();
                    glib::Propagation::Proceed
                }
                Key::Return | Key::KP_Enter | Key::Escape => {
                    me.off();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        over.add_controller(keys);
    }
}

fn round_rect(cr: &gtk4::cairo::Context, r: &graphene::Rect, grow: f64, radius: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let (x, y) = (f64::from(r.x()) - grow, f64::from(r.y()) - grow);
    let (w, h) = (
        f64::from(r.width()) + 2.0 * grow,
        f64::from(r.height()) + 2.0 * grow,
    );
    let q = radius + grow;
    cr.new_sub_path();
    cr.arc(x + w - q, y + q, q, -FRAC_PI_2, 0.0);
    cr.arc(x + w - q, y + h - q, q, 0.0, FRAC_PI_2);
    cr.arc(x + q, y + h - q, q, FRAC_PI_2, PI);
    cr.arc(x + q, y + q, q, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn draw_shade(
    area: &gtk4::DrawingArea,
    cr: &gtk4::cairo::Context,
    (w, h): (i32, i32),
    hole: Option<graphene::Rect>,
) {
    let (ring, radius) = (f64::from(style::px(4)), f64::from(style::px(16)));
    cr.set_fill_rule(gtk4::cairo::FillRule::EvenOdd);
    cr.set_source_rgba(6.0 / 255.0, 16.0 / 255.0, 14.0 / 255.0, 0.66);
    cr.rectangle(0.0, 0.0, f64::from(w), f64::from(h));
    if let Some(r) = &hole {
        round_rect(cr, r, ring, radius);
    }
    // A failed drawing has no one to tell; the page under it is whole.
    let _ = cr.fill();
    if let Some(r) = &hole {
        let c = area.color();
        cr.set_source_rgb(c.red().into(), c.green().into(), c.blue().into());
        round_rect(cr, r, ring, radius);
        round_rect(cr, r, 0.0, radius);
        let _ = cr.fill();
    }
}

fn square(icon: &str, gold: bool) -> gtk4::Image {
    let i = style::chip(icon, Tone::Teal, 20);
    i.add_css_class("sum-icon");
    if gold {
        i.add_css_class("gold");
    }
    i
}

/// The names of the lines stand in one column.
fn name_width() -> i32 {
    style::px(if style::narrow() { 130 } else { 206 })
}

/// The start of a line, and its name.
fn cells(icon: &str, name: &str, gold: bool) -> (gtk4::Box, gtk4::Label) {
    let b = gtk4::Box::builder()
        .spacing(style::px(12))
        .css_classes(["sum-line"])
        .build();
    b.append(&square(icon, gold));
    let l = style::text(name, &["sum-name"], false);
    l.set_width_request(name_width());
    b.append(&l);
    (b, l)
}

fn tag(kind: Tag, words: &str) -> gtk4::Box {
    let b = gtk4::Box::builder()
        .spacing(style::px(5))
        .valign(gtk4::Align::Center)
        .css_classes([
            "plan-chip",
            match kind {
                Tag::Red => "bad",
                Tag::Yellow => "warn",
                Tag::Green => "ok",
            },
        ])
        .build();
    if kind == Tag::Red {
        b.append(&style::glyph("alp:warn", Tone::Warn, 14));
    }
    b.append(&gtk4::Label::new(Some(words)));
    b
}

fn tick(shown: bool) -> gtk4::Image {
    let i = style::glyph("alp:check", Tone::Ok, 18);
    i.add_css_class("sum-tick");
    i.set_opacity(if shown { 1.0 } else { 0.0 });
    i
}

/// The last cell, as wide as its widest: "Change", or the "?" of the name.
const LAST: i32 = 62;

/// One answer; a press opens its question again.
/// `change`: some line of its table opens a question again.
pub(crate) fn line(t: &Texts, l: &Line, change: bool) -> gtk4::Button {
    let (b, _) = cells(l.icon, &l.name, l.change == Change::Password);
    let value = style::text(&l.value, &["sum-value"], false);
    value.set_hexpand(true);
    value.set_valign(gtk4::Align::Center);
    b.append(&value);
    if let Some((kind, words)) = &l.tag {
        b.append(&tag(*kind, words));
    }
    b.append(&tick(l.tick));
    if change {
        let words = match l.open {
            true => t.t("plan.change"),
            false => String::new(),
        };
        let change = style::text(&words, &["sum-change"], true);
        change.set_width_request(style::px(LAST));
        change.set_valign(gtk4::Align::Center);
        b.append(&change);
    }
    let row = gtk4::Button::builder()
        .child(&b)
        .css_classes(["flat", "sum-row"])
        .can_target(l.open)
        .focusable(l.open)
        .build();
    let mut spoken = vec![l.name.clone(), l.value.clone()];
    spoken.extend(l.tag.iter().map(|(_, w)| w.clone()));
    if l.open {
        spoken.push(t.t("plan.change"));
    }
    row.update_property(&[gtk4::accessible::Property::Label(&spoken.join(", "))]);
    row
}

impl Page {
    pub fn new(t: &Texts, me: &Weak<SetupUi>) -> Self {
        let head = Head::new(&t.t("summary.title"), &t.t("summary.sub"));
        let deletes = Deletes::new();

        let name = gtk4::Entry::builder()
            .max_length(NAME_MAX)
            .text(t.t("summary.name.first"))
            .valign(gtk4::Align::Center)
            .build();
        let label = t.t("summary.name");
        name.update_property(&[gtk4::accessible::Property::Label(&label)]);
        let (name_row, called) = cells("alp:person", &label, false);
        name_row.add_css_class("sum-row");
        name_row.add_css_class("name");
        name_row.append(&name);
        name_row.append(&gtk4::Box::builder().hexpand(true).build());
        let named = tick(true);
        name_row.append(&named);
        let help = style::Help::new(&t.t("summary.name.help"), &label);
        help.button.set_halign(gtk4::Align::End);
        help.button.set_hexpand(true);
        let last = gtk4::Box::builder()
            .width_request(style::px(LAST))
            .valign(gtk4::Align::Center)
            .hexpand(false)
            .build();
        last.append(&help.button);
        name_row.append(&last);

        let rows = parts::column(0);
        let table = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .margin_top(style::px(12))
            .overflow(gtk4::Overflow::Hidden)
            .css_classes(["plan-rows", "sum-table"])
            .build();
        table.append(&name_row);
        table.append(&rows);
        let inside = parts::column(0);
        inside.append(&head.root);
        inside.append(&deletes.root);
        inside.append(&table);

        let foot = Foot::new(t, &[]);
        // What it starts deletes: never with Enter in the name's field.
        style::mark_guarded(&foot.go);
        let go = act(me, |u| u.start());
        foot.go.connect_clicked(move |_| go());
        let back = act(me, |u| u.back());
        foot.back.connect_clicked(move |_| back());
        {
            let (why, go) = (foot.why.clone(), foot.go.clone());
            let (all, empty) = (t.t("summary.why"), t.t("summary.name.why"));
            let say = move |typed: bool| {
                go.set_sensitive(typed);
                why.set_label(if typed { &all } else { &empty });
                named.set_opacity(if typed { 1.0 } else { 0.0 });
            };
            say(true);
            name.connect_changed(move |e| say(!e.text().trim().is_empty()));
        }
        let shade = Shade::new(&name_row);
        let root = parts::page(&inside, &foot, 880, false);
        root.add_css_class("ready-page");
        {
            let (s, n) = (shade.clone(), name.clone());
            root.connect_map(move |_| {
                if s.on.get() && n.is_mapped() && s.area.parent().is_some() {
                    s.area.set_visible(true);
                }
            });
            let s = shade.clone();
            root.connect_unmap(move |_| s.area.set_visible(false));
        }
        Page {
            root,
            foot,
            name,
            called,
            deletes,
            rows,
            drawn: RefCell::default(),
            shade,
            me: me.clone(),
        }
    }

    /// The dark covers the whole window, its bars too.
    pub fn cover_all(&self, over: &gtk4::Overlay) {
        self.shade.attach(over);
    }

    pub fn show(&self, t: &Texts, lines: Vec<Line>, deletes: Option<String>) {
        self.deletes.show(deletes);
        let now = (style::scale(), lines);
        if *self.drawn.borrow() == now {
            return;
        }
        self.called.set_width_request(name_width());
        self.name
            .set_width_request(style::px(if style::narrow() { 180 } else { 330 }));
        let had = self.rows.focus_child().is_some();
        parts::clear(&self.rows);
        for l in &now.1 {
            let row = line(t, l, true);
            let change = l.change;
            let open = act(&self.me, move |u| u.change(change));
            row.connect_clicked(move |_| open());
            self.rows.append(&row);
        }
        if had && let Some(first) = self.rows.first_child() {
            first.grab_focus();
        }
        *self.drawn.borrow_mut() = now;
    }

    pub fn name(&self) -> String {
        self.name.text().trim().to_string()
    }

    /// The first time the name has the keyboard; afterwards Back. Never
    /// Continue: Enter held down on the page before would start the deletes.
    pub fn focus(&self) {
        if self.shade.on.get() {
            self.name.grab_focus();
            self.name.select_region(0, -1);
        } else {
            self.foot.back.grab_focus();
        }
    }

    /// Opened again after a change: nothing is dark any more.
    pub fn seen(&self) {
        self.shade.off();
    }
}
