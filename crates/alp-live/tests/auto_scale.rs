// SPDX-License-Identifier: AGPL-3.0-or-later

//! `display::auto_scale` over screen widths 1024..3840 px and physical
//! widths 200..800 mm (batch K89 task K2, local model; reviewed).
//!
//! Rules: never below 100 %; screens of 1920 px or more never below
//! 125 %; the result is always one of `prefs::SCALES`; for one pixel width
//! a smaller panel (denser pixels) never gets a smaller scale.

use alp_live::{display::auto_scale, prefs::SCALES};

fn floor(px: u32) -> u16 {
    if px >= 1920 { 125 } else { 100 }
}

#[test]
fn every_size_gets_an_allowed_scale_above_its_floor() {
    for px in (1024..=3840).step_by(64) {
        for mm in (200..=800).step_by(25) {
            let scale = auto_scale(Some(mm), Some(px));
            assert!(scale >= floor(px), "px={px} mm={mm}: {scale}");
            assert!(SCALES.contains(&scale), "px={px} mm={mm}: {scale}");
        }
    }
}

#[test]
fn denser_pixels_never_get_a_smaller_scale() {
    for px in (1024..=3840).step_by(64) {
        let mut last = 0;
        // From the widest panel to the narrowest: dots per mm go up.
        for mm in (200..=800).rev().step_by(25) {
            let scale = auto_scale(Some(mm), Some(px));
            assert!(scale >= last, "px={px} mm={mm}: {scale} after {last}");
            last = scale;
        }
    }
}

#[test]
fn unknown_sizes_still_get_an_allowed_scale() {
    for (mm, px) in [
        (None, None),
        (Some(300), None),
        (None, Some(2560)),
        (None, Some(1024)),
    ] {
        let scale = auto_scale(mm, px);
        assert!(SCALES.contains(&scale), "{mm:?} {px:?}: {scale}");
        assert!(scale >= 100, "{mm:?} {px:?}: {scale}");
    }
    assert!(auto_scale(None, Some(2560)) >= 125);
}
