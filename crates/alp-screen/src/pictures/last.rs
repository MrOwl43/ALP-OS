// SPDX-License-Identifier: AGPL-3.0-or-later
//! The picture over "LAST CHANCE!": what is deleted, its papers flying into
//! the bin, and the operating system with them (demo 0.70 `fly63`).

use crate::drive_icons::System;

use super::{Computer, Ink, Part, Pose, along, escaped, part};

/// What is emptied into the bin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The computer whose operating system goes.
    System { on: Computer, os: System },
    /// A disk with the word on it; `None`: a spinning one.
    Disk(Option<&'static str>),
    /// The recycle bin's folder.
    Folder,
}

pub const SIZE: (f64, f64) = (920.0, 168.0);

const RED: &str = "#c3202b";
/// The line of the papers, which stay white on both looks.
const PAPER_LINE: &str = "#29423f";
/// The papers' way: a curve from the source to the bin.
const WAY: [(f64, f64); 4] = [(150.0, 84.0), (270.0, 6.0), (650.0, 6.0), (790.0, 66.0)];
const PAPERS: usize = 5;
/// The source's drawing, 90 by 74, stands here this much larger.
const FROM: (f64, f64, f64) = (4.0, 40.0, 1.6216);
/// The bin's drawing, 80 by 96.
const BIN: (f64, f64, f64) = (796.0, 42.2, 1.225);

impl Source {
    fn os(self) -> Option<System> {
        match self {
            Source::System { os, .. } => Some(os),
            _ => None,
        }
    }

    /// How many fly, one each second.
    fn count(self) -> usize {
        PAPERS + usize::from(self.os().is_some())
    }

    /// Seconds.
    pub fn round(self) -> f64 {
        self.count() as f64
    }

    fn drawing(self, ink: &Ink) -> String {
        let (line, paper) = (ink.text, ink.paper);
        match self {
            Source::System {
                on: Computer::Laptop,
                ..
            } => format!(
                r##"<rect x="12" y="6" width="66" height="48" rx="6" fill="{line}"/><rect x="17.5" y="11.5" width="55" height="37" rx="2" fill="#dcebf2"/><path d="M4 58h82l-3 7a5 5 0 0 1-5 3H12a5 5 0 0 1-5-3Z" fill="{line}"/>"##
            ),
            Source::System {
                on: Computer::Desktop,
                ..
            } => format!(
                r##"<rect x="10" y="4" width="70" height="52" rx="6" fill="{line}"/><rect x="15.5" y="9.5" width="59" height="41" rx="2" fill="#dcebf2"/><path d="M38 56h14l2 9h-18ZM28 65h34a3 3 0 0 1 3 3v1H25v-1a3 3 0 0 1 3-3Z" fill="{line}"/>"##
            ),
            Source::Folder => format!(
                r#"<path d="M8 16a6 6 0 0 1 6-6h18l7 8h37a6 6 0 0 1 6 6v36a6 6 0 0 1-6 6H14a6 6 0 0 1-6-6Z" fill="{line}"/><path d="M8 28h74" stroke="{paper}" stroke-width="3"/>"#
            ),
            Source::Disk(word) => {
                let face = match word {
                    None => format!(
                        r#"<circle cx="45" cy="30" r="17" fill="none" stroke="{paper}" stroke-width="3.5"/><circle cx="45" cy="30" r="4" fill="{paper}"/>"#
                    ),
                    Some(w) => format!(
                        r#"<text x="45" y="38" text-anchor="middle" font-size="16" font-weight="700" fill="{paper}">{}</text>"#,
                        escaped(w)
                    ),
                };
                format!(
                    r#"<rect x="20" y="4" width="50" height="66" rx="8" fill="{line}"/>{face}<circle cx="59" cy="60" r="2.6" fill="{paper}"/><path d="M29 60h18" stroke="{paper}" stroke-width="3" stroke-linecap="round"/>"#
                )
            }
        }
    }
}

