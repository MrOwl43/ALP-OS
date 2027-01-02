// SPDX-License-Identifier: AGPL-3.0-or-later
//! The moving pictures of demo 0.28: what each is made of, and where every
//! part of it is at a moment. No GTK here: `motion.rs` puts the parts on the
//! screen, and shows [`Picture::still`] to a person who asked for less
//! motion.

use crate::drive_icons::System;
use crate::i18n::escaped;
use crate::icons;

pub mod choice;
pub mod last;

/// The colours of the page a picture stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ink {
    pub dark: bool,
    pub text: &'static str,
    /// What is behind the picture.
    pub paper: &'static str,
    pub soft: &'static str,
    pub blue: &'static str,
}

impl Ink {
    /// On a page (`a_bg`) of the dark or the light look.
    pub const fn page(dark: bool) -> Self {
        match dark {
            true => Self {
                dark,
                text: "#f1f4ee",
                paper: "#17211f",
                soft: "#b9c6bf",
                blue: "#8fc1f7",
            },
            false => Self {
                dark,
                text: "#16302f",
                paper: "#fbfaf4",
                soft: "#435a55",
                blue: "#2563a8",
            },
        }
    }

    /// On a card (`a_surf`) of a page.
    pub const fn card(dark: bool) -> Self {
        Self {
            paper: if dark { "#202c2a" } else { "#ffffff" },
            ..Self::page(dark)
        }
    }

    /// In the striped frame of the delete screens, and on their dialog.
    pub const fn frame(dark: bool) -> Self {
        Self {
            text: if dark { "#e8eee9" } else { "#29423f" },
            paper: if dark { "#18221f" } else { "#fbfaf4" },
            ..Self::page(dark)
        }
    }
}

/// One part, drawn once: `svg` shows the piece of the picture that starts at
/// `x`, `y` and is `w` wide and `h` high.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub svg: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// How far a part is from its place. It turns and grows around `pivot`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub dx: f64,
    pub dy: f64,
    pub grow: (f64, f64),
    pub turn: f64,
    pub alpha: f64,
    /// `None`: its middle.
    pub pivot: Option<(f64, f64)>,
}

impl Pose {
    pub const HOME: Pose = Pose {
        dx: 0.0,
        dy: 0.0,
        grow: (1.0, 1.0),
        turn: 0.0,
        alpha: 1.0,
        pivot: None,
    };

    const fn seen(alpha: f64) -> Pose {
        Pose {
            alpha,
            ..Pose::HOME
        }
    }
}

/// The computer in a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Computer {
    Laptop,
    Desktop,
}

