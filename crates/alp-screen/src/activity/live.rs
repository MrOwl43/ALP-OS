// SPDX-License-Identifier: AGPL-3.0-or-later
//! The small moving graphs of demo 0.28 (`spark`): the processor and the
//! network on Home, what the archive's disks read and write on Settings >
//! Backup Disk. The counters are the kernel's own, read once a second and
//! only while one of the graphs is on the screen.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use alp_screen::meter::{self, Rate, Sample};
use gtk4::glib;
use gtk4::prelude::*;

use crate::style;

/// Seconds a graph shows.
const SHOWN: usize = 60;
/// Without a graph on the screen for this long, the old line is history.
const FRESH: Duration = Duration::from_secs(4);
/// The top of a speed graph is never lower: a few bytes are no mountain.
const FLOOR: f64 = 1_000_000.0;

/// What a graph shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Cpu,
    Network,
    /// Reading and writing of these disks.
    Reading(Vec<String>),
    Writing(Vec<String>),
    /// The busiest of these disks' share of busy time, 0-100 (only words).
    Busy(Vec<String>),
}

#[derive(Clone)]
struct Point {
    cpu: f64,
    rate: Rate,
}

impl What {
    fn value(&self, p: &Point) -> f64 {
        match self {
            What::Cpu => p.cpu,
            What::Network => (p.rate.rx_bps + p.rate.tx_bps) as f64,
            What::Reading(d) => meter::disk_speed(&p.rate, d).0 as f64,
            What::Writing(d) => meter::disk_speed(&p.rate, d).1 as f64,
            What::Busy(d) => p
                .rate
                .disks
                .iter()
                .filter(|r| d.contains(&r.name))
                .map(|r| f64::from(r.busy))
                .fold(0.0, f64::max),
        }
    }

    /// The number for the words beside it.
    fn number(&self, p: &Point) -> String {
        match self {
            What::Cpu => format!("{:.0}", p.cpu * 100.0),
            What::Busy(_) => format!("{:.0}", self.value(p)),
            _ => meter::speed(self.value(p) as u64),
        }
    }

    fn color(&self) -> &'static str {
        match self {
            What::Cpu => "spark-blue",
            What::Network => "spark-teal",
            What::Reading(_) => "spark-green",
            What::Writing(_) => "spark-orange",
            What::Busy(_) => "spark-blue",
        }
    }
}

struct Shown {
    /// The graph; `None` for words alone ([`words`]).
    area: Option<glib::WeakRef<gtk4::DrawingArea>>,
    /// The words; `None` for a graph alone ([`disk_use`]).
    label: Option<glib::WeakRef<gtk4::Label>>,
    what: What,
    words: Rc<dyn Fn(&str) -> String>,
}

type Counters = (Instant, Sample, (u64, u64));

#[derive(Default)]
struct Live {
    last: RefCell<Option<Counters>>,
    points: RefCell<VecDeque<Point>>,
    shown: RefCell<Vec<Shown>>,
    on: Cell<bool>,
}

thread_local! {
    static LIVE: Rc<Live> = Rc::default();
}

/// A graph and the line of words for it. `words` gets the number as text
/// ("6", "38 MB/s").
pub fn graph(
    what: What,
    height: i32,
    words: impl Fn(&str) -> String + 'static,
) -> (gtk4::DrawingArea, gtk4::Label) {
    let area = gtk4::DrawingArea::builder()
        .content_height(style::px(height))
        .hexpand(true)
        .css_classes(["spark", what.color()])
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .build();
    let label = style::text("", &["dim-label", "caption"], false);
    let live = LIVE.with(Rc::clone);
    let w = what.clone();
    let l = live.clone();
    area.set_draw_func(move |a, cr, width, height| {
        let points = l.points.borrow();
        draw(a, cr, (f64::from(width), f64::from(height)), &points, &w);
    });
    let s = Shown {
        area: Some(area.downgrade()),
        label: Some(label.downgrade()),
        what,
        words: Rc::new(words),
    };
    live.show(s);
    (area, label)
}

/// Words alone that follow the counters every second (the status window's
/// lines): `words` gets the number as text.
pub fn words(what: What, words: impl Fn(&str) -> String + 'static) -> gtk4::Label {
    let label = style::text("", &[], false);
    LIVE.with(Rc::clone).show(Shown {
        area: None,
        label: Some(label.downgrade()),
        what,
        words: Rc::new(words),
    });
    label
}

/// The disk window's graph (demo 0.36 "Live use"): reading in blue and
/// writing in green on one scale, the last minute.
pub fn disk_use(disks: Vec<String>, height: i32) -> gtk4::DrawingArea {
    let area = gtk4::DrawingArea::builder()
        .content_height(style::px(height))
        .hexpand(true)
        .css_classes(["spark", "disk-live-graph"])
        .accessible_role(gtk4::AccessibleRole::Presentation)
        .build();
    let live = LIVE.with(Rc::clone);
    let l = live.clone();
    let (r, w) = (What::Reading(disks.clone()), What::Writing(disks));
    area.set_draw_func(move |_, cr, width, height| {
        let points = l.points.borrow();
        let size = (f64::from(width), f64::from(height));
        let top = points
            .iter()
            .map(|p| r.value(p).max(w.value(p)))
            .fold(FLOOR, f64::max);
        line(cr, size, &points, &r, top, (0.384, 0.627, 0.918));
        line(cr, size, &points, &w, top, (0.341, 0.890, 0.537));
    });
    live.show(Shown {
        area: Some(area.downgrade()),
        label: None,
        what: What::Cpu,
        words: Rc::new(|n| n.to_string()),
    });
    area
}

