// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where the knob of "Slide to ..." sits in its bar (demo 0.28): a 48 px
//! knob in a 56 px bar, with the same gap at the start, at the end, above
//! and below. Pure numbers here; the GTK slide is `dialogs::Slide`.

/// The gap round the knob, in pixels at scale 1.0.
pub const GAP: i32 = 4;

/// The knob's travel, in pixels: all of the bar but the knob and its gaps.
pub fn travel(track: i32, knob: i32, gap: i32) -> f64 {
    f64::from((track - knob - 2 * gap).max(1))
}

/// Where things are, in pixels from the start of the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub knob: i32,
    /// How wide the tinted part behind the knob is.
    pub fill: i32,
}

/// The place for `p`, from 0.0 (the start) to 1.0 (confirmed).
pub fn place(p: f64, track: i32, knob: i32, gap: i32) -> Place {
    let moved = (p.clamp(0.0, 1.0) * travel(track, knob, gap)).round() as i32;
    let x = moved + gap;
    Place {
        knob: x,
        fill: if moved == 0 { 0 } else { x + knob + gap },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_knob_stays_inside_the_bar_with_an_even_gap() {
        // 100, 125 and 150 percent text.
        for (track, knob, gap) in [(440, 48, 4), (550, 60, 5), (660, 72, 6)] {
            assert_eq!(place(0.0, track, knob, gap), Place { knob: gap, fill: 0 });
            let end = place(1.0, track, knob, gap);
            assert_eq!(track - (end.knob + knob), gap);
            assert_eq!(end.fill, track);
            for i in 0..=100 {
                let at = place(f64::from(i) / 100.0, track, knob, gap);
                assert!(at.knob >= gap && at.knob + knob + gap <= track, "{at:?}");
            }
        }
    }

    #[test]
    fn before_it_is_drawn_and_past_its_ends_it_stays_put() {
        assert_eq!(place(0.0, 0, 0, 4).knob, 4);
        assert_eq!(place(-1.0, 440, 48, 4), place(0.0, 440, 48, 4));
        assert_eq!(place(2.0, 440, 48, 4), place(1.0, 440, 48, 4));
    }
}