/// Its logo, 18 by 18: one without a colour of its own in the picture's,
/// so that it is never dark on dark.
fn logo(os: System, ink: &str, paper: &str) -> String {
    let drawing = match os {
        System::Windows => {
            r##"<path fill="#2b7cd3" d="M0 1.9 7.3.9V8.3H0ZM8.3.76 18-.6V8.3H8.3ZM0 9.3H7.3V16.7L0 15.7ZM8.3 9.3H18V18.2L8.3 16.84Z"/>"##
        }
        // No logo of its own in the demo: a plain computer.
        System::ChromeOs | System::Other => "",
        System::MacOs => {
            r##"<path fill="#29423f" transform="translate(-3.4 -3.6) scale(1.05)" d="M16.5 12.6c0-2.2 1.8-3.2 1.9-3.3-1-1.5-2.6-1.7-3.2-1.7-1.4-.1-2.6.8-3.3.8s-1.7-.8-2.8-.8C7.6 7.7 6.3 8.5 5.5 9.8c-1.6 2.8-.4 6.9 1.1 9.1.8 1.1 1.7 2.3 2.8 2.2 1.1 0 1.5-.7 2.9-.7s1.7.7 2.8.7 1.9-1.1 2.6-2.2c.8-1.2 1.2-2.4 1.2-2.5-.1 0-2.4-.9-2.4-3.6zM14.4 6.1c.6-.8 1-1.8.9-2.8-.9 0-2 .6-2.6 1.4-.6.7-1.1 1.7-.9 2.7 1 .1 2-.5 2.6-1.3z"/>"##
        }
        System::Linux => {
            r##"<g transform="translate(9 9.2) scale(.35)"><path d="M-13-11Q-13-26 0-26Q13-26 13-11C13 2 26 9 17 20H-17C-26 9-13 2-13-11Z" fill="#29423f"/><g fill="#fff"><circle cx="-5" cy="-11" r="4"/><circle cx="5" cy="-11" r="4"/><path d="M-6-5H6L0 0Z"/><rect x="-10" y="2" width="20" height="15" rx="8"/></g><g fill="#29423f"><rect x="-22" y="18" width="20" height="7" rx="3"/><rect x="2" y="18" width="20" height="7" rx="3"/></g></g>"##
        }
    };
    drawing
        .replace(PAPER_LINE, ink)
        .replace("#fff\"", &format!("{paper}\""))
}