impl Live {
    fn show(self: Rc<Self>, s: Shown) {
        // Something is there before the first second is over.
        if let Some(l) = s.label.as_ref().and_then(|l| l.upgrade()) {
            // An old point (nothing was looked at since) is not "now".
            let fresh = self
                .last
                .borrow()
                .as_ref()
                .is_some_and(|(at, ..)| at.elapsed() < FRESH);
            let points = self.points.borrow();
            let now = points.back().filter(|_| fresh);
            let number = now.map_or_else(|| "…".to_string(), |p| s.what.number(p));
            drop(points);
            l.set_label(&(s.words)(&number));
        }
        self.shown.borrow_mut().push(s);
        let live = self;
        if live.on.replace(true) {
            return;
        }
        glib::timeout_add_local(Duration::from_secs(1), move || {
            let go_on = live.tick();
            live.on.set(go_on);
            if go_on {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }
}

impl Live {
    /// One second on. `false`: no graph is left.
    fn tick(&self) -> bool {
        let on_screen: Vec<(Option<gtk4::DrawingArea>, usize)> = {
            let mut shown = self.shown.borrow_mut();
            shown.retain(|s| match &s.area {
                Some(a) => a.upgrade().is_some(),
                None => s.label.as_ref().is_some_and(|l| l.upgrade().is_some()),
            });
            if shown.is_empty() {
                return false;
            }
            shown
                .iter()
                .enumerate()
                .filter_map(|(n, s)| match &s.area {
                    Some(a) => a.upgrade().filter(|a| a.is_mapped()).map(|a| (Some(a), n)),
                    None => s
                        .label
                        .as_ref()
                        .and_then(|l| l.upgrade())
                        .filter(|l| l.is_mapped())
                        .map(|_| (None, n)),
                })
                .collect()
        };
        if on_screen.is_empty() {
            return true;
        }
        let (Some(sample), Ok(stat)) = (super::read(), std::fs::read_to_string("/proc/stat"))
        else {
            return true;
        };
        let now = (Instant::now(), sample, meter::cpu(&stat));
        let Some(old) = self.last.replace(Some(now.clone())) else {
            return true;
        };
        let secs = now.0.duration_since(old.0);
        let mut points = self.points.borrow_mut();
        if secs > FRESH {
            points.clear();
            return true;
        }
        if points.len() == SHOWN {
            points.pop_front();
        }
        let p = Point {
            cpu: meter::cpu_share(old.2, now.2),
            rate: meter::rate(&old.1, &now.1, secs.as_secs_f64()),
        };
        points.push_back(p.clone());
        drop(points);
        let shown = self.shown.borrow();
        for (a, n) in on_screen {
            if let Some(a) = a {
                a.queue_draw();
            }
            if let Some(s) = shown.get(n)
                && let Some(l) = s.label.as_ref().and_then(|l| l.upgrade())
            {
                l.set_label(&(s.words)(&s.what.number(&p)));
            }
        }
        true
    }
}

/// One line of [`disk_use`] in its own colour, `top` the graph's top.
fn line(
    cr: &gtk4::cairo::Context,
    (w, h): (f64, f64),
    points: &VecDeque<Point>,
    what: &What,
    top: f64,
    (r, g, b): (f64, f64, f64),
) {
    cr.set_source_rgba(r, g, b, 1.0);
    cr.set_line_width(2.0);
    cr.set_line_join(gtk4::cairo::LineJoin::Round);
    let y = |v: f64| h - 2.0 - (v / top).clamp(0.0, 1.0) * (h - 4.0);
    let step = w / (SHOWN - 1) as f64;
    let v: Vec<f64> = points.iter().map(|p| what.value(p)).collect();
    let from = w - step * v.len().saturating_sub(1) as f64;
    cr.move_to(0.0, y(0.0));
    cr.line_to(if v.is_empty() { w } else { from }, y(0.0));
    for (n, v) in v.iter().enumerate() {
        cr.line_to(from + step * n as f64, y(*v));
    }
    let _ = cr.stroke();
}

fn draw(
    a: &gtk4::DrawingArea,
    cr: &gtk4::cairo::Context,
    (w, h): (f64, f64),
    points: &VecDeque<Point>,
    what: &What,
) {
    let c = a.color();
    cr.set_source_rgba(
        f64::from(c.red()),
        f64::from(c.green()),
        f64::from(c.blue()),
        1.0,
    );
    cr.set_line_width(2.0);
    cr.set_line_join(gtk4::cairo::LineJoin::Round);
    let v: Vec<f64> = points.iter().map(|p| what.value(p)).collect();
    let top = match what {
        What::Cpu => 1.0,
        _ => v.iter().copied().fold(FLOOR, f64::max),
    };
    // Room for the line itself at the top and at the bottom.
    let y = |v: f64| h - 2.0 - (v / top).clamp(0.0, 1.0) * (h - 4.0);
    let step = w / (SHOWN - 1) as f64;
    let from = w - step * v.len().saturating_sub(1) as f64;
    // Before there is anything to show: a quiet line.
    cr.move_to(0.0, y(0.0));
    if v.is_empty() {
        cr.line_to(w, y(0.0));
    } else {
        cr.line_to(from, y(0.0));
    }
    for (n, v) in v.iter().enumerate() {
        cr.line_to(from + step * n as f64, y(*v));
    }
    let _ = cr.stroke();
}