/// Where ALP-OS and the archive are ("Find the best option", and the page
/// after an archive disk was chosen).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// ALP-OS on the stick, the archive on a disk (`true`: one inside).
    Stick { inside: bool },
    /// ALP-OS on a disk inside, the archive on another (`true`: also
    /// inside).
    Installed { inside: bool },
    /// Both on the one disk inside.
    Shared,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picture {
    /// Files fly from a disk (`alp:<id>`) into the bin.
    Bin { disk: String },
    /// The same over LAST CHANCE!, large.
    Last { from: last::Source },
    /// The stick goes in and the computer starts from it. The words under
    /// the stick, under the computer, and once it runs.
    Start { on: Computer, words: [String; 3] },
    /// The whole way in three steps, a line of words for each.
    Best {
        on: Computer,
        plan: Plan,
        /// `HDD`, `SSD`, `USB`: the archive's disk.
        kind: String,
        names: [String; 2],
        lines: [String; 3],
    },
    /// "Do you want to keep Windows?": yes (`keep`), and no.
    Choice {
        on: Computer,
        keep: bool,
        os: System,
        /// The disks inside.
        kinds: Vec<String>,
        lines: Vec<String>,
    },
    /// Photos and files go from one place to the next. The names under the
    /// places.
    Flow { stops: Vec<Stop>, back: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Phone(String),
    Computer {
        on: Computer,
        /// It runs from the stick beside it.
        stick: bool,
        /// Disks in it (`HDD`, `SSD`).
        bays: Vec<String>,
        name: String,
    },
    /// A disk (`alp:<id>`) with a folder on it.
    Disk {
        icon: String,
        /// The folder's colour.
        folder: &'static str,
        name: String,
    },
}

impl Stop {
    fn name(&self) -> &str {
        match self {
            Stop::Phone(n) | Stop::Computer { name: n, .. } | Stop::Disk { name: n, .. } => n,
        }
    }
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// 0 before `a`, 1 after `b`.
fn ease(t: f64, a: f64, b: f64) -> f64 {
    smooth((t - a) / (b - a))
}

/// Comes from `a` to `b` and goes from `c` to `d`.
fn fade(t: f64, a: f64, b: f64, c: f64, d: f64) -> f64 {
    ease(t, a, b) * (1.0 - ease(t, c, d))
}

/// The values at `p` (0 to 1) on a way of points.
fn along<const N: usize>(p: f64, way: &[(f64, [f64; N])]) -> [f64; N] {
    let Some(i) = way.iter().rposition(|(at, _)| *at <= p) else {
        return way[0].1;
    };
    let (a, from) = way[i];
    let Some((b, to)) = way.get(i + 1) else {
        return from;
    };
    let q = smooth((p - a) / (b - a));
    std::array::from_fn(|n| from[n] + (to[n] - from[n]) * q)
}

fn part(x: f64, y: f64, w: f64, h: f64, body: &str) -> Part {
    Part {
        svg: format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{x} {y} {w} {h}" font-family="Inter,sans-serif">{body}</svg>"#
        ),
        x,
        y,
        w,
        h,
    }
}

/// One of the demo's icons as a piece of a larger drawing.
fn icon(id: &str, x: f64, y: f64, size: f64, ink: &Ink, colour: &str) -> String {
    let id = id.strip_prefix("alp:").unwrap_or(id);
    let svg = icons::known(id)
        .and_then(|id| icons::svg(id, ink.dark))
        .unwrap_or_default();
    svg.replacen(
        "<svg ",
        &format!(r#"<svg x="{x}" y="{y}" width="{size}" height="{size}" "#),
        1,
    )
    .replace("currentColor", colour)
}

fn words(x: f64, y: f64, size: f64, fill: &str, s: &str) -> String {
    format!(
        r#"<text x="{x}" y="{y}" font-size="{size}" font-weight="600" text-anchor="middle" fill="{fill}">{}</text>"#,
        escaped(s)
    )
}

/// The computer with the disks in it, and its dark screen as a second
/// drawing (the demo's `machine20`: a laptop at 118..222, a desktop at
/// 94..255).
fn machine(on: Computer, bays: &[String], ink: &Ink) -> (String, String) {
    let (txt, paper) = (ink.text, ink.paper);
    let lap = on == Computer::Laptop;
    let mut s = match on {
        // What is behind the keys is not the stick in its socket.
        Computer::Laptop => {
            format!(r#"<rect x="131" y="76" width="78" height="51" rx="6" fill="{paper}"/>"#)
                + &icon("laptoptop", 118.0, 30.0, 104.0, ink, txt)
        }
        Computer::Desktop => {
            format!(
                r#"<rect x="94" y="47" width="54" height="92" rx="6" fill="{txt}"/><circle cx="121" cy="58" r="6" fill="{paper}"/><path d="M121 54.8V59" stroke="{txt}" stroke-width="1.6" stroke-linecap="round"/>"#
            ) + &icon("display", 151.0, 47.0, 104.0, ink, txt)
        }
    };
    if lap && !bays.is_empty() {
        s += &format!(r#"<rect x="129" y="76" width="82" height="59" rx="7" fill="{txt}"/>"#);
    }
    let two = bays.len() > 1;
    let x = if lap { 170.0 } else { 121.0 };
    for (i, kind) in bays.iter().take(2).enumerate() {
        let i = i as f64;
        let (w, h, y, small, big) = match (lap, two) {
            (true, true) => (58.0, 22.0, 92.0 + 27.0 * i, (-2.0, 6.0), (8.0, 10.0)),
            (true, false) => (66.0, 39.0, 105.0, (-4.0, 8.0), (12.0, 16.0)),
            (false, true) => (44.0, 28.0, 83.0 + 34.0 * i, (-2.0, 6.0), (10.0, 12.0)),
            (false, false) => (44.0, 28.0, 117.0, (-2.0, 6.0), (10.0, 12.0)),
        };
        s += &format!(
            r#"<rect x="{}" y="{}" width="{w}" height="{h}" rx="4" fill="{paper}"/>"#,
            x - w / 2.0,
            y - h / 2.0
        );
        s += &words(x, y + small.0, small.1, txt, "INTERNAL");
        s += &words(x, y + big.0, big.1, txt, kind);
    }
    let cover = match on {
        Computer::Laptop => r##"<path d="M130 40.5H210L203 68.3H137Z" fill="#181a1e"/>"##,
        Computer::Desktop => {
            r##"<rect x="160.75" y="60.8" width="84.5" height="52.8" rx="2.4" fill="#181a1e"/>"##
        }
    };
    (s, cover.into())
}

/// The ALP-OS stick with its plug at `x`, `y`, pointing right.
fn stick(x: f64, y: f64, ink: &Ink) -> Part {
    stick_from(x, y, false, ink)
}

/// The same; `right`: it comes from the right, its plug to the left.
fn stick_from(x: f64, y: f64, right: bool, ink: &Ink) -> Part {
    let (txt, paper, soft) = (ink.text, ink.paper, ink.soft);
    let side = if right { -1 } else { 1 };
    let body = format!(
        r#"<g transform="translate({x} {y})"><g transform="scale({side} 1)"><rect x="-14" y="-7" width="14" height="14" rx="1.4" fill="{soft}"/><path d="M-7 -3h4m-4 6h4" stroke="{paper}" stroke-width="2.6"/><rect x="-55" y="-11" width="43" height="22" rx="5" fill="{txt}"/></g>{}</g>"#,
        words(-33.5 * f64::from(side), 3.0, 8.6, paper, "ALP-OS")
    );
    let left = if right { x - 1.0 } else { x - 56.0 };
    part(left, y - 12.0, 57.0, 24.0, &body)
}

/// The green disc with a tick, around its middle.
fn tick(x: f64, y: f64, r: f64, ink: &Ink) -> Part {
    let k = r / 10.0;
    let body = format!(
        r##"<g transform="translate({x} {y}) scale({k})"><circle r="10" fill="#1a8752" stroke="{}" stroke-width="2"/><path d="M-4 0L-1 3L5 -4" fill="none" stroke="#fff" stroke-width="2.3" stroke-linejoin="round" stroke-linecap="round"/></g>"##,
        ink.paper
    );
    let s = r * 1.2;
    part(x - s, y - s, s * 2.0, s * 2.0, &body)
}

/// A small photo around 0, 0.
fn photo(ink: &Ink) -> Part {
    let (paper, blue) = (ink.paper, ink.blue);
    part(
        -12.0,
        -10.0,
        24.0,
        20.0,
        &format!(
            r#"<rect x="-11" y="-9" width="22" height="18" rx="3" fill="{paper}" stroke="{blue}" stroke-width="1.7"/><circle cx="5" cy="-4" r="2" fill="{blue}"/><path d="M-8 6V3L-3 -3L2 3L5 0L9 5V6Z" fill="{blue}"/>"#
        ),
    )
}

/// A name with its number, as wide as it is long.
fn label(x: f64, y: f64, n: &str, name: &str, filled: bool, ink: &Ink) -> Part {
    let w = name.chars().count() as f64 * 7.6 + 34.0;
    let (fill, disc, digit, text) = match filled {
        true => ("#2d6fc4", "#ffffff", "#2d6fc4", "#ffffff"),
        false => ("none", "#2d6fc4", "#ffffff", ink.blue),
    };
    let x0 = x - w / 2.0;
    let body = format!(
        r##"<rect x="{x0}" y="{y}" width="{w}" height="22" rx="11" fill="{fill}" stroke="#2d6fc4" stroke-width="2"/><circle cx="{}" cy="{}" r="8" fill="{disc}"/>{}<text x="{}" y="{}" font-size="11.5" font-weight="600" fill="{text}">{}</text>"##,
        x0 + 11.0,
        y + 11.0,
        words(x0 + 11.0, y + 15.0, 11.0, digit, n),
        x0 + 24.0,
        y + 15.2,
        escaped(name)
    );
    part(x0 - 1.5, y - 1.5, w + 3.0, 25.0, &body)
}

// ---------- the four pictures ----------

const HOP: f64 = 8.0;
/// Width of a place and of the way between two in a [`Picture::Flow`].
const PLACE: f64 = 150.0;
const WAY: f64 = 96.0;

impl Picture {
    /// Width and height, in pixels at 100 %.
    pub fn size(&self) -> (f64, f64) {
        match self {
            Picture::Bin { .. } => (270.0, 112.0),
            Picture::Last { .. } => last::SIZE,
            Picture::Start { on, .. } => match on {
                Computer::Laptop => (240.0, 144.0),
                Computer::Desktop => (278.0, 144.0),
            },
            Picture::Best { .. } => (340.0, 150.0),
            Picture::Choice { .. } => choice::SIZE,
            Picture::Flow { stops, .. } => {
                let n = stops.len() as f64;
                (n * PLACE + (n - 1.0) * WAY, flow_height(stops))
            }
        }
    }

    /// It starts again after this many seconds.
    pub fn round(&self) -> f64 {
        match self {
            Picture::Bin { .. } => 3.8,
            Picture::Last { from } => from.round(),
            Picture::Start { .. } => 8.0,
            Picture::Best { .. } => 10.6,
            Picture::Choice { on, .. } => choice::round(*on),
            Picture::Flow { .. } => HOP,
        }
    }

    /// The moment that says it without motion.
    pub fn still(&self) -> f64 {
        match self {
            Picture::Bin { .. } => 1.75,
            Picture::Last { .. } => 0.5,
            Picture::Start { .. } => 7.0,
            Picture::Best { .. } => 8.8,
            Picture::Choice { on, keep, .. } => choice::still(*on, *keep),
            Picture::Flow { .. } => 2.1,
        }
    }

    /// The words under the picture at `t`, and how much of them is seen.
    pub fn line(&self, t: f64) -> Option<(&str, f64)> {
        let lines = match self {
            Picture::Choice {
                on, keep, lines, ..
            } => {
                let (i, seen) = choice::line(*on, *keep, t);
                return Some((lines.get(i)?, seen));
            }
            Picture::Best { lines, .. } => lines,
            _ => return None,
        };
        let a = [
            1.0 - ease(t, 2.7, 2.96),
            fade(t, 2.96, 3.24, 6.05, 6.32),
            fade(t, 6.32, 6.62, 10.25, 10.58),
        ];
        let i = (0..3).max_by(|x, y| a[*x].total_cmp(&a[*y]))?;
        Some((&lines[i], a[i]))
    }

    /// All of it in words, for a person who does not see it.
    pub fn told(&self) -> String {
        match self {
            Picture::Bin { .. } | Picture::Last { .. } => String::new(),
            Picture::Start { words, .. } => words.join(". "),
            Picture::Best { lines, .. } => lines.join(". "),
            Picture::Choice { lines, .. } => lines.join(". "),
            Picture::Flow { stops, .. } => {
                stops.iter().map(Stop::name).collect::<Vec<_>>().join(", ")
            }
        }
    }

    /// Its parts, the farthest first.
    pub fn parts(&self, ink: &Ink) -> Vec<Part> {
        match self {
            Picture::Bin { disk } => bin_parts(disk, ink),
            Picture::Last { from } => last::parts(*from, ink),
            Picture::Start { on, words } => start_parts(*on, words, ink),
            Picture::Best {
                on,
                plan,
                kind,
                names,
                ..
            } => best_parts(*on, *plan, kind, names, ink),
            Picture::Choice {
                on,
                keep,
                os,
                kinds,
                ..
            } => choice::parts(*on, *keep, *os, kinds, ink),
            Picture::Flow { stops, back } => flow_parts(stops, *back, ink),
        }
    }

    /// Where each of [`Self::parts`] is, `t` seconds into the round.
    pub fn poses(&self, t: f64) -> Vec<Pose> {
        match self {
            Picture::Bin { .. } => bin_poses(t),
            Picture::Last { from } => last::poses(*from, t),
            Picture::Start { .. } => start_poses(t),
            Picture::Best { on, plan, .. } => best_poses(*on, *plan, t),
            Picture::Choice {
                on, keep, kinds, ..
            } => choice::poses(*on, *keep, kinds.len(), t),
            Picture::Flow { stops, .. } => flow_poses(stops, t),
        }
    }
}

fn bin_parts(disk: &str, ink: &Ink) -> Vec<Part> {
    let sheet = part(
        26.0,
        40.0,
        26.0,
        32.0,
        r##"<rect x="26" y="40" width="26" height="32" rx="3" fill="#ffffff"/><path d="M31 50h16M31 56h16M31 62h10" stroke="#888888" stroke-width="2"/>"##,
    );
    vec![
        sheet.clone(),
        sheet.clone(),
        sheet,
        part(
            0.0,
            18.0,
            74.0,
            74.0,
            &icon(disk, 0.0, 18.0, 74.0, ink, ink.text),
        ),
        part(
            196.0,
            28.0,
            62.0,
            12.0,
            r##"<rect x="198" y="30" width="58" height="8" rx="3" fill="#dddddd"/>"##,
        ),
        part(
            202.0,
            40.0,
            50.0,
            65.0,
            r##"<path d="M204 42h46l-4 56a5 5 0 0 1-5 5h-28a5 5 0 0 1-5-5z" fill="#333333" stroke="#dddddd" stroke-width="2.5"/><path d="M216 52v40M227 52v40M238 52v40" stroke="#999999" stroke-width="2"/>"##,
        ),
    ]
}

fn bin_poses(t: f64) -> Vec<Pose> {
    let round = 3.8;
    let sheet = |late: f64| {
        let p = (t - late).rem_euclid(round) / round;
        // dx, dy, grow, turn, alpha.
        let [dx, dy, grow, turn, alpha] = along(
            p,
            &[
                (0.00, [0.0, 0.0, 0.45, 0.0, 0.0]),
                (0.06, [0.0, 0.0, 0.45, 0.0, 0.0]),
                (0.20, [58.0, -17.0, 1.0, -8.0, 1.0]),
                (0.43, [137.0, -27.0, 1.0, 10.0, 1.0]),
                (0.54, [185.0, -19.0, 0.78, 0.0, 1.0]),
                (0.68, [188.0, 22.0, 0.32, 0.0, 0.0]),
            ],
        );
        Pose {
            dx,
            dy,
            grow: (grow, grow),
            turn,
            alpha,
            pivot: None,
        }
    };
    let open = fade(t / round, 0.27, 0.41, 0.81, 0.94);
    let lid = Pose {
        dy: -12.0 * open,
        turn: 15.0 * open,
        pivot: Some((256.0, 34.0)),
        ..Pose::HOME
    };
    vec![
        sheet(0.0),
        sheet(0.42),
        sheet(0.84),
        Pose::HOME,
        lid,
        Pose::HOME,
    ]
}

fn start_parts(on: Computer, w: &[String; 3], ink: &Ink) -> Vec<Part> {
    let lap = on == Computer::Laptop;
    // Everything is drawn at 0, 0 of the demo and moved into the frame.
    let (x0, port, y) = if lap {
        (18.0, 131.0, 103.0)
    } else {
        (-4.0, 94.0, 82.0)
    };
    let (body, cover) = machine(on, &[], ink);
    let (cx, cy) = if lap { (201.0, 46.0) } else { (243.0, 66.0) };
    let stick_x = port - if lap { 41.0 } else { 39.0 };
    let bar = if lap {
        (143.0, 64.0, 54.0)
    } else {
        (172.0, 106.0, 62.0)
    };
    let under = words(stick_x, 154.0, 8.8, ink.text, &w[0])
        + &words(if lap { 170.0 } else { 195.0 }, 154.0, 8.8, ink.text, &w[1]);
    let mut v = vec![
        stick(port - 7.0, y, ink),
        part(
            x0,
            22.0,
            if lap { 240.0 } else { 278.0 },
            144.0,
            &(body + &under),
        ),
        part(129.0, 39.0, if lap { 82.0 } else { 118.0 }, 76.0, &cover),
        part(
            port - if lap { 42.0 } else { 40.0 },
            y - 10.0,
            6.0,
            6.0,
            &format!(
                r##"<circle cx="{}" cy="{}" r="1.8" fill="#2ec27e"/>"##,
                port - if lap { 39.0 } else { 37.0 },
                y - 7.0
            ),
        ),
        part(
            bar.0,
            bar.1,
            bar.2,
            2.4,
            &format!(
                r##"<rect x="{}" y="{}" width="{}" height="2.4" rx="1.2" fill="#62a0ea"/>"##,
                bar.0, bar.1, bar.2
            ),
        ),
        tick(cx, cy, 8.0, ink),
        part(
            stick_x - 50.0,
            y + 14.0,
            100.0,
            14.0,
            &words(stick_x, y + 24.0, 8.0, ink.text, &w[2]),
        ),
    ];
    for p in &mut v {
        p.x -= x0;
        p.y -= 22.0;
    }
    v
}

fn start_poses(t: f64) -> Vec<Pose> {
    // The demo plays five seconds once; here the end stands for three more.
    let p = (t / 5.0).min(1.0);
    let ready = ease(p, 0.70, 0.80);
    let up = Pose {
        dy: 6.0 * (1.0 - ready),
        ..Pose::seen(ready)
    };
    let bar = ease(p, 0.30, 0.65);
    vec![
        Pose {
            dx: -21.0 + 40.0 * ease(p, 0.07, 0.26),
            ..Pose::HOME
        },
        Pose::HOME,
        Pose::seen(1.0 - ease(p, 0.24, 0.37)),
        Pose {
            dx: 0.0,
            ..Pose::seen(ease(p, 0.22, 0.26))
        },
        Pose {
            dx: -(1.0 - bar) * 0.5,
            grow: (bar.max(0.001), 1.0),
            ..Pose::seen(fade(p, 0.30, 0.36, 0.65, 0.73))
        },
        up,
        up,
    ]
}

/// Where the archive's disk is in a [`Picture::Best`].
fn best_disk(on: Computer, plan: Plan) -> (f64, f64) {
    let lap = on == Computer::Laptop;
    match plan {
        Plan::Stick { inside: true } | Plan::Shared if lap => (170.0, 105.0),
        Plan::Installed { inside: true } if lap => (170.0, 119.0),
        Plan::Stick { inside: true } | Plan::Installed { inside: true } | Plan::Shared => {
            (121.0, 117.0)
        }
        _ => (302.0, 92.0),
    }
}

fn best_parts(on: Computer, plan: Plan, kind: &str, names: &[String; 2], ink: &Ink) -> Vec<Part> {
    let lap = on == Computer::Laptop;
    let (stick_run, inside) = match plan {
        Plan::Stick { inside } => (true, inside),
        Plan::Installed { inside } => (false, inside),
        Plan::Shared => (false, true),
    };
    let bays: Vec<String> = match plan {
        Plan::Stick { inside: false } => vec![],
        Plan::Stick { inside: true } | Plan::Shared => vec![kind.to_string()],
        Plan::Installed { inside: true } => vec!["ALP-OS".into(), kind.to_string()],
        Plan::Installed { inside: false } => vec!["ALP-OS".into()],
    };
    let (mut body, cover) = machine(on, &bays, ink);
    if !inside {
        let p = if lap { 211.0 } else { 251.0 };
        let txt = ink.text;
        body = format!(
            r#"<path d="M{p} 99 C{} 99 254 80 272 80" stroke="{txt}" stroke-width="3" fill="none"/><rect x="{}" y="95" width="7" height="8" rx="2" fill="{txt}"/>"#,
            p + 19.0,
            p - 1.0
        ) + &body;
    }
    let (txt, paper) = (ink.text, ink.paper);
    let (dx, dy) = best_disk(on, plan);
    let disk = if inside {
        // The bay itself is the disk; a ring grows when a photo comes in.
        let (w, h) = match (lap, bays.len()) {
            (true, 1) => (70.0, 43.0),
            (true, _) => (62.0, 26.0),
            _ => (48.0, 32.0),
        };
        part(
            dx - w / 2.0 - 2.0,
            dy - h / 2.0 - 2.0,
            w + 4.0,
            h + 4.0,
            &format!(
                r##"<rect x="{}" y="{}" width="{w}" height="{h}" rx="5" fill="none" stroke="#2ec27e" stroke-width="2"/>"##,
                dx - w / 2.0,
                dy - h / 2.0
            ),
        )
    } else {
        part(
            271.0,
            66.0,
            63.0,
            51.0,
            &(format!(
                r#"<rect x="272" y="67" width="61" height="49" rx="9" fill="{txt}"/><circle cx="322" cy="76" r="2.2" fill="{paper}"/>"#
            ) + &words(302.0, 97.0, 15.0, paper, kind)),
        )
    };
    let (sx, sy) = if lap { (63.0, 103.0) } else { (61.0, 82.0) };
    let bar = if lap { (144.0, 56.0) } else { (177.0, 88.0) };
    let bar_part = |fill: &str| {
        part(
            bar.0,
            bar.1,
            52.0,
            3.6,
            &format!(
                r#"<rect x="{}" y="{}" width="52" height="3.6" rx="1.8" fill="{fill}"/>"#,
                bar.0, bar.1
            ),
        )
    };
    let blank = || part(0.0, 0.0, 1.0, 1.0, "");
    vec![
        if stick_run {
            stick(sx, sy, ink)
        } else {
            blank()
        },
        part(92.0, 28.0, 185.0, 116.0, &body),
        part(129.0, 39.0, if lap { 82.0 } else { 118.0 }, 76.0, &cover),
        if stick_run {
            blank()
        } else {
            bar_part("#494e55")
        },
        if stick_run {
            blank()
        } else {
            bar_part("#62a0ea")
        },
        disk,
        photo(ink),
        photo(ink),
        tick(0.0, 0.0, 10.0, ink),
        label(54.0, 2.0, "1", &names[0], true, ink),
        label(268.0, 2.0, "2", &names[1], false, ink),
        label(268.0, 2.0, "2", &names[1], true, ink),
    ]
}

fn best_poses(on: Computer, plan: Plan, t: f64) -> Vec<Pose> {
    let lap = on == Computer::Laptop;
    let full = matches!(plan, Plan::Installed { .. } | Plan::Shared);
    let inside = matches!(
        plan,
        Plan::Installed { inside: true } | Plan::Stick { inside: true } | Plan::Shared
    );
    // Only a stick with the archive inside stays in to the end.
    let stays = plan == (Plan::Stick { inside: true });
    let (dx, dy) = best_disk(on, plan);
    let e = |a, b| ease(t, a, b);
    let start = if full { 2.65 } else { 1.9 };
    let pull = if stays { 0.0 } else { e(9.95, 10.55) };
    let plugged = e(0.45, 1.55) * (1.0 - pull);
    let power = e(start, start + 0.55)
        * if stays {
            1.0 - e(10.2, 10.59)
        } else {
            1.0 - e(9.5, 9.98)
        };
    let arrival = if stays { 3.1 } else { 5.8 };
    let end = arrival + 2.45;
    let done = e(end - 0.32, end + 0.05) * (1.0 - e(9.65, 10.3));
    let mut lift = 0.0;
    let mut photos = [Pose::seen(0.0); 2];
    for (i, p) in photos.iter_mut().enumerate() {
        let a = arrival + i as f64 * 0.87;
        let q = e(a, a + 1.46);
        let (sx, sy) = if lap { (170.0, 57.0) } else { (203.0, 87.0) };
        let arc = (std::f64::consts::PI * q).sin();
        let g = 0.68 + 0.38 * arc;
        *p = Pose {
            dx: sx + (dx - sx) * q,
            dy: sy + (dy - sy) * q - if inside { 0.0 } else { 16.0 } * arc,
            grow: (g, g),
            turn: -8.0 + 12.0 * q,
            alpha: e(a, a + 0.25) * (1.0 - e(a + 1.12, a + 1.45)),
            pivot: None,
        };
        lift += e(a + 1.14, a + 1.36) * (1.0 - e(a + 1.36, a + 1.68));
    }
    let k = 0.65 + 0.35 * done;
    let bar = e(0.35, 2.18) * (1.0 - e(9.8, 10.5));
    let g = 1.0 + lift * 0.052;
    vec![
        Pose {
            dx: if lap { 80.0 } else { 45.0 } * plugged,
            ..Pose::seen(if stays {
                fade(t, 0.0, 0.3, 10.25, 10.59)
            } else {
                1.0
            })
        },
        Pose::HOME,
        Pose::seen(1.0 - power),
        Pose::seen(1.0 - power),
        Pose {
            dx: -26.0 * (1.0 - bar),
            grow: (bar.max(0.001), 1.0),
            ..Pose::seen(1.0 - power)
        },
        Pose {
            grow: (g, g),
            ..Pose::seen(if inside { lift.min(1.0) } else { 1.0 })
        },
        photos[0],
        photos[1],
        Pose {
            dx: dx
                + if inside {
                    if lap { 31.0 } else { 26.0 }
                } else {
                    22.0
                },
            dy: dy - if inside { 5.0 } else { 16.0 },
            grow: (k, k),
            ..Pose::seen(done)
        },
        Pose::HOME,
        Pose::HOME,
        Pose::seen(e(arrival - 0.15, arrival + 0.25) * (1.0 - e(9.9, 10.54))),
    ]
}

/// The middle of place `i`.
fn place_x(i: usize) -> f64 {
    i as f64 * (PLACE + WAY) + PLACE / 2.0
}

/// The name under a place, in two lines when one would be cut at the
/// place's edge (0.3.3: "Starts from the USB stick").
fn name_lines(name: &str) -> Vec<&str> {
    /// So many letters of 12.5 pixels surely fit in [`PLACE`].
    const FIT: usize = 18;
    if name.chars().count() <= FIT {
        return vec![name];
    }
    let half = name.len() / 2;
    match name
        .match_indices(' ')
        .map(|(i, _)| i)
        .min_by_key(|i| i.abs_diff(half))
    {
        Some(i) => vec![&name[..i], &name[i + 1..]],
        None => vec![name],
    }
}

/// As high as its longest name needs.
fn flow_height(stops: &[Stop]) -> f64 {
    let lines = stops.iter().map(|s| name_lines(s.name()).len()).max();
    150.0 + 16.0 * (lines.unwrap_or(1) - 1) as f64
}

fn flow_parts(stops: &[Stop], back: bool, ink: &Ink) -> Vec<Part> {
    let mut v = Vec::new();
    let high = flow_height(stops);
    for i in 1..stops.len() {
        let x = place_x(i) - PLACE / 2.0 - WAY;
        // The way, with an arrow to where it goes.
        v.push(part(
            x,
            54.0,
            WAY,
            16.0,
            &format!(
                r#"<path d="M{} 62H{}M{} 57l5 5-5 5" fill="none" stroke="{}" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>"#,
                x + 4.0,
                x + WAY - 6.0,
                x + WAY - 9.0,
                ink.blue
            ),
        ));
        for id in ["photo", "file", "video"] {
            v.push(part(
                x,
                50.0,
                24.0,
                24.0,
                &(format!(
                    r#"<rect x="{x}" y="50" width="24" height="24" rx="6" fill="{}"/>"#,
                    ink.paper
                ) + &icon(id, x + 2.0, 52.0, 20.0, ink, ink.text)),
            ));
        }
    }
    for (i, s) in stops.iter().enumerate() {
        let x = place_x(i);
        let (body, name) = match s {
            Stop::Phone(n) => (icon("phone", x - 34.0, 28.0, 68.0, ink, ink.blue), n),
            Stop::Computer {
                on,
                stick: st,
                bays,
                name,
            } => {
                let (m, _) = machine(*on, bays, ink);
                // The drawing's own middle and height, in 104 pixels.
                let (mx, k) = match on {
                    Computer::Laptop => (170.0, 1.0),
                    Computer::Desktop => (174.0, 0.82),
                };
                let port = if *on == Computer::Laptop {
                    (131.0, 103.0)
                } else {
                    (94.0, 82.0)
                };
                let own = if *st {
                    let p = stick(port.0 - 1.0, port.1, ink);
                    p.svg
                        .split_once('>')
                        .and_then(|(_, r)| r.strip_suffix("</svg>"))
                        .unwrap_or_default()
                        .to_string()
                } else {
                    String::new()
                };
                // With the stick beside it the two share the place.
                let mx = if *st { mx - 24.0 } else { mx };
                (
                    format!(
                        r#"<g transform="translate({} {}) scale({k})">{own}{m}</g>"#,
                        x - mx * k,
                        62.0 - 84.0 * k
                    ),
                    name,
                )
            }
            Stop::Disk {
                icon: id,
                folder,
                name,
            } => (
                icon(id, x - 40.0, 22.0, 80.0, ink, ink.text)
                    + &format!(
                        r#"<circle cx="{}" cy="86" r="21" fill="{}"/>"#,
                        x + 30.0,
                        ink.paper
                    )
                    + &icon("folder", x + 14.0, 70.0, 32.0, ink, folder),
                name,
            ),
        };
        v.push(part(
            x - PLACE / 2.0,
            0.0,
            PLACE,
            high,
            &name_lines(name)
                .iter()
                .enumerate()
                .fold(body, |body, (i, line)| {
                    body + &words(x, 141.0 + 16.0 * i as f64, 12.5, ink.text, line)
                }),
        ));
    }
    // It has arrived.
    let last = place_x(stops.len().saturating_sub(1));
    v.push(match back {
        true => tick(last + 44.0, 24.0, 11.0, ink),
        false => tick(last - 34.0, 96.0, 11.0, ink),
    });
    v
}

fn flow_poses(stops: &[Stop], t: f64) -> Vec<Pose> {
    let ways = stops.len().saturating_sub(1);
    let mut v = Vec::new();
    for w in 0..ways {
        v.push(Pose::HOME);
        // The second way begins once the first has brought its load.
        let late = if w == 0 { 0.0 } else { 0.44 };
        for i in 0..3 {
            let p = (t - f64::from(i) * 0.72).rem_euclid(HOP) / HOP - late;
            let [dx, grow, alpha] = along(
                p,
                &[
                    (0.00, [0.0, 0.5, 0.0]),
                    (0.05, [10.0, 1.0, 1.0]),
                    (0.27, [WAY - 34.0, 1.0, 1.0]),
                    (0.34, [WAY - 24.0, 0.6, 0.0]),
                ],
            );
            v.push(Pose {
                dx,
                grow: (grow, grow),
                ..Pose::seen(alpha)
            });
        }
    }
    v.extend(stops.iter().map(|_| Pose::HOME));
    let p = t / HOP;
    let from = if ways > 1 { 0.78 } else { 0.42 };
    let a = fade(p, from, from + 0.08, 0.97, 1.0);
    let g = 0.5 + 0.5 * a + 0.15 * fade(p, from, from + 0.08, from + 0.08, from + 0.13);
    v.push(Pose {
        grow: (g, g),
        ..Pose::seen(a)
    });
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Vec<Picture> {
        let s = |x: &str| x.to_string();
        let mut v = vec![Picture::Bin {
            disk: s("alp:exthdd"),
        }];
        for on in [Computer::Laptop, Computer::Desktop] {
            v.push(Picture::Start {
                on,
                words: [s("USB stick"), s("Laptop"), s("Ready")],
            });
            for plan in [
                Plan::Stick { inside: false },
                Plan::Stick { inside: true },
                Plan::Installed { inside: false },
                Plan::Installed { inside: true },
                Plan::Shared,
            ] {
                v.push(Picture::Best {
                    on,
                    plan,
                    kind: s("HDD"),
                    names: [s("ALP-OS"), s("ALP-Archive")],
                    lines: [s("One"), s("Two"), s("Three")],
                });
            }
            v.push(Picture::Flow {
                stops: vec![
                    Stop::Phone(s("Phone")),
                    Stop::Computer {
                        on,
                        stick: true,
                        bays: vec![],
                        name: s("A < B & C"),
                    },
                    Stop::Disk {
                        icon: s("alp:exthdd"),
                        folder: "#62a0ea",
                        name: s("Disk"),
                    },
                ],
                back: false,
            });
        }
        v
    }

    #[test]
    fn every_part_has_a_place_at_every_moment() {
        for p in some() {
            let ink = Ink::page(true);
            let n = p.parts(&ink).len();
            for i in 0..=200 {
                let t = p.round() * f64::from(i) / 200.0;
                let poses = p.poses(t);
                assert_eq!(poses.len(), n, "{p:?}");
                for q in poses {
                    assert!((0.0..=1.0).contains(&q.alpha), "{p:?} at {t}: {q:?}");
                    assert!(q.grow.0 > 0.0 && q.grow.1 > 0.0 && q.dx.is_finite());
                }
            }
        }
    }

    #[test]
    fn a_long_name_takes_two_lines() {
        assert_eq!(name_lines("Your phone"), ["Your phone"]);
        assert_eq!(
            name_lines("Starts from the USB stick"),
            ["Starts from", "the USB stick"]
        );
        // Every name the pages use: no line wider than its place.
        let t: serde_json::Value =
            serde_json::from_str(include_str!("../../../ui/live/i18n/en.json")).unwrap();
        for k in ["phone", "this", "both", "old", "fromstick"] {
            let name = t[format!("scene.{k}")].as_str().unwrap();
            assert!(
                name_lines(name).iter().all(|l| l.chars().count() <= 18),
                "{k}"
            );
        }
        let flow = |n: &str| Picture::Flow {
            stops: vec![Stop::Phone(n.into())],
            back: false,
        };
        assert_eq!(flow("Your phone").size().1, 150.0);
        assert_eq!(flow("Starts from the USB stick").size().1, 166.0);
    }

    /// A round ends where it begins, or what differs is not seen: no jump.
    #[test]
    fn a_round_goes_over_into_the_next() {
        for p in some() {
            if matches!(p, Picture::Start { .. }) {
                continue; // It starts again from the stick beside it.
            }
            let (a, b) = (p.poses(0.0), p.poses(p.round() - 0.001));
            for (a, b) in a.iter().zip(&b) {
                let near = (a.alpha - b.alpha).abs() < 0.1
                    && (a.alpha < 0.1 || ((a.dx - b.dx).abs() < 3.0 && (a.dy - b.dy).abs() < 3.0));
                assert!(near, "{p:?}: {a:?} {b:?}");
            }
        }
    }

    #[test]
    fn drawings_hold_their_icons_and_no_loose_words() {
        for p in some() {
            for dark in [true, false] {
                for part in p.parts(&Ink::page(dark)) {
                    assert!(part.w > 0.0 && part.h > 0.0);
                    assert!(!part.svg.contains("currentColor"));
                    assert!(!part.svg.contains("A < B"), "words are escaped");
                }
            }
        }
        let bin = Picture::Bin {
            disk: "alp:exthdd".into(),
        };
        assert!(
            bin.parts(&Ink::frame(true))[3].svg.contains("mask"),
            "the disk"
        );
    }

    #[test]
    fn the_words_change_with_the_picture() {
        let p = some()
            .into_iter()
            .find(|p| matches!(p, Picture::Best { .. }))
            .unwrap();
        for (t, w) in [(1.0, "One"), (4.5, "Two"), (8.0, "Three")] {
            assert_eq!(p.line(t), Some((w, 1.0)));
        }
        assert_eq!(p.line(p.still()).unwrap().0, "Three");
        assert_eq!(p.told(), "One. Two. Three");
    }

    #[test]
    fn standing_still_shows_the_point() {
        for p in some() {
            let seen: f64 = p.poses(p.still()).iter().map(|q| q.alpha).sum();
            assert!(seen >= 3.0, "{p:?}");
        }
    }
}
