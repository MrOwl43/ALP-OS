// SPDX-License-Identifier: AGPL-3.0-or-later
//! The two pictures of "Do you want to keep Windows?" (demo 0.70): the USB
//! stick comes, ALP-OS runs, and the old system is back; or the computer
//! runs ALP-OS and a phone sends its photo. They play one after the other.

use crate::drive_icons::System;

use super::{Computer, Ink, Part, Pose, ease, fade, icon, machine, part, stick, stick_from};

pub const SIZE: (f64, f64) = (340.0, 146.0);

const DONE: &str = "#15744d";
/// How long each plays, and how long both together take.
const TURN: f64 = 6.5;
/// A stick on the far side of a desktop's screen needs longer.
const SLOW: f64 = 1.8;

fn keep_turn(on: Computer) -> f64 {
    match on {
        Computer::Laptop => TURN,
        Computer::Desktop => TURN * SLOW,
    }
}

pub fn round(on: Computer) -> f64 {
    keep_turn(on) + TURN
}

/// The moment within this picture's own turn; while the other plays, its
/// beginning.
fn own(on: Computer, keep: bool, t: f64) -> f64 {
    let first = keep_turn(on);
    match keep {
        true if t >= first => 0.0,
        true => t * TURN / first,
        false => (t - first).clamp(0.0, TURN),
    }
}

/// A disc with a tick (the stick is in) or a cross, around its middle.
fn disc(x: f64, y: f64, r: f64, fill: &str, on: bool) -> Part {
    let way = match on {
        true => "M-5 0l3.5 4L6 -4",
        false => "M-4 -4L4 4M4 -4L-4 4",
    };
    let s = r * 1.15;
    part(
        x - s,
        y - s,
        s * 2.0,
        s * 2.0,
        &format!(
            r##"<g transform="translate({x} {y})"><circle r="{r}" fill="{fill}"/><path d="{way}" fill="none" stroke="#fff" stroke-width="2.7" stroke-linecap="round" stroke-linejoin="round"/></g>"##
        ),
    )
}

/// The computer with a system's logo on its screen (`None`: ALP-OS).
fn computer(on: Computer, bays: &[String], os: Option<System>, ink: &Ink) -> Part {
    let (mut body, _) = machine(on, bays, ink);
    if let Some(os) = os {
        let (base, x, y) = match on {
            Computer::Laptop => ("laptoptop", 118.0, 30.0),
            Computer::Desktop => ("display", 151.0, 47.0),
        };
        body = body.replacen(
            &icon(base, x, y, 104.0, ink, ink.text),
            &icon(os.icon_open(on), x, y, 104.0, ink, ink.text),
            1,
        );
    }
    part(92.0, 28.0, 185.0, 116.0, &body)
}