/// The piece `x`, `y`, `w`, `h` of a drawing that stands at `at`.
fn piece(at: (f64, f64, f64), x: f64, y: f64, w: f64, h: f64, body: &str) -> Part {
    let (left, top, k) = at;
    part(
        left + x * k,
        top + y * k,
        w * k,
        h * k,
        &format!(r#"<g transform="translate({left} {top}) scale({k})">{body}</g>"#),
    )
}

/// What flies, drawn at the beginning of its way.
fn flying(half: f64, body: &str) -> Part {
    let (x, y) = WAY[0];
    part(
        x - half,
        y - half,
        half * 2.0,
        half * 2.0,
        &format!(r#"<g transform="translate({x} {y})">{body}</g>"#),
    )
}

/// The source, its system's logo and name on the screen, the way, the bin
/// with its lid, and what flies.
pub fn parts(from: Source, ink: &Ink) -> Vec<Part> {
    let (line, paper) = (ink.text, ink.paper);
    let [(ax, ay), (bx, by), (cx, cy), (dx, dy)] = WAY;
    let mut v = vec![
        piece(FROM, 0.0, 0.0, 90.0, 74.0, &from.drawing(ink)),
        part(
            140.0,
            0.0,
            660.0,
            100.0,
            &format!(
                r#"<path d="M{ax} {ay}C{bx} {by} {cx} {cy} {dx} {dy}" fill="none" stroke="{RED}" stroke-width="3" stroke-linecap="round" stroke-dasharray="1 11" opacity=".55"/>"#
            ),
        ),
        piece(
            BIN,
            10.0,
            28.0,
            60.0,
            66.0,
            &format!(
                r#"<path d="M14 31h52l-4.5 54a7 7 0 0 1-7 6.5h-29a7 7 0 0 1-7-6.5Z" fill="{line}"/><path d="M30 42v38M40 42v38M50 42v38" stroke="{paper}" stroke-width="3.5" stroke-linecap="round"/>"#
            ),
        ),
        piece(
            BIN,
            6.0,
            3.0,
            68.0,
            22.0,
            &format!(
                r#"<rect x="8" y="14" width="64" height="9" rx="4.5" fill="{line}"/><path d="M31 14v-3a4 4 0 0 1 4-4h10a4 4 0 0 1 4 4v3" fill="none" stroke="{line}" stroke-width="4"/>"#
            ),
        ),
    ];
    let sheet = flying(
        22.0,
        &format!(
            r##"<path d="M-14-18h19l9 9v27h-28Z" fill="#fff" stroke="{PAPER_LINE}" stroke-width="2.2" stroke-linejoin="round"/><path d="M5-18v9h9M-8 0h15M-8 7h15M-8-7h6" fill="none" stroke="{PAPER_LINE}" stroke-width="2" stroke-linecap="round"/>"##
        ),
    );
    v.extend(std::iter::repeat_n(sheet, PAPERS));
    if let Some(os) = from.os() {
        v.push(flying(
            24.0,
            &format!(
                r#"<g transform="translate(-19 -19) scale(2.1)">{}</g>"#,
                logo(os, line, paper)
            ),
        ));
        v.push(piece(
            FROM,
            33.0,
            11.5,
            24.0,
            24.0,
            &format!(
                r#"<g transform="translate(36 14)">{}</g>"#,
                // The computer's screen is light on both looks.
                logo(os, PAPER_LINE, "#fff")
            ),
        ));
        v.push(piece(
            FROM,
            18.0,
            35.5,
            54.0,
            12.0,
            &format!(
                r#"<text x="45" y="43.5" text-anchor="middle" font-size="7.5" font-weight="700" fill="{PAPER_LINE}">{}</text>"#,
                os.name()
            ),
        ));
    }
    v
}

/// The place `share` of the way along [`WAY`], by its length.
fn on_way(share: f64) -> (f64, f64) {
    const STEPS: usize = 48;
    let at = |t: f64| {
        let u = 1.0 - t;
        let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        WAY.iter()
            .zip(w)
            .fold((0.0, 0.0), |(x, y), (p, w)| (x + p.0 * w, y + p.1 * w))
    };
    let points: [(f64, f64); STEPS + 1] = std::array::from_fn(|i| at(i as f64 / STEPS as f64));
    let long = |a: (f64, f64), b: (f64, f64)| (b.0 - a.0).hypot(b.1 - a.1);
    let all: f64 = points.windows(2).map(|p| long(p[0], p[1])).sum();
    let mut left = all * share.clamp(0.0, 1.0);
    for p in points.windows(2) {
        let l = long(p[0], p[1]);
        if left <= l {
            let q = left / l;
            return (
                p[0].0 + (p[1].0 - p[0].0) * q,
                p[0].1 + (p[1].1 - p[0].1) * q,
            );
        }
        left -= l;
    }
    WAY[3]
}

/// Where each of [`parts`] is, `t` seconds into the round.
pub fn poses(from: Source, t: f64) -> Vec<Pose> {
    let round = from.round();
    let lid = Pose {
        turn: along(
            t.rem_euclid(1.0),
            &[(0.0, [-20.0]), (0.5, [-27.0]), (1.0, [-20.0])],
        )[0],
        pivot: Some((BIN.0 + 8.0 * BIN.2, BIN.1 + 23.0 * BIN.2)),
        ..Pose::HOME
    };
    let mut v = vec![Pose::HOME, Pose::HOME, Pose::HOME, lid];
    v.extend((0..from.count()).map(|n| {
        let p = (t - n as f64).rem_euclid(round) / round;
        let (x, y) = on_way(p);
        let grow = 1.0 - 0.3 * p;
        Pose {
            dx: x - WAY[0].0,
            dy: y - WAY[0].1,
            turn: -20.0 + 46.0 * p,
            grow: (grow, grow),
            alpha: (p / 0.09).min((1.0 - p) / 0.1).clamp(0.0, 1.0),
            pivot: None,
        }
    }));
    if from.os().is_some() {
        // The logo leaves the screen when it starts to fly, and comes back.
        let p = (t - PAPERS as f64).rem_euclid(round) / round;
        let there = (1.0 - p / 0.03).max((p - 0.5) / 0.12).clamp(0.0, 1.0);
        v.push(Pose::seen(there));
        v.push(Pose::HOME);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: Source = Source::System {
        on: Computer::Laptop,
        os: System::Windows,
    };

    #[test]
    fn one_leaves_each_second_and_the_system_goes_too() {
        assert_eq!(Source::Folder.round(), 5.0);
        assert_eq!(WINDOWS.round(), 6.0);
        // The system's turn: away from the screen, and on its way.
        let v = poses(WINDOWS, 5.6);
        assert_eq!(v[4 + PAPERS].alpha, 1.0);
        assert!(v[4 + PAPERS].dx > 30.0);
        assert_eq!(v[5 + PAPERS].alpha, 0.0);
    }

    #[test]
    fn they_follow_the_dotted_way_into_the_bin() {
        assert_eq!(on_way(0.0), WAY[0]);
        let (x, y) = on_way(1.0);
        assert!((x - 790.0).abs() < 0.1 && (y - 66.0).abs() < 0.1);
        let (x, y) = on_way(0.5);
        assert!(
            (440.0..490.0).contains(&x) && (20.0..30.0).contains(&y),
            "{x} {y}"
        );
    }

    #[test]
    fn everything_stays_inside_the_picture() {
        for p in parts(WINDOWS, &Ink::frame(false)) {
            assert!(p.x >= 0.0 && p.y >= 0.0, "{p:?}");
            assert!(p.x + p.w <= SIZE.0 && p.y + p.h <= SIZE.1, "{p:?}");
        }
    }

    #[test]
    fn a_system_without_a_colour_of_its_own_is_never_dark_on_dark() {
        for os in [System::MacOs, System::Linux] {
            let from = Source::System {
                on: Computer::Laptop,
                os,
            };
            for dark in [false, true] {
                let ink = Ink::frame(dark);
                let v = parts(from, &ink);
                // What flies is on the page, the other on a light screen.
                let (flies, on_screen) = (&v[4 + PAPERS].svg, &v[5 + PAPERS].svg);
                assert!(flies.contains(ink.text), "{os:?} {flies}");
                assert!(on_screen.contains(PAPER_LINE), "{os:?} {on_screen}");
            }
        }
    }
}
