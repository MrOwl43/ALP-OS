// SPDX-License-Identifier: AGPL-3.0-or-later
//! A copy on its way, over the finder of Import and Export (demo 0.70
//! `.cc`): how far it is, how fast, what was checked, and how it ended.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use alp_screen::copy_view::{Copy, End, Speed};
use gtk4::gdk;
use gtk4::prelude::*;

use super::cell::{column_box, line, row_box};
use super::signs::sign;
use crate::dialogs::Ctx;
use crate::style;

/// What is pressed on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Stop,
    Eject,
    /// Import: the files. Export: back to Files.
    Done,
    /// A phone that was pulled out: not any more, or from where it was.
    Enough,
    GoOn,
}

pub struct Progress {
    ctx: Ctx,
    /// Over the whole finder; hidden while there is nothing to say.
    pub root: gtk4::Box,
    card: gtk4::Box,
    speed: Rc<RefCell<Speed>>,
    graph: gtk4::DrawingArea,
    /// Stop was pressed; alpd ends the file it is at.
    stopping: Cell<bool>,
    /// The parts that move while a copy runs.
    live: RefCell<Option<Live>>,
    press: Rc<dyn Fn(Press)>,
}

/// The bar, the numbers and the checked ones.
struct Live {
    bar: gtk4::ProgressBar,
    numbers: [(gtk4::Label, gtk4::Label); 4],
    checked: gtk4::Label,
    checked_bar: gtk4::ProgressBar,
    stop: gtk4::Button,
    /// The file that is copied now: its name, and its picture over the sign.
    name: gtk4::Label,
    picture: gtk4::Picture,
}

/// The box of the picture is this wide.
const PICTURE_W: i32 = 128;

/// The line of the speed: the last readings, under each other filled.
fn graph(speed: &Rc<RefCell<Speed>>) -> gtk4::DrawingArea {
    let g = gtk4::DrawingArea::builder()
        .content_height(style::px(46))
        .css_classes(["fi-graph"])
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .build();
    let speed = speed.clone();
    g.set_draw_func(move |g, c, w, h| {
        let points = speed.borrow().line(f64::from(w), f64::from(h));
        let [first, .., last] = points[..] else {
            return;
        };
        let ink = g.color();
        let (r, gr, b) = (
            f64::from(ink.red()),
            f64::from(ink.green()),
            f64::from(ink.blue()),
        );
        c.move_to(first.0, f64::from(h));
        for (x, y) in &points {
            c.line_to(*x, *y);
        }
        c.line_to(last.0, f64::from(h));
        c.close_path();
        c.set_source_rgba(r, gr, b, 0.22);
        // A surface that is gone draws nothing; the next one will.
        let _ = c.fill();
        for (x, y) in &points {
            c.line_to(*x, *y);
        }
        c.set_source_rgb(r, gr, b);
        c.set_line_width(f64::from(style::px(2)));
        let _ = c.stroke();
    });
    g
}

impl Progress {
    pub fn new(ctx: &Ctx, press: impl Fn(Press) + 'static) -> Rc<Self> {
        let card = column_box(0, &["fi-copy"]);
        card.set_halign(gtk4::Align::Center);
        card.set_valign(gtk4::Align::Center);
        card.set_hexpand(true);
        style::wide(&card, 600);
        let root = row_box(0, &["fi-copy-over"]);
        root.append(&card);
        root.set_visible(false);
        let speed: Rc<RefCell<Speed>> = Rc::default();
        Rc::new(Progress {
            ctx: ctx.clone(),
            root,
            card,
            graph: graph(&speed),
            speed,
            stopping: Cell::new(false),
            live: RefCell::default(),
            press: Rc::new(press),
        })
    }

    /// Shows the copy as it is now; `None`: nothing to show.
    pub fn show(&self, c: Option<&Copy>) {
        let Some(c) = c else {
            self.live.take();
            self.root.set_visible(false);
            return;
        };
        if let Some(e) = &c.end {
            self.live.take();
            self.stopping.set(false);
            self.draw_end(c, e);
        } else {
            self.speed
                .borrow_mut()
                .note(c.bytes, std::time::Instant::now());
            if self.live.borrow().is_none() {
                self.stopping.set(false);
                self.draw_start(c);
            }
            self.move_on(c);
        }
        self.root.set_visible(true);
    }

    fn clear(&self) {
        if let Some(p) = self.graph.parent().and_downcast::<gtk4::Box>() {
            p.remove(&self.graph);
        }
        super::sheet::empty(&self.card);
        self.card.remove_css_class("ended");
    }

    fn button(&self, words: &str, main: bool, p: Press) -> gtk4::Button {
        let b = gtk4::Button::builder()
            .label(words)
            .valign(gtk4::Align::Center)
            .build();
        if main {
            b.add_css_class("suggested-action");
        }
        let f = self.press.clone();
        b.connect_clicked(move |_| f(p));
        b
    }