pub fn parts(on: Computer, keep: bool, os: System, kinds: &[String], ink: &Ink) -> Vec<Part> {
    let lap = on == Computer::Laptop;
    if keep {
        // The laptop shows its keys: that is where the work goes on.
        let bays = if lap { &[] } else { kinds };
        let (_, cover) = machine(on, bays, ink);
        let plug = match on {
            Computer::Laptop => stick(66.0, 103.0, ink),
            Computer::Desktop => stick_from(282.0, 86.0, true, ink),
        };
        let (x, y) = mark(on);
        return vec![
            plug,
            disc(x, y, 12.0, ink.soft, false),
            disc(x, y, 12.0, DONE, true),
            computer(on, bays, Some(os), ink),
            computer(on, bays, None, ink),
            part(129.0, 39.0, if lap { 82.0 } else { 118.0 }, 76.0, &cover),
        ];
    }
    let (txt, paper) = (ink.text, ink.paper);
    let phone = format!(
        r#"<rect x="28" y="23" width="46" height="65" rx="10" fill="{txt}"/><rect x="32" y="28" width="38" height="51" rx="6" fill="{paper}"/><path d="M45 83h12" stroke="{paper}" stroke-width="2.4" stroke-linecap="round"/>"#
    );
    let photo = format!(
        r##"<rect x="-11" y="-9" width="22" height="18" rx="3" fill="{DONE}"/><circle cx="5" cy="-4" r="2" fill="#fff"/><path d="M-8 6L-8 3L-3 -3L2 3L5 0L9 5V6Z" fill="#fff"/>"##
    );
    let (lx, ly) = if lap { (197.0, 105.0) } else { (139.0, 117.0) };
    vec![
        part(26.0, 21.0, 50.0, 69.0, &phone),
        computer(on, kinds, None, ink),
        part(
            lx - 4.0,
            ly - 4.0,
            8.0,
            8.0,
            &format!(r##"<circle cx="{lx}" cy="{ly}" r="3" fill="#47dc94"/>"##),
        ),
        part(-12.0, -10.0, 24.0, 20.0, &photo),
        disc(0.0, 0.0, 13.0, DONE, true),
    ]
}

/// Where the cross and the tick of the stick stand.
fn mark(on: Computer) -> (f64, f64) {
    match on {
        Computer::Laptop => (73.0, 46.0),
        Computer::Desktop => (315.5, 58.0),
    }
}

pub fn poses(on: Computer, keep: bool, kinds: usize, t: f64) -> Vec<Pose> {
    let t = own(on, keep, t);
    let e = |a, b| ease(t, a, b);
    let f = |a, b, c, d| fade(t, a, b, c, d);
    let lap = on == Computer::Laptop;
    if keep {
        let way = if lap { 77.0 } else { -42.0 } * f(0.8, 1.52, 3.95, 4.74);
        let with = if lap { 0.0 } else { way };
        let grow = 0.82 + 0.18 * e(1.43, 1.72) + 0.09 * f(1.52, 1.68, 1.68, 1.92);
        let new = f(1.09, 1.28, 4.14, 4.32);
        return vec![
            Pose {
                dx: way,
                ..Pose::HOME
            },
            Pose {
                dx: with,
                ..Pose::seen(1.0 - f(1.22, 1.42, 4.18, 4.4))
            },
            Pose {
                dx: with,
                grow: (grow, grow),
                ..Pose::seen(f(1.43, 1.65, 3.96, 4.17))
            },
            Pose::seen(1.0 - new),
            Pose::seen(new),
            Pose::seen(f(0.68, 0.98, 1.58, 1.95) + f(3.4, 3.82, 4.83, 5.21)),
        ];
    }
    let two = kinds > 1;
    let p = e(1.85, 3.94);
    let arc = (std::f64::consts::PI * p).sin();
    let (wide, down) = match (lap, two) {
        (false, _) => (70.0, 64.0),
        (true, true) => (119.0, 66.0),
        (true, false) => (119.0, 52.0),
    };
    let grow = 0.7 + 0.3 * e(3.96, 4.35) + 0.1 * f(4.03, 4.22, 4.22, 4.53);
    let (sx, sy) = match (lap, two) {
        (false, _) => (143.0, 103.0),
        (true, true) => (199.0, 109.0),
        (true, false) => (202.0, 88.0),
    };
    vec![
        Pose::HOME,
        Pose::HOME,
        Pose::seen(f(3.68, 3.8, 3.94, 4.06) + f(4.12, 4.23, 4.44, 4.6)),
        Pose {
            dx: 51.0 + wide * p,
            dy: 53.0 + down * p - 25.0 * arc,
            turn: -7.0 * arc,
            ..Pose::seen(f(1.85, 2.21, 3.62, 3.94))
        },
        Pose {
            dx: sx,
            dy: sy,
            grow: (grow, grow),
            ..Pose::seen(e(3.98, 4.25))
        },
    ]
}

/// Which of the words under the picture is seen, and how much of it.
pub fn line(on: Computer, keep: bool, t: f64) -> (usize, f64) {
    let t = own(on, keep, t);
    let e = |a, b| ease(t, a, b);
    let f = |a, b, c, d| fade(t, a, b, c, d);
    let seen: Vec<f64> = match keep {
        true => vec![
            1.0 - e(0.68, 0.8),
            f(0.8, 0.9, 1.79, 1.9),
            f(1.9, 2.0, 3.44, 3.56),
            f(3.56, 3.68, 4.95, 5.08),
            e(5.08, 5.23),
        ],
        false => vec![
            1.0 - e(1.48, 1.68),
            f(1.68, 1.88, 3.83, 4.02),
            e(4.02, 4.24),
        ],
    };
    seen.into_iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0, 1.0))
}

/// Without motion: ALP-OS runs, and the photo is saved.
pub fn still(on: Computer, keep: bool) -> f64 {
    match keep {
        true => 2.6 * keep_turn(on) / TURN,
        false => keep_turn(on) + 5.5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: [Computer; 2] = [Computer::Laptop, Computer::Desktop];

    #[test]
    fn one_plays_while_the_other_waits() {
        for on in ON {
            let middle = keep_turn(on) / 2.0;
            assert_eq!(poses(on, false, 1, middle), poses(on, false, 1, 0.0));
            let later = keep_turn(on) + 3.0;
            assert_eq!(poses(on, true, 1, later), poses(on, true, 1, 0.0));
            assert_ne!(poses(on, false, 1, later), poses(on, false, 1, 0.0));
        }
    }

    #[test]
    fn the_still_picture_says_the_point() {
        for on in ON {
            // ALP-OS runs from the stick.
            let v = poses(on, true, 1, still(on, true));
            assert_eq!((v[3].alpha, v[4].alpha), (0.0, 1.0));
            assert_eq!(line(on, true, still(on, true)).0, 2);
            assert_eq!(line(on, false, still(on, false)).0, 2);
        }
    }

    #[test]
    fn the_old_system_is_on_the_screen() {
        let ink = Ink::card(false);
        for on in ON {
            let v = parts(on, true, System::Windows, &["SSD".into()], &ink);
            assert_ne!(v[3].svg, v[4].svg);
            assert_eq!(v.len(), poses(on, true, 1, 0.0).len());
            let v = parts(on, false, System::Windows, &["SSD".into()], &ink);
            assert_eq!(v.len(), poses(on, false, 1, 0.0).len());
        }
    }

    #[test]
    fn a_desktop_gets_its_stick_from_the_right() {
        let v = parts(
            Computer::Desktop,
            true,
            System::MacOs,
            &[],
            &Ink::card(false),
        );
        assert!(v[0].x >= 281.0 && v[0].x + v[0].w <= SIZE.0, "{:?}", v[0]);
    }
}