    fn draw_start(&self, c: &Copy) {
        let t = &self.ctx.texts;
        self.clear();
        self.speed.take();
        let head = row_box(18, &[]);
        let icon = sign(if c.import { "import" } else { "export" }, 40);
        icon.set_hexpand(true);
        let place = row_box(0, &["fi-copy-sign"]);
        place.append(&icon);
        place.set_hexpand(false);
        place.set_overflow(gtk4::Overflow::Hidden);
        let picture = gtk4::Picture::builder()
            .content_fit(gtk4::ContentFit::Cover)
            .can_shrink(true)
            .overflow(gtk4::Overflow::Hidden)
            .css_classes(["fi-copy-picture"])
            .build();
        let over = gtk4::Overlay::builder().child(&place).build();
        over.set_valign(gtk4::Align::Center);
        over.add_overlay(&picture);
        head.append(&over);
        let words = column_box(0, &[]);
        words.set_hexpand(true);
        words.set_valign(gtk4::Align::Center);
        words.append(&line(&t.t(c.title()), &["fi-copy-title"]));
        let name = line("", &["fi-small"]);
        words.append(&name);
        head.append(&words);
        let stop = self.button(&t.t("import3.stop"), false, Press::Stop);
        head.append(&stop);
        self.card.append(&head);
        let bar = gtk4::ProgressBar::builder()
            .css_classes(["fi-copy-bar"])
            .build();
        self.card.append(&bar);
        let row = gtk4::Box::builder().homogeneous(true).build();
        let numbers = [(); 4].map(|()| {
            let b = column_box(0, &[]);
            let pair = (line("", &["fi-copy-number"]), line("", &["fi-small"]));
            b.append(&pair.0);
            b.append(&pair.1);
            row.append(&b);
            pair
        });
        self.card.append(&row);
        self.card.append(&self.graph);
        let low = row_box(10, &["fi-copy-checked"]);
        low.append(&sign("shield", 20));
        let checked = line("", &["fi-copy-checked-words"]);
        low.append(&checked);
        let checked_bar = gtk4::ProgressBar::builder()
            .hexpand(true)
            .valign(gtk4::Align::Center)
            .css_classes(["fi-copy-bar", "small"])
            .build();
        low.append(&checked_bar);
        let help = style::Help::new(&t.t(c.help()), &t.t("import3.checked.help"));
        low.append(&help.button);
        self.card.append(&low);
        self.live.replace(Some(Live {
            bar,
            numbers,
            checked,
            checked_bar,
            stop,
            name,
            picture,
        }));
    }

    fn move_on(&self, c: &Copy) {
        let live = self.live.borrow();
        let Some(l) = live.as_ref() else { return };
        let t = &self.ctx.texts;
        let name = c.sub(t);
        if l.name.text() != name {
            l.name.set_label(&name);
            l.name.set_tooltip_text(Some(&name));
            self.show_picture(l, c);
        }
        let part = c.part();
        l.bar.set_fraction(part);
        let words = c.numbers(t, &self.speed.borrow());
        for ((big, small), (b, s)) in l.numbers.iter().zip(words) {
            big.set_label(&b);
            small.set_label(&s);
        }
        l.checked.set_label(&c.checked(t));
        l.checked_bar
            .set_fraction(c.files as f64 / c.all.max(1) as f64);
        if self.stopping.get() {
            l.stop.set_label(&t.t("import3.stopping"));
        }
        l.stop.set_sensitive(!self.stopping.get());
        self.graph.queue_draw();
    }

    /// The small picture of the file that is copied now, when it has one.
    fn show_picture(&self, l: &Live, c: &Copy) {
        l.picture.set_paintable(gdk::Paintable::NONE);
        let Some((name, key)) = &c.now else { return };
        let disk = c.media.last().filter(|_| c.import);
        let (p, label, name) = (l.picture.downgrade(), l.name.downgrade(), name.clone());
        let px = style::px(PICTURE_W) * l.picture.scale_factor();
        let then = move |t: &gdk::Texture| {
            // It may have gone on to another one by now.
            if let (Some(p), Some(l)) = (p.upgrade(), label.upgrade())
                && l.text() == name
            {
                p.set_paintable(Some(t));
            }
        };
        super::small::show(
            &self.ctx,
            disk.map(String::as_str),
            key,
            px,
            &l.picture,
            then,
        );
    }

    /// Stop was pressed, or could not be.
    pub fn stopping(&self, on: bool) {
        self.stopping.set(on);
        if let Some(l) = self.live.borrow().as_ref() {
            l.stop.set_sensitive(!on);
            l.stop.set_label(&self.ctx.t(if on {
                "import3.stopping"
            } else {
                "import3.stop"
            }));
        }
    }

    fn draw_end(&self, c: &Copy, e: &End) {
        let t = &self.ctx.texts;
        self.clear();
        self.card.add_css_class("ended");
        let round = row_box(0, &["fi-copy-round"]);
        if !e.good {
            round.add_css_class("warn");
        }
        round.set_halign(gtk4::Align::Center);
        let i = match () {
            _ if c.phone_gone() => sign("phone", 40),
            _ if e.good => sign("check", 44),
            _ => sign("info", 44),
        };
        i.set_hexpand(true);
        round.append(&i);
        self.card.append(&round);
        self.card
            .append(&style::text(&c.ended(t), &["fi-copy-title"], true));
        for (good, words) in c.notes(t) {
            let l = style::text(&words, &[if good { "fi-small" } else { "fi-warn" }], true);
            self.card.append(&l);
        }
        let row = row_box(12, &["fi-copy-buttons"]);
        row.set_halign(gtk4::Align::Center);
        if c.can_eject {
            let words = t.fill("import3.eject", &[("name", &c.disk)]);
            row.append(&self.button(&words, false, Press::Eject));
        }
        if c.phone_gone() {
            row.append(&self.button(&t.t("import3.stop"), false, Press::Enough));
            row.append(&self.button(&t.t("import3.phone.go"), true, Press::GoOn));
        } else if let Some(k) = c.next() {
            let b = self.button(&t.t(k), true, Press::Done);
            row.append(&b);
        }
        self.card.append(&row);
    }
}
